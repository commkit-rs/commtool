use super::*;
use crate::diag;
use Kind::*;
use layout::{fill, fixed};
#[derive(Default)]
pub(super) struct Draft {
    pub kind: Option<Kind>,
    catalog: Value,
    sid: String,
    manual: String,
    address: String,
    fields: HashMap<String, Vec<String>>,
    tester: bool,
    tester_message: Option<String>,
    history: Vec<(String, String)>,
    cursor: usize,
    focus: bool,
    parameters: Value,
}
impl Draft {
    fn new(n: &Layer, ws: &Workspace) -> Self {
        Self {
            kind: Some(n.kind),
            catalog: if n.kind.diagnostic() {
                diag::editor_catalog(n.kind)
            } else {
                Value::Null
            },
            sid: if n.kind == J1939 {
                "FECA".into()
            } else {
                String::new()
            },
            address: ws
                .children(&n.id)
                .find(|l| l.kind == Iso)
                .map(|l| l.tx.clone())
                .unwrap_or_default(),
            ..Default::default()
        }
    }
    fn request(&self, k: Kind) -> Value {
        if k == J1939 {
            return json!({"service":if self.sid.is_empty(){&self.manual}else{&self.sid},"fields":[]});
        }
        if self.sid.is_empty() {
            let mut args = json!({"data":self.manual});
            if k == Can {
                args["can_id"] = json!(self.address.trim());
            }
            if k == J1939Tp {
                args["pgn"] = json!(self.address.trim());
            }
            args
        } else {
            json!({"service":self.sid,"fields":self.fields.get(&self.sid)})
        }
    }
    fn recall(&mut self, up: bool) {
        self.cursor = if up {
            (self.cursor + 1).min(self.history.len())
        } else {
            self.cursor.saturating_sub(1)
        };
        if self.cursor == 0 {
            self.manual.clear()
        } else {
            (self.address, self.manual) = self.history[self.cursor - 1].clone();
        }
    }
}
impl App {
    pub(super) fn duplicate(&mut self, e: &Value) {
        let id = text(&e["id"]);
        let Ok(n) = self.ws.get(id).cloned() else {
            return;
        };
        if !matches!(text(&e["dir"]), "TX" | "RX") {
            return;
        }
        self.select(id);
        let d = self
            .drafts
            .entry(id.into())
            .or_insert_with(|| Draft::new(&n, &self.ws));
        d.tester = false;
        d.focus = true;
        d.sid.clear();
        d.manual = text(&e["data"]).into();
        if n.kind == J1939 {
            d.manual = e["decoded"]["requested"]
                .as_str()
                .unwrap_or(text(&e["pgn"]))
                .into();
            if list(&d.catalog).iter().any(|s| s["sid"] == d.manual) {
                d.sid = d.manual.clone();
            }
        } else if n.kind.diagnostic()
            && traffic::request(e)
            && let Ok(b) = bytes(&d.manual)
            && let Ok(fields) = diag::request_fields(n.kind, &b)
            && let Some(sid) = b.first()
        {
            d.sid = format!("{sid:02X}");
            d.fields.insert(
                d.sid.clone(),
                list(&fields).iter().map(|f| text(f).to_string()).collect(),
            );
        } else if n.kind == Can {
            d.address = text(&e["can"]).into();
        } else if n.kind == J1939Tp {
            d.address = text(&e["pgn"]).into();
        }
    }
    pub(super) fn editor(&mut self, ui: &mut Ui, n: &Layer) {
        let c = palette(ui.ctx());
        let kind = n.kind;
        let typed = kind.diagnostic();
        let timer = matches!(kind, Uds | Kwp);
        let mut d = self
            .drafts
            .remove(&n.id)
            .unwrap_or_else(|| Draft::new(n, &self.ws));
        let b = self.bus(&n.id);
        let ch = list(&b["channels"])
            .iter()
            .find(|ch| ch["id"] == n.id || ch["id"] == n.parent)
            .unwrap_or(&Value::Null);
        let remaining = list(&ch["diagnostics"])
            .iter()
            .find(|d| d["id"] == n.id)
            .and_then(|d| d["remaining_ms"].as_u64());
        let active = self.ws.active(&n.id).is_ok()
            && b["connected"] == true
            && b["recovering"] != true
            && ch["serving"] != true;
        let can_send = active && ch["can_send"] != false;
        let mut cfg = n.clone();
        let mut send = false;
        let mut stop = false;
        let mut enter = false;
        let shortcuts = "Double-click a row to reuse it\n↑ / ↓  History\nEnter  Send\nShift+Enter  Send and retain";
        let tabs = Frame::new()
            .fill(c.panel)
            .inner_margin(Margin::symmetric(9, 1))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(34.);
                    ui.spacing_mut().item_spacing.x = 2.;
                    if timer {
                        ui.spacing_mut().button_padding.x = 8.;
                        ui.spacing_mut().item_spacing.x = 0.;
                        for (tester, label) in [(false, "Send"), (true, "Tester present")] {
                            let selected = d.tester == tester;
                            let color = if selected { c.blue } else { c.ink };
                            let response = ui.add(
                                Button::new(RichText::new(label).color(color))
                                    .corner_radius(0.)
                                    .stroke(Stroke::NONE)
                                    .fill(if selected { c.paper } else { c.panel })
                                    .min_size(vec2(0., 34.)),
                            );
                            if selected || response.hovered() {
                                ui.painter().hline(
                                    response.rect.x_range(),
                                    response.rect.bottom() - 1.,
                                    Stroke::new(2_f32, if selected { c.blue } else { c.line }),
                                );
                            }
                            if response.clicked() {
                                d.tester = tester;
                            }
                        }
                    } else {
                        ui.label(heading_text(if typed {
                            "Send request"
                        } else if kind == Can {
                            "Send frame"
                        } else if kind == Uart {
                            "Send bytes"
                        } else {
                            "Send message"
                        }));
                    }
                    if ch["serving"] == true {
                        ui.colored_label(c.green, "Serving requests");
                    } else if ch["request"].is_number() {
                        ui.colored_label(c.blue, "Waiting for reply");
                    }
                    right(ui, |ui| {
                        ui.add_space(8.);
                        ui.label(RichText::new("Shortcuts").size(12.).color(c.muted))
                            .on_hover_text(shortcuts);
                        if let Some(ms) = remaining {
                            stop = ui.button("Stop").clicked();
                            ui.colored_label(
                                c.green,
                                format!("Tester present  {:.1} s", ms as f64 / 1000.),
                            );
                        }
                    });
                });
            });
        ui.painter().hline(
            tabs.response.rect.x_range(),
            tabs.response.rect.top(),
            Stroke::new(1_f32, c.line),
        );
        ui.painter().hline(
            tabs.response.rect.x_range(),
            tabs.response.rect.bottom() - 0.5,
            Stroke::new(1_f32, c.line),
        );
        let mut inputs = Vec::new();
        Frame::new()
            .fill(c.paper)
            .inner_margin(Margin {
                left: 12,
                right: 12,
                top: 10,
                bottom: 9,
            })
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 9.;
                if d.tester {
                    layout::grid(
                        ui,
                        "tester",
                        vec![fill(), fixed(122.), fixed(78.)],
                        1,
                        50.,
                        10.,
                        |grid| {
                            grid.cell(|ui| {
                                caption(ui, "Message (hex)");
                                inputs.push(entry(
                                    ui,
                                    d.tester_message
                                        .get_or_insert_with(|| n.tester_present().to_owned()),
                                ));
                            });
                            grid.cell(|ui| {
                                caption(ui, "Interval (ms)");
                                numeric(
                                    ui,
                                    (&n.id, "tester-interval"),
                                    &mut cfg.interval,
                                    1..=3_600_000,
                                    ui.available_width(),
                                );
                            });
                            grid.cell(|ui| {
                                ui.add_space(20.);
                                send = primary(
                                    ui,
                                    if remaining.is_some() {
                                        "Restart"
                                    } else {
                                        "Start"
                                    },
                                    active,
                                );
                            });
                        },
                    );
                } else if !typed {
                    let mut tracks = vec![fill(), fixed(70.)];
                    if matches!(kind, Can | J1939Tp) {
                        tracks.insert(0, fixed(if kind == Can { 116. } else { 178. }));
                    }
                    layout::grid(ui, "raw-send", tracks, 1, 50., 10., |grid| {
                        if matches!(kind, Can | J1939Tp) {
                            grid.cell(|ui| {
                                caption(
                                    ui,
                                    if kind == Can {
                                        "CAN ID (hex)"
                                    } else {
                                        "PGN (hex)"
                                    },
                                );
                                inputs.push(if kind == J1939Tp {
                                    pgn_entry(ui, &mut d.address)
                                } else {
                                    entry(ui, &mut d.address)
                                });
                            });
                        }
                        grid.cell(|ui| {
                            caption(
                                ui,
                                if kind == Can {
                                    "CAN data (hex)"
                                } else {
                                    "Data (hex)"
                                },
                            );
                            inputs.push(entry(ui, &mut d.manual));
                        });
                        grid.cell(|ui| {
                            ui.add_space(20.);
                            send = primary(ui, "Send", can_send);
                        });
                    });
                } else {
                    d.diagnostic_fields(ui, kind, &mut inputs);
                    let args = d.request(kind);
                    let pdu = if args["data"].is_string() {
                        bytes(&d.manual)
                    } else {
                        diag::encode(kind, text(&args["service"]), &args["fields"])
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("PDU").size(12.).color(c.muted));
                        let valid = pdu.is_ok();
                        let label = match pdu {
                            Ok(v) => hex(&v),
                            Err(e) => e,
                        };
                        ui.add_sized(
                            [(ui.available_width() - 132.).max(60.), 22.],
                            Label::new(RichText::new(&label).monospace().color(if valid {
                                c.blue
                            } else {
                                c.warn
                            }))
                            .truncate()
                            .halign(Align::Min),
                        )
                        .on_hover_text(label);
                        right(ui, |ui| {
                            send = primary(ui, "Send request", valid && can_send)
                        });
                    });
                }
                if typed && !d.tester {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.;
                        for (label, value) in [
                            ("no_response_timeout_ms", &mut cfg.no_response_timeout_ms),
                            ("timeout_ms", &mut cfg.timeout_ms),
                        ] {
                            ui.label(RichText::new(label).size(12.).color(c.muted));
                            numeric(ui, (&n.id, label), value, 1..=3_600_000, 85.);
                        }
                    });
                }
            });
        if d.focus
            && let Some(r) = inputs.last()
        {
            r.request_focus();
            d.focus = false;
        }
        for r in &inputs {
            if r.has_focus() || r.lost_focus() {
                if ui.input(|i| i.key_pressed(Key::Enter)) && self.dialog.is_none() {
                    enter = true;
                    r.request_focus();
                }
                if !typed {
                    if r.changed() {
                        d.cursor = 0
                    }
                    if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                        d.recall(true);
                    }
                    if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                        d.recall(false);
                    }
                }
            }
        }
        let action = || -> Result<()> {
            if d.tester && !stop && (send || enter || inputs.iter().any(Response::lost_focus)) {
                cfg.message = d.tester_message.clone();
            }
            if cfg != *n {
                self.edit(cfg)?;
            }
            if stop || (d.tester && (send || enter && active)) {
                let state = self.client.call(
                    "tester_present",
                    json!({"layer":n.id,"revision":self.revision,"enabled":!stop}),
                )?;
                self.state(state)?;
            } else if (send || enter) && can_send && !d.tester {
                let mut a = d.request(kind);
                a["layer"] = json!(n.id);
                a["revision"] = json!(self.revision);
                let result = self.client.call("send", a)?;
                self.traffic.latest();
                if !typed {
                    let h = (d.address.clone(), d.manual.clone());
                    if d.history.first() != Some(&h) {
                        d.history.insert(0, h);
                        d.history.truncate(100);
                    }
                    d.cursor = 0;
                    if !ui.input(|i| i.modifiers.shift) {
                        d.manual.clear();
                        if kind == Can {
                            d.address.clear();
                        }
                    }
                }
                self.info(if let Some(id) = result["request"].as_u64() {
                    format!("Request {id} accepted")
                } else {
                    "Queued".into()
                });
            }
            Ok(())
        };
        if let Err(e) = action() {
            self.report(e);
        }
        self.drafts.insert(n.id.clone(), d);
    }
}
fn caption(ui: &mut Ui, label: &str) {
    ui.spacing_mut().item_spacing.y = 3.;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 17.), Sense::hover());
    ui.painter()
        .with_clip_rect(rect.intersect(ui.clip_rect()))
        .text(
            rect.left_center(),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(12.),
            palette(ui.ctx()).muted,
        );
    response.on_hover_text(label);
}
fn entry(ui: &mut Ui, value: &mut String) -> Response {
    let width = ui.available_width().max(1.);
    ui.add_sized(
        [width, 29.],
        TextEdit::singleline(value)
            .font(TextStyle::Monospace)
            .vertical_align(Align::Center)
            .margin(Margin::symmetric(7, 4))
            .desired_width(width),
    )
}
fn pgn_entry(ui: &mut Ui, value: &mut String) -> Response {
    layout::grid(
        ui,
        "pgn-entry",
        vec![fill(), fixed(61.)],
        1,
        29.,
        5.,
        |grid| {
            let response = grid.cell(|ui| entry(ui, value));
            grid.cell(|ui| groups(ui, value));
            response
        },
    )
}
impl Draft {
    fn diagnostic_fields(&mut self, ui: &mut Ui, k: Kind, inputs: &mut Vec<Response>) {
        let count = list(&self.catalog)
            .iter()
            .find(|s| s["sid"] == self.sid)
            .map_or(1, |s| list(&s["fields"]).len());
        let stack = layout::compact(ui) && count > 2 || ui.available_width() < 510.;
        let tracks = if stack {
            vec![fill()]
        } else {
            vec![fixed(235.), fill()]
        };
        layout::grid(
            ui,
            "diagnostic",
            tracks,
            if stack { 2 } else { 1 },
            50.,
            8.,
            |grid| {
                grid.cell(|ui| {
                    caption(
                        ui,
                        match k {
                            Obd => "Mode",
                            J1939 => "Request PGN",
                            _ => "Service",
                        },
                    );
                    let mut items = vec![(String::new(), "Manual entry".into())];
                    for s in list(&self.catalog) {
                        items.push((
                            text(&s["sid"]).to_owned(),
                            format!("{}   {}", text(&s["sid"]), text(&s["name"])),
                        ));
                    }
                    let width = ui.available_width().clamp(1., 310.);
                    if choice(ui, "sid", &mut self.sid, &items, width) {
                        self.parameters = Value::Null;
                    }
                });
                grid.cell(|ui| {
                    if self.sid.is_empty() {
                        caption(
                            ui,
                            if k == J1939 {
                                "Requested PGN (hex)"
                            } else {
                                "Request (hex)"
                            },
                        );
                        inputs.push(if k == J1939 {
                            pgn_entry(ui, &mut self.manual)
                        } else {
                            entry(ui, &mut self.manual)
                        });
                    } else if let Some(s) =
                        list(&self.catalog).iter().find(|s| s["sid"] == self.sid)
                    {
                        let defs = list(&s["fields"]);
                        if defs.is_empty() {
                            return;
                        }
                        let fields = self.fields.entry(self.sid.clone()).or_insert_with(|| {
                            defs.iter().map(|f| text(&f["default"]).into()).collect()
                        });
                        layout::grid(
                            ui,
                            ("fields", kind(k), &self.sid),
                            vec![fill(); defs.len()],
                            1,
                            50.,
                            8.,
                            |grid| {
                                for (i, (f, value)) in defs.iter().zip(fields).enumerate() {
                                    grid.cell(|ui| {
                                        caption(ui, &format!("{} (hex)", text(&f["name"])));
                                        if i == 0 && k == Obd {
                                            layout::grid(
                                                ui,
                                                "pid-entry",
                                                vec![fill(), fixed(55.)],
                                                1,
                                                29.,
                                                5.,
                                                |grid| {
                                                    inputs.push(grid.cell(|ui| entry(ui, value)));
                                                    grid.cell(|ui| {
                                                        pid_menu(
                                                            ui,
                                                            &self.sid,
                                                            &mut self.parameters,
                                                            value,
                                                        )
                                                    });
                                                },
                                            );
                                        } else {
                                            inputs.push(entry(ui, value));
                                        }
                                    });
                                }
                            },
                        );
                    }
                });
            },
        );
    }
}
fn pid_menu(ui: &mut Ui, sid: &str, parameters: &mut Value, value: &mut String) {
    ui.menu_button("PIDs", |ui| {
        if parameters.is_null()
            && let Ok(mode) = u8::from_str_radix(sid, 16)
        {
            *parameters = crate::obd::parameters(mode);
        }
        ScrollArea::vertical().max_height(270.).show(ui, |ui| {
            for param in list(parameters) {
                if ui
                    .button(format!("{}  {}", text(&param["id"]), text(&param["name"])))
                    .clicked()
                {
                    *value = text(&param["id"]).into();
                    ui.close();
                }
            }
        });
    });
}
fn groups(ui: &mut Ui, value: &mut String) {
    let button = ui.button("PGNs");
    Popup::menu(&button)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let id = ui.id().with("pgn_search");
            let mut search = ui
                .data_mut(|d| d.get_temp::<String>(id))
                .unwrap_or_default();
            if ui.text_edit_singleline(&mut search).changed() {
                ui.data_mut(|d| d.insert_temp(id, search.clone()));
            }
            let query = search.to_lowercase();
            let items = commkit_diag_sae_j1939::PGNS
                .iter()
                .map(|g| (crate::j1939::id(g.pgn), crate::j1939::name(g.pgn)))
                .filter(|(id, name)| {
                    id.to_lowercase().contains(&query) || name.to_lowercase().contains(&query)
                })
                .collect::<Vec<_>>();
            ScrollArea::vertical()
                .max_height(285.)
                .show_rows(ui, 23., items.len(), |ui, range| {
                    for i in range {
                        let (id, name) = &items[i];
                        if ui.button(format!("{id}  {name}")).clicked() {
                            *value = id.clone();
                            ui.close();
                        }
                    }
                });
        });
}
