use crate::{
    Result,
    config::{Column, Kind, Layer, Workspace, bytes, hex},
    engine::Client,
    formats, logfile, read_workspace,
};
use eframe::egui::{self, *};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

mod catfish;
mod dialogs;
mod editor;
mod filter;
mod layout;
mod monitor;
mod terminal;
mod traffic;
mod update;
mod view;
mod widgets;
use widgets::*;

fn dispatch(client: &Client, method: &str, args: Value) -> Result<Value> {
    if method == "devices" {
        let mut devices = client.call(method, json!({}))?;
        devices["target"] = args["device"].clone();
        return Ok(devices);
    }
    if method == "import_capture" {
        let revision = args["revision"]
            .as_u64()
            .ok_or("Missing workspace revision")?;
        let mut dialog = rfd::FileDialog::new();
        let extensions = formats::PROVIDERS
            .iter()
            .flat_map(|p| p.supported_extensions().iter().copied())
            .collect::<Vec<_>>();
        dialog = dialog.add_filter("CAN captures", &extensions);
        for provider in formats::PROVIDERS {
            dialog = dialog.add_filter(provider.name(), provider.supported_extensions());
        }
        let Some(path) = dialog.pick_file() else {
            return Ok(Value::Null);
        };
        let ext = path
            .extension()
            .and_then(|v| v.to_str())
            .ok_or("Missing capture extension")?;
        let provider = formats::provider(ext)?;
        let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        let import = provider.try_from_file(
            &mut std::io::BufReader::with_capacity(256 * 1024, file),
            client.buffer_limits()?,
        )?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let mut state = client.import(revision, &name, import, || {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Warning)
                .set_title("Buffer full")
                .set_description(format!("{name} fits in an empty buffer. Clear all captured rows from every layer and retry this import? Unsaved rows will be lost. Interfaces will stay connected."))
                .set_buttons(rfd::MessageButtons::YesNo)
                .show()==rfd::MessageDialogResult::Yes
        })?;
        if state.is_null() {
            return Ok(state);
        }
        state["file"] = json!(name);
        return Ok(state);
    }
    let (label, ext) = match method {
        "save" | "load" => ("Commtool configuration", "ctcfg"),
        "save_log" | "load_log" => ("Commtool log", "ctlog"),
        "export_capture" => {
            let ext = args["extension"].as_str().ok_or("Missing export format")?;
            (formats::provider(ext)?.name(), ext)
        }
        _ => return client.call(method, args),
    };
    let revision = args["revision"]
        .as_u64()
        .ok_or("Missing workspace revision")?;
    let dialog = rfd::FileDialog::new().add_filter(label, &[ext]);
    if matches!(method, "load" | "load_log") {
        let Some(path) = dialog.pick_file() else {
            return Ok(Value::Null);
        };
        if method == "load" {
            return client.call(
                "workspace_load",
                json!({"workspace":read_workspace(&path)?,"revision":revision}),
            );
        }
        let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        let (ws, trace, request) = logfile::read_log(file, client.buffer_limits()?)?;
        let mut state = client.restore(revision, ws, trace, request)?;
        state["file"] = json!(path.file_name().unwrap_or_default().to_string_lossy());
        return Ok(state);
    }
    let state = client.call("workspace_state", json!({}))?;
    let suggested = Path::new(state["workspace"]["name"].as_str().unwrap_or("Untitled"))
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let Some(mut path) = dialog
        .set_file_name(format!("{suggested}.{ext}"))
        .save_file()
    else {
        return Ok(Value::Null);
    };
    if path.extension().is_none() {
        path.set_extension(ext);
    }
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
    {
        return Err(format!("Use the .{ext} extension"));
    }
    let (mut ws, capture) = client.snapshot(Some(revision))?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    match method {
        "save_log" => {
            logfile::save(&path, |w| logfile::write_log(w, ws, &capture))?;
            Ok(json!({"file":name,"rows":capture.len(),"lost":capture.lost}))
        }
        "export_capture" => {
            let provider = formats::provider(ext)?;
            let source = formats::Export::new(&ws, &capture);
            let (rows, skipped) = logfile::save(&path, |w| provider.try_to_file(w, &source))?;
            Ok(json!({"file":name,"rows":rows,"skipped":skipped}))
        }
        _ => {
            ws.name = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            ws.validate()?;
            save_workspace(&path, &json!(ws))?;
            client.call(
                "workspace_apply",
                json!({"workspace":ws,"revision":revision}),
            )
        }
    }
}
fn save_workspace(path: &Path, ws: &Value) -> Result<()> {
    logfile::save(path, |w| {
        serde_json::to_writer_pretty(w, ws).map_err(|e| e.to_string())
    })
}

const ALL: &str = "#all";
type Work = mpsc::Receiver<Result<Value>>;
fn background(f: impl FnOnce() -> Result<Value> + Send + 'static) -> Work {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx
}

struct App {
    client: Client,
    ipc: Option<crate::ipc::Server>,
    ws: Workspace,
    revision: u64,
    live: Value,
    selected: String,
    dirty: bool,
    notice: String,
    error: bool,
    job: Option<(&'static str, Work)>,
    version: Value,
    checking: Option<Work>,
    formats: Value,
    dialog: Option<dialogs::Dialog>,
    traffic: traffic::Traffic,
    filters: HashMap<String, filter::Filter>,
    drafts: HashMap<String, editor::Draft>,
    terminal: terminal::Screen,
    monitors: HashMap<String, monitor::Monitor>,
    catfish: Option<catfish::Window>,
}
impl App {
    fn new(client: Client, ipc: Option<crate::ipc::Server>) -> Result<Self> {
        let state = client.call("workspace_state", json!({}))?;
        let ws: Workspace =
            serde_json::from_value(state["workspace"].clone()).map_err(|e| e.to_string())?;
        Ok(Self {
            selected: ws
                .nodes
                .first()
                .map_or_else(|| ALL.to_owned(), |l| l.id.clone()),
            ws,
            revision: number(&state["revision"]),
            live: state,
            dirty: false,
            notice: String::new(),
            error: false,
            job: None,
            version: Value::Null,
            checking: Some(background(|| Ok(update::check().unwrap_or_default()))),
            formats: formats::catalog(),
            dialog: None,
            traffic: traffic::Traffic::new(client.clone()),
            filters: HashMap::new(),
            drafts: HashMap::new(),
            terminal: Default::default(),
            monitors: HashMap::new(),
            catfish: None,
            client,
            ipc,
        })
    }
    fn report(&mut self, err: String) {
        self.notice = err;
        self.error = true;
    }
    fn info(&mut self, msg: impl Into<String>) {
        self.notice = msg.into();
        self.error = false;
    }
    fn bus(&self, id: &str) -> &Value {
        let root = self.ws.root(id).map_or(id, |n| n.id.as_str());
        list(&self.live["buses"])
            .iter()
            .find(|b| b["id"] == root)
            .unwrap_or(&Value::Null)
    }
    fn selected_layer(&self) -> Option<Layer> {
        self.ws.get(&self.selected).ok().cloned()
    }
    fn logger(&self) -> Option<&crate::config::Logger> {
        self.ws.logs.iter().find(|n| n.id == self.selected)
    }
    fn layers(&self) -> Vec<String> {
        if self.selected == ALL {
            vec![]
        } else if let Some(l) = self.logger() {
            l.sources.clone()
        } else {
            vec![self.selected.clone()]
        }
    }
    fn select(&mut self, id: &str) {
        if self.selected != id {
            self.selected = id.into();
            self.traffic.reset();
            self.terminal = Default::default();
            self.info("");
        }
    }
    fn state(&mut self, mut state: Value) -> Result<()> {
        let revision = number(&state["revision"]);
        if revision < self.revision || !state["buses"].is_array() {
            return Ok(());
        }
        if revision != self.revision {
            if state["workspace"].is_null() {
                return Ok(());
            }
            self.ws =
                serde_json::from_value(state["workspace"].take()).map_err(|e| e.to_string())?;
            self.revision = revision;
            if self.selected_layer().is_none() && self.logger().is_none() {
                self.select(ALL)
            }
            self.drafts
                .retain(|id, d| self.ws.get(id).is_ok_and(|l| d.kind == Some(l.kind)));
        }
        self.live = state;
        Ok(())
    }
    fn commit(&mut self, mut ws: Workspace, selection: &str) -> Result<()> {
        ws.device_names
            .retain(|k, _| ws.nodes.iter().any(|l| &l.device == k));
        ws.columns.retain(|k, _| {
            k == ALL || ws.nodes.iter().any(|l| &l.id == k) || ws.logs.iter().any(|l| &l.id == k)
        });
        let state = self.client.call(
            "workspace_apply",
            json!({"workspace":ws,"revision":self.revision}),
        )?;
        self.state(state)?;
        self.select(selection);
        self.dirty = true;
        Ok(())
    }
    fn edit(&mut self, n: Layer) -> Result<()> {
        let mut ws = self.ws.clone();
        let id = n.id.clone();
        if let Some(i) = ws.nodes.iter().position(|x| x.id == id) {
            ws.nodes[i] = n
        } else {
            ws.nodes.push(n)
        }
        self.commit(ws, &id)
    }
    fn task(&mut self, method: &'static str, mut args: Value) {
        if self.job.is_some() {
            return;
        }
        let client = self.client.clone();
        args["revision"] = json!(self.revision);
        let confirm = matches!(method, "load" | "load_log")
            && (self.dirty
                || number(&self.live["retained"]) > 0
                || list(&self.live["buses"])
                    .iter()
                    .any(|b| b["connected"] == true));
        self.job = Some((
            method,
            background(move || {
                if confirm
                    && !dialogs::confirm(
                        "Replace workspace",
                        "Disconnect interfaces and replace the current workspace and captured rows?",
                    )
                {
                    return Ok(Value::Null);
                }
                dispatch(&client, method, args)
            }),
        ));
        self.info("");
    }
    fn completed(&mut self, method: &str, v: Value) -> Result<()> {
        if v.is_null() {
            return Ok(());
        }
        let file = text(&v["file"]);
        match method {
            "devices" => {
                self.devices(v);
                return Ok(());
            }
            "load" | "load_log" => {
                self.drafts.clear();
                self.filters.clear();
                self.terminal = Default::default();
                self.traffic.reset();
                self.dirty = false;
                self.select(v["workspace"]["nodes"][0]["id"].as_str().unwrap_or(ALL));
                self.info(format!(
                    "Opened {}",
                    if file.is_empty() {
                        text(&v["workspace"]["name"])
                    } else {
                        file
                    }
                ));
            }
            "save" | "save_log" => {
                self.dirty = false;
                self.info(if file.is_empty() {
                    "Saved".into()
                } else {
                    format!("Saved {file}")
                });
            }
            "import_capture" | "export_capture" => {
                if let Some(id) = v["imported"].as_str() {
                    self.select(id);
                    self.dirty = true;
                }
                self.info(format!(
                    "{file} · {} frames · {} skipped  {}",
                    number(&v["rows"]),
                    number(&v["skipped"]),
                    text(&v["first_issue"])
                ));
            }
            _ => self.info(""),
        }
        self.state(v)
    }
    fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.add(glyph(ui, "icon", 22.));
            ui.strong("Commtool");
            ui.separator();
            MenuBar::new().ui(ui, |ui| {
                ui.menu_button("Config", |ui| {
                    for (name, method) in [
                        ("Save .ctcfg     Ctrl+S", "save"),
                        ("Open .ctcfg    Ctrl+O", "load"),
                    ] {
                        if ui.button(name).clicked() {
                            self.task(method, json!({}));
                            ui.close();
                        }
                    }
                });
                ui.menu_button("Logs", |ui| {
                    for (name, method) in [
                        ("Save .ctlog     Ctrl+Shift+S", "save_log"),
                        ("Open .ctlog    Ctrl+Shift+O", "load_log"),
                        ("Import capture…", "import_capture"),
                    ] {
                        if ui.button(name).clicked() {
                            self.task(method, json!({}));
                            ui.close();
                        }
                    }
                    ui.separator();
                    ui.weak("Export");
                    let mut ext = None;
                    for f in list(&self.formats) {
                        if ui.button(text(&f["name"])).clicked() {
                            ext = Some(f["extensions"][0].clone());
                            ui.close();
                        }
                    }
                    if let Some(extension) = ext {
                        self.task("export_capture", json!({"extension":extension}));
                    }
                });
                ui.menu_button("Tools", |ui| {
                    if ui
                        .add(Button::image_and_text(
                            glyph(ui, "catfish", 17.),
                            "ECU Catfish",
                        ))
                        .clicked()
                    {
                        if self.catfish.is_some() {
                            ui.ctx()
                                .send_viewport_cmd_to(catfish::viewport(), ViewportCommand::Focus);
                        } else {
                            self.catfish = Some(catfish::Window::new(
                                self.client.clone(),
                                self.selected.clone(),
                            ));
                        }
                        ui.close();
                    }
                });
                if ui
                    .button(if self.ipc.is_some() { "IPC ●" } else { "IPC" })
                    .clicked()
                {
                    self.ipc_dialog();
                }
                if ui.button("Settings").clicked() {
                    self.settings();
                }
                ui.separator();
                ui.weak(format!(
                    "{}.ctcfg{}",
                    self.ws.name,
                    if self.dirty { " *" } else { "" }
                ));
                if self.job.is_some() {
                    ui.spinner();
                }
            });
        });
    }
    fn footer(&mut self, ui: &mut Ui) {
        let c = palette(ui.ctx());
        ui.horizontal(|ui| {
            ui.small(format!(
                "{} rows · {:.1} MiB",
                number(&self.live["retained"]),
                number(&self.live["retained_bytes"]) as f64 / 1048576.
            ));
            if number(&self.live["lost"]) > 0 {
                ui.colored_label(c.warn, format!("{} expired", self.live["lost"]));
            }
            if icon_button(ui, "remove", "Clear buffer") {
                self.dialog = Some(dialogs::Dialog::Clear);
            }
            ui.separator();
            ui.small(format!("{} / {}", self.traffic.total, self.traffic.scope));
            let bus = self.bus(&self.selected);
            let status = if bus.is_null() {
                ""
            } else if let Some(s) = bus["error"].as_str() {
                s
            } else if self
                .ws
                .root(&self.selected)
                .is_ok_and(|l| l.device.starts_with("log:"))
            {
                "Imported · Passive"
            } else if bus["recovering"] == true {
                "Recovering"
            } else if bus["connected"] == true && self.ws.active(&self.selected).is_err() {
                "Passive · TX disabled"
            } else if bus["connected"] == true {
                "Connected"
            } else {
                "Disconnected"
            };
            right(ui, |ui| {
                ui.monospace(stamp(
                    number(&self.live["timestamp_us"]),
                    self.ws.clock == "micro",
                ));
                ui.small(status);
                match text(&self.version["status"]) {
                    "available" => {
                        if ui
                            .link(format!("Update {}", text(&self.version["version"])))
                            .clicked()
                        {
                            let _ = open::that_detached(update::REPOSITORY);
                        }
                    }
                    "current" => {
                        ui.small("Up to date");
                    }
                    "prerelease" => {
                        ui.small("Pre-release");
                    }
                    _ => {}
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(
                        Label::new(RichText::new(&self.notice).color(if self.error {
                            c.warn
                        } else {
                            c.muted
                        }))
                        .truncate(),
                    )
                    .on_hover_text(&self.notice);
                });
            });
        });
    }

    fn tick(&mut self) -> Result<()> {
        if let Some((method, rx)) = &self.job
            && let Ok(v) = rx.try_recv()
        {
            let method = *method;
            self.job = None;
            self.completed(method, v?)?;
        }
        if let Some(rx) = &self.checking
            && let Ok(v) = rx.try_recv()
        {
            self.checking = None;
            self.version = v?;
        }
        let layers = self.layers();
        let filter = self.filters.entry(self.selected.clone()).or_default();
        if let Some(v) = self.traffic.sync(self.revision, layers, filter)? {
            self.state(v)?
        }
        Ok(())
    }
    fn body(&mut self, ctx: &Context) {
        let c = palette(ctx);
        if self.dialog.is_none()
            && !self.selected_layer().is_some_and(|l| {
                l.kind == Kind::Terminal && !l.terminal.unwrap_or_default().line_mode
            })
            && ctx.input(|i| i.modifiers.command)
        {
            let shift = ctx.input(|i| i.modifiers.shift);
            if ctx.input(|i| i.key_pressed(Key::S)) {
                self.task(if shift { "save_log" } else { "save" }, json!({}));
            }
            if ctx.input(|i| i.key_pressed(Key::O)) {
                self.task(if shift { "load_log" } else { "load" }, json!({}));
            }
        }
        TopBottomPanel::top("toolbar")
            .frame(strip(c.bar))
            .show(ctx, |ui| self.toolbar(ui));
        TopBottomPanel::bottom("footer")
            .frame(
                Frame::new()
                    .fill(c.panel)
                    .inner_margin(Margin::symmetric(8, 1)),
            )
            .show(ctx, |ui| self.footer(ui));
        CentralPanel::default()
            .frame(Frame::new().fill(c.paper))
            .show(ctx, |ui| {
                let sidebar = if layout::compact(ui) { 190. } else { 225. };
                layout::grid(
                    ui,
                    "workbench",
                    vec![layout::fixed(sidebar), layout::fill()],
                    1,
                    ui.available_height(),
                    0.,
                    |grid| {
                        grid.cell(|ui| {
                            let area = ui.max_rect();
                            ui.painter().rect_filled(area, 0., c.panel);
                            self.tree(ui);
                            ui.painter().vline(
                                area.right(),
                                area.y_range(),
                                Stroke::new(1.0_f32, c.line),
                            );
                        });
                        grid.cell(|ui| {
                            let layer = self.selected_layer();
                            TopBottomPanel::top("heading")
                                .frame(strip(c.paper))
                                .show_inside(ui, |ui| self.heading(ui, layer.as_ref()));
                            if let Some(n) = layer.as_ref().filter(|l| l.kind == Kind::Terminal) {
                                self.terminal_ui(ui, n);
                            } else {
                                if let Some(n) = layer.as_ref() {
                                    TopBottomPanel::bottom("send")
                                        .frame(Frame::new().fill(c.paper))
                                        .show_inside(ui, |ui| self.editor(ui, n));
                                }
                                self.traffic_ui(ui);
                            }
                        });
                    },
                );
            });
        self.show_dialog(ctx);
        self.show_monitors(ctx);
        if let Some(tool) = &mut self.catfish
            && tool.show(ctx)
        {
            self.catfish = None;
        }
    }
}
impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if let Err(e) = self.tick() {
            self.report(e)
        }
        self.body(ctx);
        ctx.request_repaint_after(Duration::from_millis(55));
    }
}
impl Drop for App {
    fn drop(&mut self) {
        for id in self.monitors.keys() {
            let _ = self.client.call("monitor_close", json!({"layer":id}));
        }
    }
}
pub fn run(client: Client, listen: Option<String>) -> Result<()> {
    let ipc = listen
        .map(|n| crate::ipc::Server::start(client.clone(), &n))
        .transpose()?;
    let app = App::new(client, ipc)?;
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([1180., 770.])
            .with_min_inner_size([800., 620.])
            .with_icon(native_icon(false)),
        ..Default::default()
    };
    eframe::run_native(
        "Commtool",
        options,
        Box::new(move |cc| {
            setup(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| e.to_string())
}
