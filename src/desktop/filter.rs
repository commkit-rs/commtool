use super::*;
mod completion;
use layout::{fill, fixed, grid};
use std::collections::BTreeSet;

fn fields(kinds: &[Kind], mixed: bool) -> Vec<&'static str> {
    use Kind::*;
    let mut f = vec![];
    if kinds.contains(&Can) {
        f.extend(["id", "format", "fd", "brs", "rtr"])
    }
    if kinds.iter().any(|k| matches!(k, J1939 | J1939Tp)) {
        f.extend(["pgn", "sa", "da", "prio"])
    }
    if kinds.iter().any(|k| matches!(k, Obd | Uds | Kwp)) {
        f.extend(["sid", "service", "nrc"])
    }
    if kinds.contains(&Obd) {
        f.push("mode")
    }
    if mixed {
        f.push("layer")
    }
    f.extend(["dir", "len", "time", "seq", "data", "data[0]"]);
    f
}
fn normalize(key: &str, s: &str) -> Result<String> {
    if s.is_empty() {
        return Err("Missing value".into());
    }
    if key == "layer" {
        return Ok(s.into());
    }
    let upper = s.to_ascii_uppercase();
    let v = upper.strip_prefix("0X").unwrap_or(&upper);
    let allowed = match key {
        "dir" => matches!(v, "TX" | "RX" | "ERR" | "INFO"),
        "format" => matches!(v, "STD" | "EXT"),
        "brs" | "fd" | "rtr" => match v {
            "1" => return Ok("TRUE".into()),
            "0" => return Ok("FALSE".into()),
            _ => matches!(v, "TRUE" | "FALSE"),
        },
        "prio" => matches!(v.parse::<u8>(), Ok(0..=7)),
        _ => {
            if key == "pgn" {
                if let Some(n) = v.strip_prefix('#') {
                    return Ok(format!(
                        "{:04X}",
                        n.parse::<u32>().map_err(|_| "Expected decimal PGN")?
                    ));
                }
                if !v.is_empty()
                    && !v.bytes().all(|c| c.is_ascii_hexdigit())
                    && v.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.?*-".contains(&c))
                {
                    return Ok(v.into());
                }
            }
            let width = match key {
                "id" => 8,
                "pgn" => 6,
                _ => 2,
            };
            if v.len() <= width
                && v.bytes()
                    .all(|c| c.is_ascii_hexdigit() || b"*?".contains(&c))
            {
                if v.contains(['*', '?']) {
                    return Ok(v.into());
                }
                let n = u32::from_str_radix(v, 16).map_err(|_| "Expected hex digits")?;
                return Ok(match key {
                    "id" if n > 0x1fffffff => return Err("CAN ID out of range".into()),
                    "id" if v.len() > 3 || n > 0x7ff => format!("{n:08X}"),
                    "id" => format!("{n:03X}"),
                    "pgn" => format!("{n:04X}"),
                    _ => format!("{n:02X}"),
                });
            }
            false
        }
    };
    if allowed {
        Ok(v.into())
    } else {
        Err(format!("Invalid value for {key}"))
    }
}
fn condition(token: &str, keys: &[&str]) -> Result<Value> {
    let (key, op, raw) = if let Some(i) = token.find([':', '<', '>', '=', '!']) {
        let tail = &token[i..];
        let n = if tail.as_bytes().get(1) == Some(&b'=') {
            2
        } else {
            1
        };
        (&token[..i], &tail[..n], &tail[n..])
    } else {
        (keys[0], ":", token)
    };
    let key = key.to_ascii_lowercase();
    let key = key.as_str();
    let index = key
        .strip_prefix("data[")
        .and_then(|s| s.strip_suffix(']'))
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&n| n <= 1_048_576);
    if !keys.contains(&key) && index.is_none() {
        return Err(format!("{key} is unavailable in this view"));
    }
    let raw = raw.trim_matches('"');
    if raw.is_empty() {
        return Err(format!("Choose a value for {key}"));
    }
    let expr = if index.is_some() || matches!(key, "time" | "seq" | "len") {
        let parse = |s: &str| {
            if index.is_some() {
                u8::from_str_radix(s.trim_start_matches("0x"), 16)
                    .map(u64::from)
                    .map_err(|_| "Expected hex byte")
            } else {
                s.parse::<u64>().map_err(|_| "Expected decimal number")
            }
        };
        let (lo, hi) = if let Some((a, b)) = raw.split_once("..") {
            if op != ":" {
                return Err("Use : for ranges".into());
            }
            (parse(a)?, parse(b)?)
        } else {
            let n = parse(raw)?;
            match op {
                ">" => (n.checked_add(1).ok_or("Empty range")?, u64::MAX),
                ">=" => (n, u64::MAX),
                "<" => (0, n.checked_sub(1).ok_or("Empty range")?),
                "<=" => (0, n),
                _ => (n, n),
            }
        };
        if hi < lo {
            return Err("Use an ascending range".into());
        }
        json!({"range":{"field":if index.is_some(){"byte"}else{key},"index":index,"lo":lo,"hi":hi}})
    } else if !matches!(op, ":" | "=" | "==" | "!=") {
        return Err(format!("Use : or != for {key}"));
    } else if key == "data" {
        let s = raw
            .split_whitespace()
            .collect::<String>()
            .to_ascii_uppercase();
        if s.is_empty()
            || !s.len().is_multiple_of(2)
            || !s.bytes().all(|c| c.is_ascii_hexdigit() || c == b'?')
        {
            return Err("Use hex byte pairs or ??".into());
        }
        json!({"data":(0..s.len()).step_by(2).map(|i|&s[i..i+2]).collect::<Vec<_>>().join(" ")})
    } else {
        let (patterns, values): (Vec<_>, Vec<_>) = raw
            .split(',')
            .map(|v| normalize(key, v))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .partition(|s| s.contains(['?', '*']));
        json!({"text":{"field":key,"values":values,"patterns":patterns}})
    };
    Ok(if op == "!=" {
        json!({"not":expr})
    } else {
        expr
    })
}
fn parse(query: &str, keys: &[&str]) -> Result<Value> {
    let mut tokens = Vec::new();
    let mut quoted = false;
    let mut start = 0;
    for (i, ch) in query.char_indices() {
        if ch == '"' {
            quoted = !quoted;
        }
        if !quoted
            && (ch.is_whitespace()
                || "()|".contains(ch)
                || ch == '!' && !query[i..].starts_with("!="))
        {
            if start < i {
                tokens.push(&query[start..i])
            }
            start = i + ch.len_utf8();
            if !ch.is_whitespace() {
                tokens.push(&query[i..start])
            }
        }
    }
    if quoted {
        return Err("Close the quoted value".into());
    }
    if start < query.len() {
        tokens.push(&query[start..]);
    }
    if tokens.is_empty() {
        return Ok(Value::Null);
    }
    if tokens.len() > 128 {
        return Err("Use comma lists to group values".into());
    }
    fn group(tokens: &mut &[&str], keys: &[&str], depth: u8) -> Result<Value> {
        if depth > 18 {
            return Err("Too many nested conditions".into());
        }
        let mut any = vec![];
        loop {
            let mut all = vec![];
            while !matches!(tokens.first(), None | Some(&("|" | ")"))) {
                let mut invert = false;
                while tokens.first() == Some(&"!") {
                    invert = !invert;
                    *tokens = &tokens[1..];
                }
                let (&t, tail) = tokens.split_first().ok_or("Missing condition")?;
                *tokens = tail;
                let expr = if t == "(" {
                    let v = group(tokens, keys, depth + 1)?;
                    if tokens.first() != Some(&")") {
                        return Err("Close the group with )".into());
                    }
                    *tokens = &tokens[1..];
                    v
                } else {
                    condition(t, keys)?
                };
                all.push(if invert { json!({"not":expr}) } else { expr })
            }
            any.push(match all.len() {
                0 => return Err("Missing condition".into()),
                1 => all.remove(0),
                _ => json!({"and":all}),
            });
            if tokens.first() != Some(&"|") {
                break;
            }
            *tokens = &tokens[1..];
        }
        Ok(if any.len() == 1 {
            any.remove(0)
        } else {
            json!({"or":any})
        })
    }
    let mut rest = tokens.as_slice();
    let v = group(&mut rest, keys, 0)?;
    if rest.is_empty() {
        Ok(v)
    } else {
        Err("Unexpected )".into())
    }
}

#[derive(Default)]
struct Quick {
    field: String,
    search: String,
    exclude: bool,
    selected: BTreeSet<String>,
    alpha: bool,
    base: String,
    original: String,
}
#[derive(Default)]
pub(super) struct Filter {
    query: String,
    valid: String,
    expr: Value,
    bypass: bool,
    error: String,
    pub near: Option<u64>,
    pub field: String,
    pub values: Vec<(String, u64)>,
    saved: Vec<String>,
    recent: Vec<String>,
    quick: Option<Quick>,
    completion: completion::Completion,
    keys: Vec<&'static str>,
}
impl Filter {
    pub fn expr(&self) -> &Value {
        if self.bypass {
            &Value::Null
        } else {
            &self.expr
        }
    }
    fn apply(&mut self) {
        match parse(&self.query, &self.keys) {
            Ok(e) => {
                self.expr = e;
                self.valid.clone_from(&self.query);
                self.bypass = false;
                self.near = None;
                self.error.clear();
            }
            Err(e) => self.error = e,
        }
    }
    fn remember(&mut self) {
        if !self.valid.is_empty() {
            self.recent.retain(|s| s != &self.valid);
            self.recent.insert(0, self.valid.clone());
            self.recent.truncate(12)
        }
    }
    pub fn cell_menu(&mut self, ui: &mut Ui, term: &str) -> bool {
        ui.separator();
        ui.add(Label::new(RichText::new(term).monospace()).truncate());
        let has_filter = !self.valid.is_empty();
        let base = if self.valid.contains('|') {
            format!("({})", self.valid)
        } else {
            self.valid.clone()
        };
        for (label, query) in [
            ("Only", term.to_owned()),
            ("Include", format!("{base} {term}")),
            ("Exclude", format!("{base} !{term}")),
            ("Or match", format!("{} | {term}", self.valid)),
        ] {
            if !has_filter && matches!(label, "Include" | "Or match") {
                continue;
            }
            if ui.button(label).clicked() {
                self.quick = None;
                self.query = query.trim().into();
                self.apply();
                self.remember();
                ui.close();
                return true;
            }
        }
        if has_filter
            && ui
                .button(if self.bypass {
                    "Resume filter"
                } else {
                    "Show in full log"
                })
                .clicked()
        {
            self.bypass = !self.bypass;
            ui.close();
            return true;
        }
        false
    }
    fn counts(&mut self, field: &str) {
        if self.field != field {
            self.field = field.into();
            self.values.clear();
        }
    }
    pub fn ui(&mut self, ui: &mut Ui, kinds: &[Kind], mixed: bool, ws: &Workspace) {
        let keys = fields(kinds, mixed);
        if keys != self.keys {
            self.keys = keys;
            self.quick = None;
            self.expr = Value::Null;
            self.apply();
        }
        let c = palette(ui.ctx());
        let input_id = ui.make_persistent_id("view-query");
        let keys = self.completion.keys(ui, input_id);
        let (find, mut toggle, alt) = ui.input(|i| {
            (
                i.modifiers.command && i.key_pressed(Key::F),
                i.modifiers.shift && i.modifiers.command && i.key_pressed(Key::F),
                i.modifiers.alt && i.key_pressed(Key::B),
            )
        });
        let find =
            find || (!ui.ctx().wants_keyboard_input() && ui.input(|i| i.key_pressed(Key::Slash)));
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            if let Some(q) = self.quick.take() {
                self.query = q.original;
                self.apply();
            } else if !self.error.is_empty() {
                self.query.clone_from(&self.valid);
                self.error.clear();
            } else if self.near.take().is_none() {
                self.bypass = false;
            }
        }
        if alt {
            self.bypass = !self.bypass;
        }
        let mut edited = false;
        let help = format!(
            "{}\nComma lists · ! exclude · space AND · | OR · ( ) group\n{}:01,02  !dir:TX  len:1..8  data[0]>=10  data:\"AA ?? FF\"",
            self.keys.join(", "),
            self.keys[0]
        );
        let small = layout::compact(ui);
        let button = |width| fixed(if small { width - 8. } else { width });
        let input = Frame::new()
            .inner_margin(Margin::symmetric(9, 5))
            .fill(c.panel)
            .show(ui, |ui| {
                grid(
                    ui,
                    "filter-bar",
                    vec![fill(), button(94.), button(80.), button(72.), fixed(28.)],
                    1,
                    30.,
                    5.,
                    |grid| {
                        let input = grid.cell(|ui| {
                            let bounds = ui.max_rect();
                            let outline = if !self.error.is_empty() {
                                c.warn
                            } else if ui.memory(|m| m.has_focus(input_id)) {
                                c.blue
                            } else {
                                c.line
                            };
                            ui.painter().rect(
                                bounds.shrink(0.5),
                                4.,
                                c.paper,
                                Stroke::new(1_f32, outline),
                                StrokeKind::Inside,
                            );
                            let label = if small { 0. } else { 78. };
                            if !small {
                                row_text(
                                    ui,
                                    bounds.shrink2(vec2(3., 0.)),
                                    "Filter view",
                                    c.blue,
                                    false,
                                );
                            }
                            let mut editor = bounds.shrink2(vec2(6., 1.));
                            editor.min.x += label;
                            editor.max.x = (editor.max.x - 22.).max(editor.min.x + 1.);
                            let mut field_ui = ui.new_child(UiBuilder::new().max_rect(editor));
                            let input = TextEdit::singleline(&mut self.query)
                                .id(input_id)
                                .frame(false)
                                .margin(0)
                                .min_size(editor.size())
                                .vertical_align(Align::Center)
                                .desired_width(editor.width())
                                .font(TextStyle::Monospace)
                                .text_color(if self.bypass { c.muted } else { c.ink })
                                .hint_text(format!("Ctrl+F · {}, data…", self.keys[..3].join(", ")))
                                .show(&mut field_ui);
                            if self.bypass {
                                ui.painter().hline(
                                    editor.x_range(),
                                    editor.center().y,
                                    Stroke::new(1_f32, c.muted),
                                );
                            }
                            if find && !toggle {
                                input.response.request_focus();
                                if let Some(mut state) =
                                    TextEdit::load_state(ui.ctx(), input.response.id)
                                {
                                    state.cursor.set_char_range(Some(text::CCursorRange::two(
                                        text::CCursor::new(0),
                                        text::CCursor::new(self.query.chars().count()),
                                    )));
                                    state.store(ui.ctx(), input.response.id);
                                }
                            }
                            edited = input.response.changed();
                            if !self.query.is_empty()
                                && ui
                                    .put(
                                        Rect::from_center_size(
                                            bounds.right_center() - vec2(15., 0.),
                                            vec2(23., 24.),
                                        ),
                                        Button::image(glyph(ui, "close", 13.)).frame(false),
                                    )
                                    .on_hover_text("Clear filter")
                                    .clicked()
                            {
                                self.query.clear();
                                edited = true;
                            }
                            input
                        });
                        grid.cell(|ui| {
                            toggle |= ui
                                .add_sized(
                                    ui.available_size(),
                                    Button::new("Quick Filter").selected(self.quick.is_some()),
                                )
                                .on_hover_text("Ctrl+Shift+F")
                                .clicked();
                        });
                        grid.cell(|ui| {
                            ui.add_enabled_ui(!self.valid.is_empty(), |ui| {
                                if ui
                                    .add_sized(
                                        ui.available_size(),
                                        Button::new(if self.bypass {
                                            "Resume"
                                        } else {
                                            "Show all"
                                        })
                                        .selected(self.bypass),
                                    )
                                    .on_hover_text("Alt+B")
                                    .clicked()
                                {
                                    self.bypass = !self.bypass;
                                }
                            });
                        });
                        grid.cell(|ui| {
                            ui.menu_button("Saved", |ui| {
                                if ui
                                    .add_enabled(
                                        !self.valid.is_empty() && !self.saved.contains(&self.valid),
                                        Button::new("Save current filter"),
                                    )
                                    .clicked()
                                {
                                    self.saved.push(self.valid.clone());
                                }
                                let mut remove = None;
                                for (i, s) in self.saved.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        if ui.button(s).clicked() {
                                            self.query = s.clone();
                                            edited = true;
                                            ui.close();
                                        }
                                        if icon_button(ui, "remove", "Forget") {
                                            remove = Some(i);
                                        }
                                    });
                                }
                                if let Some(i) = remove {
                                    self.saved.remove(i);
                                }
                                ui.separator();
                                ui.weak("Recent");
                                for s in &self.recent {
                                    if ui.button(s).clicked() {
                                        self.query = s.clone();
                                        edited = true;
                                        ui.close();
                                    }
                                }
                            });
                        });
                        grid.cell(|ui| {
                            ui.add_sized(ui.available_size(), Button::new("?"))
                                .on_hover_text(help);
                        });
                        input
                    },
                )
            })
            .inner;
        if edited {
            self.completion = Default::default();
            self.apply();
            self.quick = None;
        }
        if !self.error.is_empty() {
            ui.colored_label(c.warn, &self.error);
        }
        if toggle {
            if self.quick.is_some() {
                self.quick = None;
                self.remember();
            } else {
                let mut q = Quick {
                    field: self.keys[0].into(),
                    base: self.valid.clone(),
                    original: self.valid.clone(),
                    ..Default::default()
                };
                if let Some((key, value)) = self.valid.trim_start_matches('!').split_once(':')
                    && self
                        .keys
                        .iter()
                        .take_while(|&&k| k != "len")
                        .any(|&k| k == key)
                    && !value.contains([' ', '?', '*', '|', '(', ')'])
                {
                    q.exclude = self.valid.starts_with('!');
                    q.field = key.into();
                    q.base.clear();
                    q.selected = value
                        .split(',')
                        .filter_map(|v| normalize(key, v).ok())
                        .collect();
                }
                self.quick = Some(q);
            }
        }
        if let Some(mut q) = self.quick.take() {
            self.completion = Default::default();
            self.counts(&q.field);
            let mut close = false;
            let mut cancel = false;
            let old = q.field.clone();
            SidePanel::right("quick")
                .exact_width(295.)
                .frame(strip(c.panel))
                .show_inside(ui, |ui| {
                    let opts = self
                        .keys
                        .iter()
                        .take_while(|&&s| s != "len")
                        .map(|&k| (k.to_owned(), completion::title(k).to_owned()))
                        .collect::<Vec<_>>();
                    grid(
                        ui,
                        "quick-field",
                        vec![fill(), fixed(28.)],
                        1,
                        29.,
                        5.,
                        |grid| {
                            grid.cell(|ui| {
                                if choice(
                                    ui,
                                    "field",
                                    &mut q.field,
                                    &opts,
                                    ui.available_width().max(1.),
                                ) {
                                    q.search.clear();
                                    q.selected.clear();
                                    q.base = self.valid.clone();
                                }
                            });
                            grid.cell(|ui| {
                                close = icon_button(ui, "close", "Close Quick Filter");
                            });
                        },
                    );
                    grid(ui, "quick-mode", vec![fill(), fill()], 1, 29., 5., |grid| {
                        for (exclude, label) in [(false, "Include"), (true, "Exclude")] {
                            grid.cell(|ui| {
                                let active = exclude == q.exclude;
                                let color = if !active {
                                    c.ink
                                } else if exclude {
                                    c.warn
                                } else {
                                    c.blue
                                };
                                let btn =
                                    Button::new(RichText::new(label).color(color)).selected(active);
                                if ui.add_sized(ui.available_size(), btn).clicked() {
                                    q.exclude = exclude;
                                }
                            });
                        }
                    });
                    let search = ui.add(
                        TextEdit::singleline(&mut q.search)
                            .hint_text("Search values and names…")
                            .desired_width(f32::INFINITY),
                    );
                    if toggle {
                        search.request_focus();
                    }
                    let needle = q
                        .search
                        .to_ascii_lowercase()
                        .trim_start_matches("0x")
                        .replace(['*', '?'], "");
                    let mut visible = self
                        .values
                        .iter()
                        .filter(|_| q.field == old)
                        .filter_map(|(key, n)| {
                            let name = traffic::description(&q.field, key, kinds, ws);
                            (needle.is_empty()
                                || key.to_ascii_lowercase().contains(&needle)
                                || name.to_lowercase().contains(&needle))
                            .then_some((key, name, n))
                        })
                        .collect::<Vec<_>>();
                    if search.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        if let [(key, _, _)] = visible.as_slice() {
                            if !q.selected.remove(*key) {
                                q.selected.insert((*key).clone());
                            }
                            q.search.clear();
                            search.request_focus();
                        } else {
                            close = true;
                        }
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().button_padding.x = 6.;
                        let all = ui.button("All").clicked();
                        if ui.button("Clear").clicked() {
                            q.selected.clear();
                        }
                        let invert = ui.button("Invert").clicked();
                        if all || invert {
                            for (k, ..) in &visible {
                                if !invert || !q.selected.remove(*k) {
                                    q.selected.insert((*k).clone());
                                }
                            }
                        }
                        if ui
                            .button(if q.alpha { "Value ↑" } else { "Count ↓" })
                            .clicked()
                        {
                            q.alpha = !q.alpha;
                        }
                    });
                    if q.alpha {
                        visible.sort_unstable_by_key(|p| p.0);
                    }
                    TopBottomPanel::bottom("quick-apply")
                        .frame(Frame::new())
                        .show_inside(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.set_min_height(34.);
                                ui.small(format!("{} selected", q.selected.len()));
                                right(ui, |ui| {
                                    close |= primary(ui, "Done", true);
                                    cancel = ui.button("Cancel").clicked();
                                    if ui.button("Reset").clicked() {
                                        q.selected.clear();
                                    }
                                });
                            });
                        });
                    ui.spacing_mut().item_spacing.y = 0.;
                    ScrollArea::vertical().auto_shrink([false; 2]).show_rows(
                        ui,
                        29.,
                        visible.len(),
                        |ui, rows| {
                            for i in rows {
                                let (key, name, count) = &visible[i];
                                let checked = q.selected.contains(*key);
                                let (r, response) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 29.),
                                    Sense::click(),
                                );
                                let selected = checked || response.hovered();
                                ui.painter().rect_filled(
                                    r,
                                    0.,
                                    if selected { c.sel } else { c.paper },
                                );
                                ui.painter().hline(
                                    r.x_range(),
                                    r.bottom(),
                                    Stroke::new(1_f32, c.rule),
                                );
                                let box_rect = Rect::from_center_size(
                                    r.left_center() + vec2(14., 0.),
                                    Vec2::splat(14.),
                                );
                                let accent = if q.exclude { c.warn } else { c.blue };
                                if checked {
                                    ui.painter().rect_filled(box_rect, 2., accent);
                                    ui.painter().text(
                                        box_rect.center(),
                                        Align2::CENTER_CENTER,
                                        "✓",
                                        FontId::proportional(12.),
                                        c.paper,
                                    );
                                } else {
                                    ui.painter().rect_stroke(
                                        box_rect,
                                        2.,
                                        Stroke::new(1_f32, c.muted),
                                        StrokeKind::Inside,
                                    );
                                }
                                let mut code = r;
                                code.min.x += 24.;
                                code.max.x = (code.min.x + key.len() as f32 * 7.4 + 14.)
                                    .min(r.right() - 72.);
                                row_text(ui, code, key, c.ink, true);
                                let mut desc = r;
                                desc.min.x = code.max.x;
                                desc.max.x -= 70.;
                                row_text(ui, desc, name, c.muted, false);
                                ui.painter().text(
                                    r.right_center() - vec2(9., 0.),
                                    Align2::RIGHT_CENTER,
                                    count.to_string(),
                                    FontId::monospace(12.),
                                    c.muted,
                                );
                                if response
                                    .on_hover_text(format!("{key}  {name}"))
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                    && !q.selected.remove(*key)
                                {
                                    q.selected.insert((*key).clone());
                                }
                            }
                        },
                    );
                });
            let next = if cancel {
                q.original.clone()
            } else if q.selected.is_empty() {
                q.base.clone()
            } else {
                let prefix = if q.base.is_empty() {
                    String::new()
                } else if q.base.contains('|') {
                    format!("({}) ", q.base)
                } else {
                    format!("{} ", q.base)
                };
                format!(
                    "{prefix}{}{}:{}",
                    if q.exclude { "!" } else { "" },
                    q.field,
                    q.selected.iter().cloned().collect::<Vec<_>>().join(",")
                )
            };
            if self.query != next {
                self.query = next;
                self.apply();
            }
            if !close && !cancel {
                self.quick = Some(q)
            } else {
                self.remember();
            }
        } else {
            self.complete(ui, input, keys, kinds, ws);
        }
    }
}
