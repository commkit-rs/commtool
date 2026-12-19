use super::*;
use crate::terminal::{Enter, Settings};

pub(super) fn options(ui: &mut Ui, t: &mut Settings) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Columns");
        ui.add(DragValue::new(&mut t.cols).range(2..=240));
        ui.label("Rows");
        ui.add(DragValue::new(&mut t.rows).range(2..=100));
        ui.label("Scrollback");
        ui.add(DragValue::new(&mut t.scrollback).range(0..=10000));
    });
    ui.horizontal_wrapped(|ui| {
        choice(
            ui,
            "input",
            &mut t.line_mode,
            &[
                (false, "Direct keyboard".into()),
                (true, "Line editor".into()),
            ],
            142.,
        );
        ui.label("Enter");
        choice(
            ui,
            "enter",
            &mut t.enter,
            &[
                (Enter::Cr, "CR".into()),
                (Enter::Lf, "LF".into()),
                (Enter::Crlf, "CRLF".into()),
            ],
            78.,
        );
        ui.label("Backspace");
        choice(
            ui,
            "backspace",
            &mut t.backspace_del,
            &[(true, "DEL (7F)".into()), (false, "BS (08)".into())],
            95.,
        );
    });
    ui.checkbox(&mut t.local_echo, "Local echo");
    ui.checkbox(
        &mut t.replies,
        "Answer cursor, status and device queries on live RX",
    );
}
#[derive(Default)]
pub(super) struct Screen {
    data: Value,
    offset: usize,
    last: Option<Instant>,
    line: String,
    history: Vec<String>,
    recall: usize,
    revision: u64,
}
fn color(v: &Value, default: usize) -> Color32 {
    if let Some(s) = v.as_str()
        && let Ok(c) = Color32::from_hex(s)
    {
        return c;
    }
    let index = v.as_u64().unwrap_or(default as u64) as u8;
    match index {
        0..=15 => {
            let n = [
                0x15191f, 0xe86a70, 0x77bc83, 0xe0b96b, 0x699ceb, 0xc586d0, 0x65bcbc, 0xd4d9e1,
                0x717984, 0xff858b, 0x91df9c, 0xffda85, 0x98c0ff, 0xe3a2f0, 0x84e0df, 0xffffff,
            ][index as usize];
            Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
        }
        232.. => Color32::from_gray(8 + 10 * (index - 232)),
        _ => {
            let channel = |d: u8| match (index - 16) / d % 6 {
                0 => 0,
                n => 55 + 40 * n,
            };
            Color32::from_rgb(channel(36), channel(6), channel(1))
        }
    }
}
fn key_event(event: &Event) -> Option<Value> {
    match event {
        Event::Paste(s) => Some(json!({"text":s,"paste":true})),
        Event::Text(s) => Some(json!({"text":s})),
        Event::Copy => Some(json!({"key":"Ctrl+C"})),
        Event::Cut => Some(json!({"key":"Ctrl+X"})),
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => {
            if modifiers.ctrl && key.name().len() == 1 {
                if matches!(key, Key::C | Key::X | Key::V) {
                    return None;
                }
                return Some(json!({"key":format!("Ctrl+{}",key.name())}));
            }
            if matches!(
                key,
                Key::Enter
                    | Key::Escape
                    | Key::Tab
                    | Key::Backspace
                    | Key::ArrowLeft
                    | Key::ArrowRight
                    | Key::ArrowUp
                    | Key::ArrowDown
                    | Key::Home
                    | Key::End
                    | Key::PageUp
                    | Key::PageDown
                    | Key::Delete
                    | Key::Insert
                    | Key::F1
                    | Key::F2
                    | Key::F3
                    | Key::F4
                    | Key::F5
                    | Key::F6
                    | Key::F7
                    | Key::F8
                    | Key::F9
                    | Key::F10
                    | Key::F11
                    | Key::F12
            ) {
                Some(json!({"key":format!("{key:?}")}))
            } else {
                None
            }
        }
        _ => None,
    }
}
impl Screen {
    pub fn invalidate(&mut self) {
        self.last = None;
        self.offset = 0;
    }
    fn draw(&self, ui: &mut Ui) {
        let lines = list(&self.data["lines"]);
        let font = FontId::monospace(14.);
        let cw = ui.fonts_mut(|f| f.glyph_width(&font, 'M'));
        let blink = ui.input(|i| ((i.time * 2.) as u64).is_multiple_of(2));
        let (r, _) = ui.allocate_exact_size(
            vec2(
                number(&self.data["cols"]) as f32 * cw,
                lines.len() as f32 * 20.,
            ),
            Sense::click(),
        );
        for (i, row) in lines.iter().enumerate() {
            let mut p = r.min + vec2(0., i as f32 * 20.);
            for run in list(row) {
                let mut fg = color(&run[1], 7);
                let mut bg = color(&run[2], 0);
                let flags = number(&run[3]);
                if flags & 32 != 0 {
                    std::mem::swap(&mut fg, &mut bg)
                }
                if flags & 2 != 0 {
                    fg = fg.gamma_multiply(0.6)
                }
                let bounds = Rect::from_min_size(p, vec2(cw * number(&run[4]) as f32, 20.));
                ui.painter().rect_filled(bounds, 0., bg);
                if flags & 64 == 0 && (flags & 16 == 0 || blink) {
                    let stroke = Stroke::new(1.0_f32, fg);
                    let fmt = TextFormat {
                        font_id: font.clone(),
                        color: fg,
                        italics: flags & 4 != 0,
                        underline: if flags & 8 != 0 { stroke } else { Stroke::NONE },
                        strikethrough: if flags & 128 != 0 {
                            stroke
                        } else {
                            Stroke::NONE
                        },
                        ..Default::default()
                    };
                    let job = egui::text::LayoutJob::single_section(text(&run[0]).into(), fmt);
                    let galley = ui.painter().layout_job(job);
                    if flags & 1 != 0 {
                        ui.painter().galley(p + vec2(0.5, 0.), galley.clone(), fg);
                    }
                    ui.painter().galley(p, galley, fg);
                }
                p.x = bounds.right();
            }
        }
        let cursor = &self.data["cursor"];
        if self.offset == 0 && cursor["visible"] == true {
            let p = r.min
                + vec2(
                    (number(&cursor["column"]) as f32 - 1.) * cw,
                    (number(&cursor["row"]) as f32 - 1.) * 20.,
                );
            let bounds = Rect::from_min_size(p, vec2(cw, 20.));
            if blink {
                ui.painter()
                    .rect_filled(bounds, 0., Color32::from_white_alpha(130));
            }
            ui.scroll_to_rect(bounds, None);
        }
    }
}
impl App {
    pub(super) fn terminal_ui(&mut self, ui: &mut Ui, n: &Layer) {
        let s = &mut self.terminal;
        let line = n.terminal.unwrap_or_default().line_mode;
        let mut send = vec![];
        let mut error = None;
        let offset = s.offset;
        TopBottomPanel::bottom("terminal-controls")
            .frame(
                Frame::new()
                    .fill(palette(ui.ctx()).panel)
                    .inner_margin(Margin::symmetric(10, 8)),
            )
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    if line {
                        let response =
                            mono(ui, &mut s.line, (ui.available_width() - 220.).max(80.));
                        if response.has_focus()
                            && ui.input(|i| {
                                i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::ArrowDown)
                            })
                        {
                            s.recall = if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                                (s.recall + 1).min(s.history.len())
                            } else {
                                s.recall.saturating_sub(1)
                            };
                            s.line = s
                                .recall
                                .checked_sub(1)
                                .map(|i| s.history[i].clone())
                                .unwrap_or_default();
                        }
                        if primary(ui, "Send", true)
                            || response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
                        {
                            send.push(json!({"text":s.line,"enter":true}));
                            response.request_focus();
                        }
                    } else {
                        ui.label("Direct keyboard");
                        if self.dialog.is_none() && !ui.ctx().wants_keyboard_input() {
                            send = ui.input(|i| i.events.iter().filter_map(key_event).collect());
                        }
                    }
                    if ui
                        .add_enabled(offset > 0, Button::new(format!("Latest · {offset}")))
                        .clicked()
                    {
                        s.offset = 0;
                    }
                });
            });
        if ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
            let wheel = ui.input(|i| i.raw_scroll_delta.y);
            if wheel != 0. {
                s.offset = s
                    .offset
                    .saturating_add_signed(if wheel > 0. { 3 } else { -3 })
                    .min(number(&s.data["scrollback"]) as usize);
            }
        }
        for mut args in send {
            args["revision"] = json!(self.revision);
            args["layer"] = json!(n.id);
            let method = if args["key"].is_string() {
                "terminal_key"
            } else {
                "terminal_write"
            };
            if let Err(e) = self.client.call(method, args) {
                error = Some(e);
                break;
            }
            if line {
                if !s.line.is_empty() && s.history.first() != Some(&s.line) {
                    s.history.insert(0, s.line.clone());
                    s.history.truncate(100);
                }
                s.recall = 0;
                s.line.clear();
            }
            s.offset = 0;
        }
        let reload = offset != s.offset || s.revision != self.revision || s.last.is_none();
        if reload || s.offset == 0 && s.last.is_some_and(|at| at.elapsed().as_millis() > 45) {
            let after = (!reload).then_some(&s.data["version"]);
            match self.client.call("terminal_read",json!({"revision":self.revision,"layer":n.id,"styled":true,"offset":s.offset,"after":after})){
                Ok(v) if v["unchanged"]!=true=>{s.offset=number(&v["offset"])as usize;s.data=v;s.revision=self.revision;}
                Ok(_)=>{},Err(e)=>error=Some(e)
            }
            s.last = Some(Instant::now());
        }
        Frame::new()
            .fill(color(&Value::Null, 0))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ScrollArea::both().show(ui, |ui| s.draw(ui));
            });
        if let Some(e) = error {
            self.report(e);
        }
    }
}
