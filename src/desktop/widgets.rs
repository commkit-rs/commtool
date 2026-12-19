use super::*;

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub paper: Color32,
    pub panel: Color32,
    pub bar: Color32,
    pub line: Color32,
    pub rule: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub blue: Color32,
    pub sel: Color32,
    pub green: Color32,
    pub warn: Color32,
}
fn rgb(n: u32) -> Color32 {
    Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}
pub(super) fn palette(ctx: &Context) -> Palette {
    colors(ctx.theme())
}
fn colors(theme: Theme) -> Palette {
    let [
        paper,
        panel,
        bar,
        line,
        rule,
        ink,
        muted,
        blue,
        sel,
        green,
        warn,
    ] = if theme == Theme::Dark {
        [
            0x191c21, 0x23262c, 0x2e3239, 0x424850, 0x2d3239, 0xdee4eb, 0xa9b5c6, 0x8abdfa,
            0x213e5d, 0x72d9ad, 0xffab79,
        ]
    } else {
        [
            0xffffff, 0xf4f5f7, 0xeceef1, 0xccd1d8, 0xe8ebef, 0x192431, 0x535e6b, 0x164f96,
            0xdceafa, 0x08664a, 0xaa3c15,
        ]
    }
    .map(rgb);
    Palette {
        paper,
        panel,
        bar,
        line,
        rule,
        ink,
        muted,
        blue,
        sel,
        green,
        warn,
    }
}
// Match the original Windows UI without shipping licensed system fonts.
fn system_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let semibold = FontFamily::Name("Segoe Semibold".into());
    fonts.families.insert(
        semibold.clone(),
        fonts.families[&FontFamily::Proportional].clone(),
    );
    #[cfg(windows)]
    if let Some(windows) = std::env::var_os("WINDIR") {
        let dir = std::path::PathBuf::from(windows).join("Fonts");
        for (family, file) in [
            (semibold, "seguisb.ttf"),
            (FontFamily::Proportional, "segoeui.ttf"),
            (FontFamily::Monospace, "consola.ttf"),
        ] {
            if let Ok(bytes) = std::fs::read(dir.join(file)) {
                let mut data = FontData::from_owned(bytes);
                if family == FontFamily::Monospace {
                    data.tweak.y_offset_factor = 0.17;
                }
                fonts.font_data.insert(file.into(), data.into());
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .insert(0, file.into());
            }
        }
    }
    ctx.set_fonts(fonts);
}
pub(super) fn setup(ctx: &Context) {
    system_fonts(ctx);
    for theme in [Theme::Dark, Theme::Light] {
        let c = colors(theme);
        ctx.style_mut_of(theme, |s| {
            s.spacing.item_spacing = vec2(7., 5.);
            s.spacing.button_padding = vec2(9., 4.);
            s.text_styles
                .insert(TextStyle::Small, FontId::proportional(12.));
            s.spacing.interact_size.y = 29.;
            s.spacing.combo_width = 80.;
            s.spacing.window_margin = Margin::same(12);
            s.text_styles
                .insert(TextStyle::Body, FontId::proportional(13.));
            s.text_styles
                .insert(TextStyle::Button, FontId::proportional(13.));
            s.text_styles
                .insert(TextStyle::Monospace, FontId::monospace(13.));
            let v = &mut s.visuals;
            v.panel_fill = c.paper;
            v.window_fill = c.paper;
            v.disabled_alpha = 0.53;
            v.weak_text_color = Some(c.muted);
            v.extreme_bg_color = c.paper;
            v.faint_bg_color = c.panel;
            v.window_stroke = Stroke::new(1.0_f32, c.line);
            v.window_corner_radius = 5.into();
            v.window_shadow = epaint::Shadow {
                offset: [0, 10],
                blur: 28,
                spread: 0,
                color: Color32::from_black_alpha(51),
            };
            v.popup_shadow = epaint::Shadow {
                offset: [0, 6],
                blur: 20,
                spread: 0,
                color: Color32::from_black_alpha(51),
            };
            v.menu_corner_radius = 4.into();
            v.selection.bg_fill = c.sel;
            v.selection.stroke = Stroke::new(1.0_f32, c.blue);
            v.hyperlink_color = c.blue;
            v.warn_fg_color = c.warn;
            v.error_fg_color = c.warn;
            v.override_text_color = None;
            for w in [
                &mut v.widgets.inactive,
                &mut v.widgets.noninteractive,
                &mut v.widgets.hovered,
                &mut v.widgets.active,
                &mut v.widgets.open,
            ] {
                w.bg_stroke = Stroke::new(1.0_f32, c.line);
                w.fg_stroke = Stroke::new(1.3f32, c.ink);
                w.corner_radius = 3.into();
                w.weak_bg_fill = c.panel;
                w.bg_fill = c.bar;
                w.expansion = 0.;
            }
            v.widgets.hovered.weak_bg_fill = c.sel;
            v.widgets.hovered.bg_stroke.color = c.line;
            v.widgets.active.weak_bg_fill = c.sel;
            v.widgets.open.weak_bg_fill = c.sel;
        });
    }
}
pub(super) fn native_icon(fish: bool) -> IconData {
    let pixels = if fish {
        include_bytes!(concat!(env!("OUT_DIR"), "/catfish.rgba"))
    } else {
        include_bytes!(concat!(env!("OUT_DIR"), "/commkit.rgba"))
    };
    IconData {
        rgba: pixels.to_vec(),
        width: 64,
        height: 64,
    }
}
fn mask(name: &str) -> &'static [u8] {
    macro_rules! masks {
        ($($icon:literal),* $(,)?) => {
            match name {
                $($icon => include_bytes!(concat!(env!("OUT_DIR"), "/", $icon, ".mask")),)*
                _ => unreachable!("unknown icon {name}"),
            }
        }
    }
    masks!(
        "icon",
        "catfish",
        "device",
        "interface",
        "transport",
        "terminal",
        "diagnostics",
        "logger",
        "passive",
        "hide",
        "add",
        "remove",
        "arrow-down",
        "close",
        "expand",
        "collapse",
        "clock",
        "pause",
        "play",
    )
}
pub(super) fn glyph(ui: &Ui, name: &'static str, size: f32) -> Image<'static> {
    // Match the SVG raster to the display scale so thin strokes keep their coverage.
    let side = (size * ui.ctx().pixels_per_point()).round().clamp(12., 48.) as usize;
    let id = Id::new(("svg", name, side));
    let tex = ui
        .data(|d| d.get_temp::<TextureHandle>(id))
        .unwrap_or_else(|| {
            let offset = (12..side).map(|n| 4 * n * n).sum::<usize>();
            let px = &mask(name)[offset..offset + 4 * side * side];
            let handle = ui.ctx().load_texture(
                name,
                ColorImage::from_rgba_unmultiplied([side, side], px),
                TextureOptions::LINEAR,
            );
            ui.data_mut(|d| d.insert_temp(id, handle.clone()));
            handle
        });
    Image::new((tex.id(), Vec2::splat(size))).tint(if name == "icon" {
        Color32::WHITE
    } else {
        ui.visuals().text_color()
    })
}
pub(super) fn icon_button(ui: &mut Ui, name: &'static str, help: &str) -> bool {
    icon_control(ui, name, Vec2::splat(24.), help)
}
pub(super) fn primary(ui: &mut Ui, text: &str, enabled: bool) -> bool {
    let c = palette(ui.ctx());
    let width = ui
        .painter()
        .layout_no_wrap(text.into(), TextStyle::Button.resolve(ui.style()), c.paper)
        .size()
        .x
        + 2. * ui.spacing().button_padding.x;
    ui.add_enabled_ui(enabled, |ui| {
        ui.add_sized(
            [width.ceil().max(70.), 29.],
            Button::new(RichText::new(text).color(c.paper))
                .fill(c.blue)
                .stroke(Stroke::NONE),
        )
        .clicked()
    })
    .inner
}
pub(super) fn strip(color: Color32) -> Frame {
    Frame::new()
        .fill(color)
        .inner_margin(Margin::symmetric(10, 6))
}
pub(super) fn right(ui: &mut Ui, f: impl FnOnce(&mut Ui)) {
    ui.with_layout(Layout::right_to_left(Align::Center), f);
}
pub(super) fn mono(ui: &mut Ui, value: &mut String, width: f32) -> Response {
    ui.add(
        TextEdit::singleline(value)
            .font(TextStyle::Monospace)
            .desired_width(width),
    )
}
#[derive(Default)]
struct Digits(String);

impl TextBuffer for Digits {
    fn is_mutable(&self) -> bool {
        true
    }
    fn as_str(&self) -> &str {
        &self.0
    }
    fn insert_text(&mut self, text: &str, index: usize) -> usize {
        let text = text.trim();
        if text.bytes().all(|b| b.is_ascii_digit()) {
            self.0.insert_text(text, index)
        } else {
            0
        }
    }
    fn delete_char_range(&mut self, range: std::ops::Range<usize>) {
        self.0.delete_char_range(range);
    }
    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<Self>()
    }
}

// Keep incomplete edits local. In particular, typing the first digit of an
// expiration time must not immediately expire rows in a running monitor.
pub(super) fn numeric<T: ToString + std::str::FromStr + PartialOrd>(
    ui: &mut Ui,
    salt: impl std::hash::Hash,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    width: f32,
) -> Response {
    let id = ui.make_persistent_id(salt);
    let draft = id.with("numeric-draft");
    let editing = ui.memory(|m| m.had_focus_last_frame(id) || m.has_focus(id));
    let mut input = Digits(
        ui.data_mut(|d| d.remove_temp::<String>(draft))
            .filter(|_| editing)
            .unwrap_or_else(|| value.to_string()),
    );
    let response = ui.add_sized(
        [width.max(1.), 29.],
        TextEdit::singleline(&mut input)
            .id(id)
            .font(TextStyle::Monospace)
            .margin(Margin::symmetric(7, 4))
            .vertical_align(Align::Center),
    );
    let parsed = input
        .as_str()
        .parse::<T>()
        .ok()
        .filter(|n| range.contains(n));
    if response.has_focus() {
        if parsed.is_none() {
            ui.painter().rect_stroke(
                response.rect,
                3.,
                Stroke::new(1_f32, palette(ui.ctx()).warn),
                StrokeKind::Inside,
            );
        }
        ui.data_mut(|d| d.insert_temp(draft, input.0));
    } else if (editing || response.changed())
        && !ui.input(|i| i.key_pressed(Key::Escape))
        && let Some(n) = parsed
    {
        *value = n;
    }
    response
}

pub(super) fn choice<T: PartialEq + Clone>(
    ui: &mut Ui,
    id: impl std::hash::Hash,
    value: &mut T,
    items: &[(T, String)],
    width: f32,
) -> bool {
    let mut changed = false;
    let label = items
        .iter()
        .find(|(k, _)| k == value)
        .map_or("", |(_, v)| v);
    let c = palette(ui.ctx());
    ui.scope(|ui| {
        ui.visuals_mut().widgets.inactive.weak_bg_fill = c.paper;
        ComboBox::from_id_salt(id)
            .icon(|ui, r, _, _| {
                glyph(ui, "collapse", 16.)
                    .paint_at(ui, Rect::from_center_size(r.center(), Vec2::splat(16.)))
            })
            .width(width)
            .truncate()
            .selected_text(label)
            .show_ui(ui, |ui| {
                for (key, label) in items {
                    changed |= ui.selectable_value(value, key.clone(), label).changed();
                }
            });
    });
    changed
}
pub(super) fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
pub(super) fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
pub(super) fn number(v: &Value) -> u64 {
    v.as_u64().unwrap_or_default()
}
pub(super) fn kind(k: Kind) -> &'static str {
    use Kind::*;
    match k {
        Can => "CAN",
        Uart => "UART",
        Terminal => "Terminal",
        Iso => "ISO-TP",
        Cobs => "COBS",
        J1939Tp => "J1939-TP",
        J1939 => "J1939",
        Obd => "OBD-II",
        Kwp => "KWP2000",
        Uds => "UDS",
    }
}
pub(super) fn stamp(us: u64, micro: bool) -> String {
    let (h, m, s) = (us / 3600000000 % 24, us / 60000000 % 60, us % 60000000);
    if micro {
        format!("{h:02}:{m:02}:{s:08}")
    } else {
        format!("{h:02}:{m:02}:{:02}.{:06}", s / 1000000, s % 1000000)
    }
}
pub(super) fn clip(ui: &mut Ui, label: impl Into<String>, width: f32) -> Response {
    let s = label.into();
    ui.add_sized(
        [width.max(8.), 22.],
        Label::new(&s).truncate().halign(Align::Min),
    )
    .on_hover_text(s)
}
/// Keep egui's extra scroll-area paint margin out of the fixed table header.
pub(super) fn clip_table_body(ui: &mut Ui) {
    ui.shrink_clip_rect(ui.available_rect_before_wrap());
}
pub(super) fn row_text(ui: &Ui, r: Rect, s: &str, color: Color32, code: bool) {
    let font = if code {
        FontId::monospace(12.)
    } else {
        FontId::proportional(13.)
    };
    ui.painter()
        .with_clip_rect(r.intersect(ui.clip_rect()))
        .text(
            r.left_center() + vec2(6., 0.),
            Align2::LEFT_CENTER,
            s,
            font,
            color,
        );
}

pub(super) fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("Segoe Semibold".into()))
}
pub(super) fn heading_text(s: &str) -> RichText {
    RichText::new(s).font(semibold(13.))
}
pub(super) fn icon_control(ui: &mut Ui, name: &'static str, size: Vec2, help: &str) -> bool {
    let c = palette(ui.ctx());
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 3., c.sel);
    }
    let color = if name == "remove" && resp.hovered() {
        c.warn
    } else {
        c.ink
    };
    glyph(ui, name, 16.)
        .tint(color)
        .paint_at(ui, Rect::from_center_size(r.center(), Vec2::splat(16.)));
    resp.on_hover_text(help)
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}
pub(super) fn separator(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(1., 19.), Sense::hover());
    ui.painter().rect_filled(r, 0., palette(ui.ctx()).line);
}
pub(super) fn menu_style(s: &mut Style) {
    egui::containers::menu::menu_style(s);
    s.spacing.button_padding = vec2(10., 4.);
    s.spacing.item_spacing.x = 7.;
}
pub(super) fn popup_style(ui: &mut Ui, width: f32) {
    ui.set_width(width);
    ui.spacing_mut().button_padding = vec2(8., 4.);
    ui.spacing_mut().item_spacing.y = 0.;
    ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
}
pub(super) fn action(ui: &mut Ui, label: &str, key: &str) -> bool {
    let c = palette(ui.ctx());
    let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), 29.), Sense::click());
    if res.hovered() || res.has_focus() {
        ui.painter().rect_filled(r, 3., c.sel);
    }
    let shortcut = ui.painter().text(
        r.right_center() - vec2(8., 0.),
        Align2::RIGHT_CENTER,
        key,
        FontId::proportional(12.),
        c.muted,
    );
    let mut bounds = r;
    bounds.max.x = shortcut.left() - 4.;
    row_text(ui, bounds, label, c.ink, false);
    res.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
pub(super) fn format_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.char_indices() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',')
        }
        out.push(ch);
    }
    out
}
pub(super) fn buffer_usage(rows: u64, bytes: u64) -> String {
    let size = match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1048576 => format!("{:.1} KiB", bytes as f64 / 1024.),
        _ => format!("{:.2} MiB", bytes as f64 / 1048576.),
    };
    format!(
        "{} {} · {size}",
        format_count(rows),
        if rows == 1 { "row" } else { "rows" }
    )
}
