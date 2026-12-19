//! CSS grid tracks for the desktop. The log still virtualizes its own rows.
use eframe::egui::{self, Ui, UiBuilder};
use egui_taffy::{Tui, TuiBuilderLogic, TuiContainerResponse, taffy::prelude::*};

pub(super) fn compact(ui: &Ui) -> bool {
    ui.ctx().content_rect().width() <= 970.
}

pub(super) fn fixed(px: f32) -> TrackSizingFunction {
    length(px)
}
pub(super) fn fill() -> TrackSizingFunction {
    flex(1_f32)
}

pub(super) struct Grid<'a>(&'a mut Tui);
impl Grid<'_> {
    // Grid tracks own both dimensions. Don't let a previous frame's text width
    // become a minimum that prevents the next frame from shrinking.
    pub(super) fn cell<R>(&mut self, contents: impl FnOnce(&mut Ui) -> R) -> R {
        self.0.ui_manual(|ui, _| {
            ui.shrink_clip_rect(ui.max_rect().expand(1.));
            TuiContainerResponse {
                inner: contents(ui),
                min_size: egui::Vec2::ZERO,
                max_size: egui::Vec2::ZERO,
                intrinsic_size: None,
                infinite: egui::Vec2b::FALSE,
            }
        })
    }
}

pub(super) fn grid<R>(
    ui: &mut Ui,
    salt: impl std::hash::Hash,
    columns: Vec<TrackSizingFunction>,
    rows: usize,
    row_height: f32,
    gap: f32,
    contents: impl FnOnce(&mut Grid<'_>) -> R,
) -> R {
    let height = rows as f32 * row_height + rows.saturating_sub(1) as f32 * gap;
    let size = egui::vec2(ui.available_width().max(0.), height.max(0.));
    let (bounds, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let id = ui.make_persistent_id(salt);
    let mut inner = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(bounds)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    egui_taffy::tui(&mut inner, id)
        .reserve_available_space()
        .style(Style {
            display: Display::Grid,
            size: Size {
                width: percent(1_f32),
                height: percent(1_f32),
            },
            grid_template_columns: columns,
            grid_template_rows: vec![flex(1_f32); rows],
            gap: Size {
                width: length(gap),
                height: length(gap),
            },
            ..Default::default()
        })
        .show(|tui| contents(&mut Grid(tui)))
}
