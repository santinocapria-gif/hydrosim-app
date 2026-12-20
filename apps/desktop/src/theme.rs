//! Identidad visual: oscuro neutro, sobrio, alta legibilidad, un solo acento.
//! Sin gradientes ni decoración: los colores codifican estado, no adornan.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};

/// Acento (azul agua sobrio). Se usa sólo para selección y foco.
pub const ACCENT: Color32 = Color32::from_rgb(64, 156, 196);
pub const WARN: Color32 = Color32::from_rgb(214, 160, 64);
pub const ERROR: Color32 = Color32::from_rgb(214, 84, 72);
pub const OK: Color32 = Color32::from_rgb(110, 176, 110);
pub const MUTED: Color32 = Color32::from_rgb(140, 146, 152);

pub fn apply(ctx: &egui::Context) {
    let mut v = Visuals::dark();
    let bg = Color32::from_rgb(30, 32, 35);
    let panel = Color32::from_rgb(37, 39, 43);
    v.panel_fill = panel;
    v.window_fill = panel;
    v.extreme_bg_color = Color32::from_rgb(24, 25, 28);
    v.faint_bg_color = bg;
    v.selection.bg_fill = ACCENT.linear_multiply(0.55);
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = WARN;
    v.error_fg_color = ERROR;
    let r = CornerRadius::same(2);
    v.window_corner_radius = r;
    v.menu_corner_radius = r;
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = r;
    }
    v.window_shadow = egui::epaint::Shadow::NONE;
    v.popup_shadow = egui::epaint::Shadow::NONE;
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, v);

    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(6.0, 4.0);
        s.spacing.button_padding = egui::vec2(6.0, 2.0);
        s.animation_time = 0.0; // sin animaciones decorativas
    });
}
