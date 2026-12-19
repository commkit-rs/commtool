use super::{Client, Result, Value, json, logfile};
use crate::{
    catfish::{Profile, Rules},
    config::Workspace,
    engine::string,
    trace::Capture,
};
use std::fs::File;

#[derive(Default)]
pub struct Session {
    running: Option<Run>,
    workspace: Workspace,
    file: Option<(Workspace, Capture)>,
}

struct Run {
    layer: String,
    ids: Vec<usize>,
    next_id: usize,
}

impl Run {
    fn replace(
        &mut self,
        client: &Client,
        mut rules: Rules,
        count: usize,
        removed: Option<usize>,
        reload: bool,
    ) -> Result<()> {
        let mut ids = if reload { Vec::new() } else { self.ids.clone() };
        if let Some(i) = removed {
            if i >= ids.len() {
                return Err("Unknown rule".into());
            }
            ids.remove(i);
        }
        let added = count.checked_sub(ids.len()).ok_or("Rule list changed")?;
        let next = self.next_id + added;
        ids.extend(self.next_id..next);
        rules.bind_ids(&ids);
        client.update_responder(self.layer.clone(), Box::new(rules))?;
        self.next_id = next;
        self.ids = ids;
        Ok(())
    }
}

fn streams(ws: &Workspace) -> Result<Vec<Value>> {
    let mut streams = Vec::new();
    for t in ws.nodes.iter().filter(|l| l.kind.transport()) {
        let label = format!("{} / {}", ws.get(&t.parent)?.name, t.name);
        let mut diagnostics = ws
            .children(&t.id)
            .filter(|l| l.kind.diagnostic())
            .peekable();
        if diagnostics.peek().is_some() {
            streams.push(
                json!({"id":t.id,"stack":true,"kind":t.kind,"label":format!("{label} · Auto")}),
            );
        }
        for d in diagnostics {
            streams.push(json!({"id":d.id,"kind":t.kind,"label":format!("{label} / {}",d.name),"protocol":d.kind}));
        }
        streams.push(json!({"id":t.id,"kind":t.kind,"label":format!("{label} · Transport")}));
    }
    Ok(streams)
}

fn picker() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter("ECU Catfish profile", &["catfish"])
}

fn save(profile: &Profile) -> Result<Value> {
    let Some(mut path) = picker().set_file_name("ECU.catfish").save_file() else {
        return Ok(Value::Null);
    };
    if path.extension().is_none() {
        path.set_extension("catfish");
    }
    logfile::save(&path, |w| {
        serde_json::to_writer_pretty(w, profile).map_err(|e| e.to_string())
    })?;
    Ok(json!(
        path.file_name().unwrap_or_default().to_string_lossy()
    ))
}

impl Session {
    fn sync(&mut self, client: &Client, args: &Value) -> Result<Value> {
        let (revision, workspace, links) = client.endpoints(args["revision"].as_u64())?;
        let mut state = json!({"revision":revision,"links":links});
        if let Some(ws) = workspace {
            let mut endpoints = Vec::new();
            for t in ws.nodes.iter().filter(|n| n.kind.transport()) {
                let bus = ws.get(&t.parent)?;
                endpoints.push(json!({
                    "id":t.id,"bus":bus.id,"name":format!("{} / {}",bus.name,t.name),
                    "protocol":t.kind.describe_transport(),"route":t.route(),
                    "passive":ws.active(&t.id).is_err(),"binding":ws.endpoint_key(&t.id)?
                }));
            }
            if let Some(layer) = args["layer"].as_str().and_then(|id| ws.get(id).ok()) {
                state["selected"] = json!(if layer.kind.diagnostic() {
                    &layer.parent
                } else {
                    &layer.id
                });
            }
            state["endpoints"] = Value::Array(endpoints);
            state["streams"] = Value::Array(streams(&ws)?);
            self.workspace = ws;
        }
        Ok(state)
    }

    fn open_log(&mut self, client: &Client) -> Result<Value> {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Commtool logs", &["ctlog"])
            .pick_file()
        else {
            return Ok(Value::Null);
        };
        let file = File::open(&path).map_err(|e| e.to_string())?;
        let (ws, trace, _) = logfile::read_log(file, client.buffer_limits()?)?;
        let result = json!({"name":path.file_name().unwrap_or_default().to_string_lossy(),"streams":streams(&ws)?});
        self.file = Some((ws, trace.capture));
        Ok(result)
    }
}

impl Session {
    fn stop(&mut self, client: &Client) -> Result<()> {
        if let Some(run) = self.running.take() {
            client.stop_responder(run.layer)?;
        }
        Ok(())
    }
    fn call(&mut self, client: &Client, method: &str, args: &Value) -> Result<Value> {
        match method {
            "endpoints" => return self.sync(client, args),
            "save" => {
                return save(
                    &serde_json::from_value(args["profile"].clone()).map_err(|e| e.to_string())?,
                );
            }
            "stop" => {
                self.stop(client)?;
                return Ok(Value::Null);
            }
            "poll" => {
                let Some(run) = &self.running else {
                    return Ok(Value::Null);
                };
                let status = client.responder_status(
                    run.layer.clone(),
                    args["after"].as_u64().unwrap_or_default(),
                )?;
                if status.is_null() {
                    self.running = None;
                }
                return Ok(status);
            }
            "start" if self.running.is_some() => return Err("Responder running".into()),
            "open_log" => return self.open_log(client),
            _ => {}
        }
        let id = string(args, "layer")?;
        if let Some(run) = &self.running
            && run.layer != id
        {
            return Err("Transport changed".into());
        }
        let target = self.workspace.get(id)?;
        let mut profile: Profile = if method == "load" {
            let Some(path) = picker().pick_file() else {
                return Ok(Value::Null);
            };
            serde_json::from_reader(std::io::BufReader::new(
                File::open(path).map_err(|e| e.to_string())?,
            ))
            .map_err(|e| e.to_string())?
        } else {
            serde_json::from_value(args["profile"].clone()).map_err(|e| e.to_string())?
        };
        let removed = match method {
            "remove" => {
                let index = args["index"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|&i| i < profile.rules.len())
                    .ok_or("Unknown rule")?;
                profile.rules.remove(index);
                Some(index)
            }
            "start" | "apply" | "load" | "import" => None,
            _ => return Err("Unknown tool action".into()),
        };
        let (rules, report) = if method == "import" {
            // Local menus need only layer metadata. Freeze the actual log at Import.
            let current;
            let (source, log) = if args["file"] == true {
                self.file.as_ref().ok_or("No log open")?
            } else {
                current = client.snapshot(None)?;
                &current
            };
            let (rules, report) = profile.import(
                target,
                source,
                log,
                string(args, "source")?,
                args["stack"] == true,
            )?;
            (rules, Some(report))
        } else {
            (profile.compile(target)?, None)
        };
        if method == "start" {
            let binding = self.workspace.endpoint_key(id)?;
            if binding != args["binding"] {
                return Err("Transport changed".into());
            }
            client.serve(id.into(), binding, Box::new(rules))?;
            let next_id = profile.rules.len();
            self.running = Some(Run {
                layer: id.into(),
                ids: (0..next_id).collect(),
                next_id,
            });
            return Ok(Value::Null);
        }
        if let Some(run) = &mut self.running {
            run.replace(
                client,
                rules,
                profile.rules.len(),
                removed,
                method == "load",
            )?;
        }
        Ok(
            json!({"profile":profile,"report":report,"ids":self.running.as_ref().map(|run|&run.ids)}),
        )
    }
}

use super::{Duration, HashMap, Instant, egui::*, layout, mpsc, thread, widgets::*};

pub(super) fn viewport() -> ViewportId {
    ViewportId::from_hash_of("ECU Catfish")
}
const ACTION_WIDTH: f32 = 105.;
type Job = (&'static str, Value);
pub(super) struct Window {
    tx: mpsc::Sender<Job>,
    rx: mpsc::Receiver<(&'static str, Result<Value>)>,
    pending: bool,
    last: Option<Instant>,
    initial: String,
    selected: String,
    links: Value,
    workspace: Value,
    profile: Value,
    drafts: HashMap<String, Value>,
    running: bool,
    activity: bool,
    follow: bool,
    events: Vec<Value>,
    first: Option<u64>,
    after: u64,
    hits: Value,
    ids: Value,
    queued: u64,
    file: Value,
    external: bool,
    stream: String,
    search: String,
    editing: Option<(usize, Value)>,
    message: String,
    error: bool,
}
fn wire(value: &Value) -> String {
    let s = text(&value["data"]);
    if let Some(meta) = value["meta"].as_str() {
        format!("{meta} · {s}")
    } else {
        s.into()
    }
}
fn normalized(s: &str) -> String {
    s.split_whitespace().collect::<String>().to_lowercase()
}
impl Window {
    pub(super) fn new(client: Client, initial: String) -> Self {
        let (tx, input) = mpsc::channel::<Job>();
        let (reply, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut session = Session::default();
            while let Ok((name, args)) = input.recv() {
                let result = session.call(&client, name, &args);
                if reply.send((name, result)).is_err() {
                    break;
                }
            }
            let _ = session.stop(&client);
        });
        Self {
            tx,
            rx,
            pending: false,
            last: None,
            initial,
            selected: String::new(),
            links: Value::Null,
            workspace: Value::Null,
            profile: Value::Null,
            drafts: HashMap::new(),
            running: false,
            activity: false,
            follow: true,
            events: vec![],
            first: None,
            after: 0,
            hits: Value::Null,
            ids: Value::Null,
            queued: 0,
            file: Value::Null,
            external: false,
            stream: String::new(),
            search: String::new(),
            editing: None,
            message: String::new(),
            error: false,
        }
    }
    fn submit(&mut self, action: &'static str, args: Value) {
        if self.tx.send((action, args)).is_err() {
            self.error = true;
            self.message = "Tool closed".into();
            return;
        }
        if !matches!(action, "poll" | "endpoints") {
            self.pending = true;
            self.message.clear();
            self.error = false;
        }
        self.last = Some(Instant::now());
    }
    fn target(&self) -> &Value {
        list(&self.workspace["endpoints"])
            .iter()
            .find(|t| t["id"] == self.selected)
            .unwrap_or(&Value::Null)
    }
    fn select(&mut self, id: String) {
        self.selected = id;
        self.stream.clear();
        self.editing = None;
        let kind = self.target()["protocol"]["kind"].clone();
        if !kind.is_null() && kind != self.profile["transport"] {
            let next = self
                .drafts
                .remove(text(&kind))
                .unwrap_or_else(|| json!({"transport":kind,"rules":[],"fallback":"silent"}));
            let prev = std::mem::replace(&mut self.profile, next);
            if !prev.is_null() {
                self.drafts.insert(text(&prev["transport"]).into(), prev);
            }
            self.ids = Value::Null;
            self.hits = Value::Null;
        }
    }
    fn connection(&self, t: &Value) -> &str {
        if t.is_null() {
            ""
        } else if t["passive"] == true {
            "Passive"
        } else {
            self.links[text(&t["bus"])]
                .as_str()
                .unwrap_or("Disconnected")
        }
    }
    fn receive(&mut self, method: &str, mut v: Value) {
        match method {
            "endpoints" => {
                self.links = v["links"].take();
                if !v["endpoints"].is_array() {
                    return;
                }
                let options = list(&v["endpoints"]);
                let preferred = options.iter().min_by_key(|t| {
                    let online = self.connection(t) == "Connected";
                    if t["id"] == v["selected"] {
                        0
                    } else if t["bus"] == v["selected"] {
                        if online { 1 } else { 2 }
                    } else if online {
                        3
                    } else if t["passive"] != true {
                        4
                    } else {
                        5
                    }
                });
                let id = if self.selected.is_empty() {
                    preferred
                        .map(|t| text(&t["id"]))
                        .unwrap_or_default()
                        .to_owned()
                } else {
                    self.selected.clone()
                };
                self.workspace = v;
                if self.selected != id
                    || self.target()["protocol"]["kind"] != self.profile["transport"]
                {
                    self.select(id);
                }
            }
            "start" => {
                self.running = true;
                self.ids = Value::Null;
                self.hits = Value::Null;
                self.queued = 0;
                self.after = 0;
                self.first = None;
                self.events.clear();
                self.last = None;
            }
            "stop" => {
                self.running = false;
                self.last = None;
            }
            "poll" => {
                if v.is_null() {
                    self.running = false;
                    self.message = "Responder stopped".into();
                    self.error = true;
                    return;
                }
                self.queued = number(&v["queued"]);
                self.hits = v["hits"].take();
                for e in list(&v["events"]) {
                    self.first.get_or_insert(number(&e["at"]));
                    self.after = number(&e["seq"]);
                    self.events.push(e.clone());
                }
                self.events.drain(..self.events.len().saturating_sub(256));
            }
            _ if v.is_null() => {}
            "open_log" => {
                self.file = v;
                self.external = true;
                self.stream.clear();
            }
            "save" => self.message = format!("Saved {}", text(&v)),
            _ => {
                self.profile = v["profile"].take();
                self.ids = v["ids"].take();
                self.editing = None;
                if self.ids.is_null() {
                    self.hits = Value::Null;
                }
                let r = &v["report"];
                if !r.is_null() {
                    self.message = format!(
                        "{} added · {} duplicates · {} conflicts · {} skipped",
                        r["added"],
                        r["duplicates"],
                        r["conflicts"],
                        number(&r["skipped"]) + number(&r["incompatible"])
                    );
                }
            }
        }
    }
    pub(super) fn show(&mut self, ctx: &Context) -> bool {
        let mut closed = false;
        let builder = ViewportBuilder::default()
            .with_title("ECU Catfish · Commtool")
            .with_inner_size([1000., 650.])
            .with_min_inner_size([780., 470.])
            .with_icon(native_icon(true));
        ctx.show_viewport_immediate(viewport(), builder, |ctx, _| {
            if ctx.input(|i| i.viewport().close_requested()) {
                closed = true;
                return;
            }
            while let Ok((method, result)) = self.rx.try_recv() {
                if !matches!(method, "endpoints" | "poll") {
                    self.pending = false;
                }
                match result {
                    Ok(v) => self.receive(method, v),
                    Err(e) => {
                        self.message = e;
                        self.error = true;
                    }
                }
            }
            self.body(ctx);
            if !self.pending
                && self.last.is_none_or(|at| {
                    at.elapsed().as_millis() >= if self.running { 180 } else { 700 }
                })
            {
                if self.running {
                    self.submit("poll", json!({"after":self.after}));
                } else {
                    self.submit(
                        "endpoints",
                        json!({"revision":self.workspace["revision"],"layer":self.initial}),
                    );
                }
            }
            ctx.request_repaint_after(Duration::from_millis(60));
        });
        closed
    }
    fn toolbar(&mut self, ui: &mut Ui) {
        use layout::{fill, fixed};
        let c = palette(ui.ctx());
        let opts = list(&self.workspace["endpoints"])
            .iter()
            .map(|t| {
                (
                    text(&t["id"]).to_owned(),
                    format!("{} · {}", text(&t["name"]), text(&t["protocol"]["kind"])),
                )
            })
            .collect::<Vec<_>>();
        let editable = !self.pending && self.editing.is_none();
        // Keep the actions in place even when no transport supplies a status.
        layout::grid(
            ui,
            "catfish-controls",
            vec![
                fill(),
                fixed(104.),
                fixed(70.),
                fixed(1.),
                fixed(ACTION_WIDTH),
                fixed(ACTION_WIDTH),
            ],
            1,
            29.,
            10.,
            |grid| {
                grid.cell(|ui| {
                    if opts.is_empty() {
                        ui.horizontal_centered(|ui| ui.weak("No transports"));
                    } else {
                        let mut id = self.selected.clone();
                        ui.add_enabled_ui(editable && !self.running, |ui| {
                            if choice(ui, "target", &mut id, &opts, ui.available_width().max(1.)) {
                                self.select(id);
                            }
                        });
                    }
                });
                let target = self.target();
                grid.cell(|ui| {
                    ui.horizontal_centered(|ui| {
                        if self.pending {
                            ui.spinner();
                        } else {
                            let status = if self.running {
                                "Running"
                            } else {
                                self.connection(target)
                            };
                            if !status.is_empty() {
                                let color = if matches!(status, "Running" | "Connected") {
                                    c.green
                                } else {
                                    c.muted
                                };
                                ui.add(Label::new(RichText::new(status).color(color)).truncate())
                                    .on_hover_text(status);
                            }
                        }
                    });
                });
                let start =
                    !target.is_null() && target["passive"] != true && self.editing.is_none();
                if grid.cell(|ui| {
                    primary(
                        ui,
                        if self.running { "Stop" } else { "Start" },
                        !self.pending && (self.running || start),
                    )
                }) {
                    if self.running {
                        self.submit("stop", json!({}));
                    } else {
                        let args = json!({"layer":self.selected,"binding":target["binding"],"profile":self.profile});
                        self.submit("start", args);
                    }
                }
                grid.cell(|ui| ui.horizontal_centered(separator));
                grid.cell(|ui| {
                    if ui
                        .add_enabled(
                            editable && !self.target().is_null(),
                            Button::new("Open profile").min_size(ui.available_size()),
                        )
                        .clicked()
                    {
                        self.submit("load", json!({"layer":self.selected}));
                    }
                });
                grid.cell(|ui| {
                    if ui
                        .add_enabled(
                            editable && !self.profile.is_null(),
                            Button::new("Save profile").min_size(ui.available_size()),
                        )
                        .clicked()
                    {
                        self.submit("save", json!({"profile":self.profile}));
                    }
                });
            },
        );
    }

    fn body(&mut self, ctx: &Context) {
        let strip = |color| {
            Frame::new()
                .fill(color)
                .inner_margin(Margin::symmetric(14, 8))
        };
        let c = palette(ctx);
        TopBottomPanel::top("catfish_toolbar")
            .frame(strip(c.bar))
            .show(ctx, |ui| self.toolbar(ui));
        let protocol = self.target()["protocol"].clone();
        TopBottomPanel::bottom("catfish_status")
            .frame(strip(c.panel))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.weak(text(&self.target()["route"]));
                    if self.activity {
                        ui.label(format!("{} events · {} queued", self.after, self.queued));
                    }
                    ui.add(
                        Label::new(RichText::new(&self.message).color(if self.error {
                            c.warn
                        } else {
                            c.ink
                        }))
                        .truncate(),
                    )
                    .on_hover_text(&self.message);
                });
            });
        TopBottomPanel::top("catfish_tabs")
            .frame(strip(c.paper))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(
                        &mut self.activity,
                        false,
                        format!("Rules ({})", list(&self.profile["rules"]).len()),
                    );
                    ui.selectable_value(&mut self.activity, true, "Activity");
                    ui.separator();
                    let gap = ui.spacing().item_spacing.x;
                    let actions = ACTION_WIDTH
                        + if self.activity {
                            56. + 2. * gap
                        } else {
                            56. + 150. + 3. * gap
                        };
                    ui.add_sized(
                        [(ui.available_width() - actions).max(80.), 29.],
                        TextEdit::singleline(&mut self.search)
                            .hint_text("Search…")
                            .margin(Margin::symmetric(7, 4))
                            .vertical_align(Align::Center),
                    );
                    if self.activity {
                        ui.checkbox(&mut self.follow, "Follow");
                        if ui
                            .add_sized([ui.available_width(), 29.], Button::new("Clear"))
                            .clicked()
                        {
                            self.events.clear();
                        }
                    } else {
                        ui.add_enabled_ui(
                            !self.pending && !protocol.is_null() && self.editing.is_none(),
                            |ui| {
                                ui.label("No match");
                                let mut options = vec![(json!("silent"), "No response".into())];
                                for d in list(&protocol["diagnostics"]) {
                                    let kind = &d["kind"];
                                    options.push((
                                        json!({"error":kind}),
                                        format!("Error · {}", text(kind)),
                                    ));
                                    if d["positive"] == true {
                                        options.push((
                                            json!({"positive":kind}),
                                            format!("Positive · {}", text(kind)),
                                        ));
                                    }
                                }
                                let mut fallback = self.profile["fallback"].clone();
                                if choice(ui, "fallback", &mut fallback, &options, 150.) {
                                    let mut candidate = self.profile.clone();
                                    candidate["fallback"] = fallback;
                                    let args = json!({
                                    "layer":self.selected,
                                    "profile":candidate
                                    });
                                    self.submit("apply", args);
                                }
                                let add = Button::new(RichText::new("Add rule").color(c.paper))
                                    .fill(c.blue)
                                    .stroke(Stroke::NONE);
                                if ui.add_sized([ui.available_width(), 29.], add).clicked() {
                                    let blank = json!({
                                        "diagnostic":null,
                                        "enabled":true,
                                        "request":{"data":""},
                                        "response":{"data":""},
                                        "delay_ms":0
                                    });
                                    self.editing =
                                        Some((list(&self.profile["rules"]).len(), blank));
                                }
                            },
                        );
                    }
                });
                if !self.activity && self.editing.is_none() {
                    ui.add_enabled_ui(!self.pending && !protocol.is_null(), |ui| {
                        self.import_ui(ui)
                    });
                }
            });
        if !self.activity && self.editing.is_some() {
            TopBottomPanel::bottom("catfish_editor")
                .frame(strip(c.panel))
                .show(ctx, |ui| {
                    ui.add_enabled_ui(!self.pending, |ui| self.editor_ui(ui, &protocol));
                });
        }
        CentralPanel::default()
            .frame(Frame::new().fill(c.paper))
            .show(ctx, |ui| {
                let query = normalized(&self.search);
                ScrollArea::horizontal().show(ui, |ui| {
                    if self.activity {
                        self.activity_ui(ui, &query);
                    } else {
                        self.rules_ui(ui, &query);
                    }
                });
            });
    }

    fn import_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let mut sources = vec![(false, "Local capture".into())];
            if !self.file.is_null() {
                sources.push((true, text(&self.file["name"]).into()));
            }
            if choice(ui, "source", &mut self.external, &sources, 156.) {
                self.stream.clear();
            }
            if ui.button("Open .ctlog").clicked() {
                self.submit("open_log", json!({}));
            }
            let source = if self.external {
                &self.file
            } else {
                &self.workspace
            };
            let streams = list(&source["streams"])
                .iter()
                .filter(|s| s["kind"] == self.profile["transport"])
                .collect::<Vec<_>>();
            let opts = streams
                .iter()
                .map(|s| {
                    (
                        format!("{}:{}", s["stack"] == true, text(&s["id"])),
                        format!("{} {}", text(&s["label"]), text(&s["protocol"])),
                    )
                })
                .collect::<Vec<_>>();
            if !opts.iter().any(|(k, _)| k == &self.stream) {
                let i = streams
                    .iter()
                    .position(|s| !self.external && s["id"] == self.selected)
                    .unwrap_or(0);
                self.stream = opts.get(i).map(|p| p.0.clone()).unwrap_or_default();
            }
            choice(
                ui,
                "stream",
                &mut self.stream,
                &opts,
                (ui.available_width() - ACTION_WIDTH - ui.spacing().item_spacing.x).max(80.),
            );
            if ui
                .add_enabled(
                    !opts.is_empty(),
                    Button::new("Import rules").min_size(vec2(ACTION_WIDTH, 29.)),
                )
                .clicked()
                && let Some((auto, id)) = self.stream.split_once(':')
            {
                let args = json!({
                    "layer": self.selected,
                    "source": id,
                    "stack": auto=="true",
                    "file": self.external,
                    "profile": self.profile
                });
                self.submit("import", args);
            }
        });
    }
    fn editor_ui(&mut self, ui: &mut Ui, protocol: &Value) {
        let Some((index, mut rule)) = self.editing.take() else {
            return;
        };
        let mut done = false;
        ui.horizontal_wrapped(|ui| {
            let mut options = vec![(Value::Null, "Transport".into())];
            for d in list(&protocol["diagnostics"]) {
                options.push((d["kind"].clone(), text(&d["kind"]).into()));
            }
            choice(ui, "type", &mut rule["diagnostic"], &options, 138.);
            ui.label("Delay (ms)");
            let mut delay = number(&rule["delay_ms"]);
            numeric(
                ui,
                ("delay", &self.selected, index),
                &mut delay,
                0..=u64::from(u32::MAX),
                98.,
            );
            rule["delay_ms"] = json!(delay);
            if index < list(&self.profile["rules"]).len() && ui.button("Remove").clicked() {
                self.submit(
                    "remove",
                    json!({"layer":self.selected,"profile":self.profile,"index":index}),
                );
            }
            done = ui.button("Cancel").clicked();
            if primary(ui, "Apply", !protocol.is_null()) {
                let mut candidate = self.profile.clone();
                if let Some(v) = candidate["rules"].as_array_mut() {
                    if let Some(row) = v.get_mut(index) {
                        *row = rule.clone();
                    } else {
                        v.push(rule.clone());
                        self.search.clear();
                    }
                    self.submit("apply", json!({"layer":self.selected,"profile":candidate}));
                }
            }
        });
        for (key, label) in [("request", "Request"), ("response", "Response")] {
            ui.horizontal(|ui| {
                clip(ui, label, 76.);
                if let Some(meta) = protocol["metadata"].as_str() {
                    ui.label(meta);
                    let mut value = text(&rule[key]["meta"]).to_owned();
                    if mono(ui, &mut value, 85.).changed() {
                        rule[key]["meta"] = json!(value);
                    }
                }
                let mut data = text(&rule[key]["data"]).to_owned();
                if mono(ui, &mut data, ui.available_width()).changed() {
                    rule[key]["data"] = json!(data);
                }
            });
        }
        if !done {
            self.editing = Some((index, rule));
        }
    }
    fn rules_ui(&mut self, ui: &mut Ui, query: &str) {
        let rules = list(&self.profile["rules"]);
        let rows = rules
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                query.is_empty()
                    || normalized(&format!(
                        "{} {} {} {}",
                        text(&r["diagnostic"]),
                        text(&r["name"]),
                        wire(&r["request"]),
                        wire(&r["response"])
                    ))
                    .contains(query)
            })
            .collect::<Vec<_>>();
        if rows.is_empty() {
            Frame::new()
                .inner_margin(Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    ui.weak(if rules.is_empty() {
                        "No rules"
                    } else {
                        "No matches"
                    });
                });
            return;
        }
        let width = ((ui.available_width() - 415.) / 2.).max(157.);
        let columns = [40., 198., width, width, 74., 52., 51.];
        heading(
            ui,
            &columns,
            &["On", "Match", "Request", "Response", "Delay", "Hits", ""],
        );
        let mut update = None;
        let enabled = self.editing.is_none() && !self.pending && !self.target().is_null();
        ScrollArea::vertical()
            .id_salt("rules")
            .auto_shrink([false; 2])
            .show_rows(ui, 32., rows.len(), |ui, range| {
                for i in range {
                    let (index, r) = rows[i];
                    let id = self.ids[index].as_u64().unwrap_or(index as u64);
                    let label = if let Some(kind) = r["diagnostic"].as_str() {
                        format!("{kind} / {}", text(&r["name"]))
                    } else {
                        "Transport".into()
                    };
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.;
                        let mut on = r["enabled"] == true;
                        ui.allocate_ui(vec2(columns[0], 29.), |ui| {
                            if ui
                                .add_enabled(enabled, Checkbox::without_text(&mut on))
                                .changed()
                            {
                                let mut candidate = self.profile.clone();
                                candidate["rules"][index]["enabled"] = json!(on);
                                update = Some(candidate);
                            }
                        });
                        clip(ui, format!("{} · {label}", id + 1), columns[1]);
                        for key in ["request", "response"] {
                            wire_label(ui, wire(&r[key]), width);
                        }
                        clip(ui, format!("{} ms", r["delay_ms"]), columns[4]);
                        clip(
                            ui,
                            number(&self.hits[id.to_string()]).to_string(),
                            columns[5],
                        );
                        if ui.add_enabled(enabled, Button::new("Edit")).clicked() {
                            self.editing = Some((index, r.clone()));
                        }
                    });
                }
            });
        if let Some(profile) = update {
            self.submit("apply", json!({"layer":self.selected,"profile":profile}));
        }
    }
    fn activity_ui(&self, ui: &mut Ui, query: &str) {
        let c = palette(ui.ctx());
        let width = (ui.available_width() - 420.).max(300.);
        let rows = self
            .events
            .iter()
            .filter(|e| {
                query.is_empty()
                    || normalized(&format!(
                        "{} {} {}",
                        text(&e["dir"]),
                        text(&e["note"]),
                        text(&e["message"])
                    ))
                    .contains(query)
            })
            .collect::<Vec<_>>();
        heading(
            ui,
            &[120., 60., 240., width],
            &["Time (ms)", "Dir", "Match", "Message"],
        );
        ScrollArea::vertical()
            .id_salt("activity")
            .stick_to_bottom(self.follow)
            .auto_shrink([false; 2])
            .show_rows(ui, 26., rows.len(), |ui, range| {
                for i in range {
                    let e = rows[i];
                    let mut note = text(&e["note"]).to_owned();
                    if let Some(id) = e["rule"].as_u64() {
                        note = format!("Rule {} · {note}", id + 1);
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.;
                        wire_label(
                            ui,
                            format!(
                                "{:.3}",
                                number(&e["at"]).saturating_sub(self.first.unwrap_or_default())
                                    as f64
                                    / 1000.
                            ),
                            120.,
                        );
                        ui.add_sized(
                            [60., 22.],
                            Label::new(RichText::new(text(&e["dir"])).color(if e["dir"] == "RX" {
                                c.green
                            } else {
                                c.blue
                            })),
                        );
                        clip(ui, note, 240.);
                        wire_label(ui, text(&e["message"]).into(), width);
                    });
                }
            });
    }
}
fn wire_label(ui: &mut Ui, value: String, width: f32) {
    ui.add_sized(
        [width, 22.],
        Label::new(RichText::new(&value).monospace())
            .truncate()
            .halign(Align::Min),
    )
    .on_hover_text(value);
}
fn heading(ui: &mut Ui, widths: &[f32], labels: &[&str]) {
    let c = palette(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(widths.iter().sum(), 28.), Sense::hover());
    ui.painter().rect_filled(r, 0., c.panel);
    let mut p = r.min;
    for (&w, label) in widths.iter().zip(labels) {
        row_text(
            ui,
            Rect::from_min_size(p, vec2(w, 28.)),
            label,
            c.muted,
            false,
        );
        p.x += w;
    }
    clip_table_body(ui);
}
