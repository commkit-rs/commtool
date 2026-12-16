use crate::{
    Result,
    bus::Bus,
    channel::Channel,
    config::{Kind, Workspace, bytes, hex},
    diag::{self, Exchange},
    trace::Trace,
};
use serde_json::{Value, json};
use std::{
    sync::mpsc::{self, RecvTimeoutError, SyncSender},
    thread,
    time::Duration,
};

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
    pub fn configure(&mut self, ws: Workspace, replace: bool) -> Result<()> {
        ws.validate()?;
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
            for n in &mut next {
                if let Some(old) = self.buses.iter_mut().find(|b| b.cfg.id == n.cfg.id) {
                    if old.unchanged(n) {
                        std::mem::swap(n, old)
                    } else if let Err(msg) = n.reuse(old) {
                        n.error = Some(msg)
                    }
                }
            }
        } else {
            self.trace.clear()
        }
        self.buses = next;
        self.ws = ws;
        self.revision += 1;
        Ok(())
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
            .find(|c| c.layer.id == id || c.diag.as_ref().is_some_and(|d| d.id == id))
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
        let mut state = json!({"revision":self.revision,"buses":self.buses.iter().map(|b|b.status(now)).collect::<Vec<_>>(),"latest":self.trace.seq(),"retained":self.trace.capture.len(),"lost":self.trace.capture.lost});
        if revision != Some(self.revision) {
            state["workspace"] = json!(self.ws)
        }
        state
    }
    fn send(&mut self, args: &Value) -> Result<Value> {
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
        let typed = args.get("service").is_some();
        if typed && !kind.diagnostic() {
            return Err("Service fields require a diagnostic layer".into());
        }
        let data = if typed {
            diag::encode(kind, string(args, "service")?, &args["fields"])?
        } else {
            bytes(string(args, "data")?)?
        };
        let wire = hex(&data);
        let mut request = None;
        if matches!(kind, Kind::Can | Kind::Uart) {
            let b = &mut self.buses[index];
            let p = b.raw_packet(args["can_id"].as_str().unwrap_or(""), data)?;
            b.queue(p)?
        } else {
            let exchange = if kind.diagnostic() {
                self.next_request += 1;
                request = Some(self.next_request);
                Some(Exchange::new(
                    kind,
                    self.next_request,
                    data.clone(),
                    typed,
                    false,
                )?)
            } else {
                None
            };
            self.channel(id)?.start(data, exchange)?
        }
        Ok(json!({"accepted":true,"data":wire,"request":request,"after":self.trace.seq()}))
    }
    pub fn call(&mut self, method: &str, a: Value) -> Result<Value> {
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
        let id = a["layer"].as_str().unwrap_or_default();
        match method {
            "workspace_state" => Ok(self.state(None)),
            "workspace_apply" | "workspace_load" => {
                let ws =
                    serde_json::from_value(a["workspace"].clone()).map_err(|e| e.to_string())?;
                self.configure(ws, method == "workspace_load")?;
                Ok(self.state(None))
            }
            "demo" => {
                self.configure(Workspace::demo(), true)?;
                for i in 0..self.buses.len() {
                    self.connect(i)?
                }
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
            "filters" => {
                let bus = &self.buses[self.index(id)?];
                Ok(bus.filters.as_ref().ok_or("Expected CAN")?.view(
                    &self.ws,
                    bus.online(),
                    bus.monitor.is_some(),
                ))
            }
            "monitor_open" | "monitor_close" | "monitor_update" => {
                let Some(bus) = self
                    .buses
                    .iter_mut()
                    .find(|b| b.cfg.id == id && b.cfg.kind == Kind::Can)
                else {
                    return if method == "monitor_open" {
                        Err("Select a CAN interface".into())
                    } else {
                        Ok(Value::Null)
                    };
                };
                if method != "monitor_update" {
                    bus.set_monitor(method == "monitor_open")?;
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
            "send" => self.send(&a),
            "virtual_receive" => {
                let index = self.index(id)?;
                let bus = &mut self.buses[index];
                if !bus.online() || !bus.cfg.device.starts_with("virtual-") {
                    return Err("Expected a connected virtual interface".into());
                }
                let p = bus.raw_packet(
                    a["can_id"].as_str().unwrap_or(""),
                    bytes(string(&a, "data")?)?,
                )?;
                bus.receive(&p, &mut self.trace);
                Ok(json!({"received":true}))
            }
            "tester_present" => {
                let enabled = a["enabled"].as_bool().ok_or("Expected enabled flag")?;
                let l = self.ws.get(id)?;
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
                self.channel(id)?.timer = enabled.then_some(deadline);
                Ok(self.state(None))
            }
            "request_result" => {
                let request = a["request"].as_u64().ok_or("Missing request")?;
                let ch = self.channel(id)?;
                if ch.waiting(request) {
                    return Ok(json!({"request":request,"status":"waiting"}));
                }
                ch.results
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
                Ok(self.trace.page(
                    ids,
                    a["start"].as_u64().map(|s| s as usize),
                    a["limit"].as_u64().unwrap_or(128) as usize,
                ))
            }
            "trace_read" => {
                let ids: Vec<String> =
                    serde_json::from_value(a.get("layers").cloned().unwrap_or(json!([])))
                        .map_err(|e| e.to_string())?;
                Ok(self.trace.read(
                    a["after"].as_u64().unwrap_or(0),
                    a["limit"].as_u64().unwrap_or(256) as usize,
                    ids,
                ))
            }
            "trace_inspect" => Ok(self.trace.inspect(a["seq"].as_u64().ok_or("Missing seq")?)),
            _ => Err("Unknown operation".into()),
        }
    }
}
type Command = Box<dyn FnOnce(&mut Engine) + Send>;
#[derive(Clone)]
pub struct Client(SyncSender<Command>);
impl Client {
    pub fn spawn() -> Self {
        let (tx, rx) = mpsc::sync_channel::<Command>(64);
        thread::Builder::new()
            .name("commkit".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let mut engine = Engine::new();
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
        Self(tx)
    }
    pub fn call(&self, method: &str, args: Value) -> Result<Value> {
        match method {
            "interfaces" | "devices" => return Ok(crate::io::discover(method == "devices")),
            "services" => return Ok(diag::catalog(diag::protocol(&args)?)),
            "encode" => {
                let kind = diag::protocol(&args)?;
                let data = diag::encode(kind, string(&args, "service")?, &args["fields"])?;
                return Ok(json!({"data": hex(&data)}));
            }
            _ => {}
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
    #[cfg(feature = "desktop")]
    pub fn snapshot(&self, revision: u64) -> Result<(Workspace, crate::trace::Capture)> {
        self.execute(move |e| {
            if e.revision != revision {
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
            e.configure(ws, true)?;
            trace.resume();
            e.trace = trace;
            e.next_request = e.next_request.max(next_request);
            Ok(e.state(None))
        })
    }
}
