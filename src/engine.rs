use crate::{
    Result,
    bus::Bus,
    channel::{Channel, Message},
    config::{Kind, Workspace, bytes, hex},
    diag::{self, Exchange},
    j1939,
    terminal::Terminal,
    trace::Trace,
};
use serde_json::{Value, json};
use std::{
    sync::mpsc::{self, RecvTimeoutError, SyncSender},
    thread,
    time::Duration,
};

mod history;
mod layers;
#[cfg(feature = "desktop")]
mod responder;
pub type TxReceipt = mpsc::Sender<Result<u64>>;

pub struct Engine {
    pub ws: Workspace,
    buses: Vec<Bus>,
    devices: crate::io::Devices,
    revision: u64,
    next_request: u64,
    trace: Trace,
}
pub fn string<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Missing {key}"))
}
impl Engine {
    pub fn new() -> Self {
        Self {
            ws: Workspace::default(),
            buses: vec![],
            devices: Default::default(),
            revision: 0,
            next_request: 0,
            trace: Trace::new(),
        }
    }
    pub fn configure(&mut self, mut ws: Workspace, replace: bool) -> Result<()> {
        if replace && self.buses.iter().any(Bus::serving) {
            return Err("Stop the responder before reconfiguring the workspace".into());
        }
        ws.validate()?;
        for layer in &mut ws.nodes {
            if layer.kind == Kind::Terminal {
                layer.terminal.get_or_insert_default();
            }
            if matches!(layer.kind, Kind::Uds | Kind::Kwp) && layer.message.is_none() {
                layer.message = Some(layer.tester_present().into());
            }
        }
        let mut next = ws
            .nodes
            .iter()
            .filter(|n| n.parent.is_empty())
            .map(|n| Bus::new(n, &ws))
            .collect::<Result<Vec<_>>>()?;
        if !replace {
            for bus in &self.buses {
                if bus.busy() && !next.iter().any(|n| bus.unchanged(n)) {
                    return Err(format!(
                        "{} is busy. Finish or disconnect before reconfiguring.",
                        bus.cfg.name
                    ));
                }
            }
            let history = self.backfill(&next)?;
            for n in &mut next {
                if let Some(old) = self.buses.iter_mut().find(|b| b.cfg.id == n.cfg.id) {
                    if old.unchanged(n) {
                        std::mem::swap(n, old)
                    } else {
                        n.terminal = old.terminal.take();
                        if let Err(msg) = n.reuse(old) {
                            n.error = Some(msg)
                        }
                        if !n.online()
                            && let Some(term) = &mut n.terminal
                        {
                            term.reset_stream();
                        }
                    }
                }
            }
            self.trace.append(history);
        } else {
            self.trace.clear()
        }
        self.buses = next;
        self.ws = ws;
        self.attach_terminals();
        self.revision += 1;
        Ok(())
    }
    fn attach_terminals(&mut self) {
        for bus in &mut self.buses {
            let previous = bus.terminal.take();
            if let Some(layer) = self
                .ws
                .children(&bus.cfg.id)
                .find(|n| n.kind == Kind::Terminal)
            {
                bus.terminal = Some(Terminal::attach(previous, layer, &self.trace));
            }
        }
    }
    fn terminal(&mut self, id: &str) -> Result<&mut Terminal> {
        if self.ws.get(id)?.kind != Kind::Terminal {
            return Err("Select a terminal layer".into());
        }
        let index = self.index(id)?;
        self.buses[index]
            .terminal
            .as_mut()
            .ok_or_else(|| "Missing terminal".into())
    }
    fn index(&self, id: &str) -> Result<usize> {
        let root = self.ws.root(id)?;
        self.buses
            .iter()
            .position(|b| b.cfg.id == root.id)
            .ok_or_else(|| "Missing interface".into())
    }
    fn channel(&mut self, id: &str) -> Result<&mut Channel> {
        let index = self.index(id)?;
        self.buses[index]
            .channels
            .iter_mut()
            .find(|c| c.contains(id))
            .ok_or_else(|| "Expected transport or diagnostic layer".into())
    }
    pub fn poll(&mut self) -> bool {
        let mut did_work = false;
        for bus in &mut self.buses {
            match bus.poll(&mut self.trace, &mut self.next_request) {
                Ok(work) => did_work |= work,
                Err(e) => {
                    self.trace.error(&bus.cfg.id, &e);
                    bus.disconnect(Some(e))
                }
            }
        }
        did_work
    }
    fn connect(&mut self, idx: usize) -> Result<()> {
        let id = &self.buses[idx].cfg.device;
        let extended = id.starts_with("j2534:")
            && self
                .buses
                .iter()
                .any(|bus| bus.cfg.device == *id && !bus.cfg.interface.is_empty());
        let bus = &mut self.buses[idx];
        bus.open(&mut self.devices, extended)
            .inspect_err(|e| bus.error = Some(e.clone()))
    }
    fn set_device(&mut self, id: &str, connect: bool) -> Result<()> {
        let indices = self
            .buses
            .iter()
            .enumerate()
            .filter_map(|(i, b)| (b.cfg.device == id).then_some(i))
            .collect::<Vec<_>>();
        if indices.is_empty() {
            return Err("Unknown workspace device".into());
        }
        let mut opened: Vec<usize> = vec![];
        for i in indices {
            if !connect {
                self.buses[i].disconnect(None);
            } else if !self.buses[i].online() {
                if let Err(e) = self.connect(i) {
                    // Leave previously running siblings and their requests intact.
                    for j in opened {
                        self.buses[j].disconnect(None);
                    }
                    return Err(format!("{}: {e}", self.buses[i].cfg.name));
                }
                opened.push(i);
            }
        }
        Ok(())
    }
    fn state(&self, revision: Option<u64>) -> Value {
        let now = self.trace.now();
        let mut state = json!({
            "revision": self.revision,
            "buses": self.buses.iter().map(|b| b.status(now)).collect::<Vec<_>>(),
            "latest": self.trace.seq(),
            "retained": self.trace.capture.len(),
            "retained_bytes": self.trace.used_bytes(),
            "lost": self.trace.capture.lost,
        });
        if revision != Some(self.revision) {
            state["workspace"] = json!(self.ws)
        }
        state
    }
    fn send(&mut self, args: &Value, receipt: Option<TxReceipt>) -> Result<Value> {
        let id = string(args, "layer")?;
        self.ws.active(id)?;
        let index = self.index(id)?;
        if !self.buses[index].online() {
            return Err("Interface disconnected".into());
        }
        if self.buses[index].recovering() {
            return Err("CAN recovering. Wait for the interface to resume.".into());
        }
        let kind = self.ws.get(id)?.kind;
        if kind == Kind::Can && args.get("can_id").is_none() {
            return Err("Supply can_id when sending a CAN frame".into());
        }
        let pgn = match kind {
            Kind::J1939Tp => Some(j1939::parse(string(args, "pgn")?)?),
            _ if args.get("pgn").is_some() => return Err("Supply pgn only for J1939-TP".into()),
            Kind::J1939 => Some(commkit_diag_sae_j1939::Pgn::REQUEST),
            _ => None,
        };
        let typed = args.get("service").is_some();
        let terminal_input = args.get("text").is_some() || args.get("key").is_some();
        if !terminal_input
            && (typed == args.get("data").is_some() || typed != args.get("fields").is_some())
        {
            return Err("Supply either data or both service and fields".into());
        }
        if kind != Kind::Can && args["can_id"].as_str().is_some_and(|v| !v.is_empty()) {
            return Err("can_id is for CAN interfaces only".into());
        }
        if typed && !kind.diagnostic() {
            return Err("Service fields require a diagnostic layer".into());
        }
        let data = if terminal_input {
            self.terminal(id)?.input(args)?
        } else if typed {
            diag::encode(kind, string(args, "service")?, &args["fields"])?
        } else {
            bytes(string(args, "data")?)?
        };
        let wire = hex(&data);
        let mut request = None;
        if matches!(kind, Kind::Can | Kind::Uart | Kind::Terminal) {
            let b = &mut self.buses[index];
            let p = b.raw_packet(args["can_id"].as_str().unwrap_or(""), data)?;
            b.queue(p, receipt)?
        } else {
            let exchange = if kind.diagnostic() {
                self.next_request += 1;
                request = Some(self.next_request);
                Some(Exchange::new(
                    self.ws.get(id)?,
                    self.next_request,
                    data.clone(),
                    typed,
                    false,
                )?)
            } else {
                None
            };
            let channel = self.channel(id)?;
            let message = Message::new(data, pgn);
            channel.start(message, exchange)?;
            if !kind.diagnostic() {
                channel.tx_receipt = receipt;
            }
        }
        let mut result =
            json!({"accepted":true,"data":wire,"request":request,"after":self.trace.seq()});
        if let Some(pg) = pgn {
            result["pgn"] = json!(j1939::id(pg));
        }
        Ok(result)
    }
    fn check_revision(&self, method: &str, a: &Value) -> Result<()> {
        let revision = a["revision"].as_u64();
        if a.get("revision").is_some() && revision.is_none() && method != "sync" {
            return Err("Invalid workspace revision".into());
        }
        if revision.is_some_and(|r| r != self.revision)
            && method != "sync"
            && method != "workspace_state"
        {
            return Err("Workspace changed. Refresh the configuration.".into());
        }
        Ok(())
    }
    pub(crate) fn analyze_rows(ws: &Workspace, mut page: Value) -> Value {
        let obd: Vec<_> = ws
            .nodes
            .iter()
            .filter(|n| n.kind == Kind::Obd)
            .map(|n| n.id.as_str())
            .collect();
        let annotate = |row: &mut Value| {
            if let Some(pgn) = row["pgn"].as_str().and_then(|s| j1939::parse(s).ok()) {
                if let Some(data) = row["data"].as_str().and_then(|s| bytes(s).ok()) {
                    row["decoded"] = j1939::analyze(pgn, &data);
                }
            } else if row["id"].as_str().is_some_and(|id| obd.contains(&id)) {
                crate::obd::annotate(row);
            }
        };
        if let Some(rows) = page.get_mut("events").and_then(Value::as_array_mut) {
            rows.iter_mut().for_each(annotate);
        } else if let Some(event) = page.get_mut("event") {
            annotate(event)
        }
        page
    }
    pub fn call(&mut self, method: &str, a: Value) -> Result<Value> {
        self.check_revision(method, &a)?;
        let revision = a["revision"].as_u64();
        let id = a["layer"].as_str().unwrap_or_default();
        match method {
            "workspace_state" => Ok(self.state(None)),
            #[cfg(feature = "desktop")]
            "buffer_clear" => {
                self.trace.clear();
                Ok(self.state(None))
            }
            #[cfg(feature = "desktop")]
            "buffer_settings" => {
                if let Some(value) = a.get("limits") {
                    let limits =
                        serde_json::from_value::<crate::trace::BufferLimits>(value.clone())
                            .map_err(|e| e.to_string())?
                            .validate()?;
                    if !self.trace.fits(limits) {
                        return Err("The current capture exceeds those limits. Save and clear the buffer before reducing its size.".into());
                    }
                    crate::settings::save(limits)?;
                    self.trace.limits = limits;
                }
                Ok(
                    json!({"limits":self.trace.limits,"rows":self.trace.capture.len(),"bytes":self.trace.used_bytes()}),
                )
            }
            "layer_status" => self.layer_status(id),
            "terminal_configure" => {
                let mut args = a;
                args["type"] = json!("Terminal");
                self.configure_layer(method, &args)
            }
            "terminal_read" | "terminal_wait" => Ok(self.terminal(id)?.read(&a)),
            "terminal_clear" => {
                self.terminal(id)?.clear();
                Ok(json!({"cleared":true}))
            }
            "terminal_write" | "terminal_key" => self.send(&a, None),
            "interface_configure" | "transport_configure" | "diagnostic_configure" => {
                self.configure_layer(method, &a)
            }
            "layer_remove" => self.remove_layer(id, a["cascade"] == true),
            "workspace_validate" => {
                let mut preview = Engine::new();
                let ws =
                    serde_json::from_value(a["workspace"].clone()).map_err(|e| e.to_string())?;
                preview.configure(ws, false)?;
                Ok(
                    json!({"valid":true,"interfaces":preview.buses.len(),"layers":preview.ws.nodes.len()}),
                )
            }
            "workspace_apply" | "workspace_load" => {
                let ws =
                    serde_json::from_value(a["workspace"].clone()).map_err(|e| e.to_string())?;
                self.configure(ws, method == "workspace_load")?;
                Ok(self.state(None))
            }
            "device_connect" | "device_disconnect" => {
                self.set_device(string(&a, "device")?, method == "device_connect")?;
                Ok(self.state(None))
            }
            "interface_connect" | "interface_disconnect" => {
                if !self.ws.get(id)?.parent.is_empty() {
                    return Err("Specify the physical interface ID".into());
                }
                let idx = self.index(id)?;
                if method == "interface_connect" {
                    self.connect(idx)?;
                } else {
                    self.buses[idx].disconnect(None)
                }
                Ok(self.state(None))
            }
            "filters" | "filters_configure" => {
                if method == "filters_configure" {
                    let filters =
                        serde_json::from_value(a.get("filters").ok_or("Missing filters")?.clone())
                            .map_err(|e| e.to_string())?;
                    self.configure_filters(id, filters)?;
                }
                let bus = &self.buses[self.index(id)?];
                let mut view = bus.filters.as_ref().ok_or("Expected CAN")?.view(
                    &self.ws,
                    bus.online() && !bus.recovering(),
                    bus.monitoring(),
                );
                view["revision"] = json!(self.revision);
                view["root"] = json!(bus.cfg.id);
                view["filters"] = json!(bus.cfg.filters);
                Ok(view)
            }
            "can_monitor" | "monitor_open" | "monitor_close" | "monitor_update" => {
                let Some(bus) = self
                    .buses
                    .iter_mut()
                    .find(|b| b.cfg.id == id && b.cfg.kind == Kind::Can)
                else {
                    return if method == "monitor_open" || method == "can_monitor" {
                        Err("Select a CAN interface".into())
                    } else {
                        Ok(Value::Null)
                    };
                };
                if method == "can_monitor" {
                    let owner = a["owner"].as_u64().unwrap_or_default();
                    let mut args = a.clone();
                    args["paged"] = json!(true);
                    match a["action"].as_str().unwrap_or("read") {
                        "open" => {
                            bus.set_monitor(true, Some(owner))?;
                            args["action"] = json!("");
                        }
                        "close" => {
                            bus.set_monitor(false, Some(owner))?;
                            return Ok(json!({"closed":true}));
                        }
                        "read" => args["action"] = json!(""),
                        _ => (),
                    }
                    let monitor = bus
                        .agent_monitors
                        .get_mut(&owner)
                        .ok_or("Open the CAN monitor first")?;
                    let mut page = monitor.update(&args, self.trace.timestamp_us())?;
                    page["connected"] = json!(bus.online());
                    page["recovering"] = json!(bus.recovering());
                    return Ok(page);
                }
                if method != "monitor_update" {
                    bus.set_monitor(method == "monitor_open", None)?;
                    return Ok(json!(bus.cfg.name));
                }
                let Some(monitor) = &mut bus.monitor else {
                    return Ok(Value::Null);
                };
                let mut page = monitor.update(&a, self.trace.timestamp_us())?;
                page["name"] = json!(bus.cfg.name);
                page["connected"] = json!(bus.online());
                page["recovering"] = json!(bus.recovering());
                Ok(page)
            }
            "send" => self.send(&a, None),
            "tester_present" => {
                let enabled = a["enabled"].as_bool().ok_or("Expected enabled flag")?;
                let l = self.ws.get(id)?;
                if matches!(l.kind, Kind::Obd | Kind::J1939) {
                    return Err("This protocol does not use Tester Present".into());
                }
                if !l.kind.diagnostic() {
                    return Err("Select a diagnostic client".into());
                }
                if enabled {
                    self.ws.active(id)?;
                    if !self.buses[self.index(id)?].online() {
                        return Err("Interface disconnected".into());
                    }
                    if self.buses[self.index(id)?].recovering() {
                        return Err("CAN recovering. Wait for the interface to resume.".into());
                    }
                }
                let deadline = self.trace.now() + u64::from(l.interval) * 1000;
                if enabled && self.channel(id)?.server.is_some() {
                    return Err("Endpoint is serving requests".into());
                }
                self.channel(id)?.diagnostic(id)?.timer = enabled.then_some(deadline);
                Ok(self.state(None))
            }
            "request_result" => {
                let request = a["request"].as_u64().ok_or("Missing request")?;
                let ch = self.channel(id)?;
                if ch.waiting(id, request) {
                    return Ok(json!({"request":request,"status":"waiting"}));
                }
                ch.diagnostic(id)?
                    .results
                    .iter()
                    .find(|r| r["request"] == request)
                    .cloned()
                    .ok_or_else(|| "Request unavailable or expired".into())
            }
            "sync" => {
                let mut state = self.state(revision);
                state["timestamp_us"] = json!(self.trace.timestamp_us());
                let ids = serde_json::from_value(a["layers"].clone()).map_err(|e| e.to_string())?;
                state["view"] = self.trace.summary(ids, a["anchor"].as_u64().unwrap_or(0));
                Ok(state)
            }
            "trace_page" => {
                let ids = serde_json::from_value(a["layers"].clone()).map_err(|e| e.to_string())?;
                Ok(Self::analyze_rows(
                    &self.ws,
                    self.trace.page(
                        ids,
                        a["start"].as_u64().map(|s| s as usize),
                        a["limit"].as_u64().unwrap_or(128) as usize,
                    ),
                ))
            }
            "trace_read" | "receive" => {
                let receive = method == "receive";
                let mut ids: Vec<String> = if receive {
                    let layer = self.ws.get(id)?;
                    if layer.kind != Kind::Can && a.get("can_id").is_some() {
                        return Err("CAN ID matching requires a CAN layer".into());
                    }
                    if !matches!(layer.kind, Kind::J1939Tp | Kind::J1939) && a.get("pgn").is_some()
                    {
                        return Err("PGN matching requires a J1939 layer".into());
                    }
                    vec![id.into()]
                } else {
                    serde_json::from_value(a.get("layers").cloned().unwrap_or(json!([])))
                        .map_err(|e| e.to_string())?
                };
                // Terminal bytes are recorded once, under the parent UART.
                for id in &mut ids {
                    if let Ok(layer) = self.ws.get(id)
                        && layer.kind == Kind::Terminal
                    {
                        id.clone_from(&layer.parent);
                    }
                }
                let dir = a["dir"].as_str().or(receive.then_some("RX"));
                let can = a["can_id"]
                    .as_str()
                    .map(crate::config::can_id)
                    .transpose()?
                    .map(crate::config::id_text);
                let pgn = a
                    .get("pgn")
                    .map(|_| j1939::parse(string(&a, "pgn")?))
                    .transpose()?;
                let prefix = hex(&bytes(a["prefix"].as_str().unwrap_or(""))?);
                let request = a["request"].as_u64();
                Ok(Self::analyze_rows(
                    &self.ws,
                    self.trace.read(
                        a["after"]
                            .as_u64()
                            .unwrap_or(if receive { self.trace.seq() } else { 0 }),
                        a["limit"].as_u64().unwrap_or(if receive { 1 } else { 256 }) as usize,
                        ids,
                        |row| {
                            dir.is_none_or(|d| row.dir == d)
                                && can.as_ref().is_none_or(|c| &row.can == c)
                                && request.is_none_or(|r| row.request == Some(r))
                                && pgn.is_none_or(|pg| row.pgn == Some(pg))
                                && row.data.starts_with(&prefix)
                        },
                    ),
                ))
            }
            "trace_inspect" => Ok(Self::analyze_rows(
                &self.ws,
                self.trace.inspect(a["seq"].as_u64().ok_or("Missing seq")?),
            )),
            _ => Err("Unknown operation".into()),
        }
    }
}
type Command = Box<dyn FnOnce(&mut Engine) + Send>;
#[derive(Clone)]
pub struct Client(SyncSender<Command>, u64);
impl Client {
    pub fn peer(&self) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(self.0.clone(), NEXT.fetch_add(1, Ordering::Relaxed))
    }
    pub fn close_agent_monitors(&self) -> Result<()> {
        let owner = self.1;
        self.execute(move |e| {
            for bus in &mut e.buses {
                bus.release_monitor(owner, &mut e.trace);
            }
            Ok(())
        })
    }
    // Enqueue and subscribe to this exact transmission in one worker command.
    // The caller waits outside the bus worker, leaving I/O and the GUI responsive.
    pub fn submit(
        &self,
        args: Value,
        diagnostic: bool,
    ) -> Result<(Value, mpsc::Receiver<Result<u64>>)> {
        let (tx, rx) = mpsc::channel();
        let accepted = self.execute(move |engine| {
            engine.check_revision("send", &args)?;
            if diagnostic && !engine.ws.get(string(&args, "layer")?)?.kind.diagnostic() {
                return Err("Select a diagnostic layer".into());
            }
            engine.send(&args, Some(tx))
        })?;
        Ok((accepted, rx))
    }
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::sync_channel::<Command>(64);
        thread::Builder::new()
            .name("commkit".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let mut engine = Engine::new();
                #[cfg(feature = "desktop")]
                {
                    engine.trace.limits = crate::settings::load();
                }
                loop {
                    let work = engine.poll();
                    let delay = if work {
                        Duration::ZERO
                    } else if engine.buses.iter().any(Bus::online) {
                        Duration::from_micros(500)
                    } else {
                        Duration::from_secs(1)
                    };
                    match rx.recv_timeout(delay) {
                        Ok(cmd) => cmd(&mut engine),
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .expect("commkit worker");
        Self(tx, 0)
    }
    pub fn call(&self, method: &str, mut args: Value) -> Result<Value> {
        match method {
            "interfaces" | "devices" => return Ok(crate::io::discover(method == "devices")),
            "services" => return diag::describe_services(&args),
            "editor_catalog" => return Ok(diag::editor_catalog(diag::protocol(&args)?)),
            "j1939_groups" => {
                return Ok(Value::Array(
                    commkit_diag_sae_j1939::PGNS
                        .iter()
                        .map(|g| json!([j1939::id(g.pgn), j1939::name(g.pgn)]))
                        .collect(),
                ));
            }
            "j1939_decode" => {
                return Ok(j1939::analyze(
                    j1939::parse(string(&args, "pgn")?)?,
                    &bytes(string(&args, "data")?)?,
                ));
            }
            "obd_decode" => return Ok(crate::obd::analyze(&bytes(string(&args, "data")?)?)),
            "request_fields" => {
                let kind = diag::protocol(&args)?;
                return Ok(diag::request_fields(kind, &bytes(string(&args, "data")?)?)
                    .unwrap_or(Value::Null));
            }
            "encode" => {
                let kind = diag::protocol(&args)?;
                let data = diag::encode(kind, string(&args, "service")?, &args["fields"])?;
                if kind == Kind::J1939 {
                    return Ok(
                        json!({"pgn":j1939::id(commkit_diag_sae_j1939::Pgn::REQUEST), "data":hex(&data)}),
                    );
                }
                return Ok(json!({"data": hex(&data)}));
            }
            _ => {}
        }
        if method == "can_monitor" {
            args["owner"] = json!(self.1);
        }
        let method = method.to_owned();
        self.execute(move |engine| engine.call(&method, args))
    }
    fn execute<T: Send + 'static>(
        &self,
        task: impl FnOnce(&mut Engine) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.0
            .send(Box::new(move |engine| {
                let _ = tx.send(task(engine));
            }))
            .map_err(|_| "Session closed")?;
        rx.recv().map_err(|_| "Session closed")?
    }
    // Copy block handles in a single worker turn. Sorting, matching and formatting
    // run on the desktop dispatcher so a long search cannot delay physical I/O.
    #[cfg(feature = "desktop")]
    pub fn view_snapshot(
        &self,
        revision: Option<u64>,
        cached: Option<u64>,
        sync: bool,
    ) -> Result<(Value, crate::trace::Capture, Option<Workspace>)> {
        self.execute(move |e| {
            let mut state = if sync {
                let mut state = e.state(revision);
                state["timestamp_us"] = json!(e.trace.timestamp_us());
                state
            } else {
                json!({"revision":e.revision,"latest":e.trace.seq()})
            };
            state["lost"] = json!(e.trace.capture.lost);
            Ok((
                state,
                e.trace.capture.clone(),
                (cached != Some(e.revision)).then(|| e.ws.clone()),
            ))
        })
    }
    #[cfg(feature = "desktop")]
    pub fn snapshot(&self, revision: Option<u64>) -> Result<(Workspace, crate::trace::Capture)> {
        self.execute(move |e| {
            if revision.is_some_and(|r| r != e.revision) {
                return Err("Workspace changed, retry Save".into());
            }
            Ok((e.ws.clone(), e.trace.capture.clone()))
        })
    }
    #[cfg(feature = "desktop")]
    pub fn restore(
        &self,
        revision: u64,
        ws: Workspace,
        mut trace: Trace,
        next_request: u64,
    ) -> Result<Value> {
        self.execute(move |e| {
            if e.revision != revision {
                return Err("Workspace changed, retry Load".into());
            }
            if !trace.fits(e.trace.limits) {
                return Err(e.trace.limits.too_small());
            }
            trace.limits = e.trace.limits;
            e.configure(ws, true)?;
            trace.resume();
            e.trace = trace;
            for bus in &mut e.buses {
                bus.terminal = None;
            }
            e.attach_terminals();
            e.next_request = e.next_request.max(next_request);
            Ok(e.state(None))
        })
    }
}
