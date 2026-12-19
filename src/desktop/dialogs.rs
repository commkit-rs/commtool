use super::*;
use crate::config::{Filter, Logger};
use Kind::*;

pub(super) fn confirm(title: &str, description: &str) -> bool {
    rfd::MessageDialog::new()
        .set_title(title)
        .set_description(description)
        .set_level(rfd::MessageLevel::Warning)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == rfd::MessageDialogResult::Yes
}
fn uid() -> String {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    format!(
        "n{:x}_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}
fn children(k: Kind) -> &'static [Kind] {
    match k {
        Can => &[Iso, J1939Tp],
        Uart => &[Cobs, Terminal],
        _ => k.diagnostics(),
    }
}
fn icon(k: Kind) -> &'static str {
    match k {
        Can | Uart => "interface",
        Terminal => "terminal",
        k if k.diagnostic() => "diagnostics",
        _ => "transport",
    }
}
pub(super) enum Dialog {
    Layer(Box<Layer>),
    Add {
        devices: Value,
        index: usize,
        ports: Vec<(bool, Layer)>,
        name: String,
        path: String,
    },
    Device(String, String),
    Log(Logger),
    Columns(String, Vec<Column>),
    Filters(String, Value, Option<Vec<Filter>>),
    Settings(crate::trace::BufferLimits, String),
    Ipc(String, Value),
    Clear,
    Remove(String, String),
    RemoveDevice(String),
}
impl App {
    pub(super) fn tree(&mut self, ui: &mut Ui) {
        let c = palette(ui.ctx());
        strip(c.panel).show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .add(Button::image_and_text(glyph(ui, "device", 16.), "+").frame(false))
                    .on_hover_text("Add device")
                    .clicked()
                {
                    self.task("devices", json!({}));
                }
                let parent = self.selected_layer();
                let options = parent.as_ref().map_or(&[][..], |p| children(p.kind));
                ui.add_enabled_ui(!options.is_empty(), |ui| {
                    ui.menu_button("+ Layer", |ui| {
                        if let Some(p) = &parent {
                            for &k in options {
                                if matches!(k, Terminal | Cobs)
                                    && self.ws.children(&p.id).any(|l| l.kind == k)
                                {
                                    continue;
                                }
                                if ui
                                    .add(Button::image_and_text(glyph(ui, icon(k), 15.), kind(k)))
                                    .clicked()
                                {
                                    let mut n = Layer {
                                        id: uid(),
                                        name: kind(k).into(),
                                        kind: k,
                                        parent: p.id.clone(),
                                        passive: self
                                            .ws
                                            .root(&p.id)
                                            .is_ok_and(|l| l.device.starts_with("log:")),
                                        ..Default::default()
                                    };
                                    if k == J1939Tp {
                                        n.tx = "F9".into();
                                        n.rx = "00".into();
                                    }
                                    self.dialog = Some(Dialog::Layer(Box::new(n)));
                                    ui.close();
                                }
                            }
                        }
                    });
                });
            });
        });
        ui.separator();
        ScrollArea::vertical().id_salt("tree").show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            let mut devices = vec![];
            for root in self.ws.nodes.iter().filter(|l| l.parent.is_empty()) {
                if !devices.contains(&root.device) {
                    devices.push(root.device.clone());
                }
            }
            for device in devices {
                let roots = self
                    .ws
                    .nodes
                    .iter()
                    .filter(|l| l.device == device)
                    .cloned()
                    .collect::<Vec<_>>();
                let group = roots.len() > 1 || self.ws.device_names.contains_key(&device);
                if group {
                    let label = self.ws.device_names.get(&device).unwrap_or(&device).clone();
                    let connected = roots
                        .iter()
                        .filter(|l| self.bus(&l.id)["connected"] == true)
                        .count();
                    if item(
                        ui,
                        "device",
                        &label,
                        &format!("{connected}/{}", roots.len()),
                        0,
                        false,
                        None,
                    )
                    .clicked()
                    {
                        self.dialog = Some(Dialog::Device(device, label));
                    }
                }
                for n in roots {
                    self.branch(ui, &n, usize::from(group));
                }
            }
            ui.add_space(12.);
            ui.separator();
            ui.horizontal(|ui| {
                ui.add_space(6.);
                ui.weak("Log windows");
                right(ui, |ui| {
                    if icon_button(ui, "add", "Add log window") {
                        self.dialog = Some(Dialog::Log(Logger {
                            id: uid(),
                            name: "Log".into(),
                            sources: vec![],
                        }));
                    }
                });
            });
            if item(
                ui,
                "logger",
                "All traffic",
                "",
                0,
                self.selected == ALL,
                None,
            )
            .clicked()
            {
                self.select(ALL)
            }
            for log in self.ws.logs.clone() {
                if item(
                    ui,
                    "logger",
                    &log.name,
                    "",
                    0,
                    self.selected == log.id,
                    None,
                )
                .clicked()
                {
                    self.select(&log.id)
                }
            }
        });
    }
    fn branch(&mut self, ui: &mut Ui, n: &Layer, depth: usize) {
        let b = self.bus(&n.id);
        let c = palette(ui.ctx());
        let dot = n.parent.is_empty().then_some(if b["recovering"] == true {
            c.warn
        } else if b["connected"] == true {
            c.green
        } else {
            c.muted
        });
        let row = item(
            ui,
            icon(n.kind),
            &n.name,
            kind(n.kind),
            depth,
            self.selected == n.id,
            dot,
        );
        if row.clicked() {
            self.select(&n.id);
        }
        if !n.parent.is_empty() {
            row.dnd_set_drag_payload(n.clone());
        }
        if self.ws.active(&n.id).is_err() {
            let pos = row.rect.left_center() + vec2(17. + 16. * depth as f32, 0.);
            glyph(ui, "passive", 11.).paint_at(
                ui,
                Rect::from_center_size(pos + vec2(5., 6.), Vec2::splat(11.)),
            );
        }
        if let Some(payload) = row.dnd_hover_payload::<Layer>()
            && payload.parent != n.id
            && children(n.kind).contains(&payload.kind)
            && (!payload.fd || n.fd)
            && (n.kind != Uart || !self.ws.children(&n.id).any(|l| l.kind == payload.kind))
        {
            ui.painter().rect_stroke(
                row.rect,
                2.,
                Stroke::new(1.0_f32, c.blue),
                StrokeKind::Inside,
            );
            if let Some(payload) = row.dnd_release_payload::<Layer>() {
                let mut moved = (*payload).clone();
                moved.parent = n.id.clone();
                if self
                    .ws
                    .root(&n.id)
                    .is_ok_and(|root| root.device.starts_with("log:"))
                {
                    moved.passive = true;
                }
                if let Err(e) = self.edit(moved) {
                    self.report(e);
                }
            }
        }
        let children = self.ws.children(&n.id).cloned().collect::<Vec<_>>();
        for l in children {
            self.branch(ui, &l, depth + 1);
        }
    }
    pub(super) fn heading(&mut self, ui: &mut Ui, n: Option<&Layer>) {
        let name = n
            .map(|l| l.name.clone())
            .or_else(|| self.logger().map(|l| l.name.clone()))
            .unwrap_or_else(|| "All traffic".into());
        let Some(l) = n else {
            ui.horizontal(|ui| {
                ui.strong(&name);
                right(ui, |ui| {
                    if self.selected != ALL && icon_button(ui, "remove", "Remove") {
                        self.dialog = Some(Dialog::Remove(self.selected.clone(), name));
                    }
                    if let Some(log) = self.logger().cloned()
                        && ui.button("Sources").clicked()
                    {
                        self.dialog = Some(Dialog::Log(log));
                    }
                    if ui.button("Columns").clicked() {
                        self.columns_dialog();
                    }
                });
            });
            return;
        };
        let root = self.ws.root(&l.id).unwrap().clone();
        let imported = root.device.starts_with("log:");
        let online = self.bus(&l.id)["connected"] == true;
        let passive = imported || !l.parent.is_empty() && self.ws.active(&l.parent).is_err();
        let mode = !imported && !l.device.starts_with("j2534:");
        let monitor = l.kind == Can && !imported;
        let filters = root.kind == Can && !imported;
        let connect = !imported && (!online || l.parent.is_empty());
        let small = layout::compact(ui);
        let gap = if small { 5. } else { 7. };
        if small {
            ui.spacing_mut().button_padding.x = 6.;
        }
        let button = |s: &str| {
            let font = TextStyle::Button.resolve(ui.style());
            ui.painter()
                .layout_no_wrap(s.into(), font, Color32::WHITE)
                .size()
                .x
                .ceil()
                + 2. * ui.spacing().button_padding.x
                + gap
                + 1.
        };
        let mut actions = button("Configure") + 38.;
        if mode {
            actions += 88. + gap;
        }
        if monitor {
            actions += button("Monitor");
        }
        if filters {
            actions += button("Filters");
        }
        if connect {
            actions += button("Disconnect");
        }
        actions += if l.kind == Terminal {
            button("Raw UART") + button("Clear")
        } else {
            button("Columns")
        };
        let stack = ui.available_width() < actions + 118.;
        let tracks = if stack {
            vec![layout::fill()]
        } else {
            vec![layout::fill(), layout::fixed(actions)]
        };
        layout::grid(
            ui,
            "layer-heading",
            tracks,
            if stack { 2 } else { 1 },
            29.,
            gap,
            |grid| {
                grid.cell(|ui| {
                    ui.horizontal_centered(|ui| {
                        if passive {
                            ui.add(glyph(ui, "passive", 16.))
                                .on_hover_text("Passive · TX disabled");
                        }
                        let info = if l.parent.is_empty() {
                            if imported {
                                "Imported capture".into()
                            } else {
                                format!(
                                    "{} {} · {}{}",
                                    l.device,
                                    l.interface,
                                    l.rate,
                                    if l.fd { " FD" } else { "" }
                                )
                            }
                        } else if matches!(l.kind, Iso | J1939Tp) {
                            format!(
                                "{} · {} · {} ↔ {}",
                                root.name,
                                if l.fd { "CAN FD" } else { "Classic CAN" },
                                l.tx,
                                l.rx
                            )
                        } else {
                            format!(
                                "{} / {}",
                                self.ws.get(&l.parent).unwrap().name,
                                kind(l.kind)
                            )
                        };
                        let c = palette(ui.ctx());
                        let mut job = egui::text::LayoutJob::default();
                        job.append(
                            &name,
                            0.,
                            TextFormat {
                                font_id: FontId::proportional(13.),
                                color: c.ink,
                                ..Default::default()
                            },
                        );
                        job.append(
                            &info,
                            8.,
                            TextFormat {
                                font_id: FontId::proportional(12.),
                                color: c.muted,
                                ..Default::default()
                            },
                        );
                        ui.add(Label::new(job).truncate())
                            .on_hover_text(format!("{name}   {info}"));
                    })
                });
                grid.cell(|ui| {
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        if mode {
                            let mut passive = l.passive;
                            if choice(
                                ui,
                                "mode",
                                &mut passive,
                                &[(false, "Active".into()), (true, "Passive".into())],
                                88.,
                            ) {
                                let mut changed = l.clone();
                                changed.passive = passive;
                                if let Err(e) = self.edit(changed) {
                                    self.report(e);
                                }
                            }
                        }
                        if monitor && ui.button("Monitor").clicked() {
                            self.open_monitor(ui.ctx(), l);
                        }
                        if l.kind == Terminal {
                            if ui.button("Raw UART").clicked() {
                                self.select(&root.id);
                            }
                            if ui.button("Clear").clicked() {
                                self.terminal.invalidate();
                                if let Err(e) = self.client.call(
                                    "terminal_clear",
                                    json!({"layer":l.id,"revision":self.revision}),
                                ) {
                                    self.report(e);
                                }
                            }
                        } else if ui.button("Columns").clicked() {
                            self.columns_dialog();
                        }
                        if filters && ui.button("Filters").clicked() {
                            match self
                                .client
                                .call("filters", json!({"layer":root.id,"revision":self.revision}))
                            {
                                Ok(v) => {
                                    self.dialog =
                                        Some(Dialog::Filters(root.id.clone(), v, root.filters))
                                }
                                Err(e) => self.report(e),
                            }
                        }
                        if ui.button("Configure").clicked() {
                            self.dialog = Some(Dialog::Layer(Box::new(l.clone())));
                        }
                        if connect
                            && primary(
                                ui,
                                if online { "Disconnect" } else { "Connect" },
                                self.job.is_none(),
                            )
                        {
                            self.task(
                                if online {
                                    "interface_disconnect"
                                } else {
                                    "interface_connect"
                                },
                                json!({"layer":root.id}),
                            );
                        }
                        if icon_button(ui, "remove", "Remove") {
                            self.dialog = Some(Dialog::Remove(self.selected.clone(), name));
                        }
                    })
                });
            },
        );
    }
    pub(super) fn devices(&mut self, devices: Value) {
        let mut devices = devices;
        let target = devices["target"].as_str().map(str::to_owned);
        if let Some(list) = devices["devices"].as_array_mut() {
            list.retain(|d| {
                target.as_ref().is_none_or(|id| d["id"] == *id)
                    && widgets::list(&d["interfaces"]).iter().any(|port| {
                        !self.ws.nodes.iter().any(|n| {
                            n.parent.is_empty()
                                && ((d["id"] == n.device && port["key"] == n.interface)
                                    || port["legacy_id"] == n.device)
                        })
                    })
            });
            if target.is_some() && list.is_empty() {
                self.report("No more interfaces available on this device".into());
                return;
            }
            if target.is_none() {
                list.push(json!({"id":"uart:","label":"Enter serial port","interfaces":[{"type":"UART","name":"","key":""}]}));
            }
        }
        self.dialog = Some(Dialog::Add {
            devices,
            index: 0,
            ports: vec![],
            name: String::new(),
            path: String::new(),
        });
    }
    pub(super) fn settings(&mut self) {
        match self.client.buffer_limits() {
            Ok(l) => self.dialog = Some(Dialog::Settings(l, self.ws.clock.clone())),
            Err(e) => self.report(e),
        }
    }
    pub(super) fn ipc_dialog(&mut self) {
        match crate::ipc::Server::control(&mut self.ipc, &self.client, "ipc_status", &Value::Null) {
            Ok(v) => {
                self.dialog = Some(Dialog::Ipc(
                    if v.is_null() {
                        "commtool".into()
                    } else {
                        text(&v["name"]).into()
                    },
                    v,
                ))
            }
            Err(e) => self.report(e),
        }
    }
    fn prune(&mut self, mut ids: Vec<String>) -> Result<()> {
        let mut ws = self.ws.clone();
        for _ in 0..2 {
            for l in &ws.nodes {
                if ids.contains(&l.parent) && !ids.contains(&l.id) {
                    ids.push(l.id.clone());
                }
            }
        }
        ws.nodes.retain(|l| !ids.contains(&l.id));
        for log in &mut ws.logs {
            log.sources.retain(|id| !ids.contains(id));
        }
        ws.logs
            .retain(|l| !l.sources.is_empty() && !ids.contains(&l.id));
        self.commit(ws, ALL)
    }

    pub(super) fn show_dialog(&mut self, ctx: &Context) {
        let Some(mut d) = self.dialog.take() else {
            return;
        };
        use Dialog::*;
        let title = match &d {
            Layer(_) => "Configure layer",
            Add { .. } => "Add device",
            Device(..) => "Device",
            Log(_) => "Log sources",
            Columns(..) => "Columns",
            Filters(..) => "CAN filters",
            Settings(..) => "Settings",
            Ipc(..) => "Local IPC",
            Clear => "Clear buffer",
            Remove(..) | RemoveDevice(_) => "Remove",
        };
        let mut close = false;
        let mut apply = false;
        let response = Modal::new(Id::new("configuration")).show(ctx, |ui| {
            ui.set_width(475.);
            ui.heading(title);
            ui.separator();
            let mut submit = "Apply";
            ScrollArea::vertical()
                .max_height(ctx.content_rect().height() - 160.)
                .show(ui, |ui| match &mut d {
                    Layer(n) => layer_fields(ui, &self.ws, n),
                    Add {
                        devices,
                        index,
                        ports,
                        name,
                        path,
                    } => {
                        submit = "Add";
                        let choices = list(&devices["devices"])
                            .iter()
                            .enumerate()
                            .map(|(i, d)| (i, text(&d["label"]).to_owned()))
                            .collect::<Vec<_>>();
                        let changed = choice(ui, "device", index, &choices, 430.);
                        let dev = &devices["devices"][*index];
                        let id = text(&dev["id"]);
                        if changed || ports.is_empty() {
                            *name =
                                self.ws.device_names.get(id).cloned().unwrap_or_else(|| {
                                    text(&dev["label"]).chars().take(48).collect()
                                });
                            ports.clear();
                            for port in list(&dev["interfaces"]) {
                                if self.ws.nodes.iter().any(|n| {
                                    n.parent.is_empty()
                                        && ((n.device == id && n.interface == text(&port["key"]))
                                            || port["legacy_id"] == n.device)
                                }) {
                                    continue;
                                }
                                let can = port["type"] == "CAN";
                                ports.push((
                                    port["optional"] != true || list(&dev["interfaces"]).len() == 1,
                                    crate::config::Layer {
                                        id: uid(),
                                        device: id.into(),
                                        interface: text(&port["key"]).into(),
                                        name: text(&port["name"]).chars().take(48).collect(),
                                        kind: if can { Can } else { Uart },
                                        rate: if can { 500000 } else { 115200 },
                                        ..Default::default()
                                    },
                                ));
                            }
                        }
                        if id == "uart:" {
                            field(ui, "Serial port", path);
                        }
                        if list(&dev["interfaces"]).len() > 1 {
                            field(ui, "Device name", name);
                        }
                        if ports.is_empty() {
                            ui.weak("All interfaces already added");
                        }
                        for (i, (enabled, p)) in ports.iter_mut().enumerate() {
                            ui.push_id(i, |ui| {
                                ui.separator();
                                if list(&dev["interfaces"]).len() > 1 {
                                    ui.checkbox(enabled, &p.interface);
                                }
                                ui.add_enabled_ui(*enabled, |ui| {
                                    field(ui, "Name", &mut p.name);
                                    rates(ui, p);
                                    let spec = list(&dev["interfaces"])
                                        .iter()
                                        .find(|item| item["key"] == p.interface);
                                    if spec.is_some_and(|s| s["listen_only"] != false) {
                                        ui.checkbox(&mut p.passive, "Passive");
                                    }
                                });
                            });
                        }
                        for err in list(&devices["errors"]) {
                            ui.colored_label(palette(ctx).warn, text(err));
                        }
                    }
                    Device(id, name) => {
                        field(ui, "Device name", name);
                        ui.monospace(id.as_str());
                        for l in self.ws.nodes.iter().filter(|l| l.device == *id) {
                            ui.label(format!("{}   {}   {}", l.name, l.interface, kind(l.kind)));
                        }
                        ui.horizontal(|ui| {
                            for (label, cmd) in [
                                ("Connect all", "device_connect"),
                                ("Disconnect all", "device_disconnect"),
                            ] {
                                if ui.button(label).clicked() {
                                    self.task(cmd, json!({"device":id}));
                                    close = true;
                                }
                            }
                            if ui.button("Add interface").clicked() {
                                self.task("devices", json!({"device":id}));
                                close = true;
                            }
                            if ui.button("Remove").clicked() {
                                self.dialog = Some(RemoveDevice(id.clone()));
                                close = true;
                            }
                        });
                    }
                    Log(log) => {
                        field(ui, "Name", &mut log.name);
                        for n in &self.ws.nodes {
                            let mut check = log.sources.contains(&n.id);
                            let parent = self
                                .ws
                                .get(&n.parent)
                                .map_or(String::new(), |p| format!("{} / ", p.name));
                            if ui
                                .checkbox(
                                    &mut check,
                                    format!("{parent}{} · {}", n.name, kind(n.kind)),
                                )
                                .changed()
                            {
                                if check {
                                    log.sources.push(n.id.clone())
                                } else {
                                    log.sources.retain(|x| x != &n.id)
                                }
                            }
                        }
                    }
                    Columns(id, visible) => {
                        traffic::column_picker(ui, self.ws.get(id).ok().map(|l| l.kind), visible)
                    }
                    Filters(_, manager, filters) => {
                        subscription(ui, filters);
                        ui.separator();
                        for store in list(&manager["stores"]) {
                            ui.strong(self.ws.get(text(&store["layer"])).map_or("", |n| &n.name));
                            filter_list(ui, &store["filters"]);
                        }
                        ui.strong(if manager["monitoring"] == true {
                            "Hardware · monitor active"
                        } else {
                            "Hardware filters"
                        });
                        filter_list(ui, &manager["combined"]);
                    }
                    Settings(limits, clock) => {
                        ui.horizontal(|ui| {
                            ui.label("Rows");
                            ui.add(DragValue::new(&mut limits.rows).range(1024..=10000000));
                        });
                        ui.horizontal(|ui| {
                            ui.label("Buffer (MiB)");
                            ui.add(DragValue::new(&mut limits.mib).range(1..=16384));
                        });
                        choice(
                            ui,
                            "clock",
                            clock,
                            &[
                                ("full".into(), "HH:MM:SS.µs".into()),
                                ("micro".into(), "HH:MM:µs".into()),
                            ],
                            180.,
                        );
                    }
                    Ipc(name, v) => {
                        if v.is_null() {
                            submit = "Start";
                            field(ui, "Session name", name);
                        } else {
                            submit = "Stop";
                            ui.label(text(&v["name"]));
                            ui.monospace(text(&v["endpoint"]));
                        }
                    }
                    Clear => {
                        submit = "Clear";
                        ui.label("Clear captured rows from every layer?");
                    }
                    Remove(_, name) | RemoveDevice(name) => {
                        submit = "Remove";
                        ui.label(format!("Remove {name} and its children?"));
                    }
                });
            if self.error {
                ui.colored_label(palette(ctx).warn, &self.notice);
            }
            ui.separator();
            ui.horizontal(|ui| {
                right(ui, |ui| {
                    apply = primary(ui, submit, true);
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                })
            });
        });
        if apply {
            match self.apply_dialog(&d) {
                Ok(()) => {
                    close = true;
                    self.info("");
                }
                Err(e) => self.report(e),
            }
        }
        if !close && !response.should_close() {
            self.dialog = Some(d)
        }
    }
    fn apply_dialog(&mut self, d: &Dialog) -> Result<()> {
        use Dialog::*;
        let mut ws = self.ws.clone();
        let selected = self.selected.clone();
        match d {
            Layer(n) => return self.edit(*n.clone()),
            Add {
                devices,
                index,
                ports,
                name,
                path,
            } => {
                let dev = &devices["devices"][*index];
                if list(&dev["interfaces"]).len() > 1 {
                    ws.device_names
                        .insert(text(&dev["id"]).into(), name.clone());
                }
                let mut first = None;
                for (_, l) in ports.iter().filter(|p| p.0) {
                    let mut l = l.clone();
                    if l.device == "uart:" {
                        l.device.push_str(path.trim());
                        if l.name.is_empty() {
                            l.name = path.trim().into();
                        }
                    }
                    first.get_or_insert(l.id.clone());
                    ws.nodes.push(l);
                }
                return self.commit(ws, &first.ok_or("Select an interface")?);
            }
            Device(id, name) => {
                ws.device_names.insert(id.clone(), name.clone());
            }
            Log(log) => {
                ws.logs.retain(|l| l.id != log.id);
                ws.logs.push(log.clone());
                return self.commit(ws, &log.id);
            }
            Columns(id, v) => {
                ws.columns.insert(id.clone(), v.clone());
            }
            Filters(id, _, v) => {
                self.client.call(
                    "filters_configure",
                    json!({"revision":self.revision,"layer":id,"filters":v}),
                )?;
                self.dirty = true;
                return self.state(self.client.call("workspace_state", json!({}))?);
            }
            Settings(limits, clock) => {
                self.client
                    .call("buffer_settings", json!({"limits":limits}))?;
                if *clock == ws.clock {
                    return Ok(());
                }
                ws.clock = clock.clone();
            }
            Ipc(name, v) => {
                crate::ipc::Server::control(
                    &mut self.ipc,
                    &self.client,
                    if v.is_null() { "ipc_start" } else { "ipc_stop" },
                    &json!({"name":name.trim()}),
                )?;
                return Ok(());
            }
            Clear => {
                let v = self
                    .client
                    .call("buffer_clear", json!({"revision":self.revision}))?;
                self.traffic.reset();
                return self.state(v);
            }
            Remove(id, _) => return self.prune(vec![id.clone()]),
            RemoveDevice(id) => {
                return self.prune(
                    ws.nodes
                        .iter()
                        .filter(|n| n.device == *id)
                        .map(|n| n.id.clone())
                        .collect(),
                );
            }
        }
        self.commit(ws, &selected)
    }
}
fn item(
    ui: &mut Ui,
    glyph_name: &'static str,
    name: &str,
    tag: &str,
    depth: usize,
    selected: bool,
    dot: Option<Color32>,
) -> Response {
    let c = palette(ui.ctx());
    let (r, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), 29.),
        if depth > 0 {
            Sense::click_and_drag()
        } else {
            Sense::click()
        },
    );
    let p = ui.painter();
    if selected || response.hovered() {
        p.rect_filled(r, 0., c.sel);
    }
    if selected {
        p.rect_filled(Rect::from_min_size(r.min, vec2(3., r.height())), 0., c.blue);
    }
    let x = r.left() + 10. + depth as f32 * 16.;
    let y = r.center().y;
    if depth != 0 {
        p.line(
            vec![pos2(x - 11., r.top()), pos2(x - 11., y), pos2(x - 3., y)],
            Stroke::new(1.0_f32, c.line),
        );
    }
    glyph(ui, glyph_name, 15.).paint_at(
        ui,
        Rect::from_center_size(pos2(x + 7., y), Vec2::splat(15.)),
    );
    let right = r.right() - if dot.is_some() { 22. } else { 9. };
    if let Some(color) = dot {
        p.circle_filled(pos2(r.right() - 10., y), 3., color);
    }
    let label = p.text(
        pos2(right, y),
        Align2::RIGHT_CENTER,
        tag,
        FontId::proportional(10.),
        c.muted,
    );
    row_text(
        ui,
        Rect::from_min_max(pos2(x + 15., r.top()), pos2(label.left() - 3., r.bottom())),
        name,
        c.ink,
        false,
    );
    response.on_hover_text(name)
}
fn field(ui: &mut Ui, label: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.add_sized([122., 22.], Label::new(label).halign(Align::Min));
        ui.text_edit_singleline(value);
    });
}
fn rates(ui: &mut Ui, n: &mut Layer) {
    ui.horizontal(|ui| {
        ui.label(if n.kind == Uart {
            "Baud rate · 8N1"
        } else {
            "Bit rate"
        });
        ui.add(DragValue::new(&mut n.rate).range(1..=100000000));
        if n.kind == Can && !n.device.starts_with("j2534:") {
            ui.checkbox(&mut n.fd, "CAN FD");
            if n.fd {
                ui.label("Data rate");
                ui.add(DragValue::new(&mut n.data_rate).range(1..=100000000));
            }
        }
    });
}
fn layer_fields(ui: &mut Ui, ws: &Workspace, n: &mut Layer) {
    field(ui, "Name", &mut n.name);
    if n.device.starts_with("log:") {
        return;
    }
    if n.parent.is_empty() {
        if n.interface.is_empty() && !ws.device_names.contains_key(&n.device) {
            field(ui, "Interface", &mut n.device);
        } else {
            ui.monospace(format!("{} {}", n.device, n.interface));
        }
        rates(ui, n);
        if n.kind == Can {
            subscription(ui, &mut n.filters);
        }
    } else {
        let options = ws
            .nodes
            .iter()
            .filter(|p| children(p.kind).contains(&n.kind))
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect::<Vec<_>>();
        ui.horizontal(|ui| {
            ui.label("Parent");
            choice(ui, "parent", &mut n.parent, &options, 285.);
        });
        if matches!(n.kind, Iso | J1939Tp) {
            let j = n.kind == J1939Tp;
            let fd = ws.get(&n.parent).is_ok_and(|p| p.fd);
            if !fd {
                n.fd = false;
            }
            ui.add_enabled(fd, Checkbox::new(&mut n.fd, "CAN FD · BRS"));
            field(ui, if j { "Local address" } else { "TX CAN ID" }, &mut n.tx);
            field(ui, if j { "Peer address" } else { "RX CAN ID" }, &mut n.rx);
            if j {
                ui.checkbox(&mut n.broadcast, "Broadcast raw transport sends");
            }
        }
        if n.kind == Terminal {
            terminal::options(ui, n.terminal.get_or_insert_default());
        }
    }
    let imported = ws
        .root(&n.parent)
        .is_ok_and(|l| l.device.starts_with("log:"));
    if imported {
        n.passive = true;
    }
    ui.add_enabled(
        !imported && !n.device.starts_with("j2534:"),
        Checkbox::new(&mut n.passive, "Passive"),
    );
}
fn filter_list(ui: &mut Ui, filters: &Value) {
    for f in list(filters) {
        ui.monospace(format!(
            "{}    {}   {}",
            text(&f["id"]),
            text(&f["mask"]),
            text(&f["format"])
        ));
    }
}
fn subscription(ui: &mut Ui, filters: &mut Option<Vec<Filter>>) {
    let mut mode = match filters {
        None => 0,
        Some(v) if v.is_empty() => 1,
        _ => 2,
    };
    let blank = || Filter {
        id: "7E0".into(),
        mask: "7F0".into(),
    };
    ui.label("Raw CAN subscription");
    if choice(
        ui,
        "subscription",
        &mut mode,
        &[
            (0, "All IDs".into()),
            (1, "Transport subscriptions only".into()),
            (2, "Custom filters".into()),
        ],
        260.,
    ) {
        *filters = match mode {
            0 => None,
            1 => Some(vec![]),
            _ => Some(vec![blank()]),
        };
    }
    if let Some(v) = filters
        && !v.is_empty()
    {
        v.retain_mut(|f| {
            ui.horizontal(|ui| {
                ui.label("ID");
                mono(ui, &mut f.id, 95.);
                ui.label("Mask");
                mono(ui, &mut f.mask, 95.);
                !icon_button(ui, "remove", "Remove")
            })
            .inner
        });
        if ui.button("+ Filter").clicked() {
            v.push(blank());
        }
    }
}
