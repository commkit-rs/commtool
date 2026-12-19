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
        ui.spacing_mut().item_spacing.y = 0.;
        let bar = Frame::new()
            .inner_margin(Margin {
                left: 8,
                right: 8,
                top: 7,
                bottom: 8,
            })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    if add_control(ui, "device", false)
                        .on_hover_text("Add device")
                        .clicked()
                    {
                        self.task("devices", json!({}));
                    }
                    let parent = self.selected_layer();
                    let options = parent.as_ref().map_or(&[][..], |p| children(p.kind));
                    ui.add_enabled_ui(!options.is_empty(), |ui| {
                        let layer_icon = if parent
                            .as_ref()
                            .is_some_and(|p| matches!(p.kind, Iso | J1939Tp | Cobs))
                        {
                            "diagnostics"
                        } else {
                            "transport"
                        };
                        let button = add_control(ui, layer_icon, !options.is_empty())
                            .on_hover_text("Add layer");
                        Popup::menu(&button).show(|ui| {
                            popup_style(ui, 155.);
                            if let Some(p) = &parent {
                                for &k in options {
                                    if matches!(k, Terminal | Cobs)
                                        && self.ws.children(&p.id).any(|l| l.kind == k)
                                    {
                                        continue;
                                    }
                                    if ui
                                        .add(Button::image_and_text(
                                            glyph(ui, icon(k), 15.),
                                            kind(k),
                                        ))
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
        ui.painter().hline(
            ui.max_rect().x_range(),
            bar.response.rect.bottom() - 0.5,
            Stroke::new(1_f32, c.line),
        );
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
            ui.add_space(10.);
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover());
            ui.painter().rect_filled(line, 0., c.line);
            Frame::new()
                .inner_margin(Margin {
                    left: 10,
                    right: 7,
                    top: 4,
                    bottom: 4,
                })
                .show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = 24.;
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Log windows")
                                .font(semibold(12.))
                                .color(c.muted),
                        );
                        right(ui, |ui| {
                            if ui
                                .add_enabled_ui(!self.ws.nodes.is_empty(), |ui| {
                                    icon_button(ui, "add", "Add log window")
                                })
                                .inner
                            {
                                self.dialog = Some(Dialog::Log(Logger {
                                    id: uid(),
                                    name: "Log".into(),
                                    sources: vec![],
                                }));
                            }
                        });
                    })
                });
            if item(
                ui,
                "logger",
                "All Sessions",
                "",
                0,
                self.selected == ALL && !self.workspace_empty(),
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
                    &log.sources.len().to_string(),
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
            Some((dot, self.ws.active(&n.id).is_err())),
        );
        if row.clicked() {
            self.select(&n.id);
        }
        if !n.parent.is_empty() {
            row.dnd_set_drag_payload(n.clone());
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
        if self.workspace_empty() {
            ui.horizontal(|ui| ui.label(heading_text("Workspace")));
            return;
        }
        let name = n
            .map(|l| l.name.clone())
            .or_else(|| self.logger().map(|l| l.name.clone()))
            .unwrap_or_else(|| "All Sessions".into());
        let Some(l) = n else {
            ui.horizontal(|ui| {
                let reserved = if self.selected == ALL { 112. } else { 187. };
                let sources = self.logger().map_or_else(
                    || "All interfaces and layers".to_owned(),
                    |log| {
                        log.sources
                            .iter()
                            .filter_map(|id| self.ws.get(id).ok())
                            .map(|n| n.name.as_str())
                            .collect::<Vec<_>>()
                            .join(" + ")
                    },
                );
                let c = palette(ui.ctx());
                let mut job = egui::text::LayoutJob::default();
                job.append(
                    &name,
                    0.,
                    TextFormat {
                        font_id: semibold(13.),
                        color: c.ink,
                        ..Default::default()
                    },
                );
                job.append(
                    &sources,
                    7.,
                    TextFormat {
                        font_id: FontId::proportional(12.),
                        color: c.muted,
                        ..Default::default()
                    },
                );
                ui.add_sized(
                    [(ui.available_width() - reserved).max(1.), 29.],
                    Label::new(job).truncate().halign(Align::Min),
                )
                .on_hover_text(&sources);
                right(ui, |ui| {
                    if self.selected == ALL
                        && icon_button(ui, "remove", "Clear master buffer across all sessions")
                    {
                        self.dialog = Some(Dialog::Clear);
                    }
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
        };
        let mut actions = button("Configure") + 24.;
        if mode {
            actions += 70. + gap;
        }
        if monitor {
            actions += button("Monitor");
        }
        if filters {
            actions += button("Filters");
        }
        if connect {
            actions += button(if online { "Disconnect" } else { "Connect" });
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
                                "Imported CAN capture".into()
                            } else {
                                let mut address = self
                                    .ws
                                    .device_names
                                    .get(&l.device)
                                    .unwrap_or(&l.device)
                                    .clone();
                                if !l.interface.is_empty() {
                                    address.push_str(" · ");
                                    address.push_str(&l.interface);
                                }
                                if l.kind == Uart {
                                    format!("{address} · {} 8N1", l.rate)
                                } else {
                                    format!(
                                        "{address} · {}{} kbit/s",
                                        if l.fd { "FD · " } else { "" },
                                        l.rate as f64 / 1000.
                                    )
                                }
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
                            let parent = self.ws.get(&l.parent).unwrap();
                            let link = if matches!(parent.kind, Iso | J1939Tp) {
                                if parent.fd {
                                    " · CAN FD"
                                } else {
                                    " · Classic CAN"
                                }
                            } else {
                                ""
                            };
                            if parent.parent.is_empty() {
                                format!("{} / {}", parent.name, kind(l.kind))
                            } else {
                                format!("{} / {}{link} / {}", root.name, parent.name, kind(l.kind))
                            }
                        };
                        let c = palette(ui.ctx());
                        let mut job = egui::text::LayoutJob::default();
                        job.append(
                            &name,
                            0.,
                            TextFormat {
                                font_id: semibold(13.),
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
                            if ui
                                .scope(|ui| {
                                    ui.spacing_mut().combo_width = 60.;
                                    ui.spacing_mut().interact_size.y = 26.;
                                    ui.spacing_mut().button_padding.x = 6.;
                                    ui.style_mut().override_font_id =
                                        Some(FontId::proportional(12.));
                                    choice(
                                        ui,
                                        "mode",
                                        &mut passive,
                                        &[(false, "Active".into()), (true, "Passive".into())],
                                        70.,
                                    )
                                })
                                .inner
                            {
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
                        let c = palette(ui.ctx());
                        if connect
                            && ui
                                .add_enabled(
                                    self.job.is_none(),
                                    if online {
                                        Button::new("Disconnect")
                                    } else {
                                        Button::new(RichText::new("Connect").color(c.paper))
                                            .fill(c.blue)
                                            .stroke(Stroke::NONE)
                                    },
                                )
                                .clicked()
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
        let c = palette(ctx);
        let id = Id::new("configuration");
        let width = if matches!(d, Filters(..)) {
            750_f32
        } else {
            460.
        };
        let response = Modal::new(id)
            .area(Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0., 34.)))
            .frame(
                Frame::window(&ctx.style())
                    .inner_margin(0)
                    .corner_radius(5.),
            )
            .backdrop_color(Color32::from_rgba_unmultiplied(16, 25, 36, 66))
            .show(ctx, |ui| {
                ui.set_width(width.min(ctx.content_rect().width() - 24.) - 2.);
                ui.spacing_mut().item_spacing.y = 0.;
                let head = Frame::new()
                    .fill(c.panel)
                    .inner_margin(Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(heading_text(title));
                            right(ui, |ui| close = icon_button(ui, "close", "Close"));
                        });
                    });
                ui.painter().hline(
                    head.response.rect.x_range(),
                    head.response.rect.bottom() - 0.5,
                    Stroke::new(1_f32, c.line),
                );
                Frame::new().inner_margin(14).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 11.;
                    let submit = ScrollArea::vertical()
                        .max_height((ctx.content_rect().height() - 220.).max(64.))
                        .show(ui, |ui| self.dialog_fields(ui, &mut d, &mut close))
                        .inner;
                    if self.error {
                        ui.colored_label(palette(ctx).warn, &self.notice);
                    }
                    ui.add_space(8.);
                    ui.horizontal(|ui| {
                        right(ui, |ui| {
                            apply = primary(ui, submit, true);
                            if ui.button("Cancel").clicked() {
                                close = true;
                            }
                        })
                    });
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
    fn dialog_fields(&mut self, ui: &mut Ui, d: &mut Dialog, close: &mut bool) -> &'static str {
        use Dialog::*;
        let c = palette(ui.ctx());
        let mut submit = "Apply";
        match d {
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
                    *name = self
                        .ws
                        .device_names
                        .get(id)
                        .cloned()
                        .unwrap_or_else(|| text(&dev["label"]).chars().take(48).collect());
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
                    ui.colored_label(c.warn, text(err));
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
                            *close = true;
                        }
                    }
                    if ui.button("Add interface").clicked() {
                        self.task("devices", json!({"device":id}));
                        *close = true;
                    }
                    if ui.button("Remove").clicked() {
                        self.dialog = Some(RemoveDevice(id.clone()));
                        *close = true;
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
                        .checkbox(&mut check, format!("{parent}{} · {}", n.name, kind(n.kind)))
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
                submit = "Save";
                ui.label(heading_text("Master buffer"));
                ui.label(
                    RichText::new(format!(
                        "{} in use",
                        buffer_usage(
                            number(&self.live["retained"]),
                            number(&self.live["retained_bytes"])
                        )
                    ))
                    .size(12.)
                    .color(c.muted),
                );
                ui.columns(2, |cols| {
                    cols[0].small("Maximum rows");
                    cols[0].add_sized(
                        [cols[0].available_width(), 29.],
                        DragValue::new(&mut limits.rows).range(1024..=10000000),
                    );
                    cols[1].small("Memory limit (MiB)");
                    cols[1].add_sized(
                        [cols[1].available_width(), 29.],
                        DragValue::new(&mut limits.mib).range(1..=16384),
                    );
                });
                ui.label("Time format");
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
                    submit = "Start IPC";
                    field(ui, "Session name", name);
                    ui.label("Local clients can configure this workspace, open interfaces and send traffic.");
                } else {
                    submit = "Stop IPC";
                    ui.label(text(&v["name"]));
                    ui.monospace(text(&v["endpoint"]));
                    ui.small("MCP command");
                    ui.monospace(format!("commtool --mcp --attach {}", text(&v["name"])));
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
        }
        submit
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
fn add_control(ui: &mut Ui, name: &'static str, menu: bool) -> Response {
    let c = palette(ui.ctx());
    let width = if menu { 61. } else { 46. };
    let (rect, response) = ui.allocate_exact_size(vec2(width, 29.), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 3., c.sel);
    }
    let paint = |name, offset, size| {
        glyph(ui, name, size)
            .tint(if ui.is_enabled() {
                c.ink
            } else {
                c.ink.gamma_multiply(0.6)
            })
            .paint_at(
                ui,
                Rect::from_center_size(rect.left_center() + vec2(offset, 0.), Vec2::splat(size)),
            );
    };
    paint("add", 13.5, 13.);
    paint(name, 30.5, 17.);
    if menu {
        paint("collapse", 47.5, 13.);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}
fn item(
    ui: &mut Ui,
    glyph_name: &'static str,
    name: &str,
    tag: &str,
    depth: usize,
    selected: bool,
    state: Option<(Option<Color32>, bool)>,
) -> Response {
    let (dot, passive) = state.unwrap_or_default();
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
    let x = r.left()
        + 8.
        + if depth > 0 {
            14. + depth as f32 * 12.
        } else {
            0.
        };
    let y = r.center().y;
    if depth != 0 {
        p.line(
            vec![pos2(x - 14., r.top()), pos2(x - 14., y), pos2(x - 5., y)],
            Stroke::new(1.0_f32, c.line),
        );
    }
    glyph(ui, glyph_name, 14.).tint(c.muted).paint_at(
        ui,
        Rect::from_center_size(pos2(x + 7., y), Vec2::splat(14.)),
    );
    let right = r.right() - if dot.is_some() { 22. } else { 9. };
    if let Some(color) = dot {
        p.circle_filled(pos2(r.right() - 12.5, y), 3.5, color);
    }
    let label = p.text(
        pos2(right, y),
        Align2::RIGHT_CENTER,
        tag,
        FontId::monospace(11.),
        c.muted,
    );
    let font = if glyph_name == "device" {
        semibold(13.)
    } else {
        FontId::proportional(13.)
    };
    let start = x + 19.;
    let end = label.left() - 5. - if passive { 24. } else { 0. };
    let galley = p.layout_no_wrap(name.into(), font, c.ink);
    let badge_x = (start + galley.size().x).min(end) + 5.;
    let pos = pos2(start, y - galley.size().y / 2.);
    p.with_clip_rect(Rect::from_min_max(
        pos2(start, r.top()),
        pos2(end, r.bottom()),
    ))
    .galley(pos, galley, c.ink);
    if passive {
        let badge = Rect::from_center_size(pos2(badge_x + 9.5, y), vec2(19., 15.));
        p.rect_filled(badge, 3., if selected { c.paper } else { c.sel });
        glyph(ui, "passive", 13.)
            .tint(c.blue)
            .paint_at(ui, badge.shrink2(vec2(3., 1.)));
    }
    response.on_hover_text(name)
}
fn field(ui: &mut Ui, label: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.add_sized([122., 22.], Label::new(label).halign(Align::Min));
        ui.text_edit_singleline(value);
    });
}
fn rate_picker(ui: &mut Ui, label: &str, value: &mut u32, presets: &[u32]) {
    ui.horizontal(|ui| {
        ui.add_sized([122., 29.], Label::new(label).halign(Align::Min));
        ui.spacing_mut().item_spacing.x = 0.;
        let input = numeric(ui, label, value, 1..=100_000_000, 133.);
        ui.spacing_mut().button_padding.x = 6.;
        let button = ui
            .add_sized([29., 29.], Button::image(glyph(ui, "collapse", 16.)))
            .on_hover_text("Choose a preset");
        let bounds = input.rect.union(button.rect);
        Popup::menu(&button)
            .anchor(bounds)
            .width(bounds.width())
            .frame(Frame::popup(ui.style()).inner_margin(4))
            .show(|ui| {
                ui.set_width(bounds.width() - 10.);
                ui.spacing_mut().item_spacing.y = 0.;
                let height = ui.spacing().interact_size.y;
                let mut list = ScrollArea::vertical()
                    .max_height(8. * height)
                    .auto_shrink([false, true]);
                if button.clicked() {
                    let current = presets.partition_point(|rate| *rate < *value);
                    list = list.vertical_scroll_offset(current.saturating_sub(3) as f32 * height);
                }
                list.show(ui, |ui| {
                    for &rate in presets {
                        if ui
                            .selectable_value(
                                value,
                                rate,
                                RichText::new(rate.to_string()).monospace(),
                            )
                            .clicked()
                        {
                            ui.close();
                        }
                    }
                });
            });
    });
}
fn rates(ui: &mut Ui, n: &mut Layer) {
    const BAUD: &[u32] = &[
        300, 600, 1200, 2400, 4800, 9600, 14400, 19200, 28800, 38400, 57600, 115200, 230400,
        460800, 500000, 576000, 921600, 1_000_000, 1_500_000, 2_000_000, 3_000_000, 4_000_000,
    ];
    const CAN: &[u32] = &[
        10_000, 20_000, 33_333, 50_000, 83_333, 100_000, 125_000, 250_000, 500_000, 800_000,
        1_000_000,
    ];
    const FD: &[u32] = &[
        500_000, 1_000_000, 2_000_000, 3_000_000, 4_000_000, 5_000_000, 8_000_000, 10_000_000,
    ];
    ui.push_id(&n.id, |ui| {
        if n.kind == Uart {
            rate_picker(ui, "Baud rate · 8N1", &mut n.rate, BAUD);
        } else {
            rate_picker(ui, "Bit rate (bit/s)", &mut n.rate, CAN);
            if !n.device.starts_with("j2534:") {
                ui.checkbox(&mut n.fd, "CAN FD");
                if n.fd {
                    rate_picker(ui, "Data rate (bit/s)", &mut n.data_rate, FD);
                }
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
