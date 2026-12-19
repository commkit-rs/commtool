use super::*;

pub(super) struct Monitor {
    name: String,
    controls: Option<&'static str>,
    page: Value,
    bits: bool,
    delta: bool,
    keep: u64,
    duration: u64,
    byte: bool,
    hide: bool,
    mute: bool,
    expire: bool,
    timeout: u64,
    start: usize,
    last: Option<Instant>,
    error: String,
}
fn viewport(id: &str) -> ViewportId {
    ViewportId::from_hash_of(("monitor", id))
}
impl App {
    pub(super) fn open_monitor(&mut self, ctx: &Context, l: &Layer) {
        if self.monitors.contains_key(&l.id) {
            ctx.send_viewport_cmd_to(viewport(&l.id), ViewportCommand::Focus);
            return;
        }
        match self.client.call(
            "monitor_open",
            json!({"layer":l.id,"revision":self.revision}),
        ) {
            Ok(v) => {
                self.monitors.insert(
                    l.id.clone(),
                    Monitor {
                        name: text(&v).into(),
                        controls: None,
                        page: Value::Null,
                        bits: false,
                        delta: true,
                        keep: 1000,
                        duration: 5000,
                        byte: false,
                        hide: true,
                        mute: true,
                        expire: false,
                        timeout: 10000,
                        start: 0,
                        last: None,
                        error: String::new(),
                    },
                );
            }
            Err(e) => self.report(e),
        }
    }
    pub(super) fn show_monitors(&mut self, ctx: &Context) {
        self.monitors.retain(|id, m| {
            let mut closed = false;
            let builder = ViewportBuilder::default()
                .with_title(format!("CAN Monitor · {}", m.name))
                .with_icon(native_icon(false))
                .with_inner_size([960., 550.])
                .with_min_inner_size([610., 320.]);
            ctx.show_viewport_immediate(viewport(id), builder, |ctx, _| {
                closed =
                    ctx.input(|i| i.viewport().close_requested()) || !m.show(ctx, id, &self.client);
                ctx.request_repaint_after(Duration::from_millis(60));
            });
            if closed {
                let _ = self.client.call("monitor_close", json!({"layer":id}));
            }
            !closed
        });
    }
}
fn ms(ui: &mut Ui, label: &str, value: &mut u64) {
    ui.horizontal(|ui| {
        ui.label(format!("{label} (ms)"));
        right(ui, |ui| {
            numeric(ui, label, value, 1..=86_400_000, 103.);
        });
    });
}
fn mode_picker(ui: &mut Ui, label: &str, value: &mut bool, options: [&str; 2]) {
    ui.horizontal(|ui| {
        ui.label(label);
        right(ui, |ui| {
            choice(
                ui,
                label,
                value,
                &[(false, options[0].into()), (true, options[1].into())],
                103.,
            );
        });
    });
}

// egui keeps one memory-backed popup per viewport. Keep the settings panel
// separate so its combobox can own that slot while the panel stays open.
fn controls(
    ui: &mut Ui,
    active: &mut Option<&'static str>,
    icon: &'static str,
    label: &'static str,
    contents: impl FnOnce(&mut Ui),
) {
    let button = ui.add(
        Button::image_and_text(glyph(ui, icon, 16.), label)
            .frame_when_inactive(false)
            .selected(*active == Some(label)),
    );
    if button.clicked() {
        *active = if *active == Some(label) {
            None
        } else {
            Some(label)
        };
    }
    if *active != Some(label) {
        return;
    }
    let ctx = ui.ctx();
    // A click in a child list is reported as outside the parent area.
    let child_click = Popup::is_any_open(ctx)
        && ctx
            .pointer_interact_pos()
            .and_then(|p| ctx.layer_id_at(p))
            .is_some_and(|l| l.order == Order::Foreground);
    let mut open = true;
    Popup::from_response(&button)
        .open_bool(&mut open)
        .close_behavior(if child_click {
            PopupCloseBehavior::IgnoreClicks
        } else {
            PopupCloseBehavior::CloseOnClickOutside
        })
        .frame(Frame::popup(ui.style()).inner_margin(12))
        .show(|ui| {
            ui.set_width(228.);
            ui.spacing_mut().item_spacing.y = 7.;
            contents(ui);
        });
    if !open {
        *active = None;
    }
}
impl Monitor {
    fn show(&mut self, ctx: &Context, id: &str, client: &Client) -> bool {
        let c = palette(ctx);
        let mut action = "";
        let paused = self.page["paused"] == true;
        let remaining = number(&self.page["remaining"]);
        TopBottomPanel::top(Id::new(("controls", id)))
            .frame(
                Frame::new()
                    .fill(c.bar)
                    .inner_margin(Margin::symmetric(9, 5)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (label, icon) = if paused {
                        ("Play", "play")
                    } else {
                        ("Pause", "pause")
                    };
                    if ui
                        .add(Button::image_and_text(glyph(ui, icon, 15.), label))
                        .clicked()
                    {
                        action = icon;
                    }
                    separator(ui);
                    controls(ui, &mut self.controls, "passive", "View", |ui| {
                        ui.checkbox(&mut self.bits, "Show bits");
                        mode_picker(ui, "Mode", &mut self.delta, ["Standard", "Delta"]);
                        ms(ui, "Delta hold", &mut self.keep);
                    });
                    controls(ui, &mut self.controls, "hide", "Muting", |ui| {
                        ms(ui, "Duration", &mut self.duration);
                        mode_picker(ui, "Granularity", &mut self.byte, ["Bit", "Byte"]);
                        if primary(
                            ui,
                            if remaining > 0 {
                                "Stop recording"
                            } else {
                                "Record changes"
                            },
                            remaining > 0 || !paused,
                        ) {
                            action = if remaining > 0 { "stop" } else { "learn" };
                        }
                        if ui.button("Clear masks").clicked() {
                            action = "clear";
                        }
                        ui.checkbox(&mut self.hide, "Hide in Delta view");
                        ui.checkbox(&mut self.mute, "Mute in Standard view");
                    });
                    controls(ui, &mut self.controls, "clock", "Expiration", |ui| {
                        ui.checkbox(&mut self.expire, "Remove inactive IDs");
                        ms(ui, "Timeout", &mut self.timeout);
                    });
                    if remaining > 0 {
                        ui.colored_label(
                            c.warn,
                            format!("Recording   {:.1} s", remaining as f64 / 1000.),
                        );
                    }
                });
            });
        if !action.is_empty() || self.last.is_none_or(|t| t.elapsed().as_millis() >= 50) {
            let args = json!({"layer":id,"action":action,"keep_ms":self.keep,"duration_ms":self.duration,"granularity":if self.byte{"byte"}else{"bit"},"hide":self.hide,"expiration_ms":if self.expire{self.timeout}else{0},"start":self.start.saturating_sub(8),"limit":128});
            match client.call("monitor_update", args) {
                Ok(v) if v.is_null() => return false,
                Ok(v) => {
                    self.name = text(&v["name"]).into();
                    self.page = v;
                    self.error.clear();
                }
                Err(e) => self.error = e,
            }
            self.last = Some(Instant::now());
        }
        let total = number(&self.page["total"]) as usize;
        TopBottomPanel::bottom(Id::new(("status", id)))
            .frame(strip(c.panel))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(heading_text(&self.name));
                    ui.separator();
                    ui.label(format!("{total} IDs"));
                    ui.label(if self.page["paused"] == true {
                        "Paused"
                    } else if self.page["recovering"] == true {
                        "Recovering"
                    } else if self.page["connected"] == true {
                        "Live · All CAN IDs"
                    } else {
                        "Disconnected"
                    });
                    ui.weak(if self.delta { "Delta" } else { "Standard" });
                    ui.colored_label(c.warn, &self.error);
                });
            });
        CentralPanel::default()
            .frame(Frame::new().fill(c.paper))
            .show(ctx, |ui| {
                let w = if self.bits { 66. } else { 34. };
                let h = if self.bits { 43. } else { 28. };
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                ScrollArea::horizontal().id_salt(id).show(ui, |ui| {
                    let rows = list(&self.page["rows"]);
                    let start = number(&self.page["start"]) as usize;
                    let width = (450.
                        + w * rows
                            .iter()
                            .map(|r| list(&r["bytes"]).len())
                            .max()
                            .unwrap_or(0) as f32)
                        .max(ui.available_width());
                    let (head, _) = ui.allocate_exact_size(vec2(width, 30.), Sense::hover());
                    ui.painter().rect_filled(head, 0., c.panel);
                    let offsets = [0., 86., 224., 267., 366., 450.];
                    for (x, label) in offsets.into_iter().zip([
                        "CAN ID",
                        "Timestamp",
                        "Dir",
                        "Interval (ms)",
                        "Count",
                        "Data",
                    ]) {
                        row_text(
                            ui,
                            Rect::from_min_size(head.min + vec2(x, 0.), vec2(136., 30.)),
                            label,
                            c.muted,
                            false,
                        );
                    }
                    clip_table_body(ui);
                    ScrollArea::vertical().auto_shrink([false; 2]).show_rows(
                        ui,
                        h,
                        total,
                        |ui, range| {
                            self.start = range.start;
                            for i in range {
                                let (r, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
                                let Some(row) = i.checked_sub(start).and_then(|j| rows.get(j))
                                else {
                                    continue;
                                };
                                ui.painter().hline(
                                    r.x_range(),
                                    r.bottom(),
                                    Stroke::new(1.0_f32, c.rule),
                                );
                                let interval = row["interval"]
                                    .as_f64()
                                    .map(|us| format!("{:.3}", us / 1000.))
                                    .unwrap_or_else(|| "—".into());
                                for (j, v) in [
                                    text(&row["id"]).into(),
                                    stamp(number(&row["time"]), false),
                                    text(&row["dir"]).into(),
                                    interval,
                                    row["count"].to_string(),
                                ]
                                .iter()
                                .enumerate()
                                {
                                    let tone = if j != 2 {
                                        c.ink
                                    } else if v == "RX" {
                                        c.green
                                    } else {
                                        c.blue
                                    };
                                    row_text(
                                        ui,
                                        Rect::from_min_size(
                                            r.min + vec2(offsets[j], 0.),
                                            vec2(offsets[j + 1] - offsets[j], h),
                                        ),
                                        v,
                                        tone,
                                        true,
                                    );
                                }
                                for (j, b) in list(&row["bytes"]).iter().enumerate() {
                                    let cell = Rect::from_min_size(
                                        r.min + vec2(450. + j as f32 * w, 0.),
                                        vec2(w, h),
                                    );
                                    if !ui.is_rect_visible(cell) {
                                        continue;
                                    }
                                    let (v, mask, recent) =
                                        (number(&b[0]), number(&b[1]), number(&b[2]));
                                    let color = if self.delta {
                                        match b[3].as_i64() {
                                            Some(1..) => c.green,
                                            Some(..=-1) => c.warn,
                                            _ => c.muted,
                                        }
                                    } else if self.mute && mask != 0 {
                                        c.muted
                                    } else {
                                        c.ink
                                    };
                                    row_text(
                                        ui,
                                        Rect::from_min_size(cell.min, vec2(w, 26.)),
                                        &format!("{v:02X}"),
                                        color,
                                        true,
                                    );
                                    ui.interact(cell, ui.id().with((i, j)), Sense::hover())
                                        .on_hover_text(format!(
                                            "Byte {j} · {v:08b} · Mask {mask:02X}"
                                        ));
                                    if self.bits {
                                        for bit in 0..8 {
                                            let flag = 1 << bit;
                                            let on = v & flag != 0;
                                            let tone = if self.delta && recent & flag != 0 {
                                                if on { c.green } else { c.warn }
                                            } else if self.delta || self.mute && mask & flag != 0 {
                                                c.line
                                            } else if on {
                                                c.blue
                                            } else {
                                                c.bar
                                            };
                                            ui.painter().rect_filled(
                                                Rect::from_min_size(
                                                    cell.min
                                                        + vec2(5. + (7 - bit) as f32 * 7., 26.),
                                                    vec2(5., 10.),
                                                ),
                                                1.,
                                                tone,
                                            );
                                        }
                                    }
                                }
                            }
                        },
                    );
                });
            });
        true
    }
}
