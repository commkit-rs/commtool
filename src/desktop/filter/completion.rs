use super::*;
use egui::text::{CCursor, CCursorRange};
use std::ops::Range;

pub(super) fn title(key: &str) -> &'static str {
    match key {
        "id" => "CAN ID",
        "format" => "Standard / extended",
        "fd" => "CAN FD",
        "brs" => "Bit rate switch",
        "rtr" => "Remote frame",
        "pgn" => "PGN",
        "sa" => "Source address",
        "da" => "Destination address",
        "prio" => "Frame priority",
        "sid" => "SID (wire)",
        "service" => "Service",
        "nrc" => "Negative response code",
        "mode" => "OBD-II mode",
        "dir" => "Direction",
        "len" => "Payload length",
        "time" => "Time (µs)",
        "seq" => "Sequence",
        "layer" => "Layer",
        "data" => "Payload pattern",
        "data[0]" => "First byte",
        _ => "",
    }
}

pub(super) fn examples(ui: &mut Ui, keys: &[&str]) -> Option<&'static str> {
    let c = palette(ui.ctx());
    ui.set_width(458.);
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    ui.label(
        RichText::new("Click to try · right-click a cell for more actions")
            .size(12.)
            .color(c.muted),
    );
    ui.add_space(6.);
    let mut selected = None;
    ScrollArea::vertical().max_height(340.).show(ui, |ui| {
        for (key, expr, label) in [
            ("id", "id:100,200", "Either CAN ID"),
            ("id", "!id:18FE*", "Exclude matching IDs"),
            ("fd", "fd:true", "CAN FD frames"),
            ("pgn", "pgn:EEC1", "Acronym or hex PGN"),
            ("pgn", "pgn:#61444", "Decimal PGN"),
            ("sa", "sa:00", "Source from backing frame"),
            ("sid", "sid:22,62", "First byte on the wire"),
            (
                "service",
                "service:22",
                "Request and replies, including negatives",
            ),
            ("nrc", "nrc:78", "Response pending"),
            ("mode", "mode:01", "OBD-II mode and its replies"),
            (
                "dir",
                "dir:RX len:1..8",
                "Spaces mean AND · length in bytes",
            ),
            (
                "dir",
                "(dir:TX | dir:RX) !len:0",
                "Use | for OR and ! to exclude",
            ),
            (
                "data",
                r#"data:"FF ?? 00""#,
                "Anywhere in payload · ?? any byte",
            ),
            ("data", "data[0]>=80", "Zero-based index · hex bytes"),
            ("time", "time:1000..2000", "Timestamp in microseconds"),
            ("seq", "seq:42", "Sequence number"),
        ] {
            if !keys.contains(&key) {
                continue;
            }
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 29.), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(r, 0., c.sel);
            }
            let code = ui.painter().text(
                r.left_center() + vec2(6., 0.),
                Align2::LEFT_CENTER,
                expr,
                FontId::monospace(13.),
                c.blue,
            );
            let mut desc = r;
            desc.min.x = code.right() + 6.;
            row_text(ui, desc, label, c.ink, false);
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                selected = Some(expr);
            }
        }
    });
    selected
}
struct Item {
    key: String,
    label: String,
    count: Option<u64>,
    insert: String,
}
struct Menu {
    heading: String,
    items: Vec<Item>,
    replace: Range<usize>,
}
#[derive(Default)]
pub(super) struct Completion {
    pub active: bool,
    visible: bool,
    selected: usize,
}
#[derive(Default)]
pub(super) struct Keys {
    step: isize,
    complete: bool,
    apply: bool,
    suggest: bool,
    hide: bool,
}
impl Completion {
    // Take navigation keys before TextEdit moves the insertion point.
    pub fn keys(&mut self, ui: &mut Ui, id: Id) -> Keys {
        if !ui.memory(|m| m.has_focus(id)) {
            return Keys::default();
        }
        ui.input_mut(|input| {
            let mut keys = Keys {
                apply: input.consume_key(Modifiers::NONE, Key::Enter),
                suggest: input.consume_key(Modifiers::CTRL, Key::Space),
                hide: [Key::ArrowLeft, Key::ArrowRight, Key::Home, Key::End]
                    .iter()
                    .any(|k| input.key_pressed(*k)),
                ..Default::default()
            };
            if self.visible {
                keys.step = input.count_and_consume_key(Modifiers::NONE, Key::ArrowDown) as isize
                    - input.count_and_consume_key(Modifiers::NONE, Key::ArrowUp) as isize;
                if input.modifiers.shift && input.key_pressed(Key::Tab) {
                    keys.hide = true;
                } else {
                    keys.complete = input.consume_key(Modifiers::NONE, Key::Tab);
                }
                keys.hide |= input.consume_key(Modifiers::NONE, Key::Escape);
            }
            keys
        })
    }
}
impl Filter {
    fn suggestions(&mut self, range: Range<usize>, kinds: &[Kind], ws: &Workspace) -> Menu {
        let mut start = self.query.byte_index_from_char_index(range.start);
        let mut end = self.query.byte_index_from_char_index(range.end);
        let separator = |ch: char| ch.is_whitespace() || "()|!".contains(ch);
        let mut raw = String::new();
        if start == end {
            let before = &self.query[..start];
            let left = before.rsplit(separator).next().unwrap_or("");
            raw = left.to_owned();
            start -= left.len();
            end += self.query[end..]
                .split(separator)
                .next()
                .unwrap_or("")
                .len();
        }
        let prefix = raw.to_ascii_lowercase();
        let mut menu = Menu {
            heading: "Fields in this view".into(),
            items: Vec::new(),
            replace: start..end,
        };
        let (key, value) = if let Some((k, _)) = prefix.split_once(':') {
            (k, &raw[k.len() + 1..])
        } else {
            for &key in &self.keys {
                let label = title(key);
                if key.contains(&prefix) || label.to_ascii_lowercase().contains(&prefix) {
                    let token = format!("{key}:");
                    menu.items.push(Item {
                        key: token.clone(),
                        label: label.into(),
                        count: None,
                        insert: token,
                    });
                    if menu.items.len() == 8 {
                        break;
                    }
                }
            }
            if !menu.items.is_empty() {
                self.counts("");
                return menu;
            }
            (self.keys[0], raw.as_str())
        };
        if key == "data" && value.is_empty() {
            menu.heading = "Payload".into();
            for (key, label, insert) in [
                ("\"FF ?? 00\"", "Pattern anywhere", "data:\"FF ?? 00\""),
                ("data[0]:FF", "First byte", "data[0]:FF"),
            ] {
                menu.items.push(Item {
                    key: key.into(),
                    label: label.into(),
                    count: None,
                    insert: insert.into(),
                });
            }
            return menu;
        }
        if !self
            .keys
            .iter()
            .take_while(|&&k| k != "len")
            .any(|&k| k == key)
        {
            self.counts("");
            return menu;
        }
        self.counts(key);
        menu.heading = format!("{} · in full view", title(key));
        let (prior, part) = value
            .rsplit_once(',')
            .map_or(("", value), |(_, p)| (&value[..value.len() - p.len()], p));
        let needle = part
            .to_ascii_lowercase()
            .trim_start_matches("0x")
            .replace(['*', '?'], "");
        for (v, n) in &self.values {
            if prior.split(',').any(|prev| prev.eq_ignore_ascii_case(v)) {
                continue;
            }
            let label = traffic::description(key, v, kinds, ws);
            if !v.to_ascii_lowercase().contains(&needle) && !label.to_lowercase().contains(&needle)
            {
                continue;
            }
            let label = if label.is_empty() {
                title(key).to_owned()
            } else {
                label
            };
            menu.items.push(Item {
                key: v.clone(),
                label,
                count: Some(*n),
                insert: format!("{key}:{prior}{v}"),
            });
            if menu.items.len() == 8 {
                break;
            }
        }
        menu
    }

    pub(super) fn complete(
        &mut self,
        ui: &mut Ui,
        input: egui::text_edit::TextEditOutput,
        keys: Keys,
        kinds: &[Kind],
        ws: &Workspace,
    ) {
        let response = input.response;
        if response.changed() || response.clicked() || response.gained_focus() || keys.suggest {
            self.completion.active = true;
            self.completion.selected = 0;
        }
        if keys.hide || keys.apply {
            self.completion.active = false;
        }
        if keys.apply {
            self.apply();
            if self.error.is_empty() {
                self.remember();
                response.surrender_focus();
            } else {
                response.request_focus();
            }
        }
        self.completion.visible = false;
        if self.completion.active && (response.has_focus() || response.lost_focus()) {
            let range = input
                .cursor_range
                .or(input.state.cursor.char_range())
                .unwrap_or_else(|| CCursorRange::one(CCursor::new(self.query.chars().count())));
            let menu = self.suggestions(range.as_sorted_char_range(), kinds, ws);
            let count = menu.items.len();
            if count > 0 {
                self.completion.visible = true;
                let index = &mut self.completion.selected;
                *index = ((*index).min(count - 1) as isize + keys.step).rem_euclid(count as isize)
                    as usize;
                let pick = if keys.complete {
                    Some(*index)
                } else {
                    menu.show(ui, response.rect, *index)
                };
                if let Some(i) = pick {
                    let mut insert = menu.items[i].insert.clone();
                    let more = insert.ends_with(':');
                    if !more && !self.query[menu.replace.end..].starts_with(' ') {
                        insert.push(' ');
                    }
                    let cursor =
                        self.query[..menu.replace.start].chars().count() + insert.chars().count();
                    self.query.replace_range(menu.replace, &insert);
                    self.apply();
                    let mut state = input.state;
                    state
                        .cursor
                        .set_char_range(Some(CCursorRange::one(CCursor::new(cursor))));
                    state.store(ui.ctx(), response.id);
                    response.request_focus();
                    self.completion = Completion {
                        active: more,
                        ..Default::default()
                    };
                }
            }
        }
        if !response.has_focus() {
            self.completion = Completion::default();
            if response.lost_focus() && self.error.is_empty() {
                self.remember();
            }
        }
        if !self.completion.active {
            self.counts("");
        }
        if self.completion.visible {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    response.id,
                    EventFilter {
                        tab: true,
                        escape: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                    },
                )
            });
        }
    }
}
impl Menu {
    fn show(&self, ui: &Ui, anchor: Rect, selected: usize) -> Option<usize> {
        let c = palette(ui.ctx());
        let mut pick = None;
        let width = (ui.ctx().content_rect().width() * 0.9).min(480.) - 2.;
        let top = anchor.left_bottom() + vec2(-4., 3.);
        Area::new(Id::new("view-completion"))
            .movable(false)
            .fixed_pos(top)
            .order(Order::Foreground)
            .show(ui.ctx(), |ui| {
                Frame::popup(ui.style())
                    .fill(c.paper)
                    .inner_margin(0)
                    .stroke(Stroke::new(1_f32, c.line))
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        let title = |ui: &mut Ui, s: &str| {
                            let (r, _) = ui.allocate_exact_size(vec2(width, 28.), Sense::hover());
                            ui.painter().rect_filled(r, 0., c.panel);
                            ui.painter().text(
                                r.left_center() + vec2(10., 0.),
                                Align2::LEFT_CENTER,
                                s,
                                FontId::proportional(12.),
                                c.muted,
                            );
                        };
                        title(ui, &self.heading);
                        for (i, item) in self.items.iter().enumerate() {
                            let (r, response) =
                                ui.allocate_exact_size(vec2(width, 29.), Sense::click());
                            if selected == i || response.hovered() {
                                ui.painter().rect_filled(r, 0., c.sel);
                            }
                            let left = r.left() + 2.;
                            let code = (item.key.chars().count() as f32 * 7.5 + 14.)
                                .clamp(68., width * 0.56);
                            let bounds = |x: f32, end: f32| {
                                Rect::from_min_max(pos2(x, r.top()), pos2(end, r.bottom()))
                            };
                            let code_rect = bounds(left, left + code);
                            ui.painter()
                                .with_clip_rect(code_rect.intersect(ui.clip_rect()))
                                .text(
                                    code_rect.left_center() + vec2(6., 0.),
                                    Align2::LEFT_CENTER,
                                    &item.key,
                                    FontId::monospace(13.),
                                    c.blue,
                                );
                            row_text(
                                ui,
                                bounds(
                                    left + code,
                                    r.right() - if item.count.is_some() { 82. } else { 10. },
                                ),
                                &item.label,
                                c.ink,
                                false,
                            );
                            if let Some(n) = item.count {
                                ui.painter().text(
                                    r.right_center() - vec2(10., 0.),
                                    Align2::RIGHT_CENTER,
                                    format_count(n),
                                    FontId::proportional(12.),
                                    c.muted,
                                );
                            }
                            if response
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .is_pointer_button_down_on()
                            {
                                pick = Some(i);
                            }
                        }
                        title(ui, "↑ ↓ move · Tab complete · Enter apply · Esc close");
                    });
            });
        pick
    }
}
