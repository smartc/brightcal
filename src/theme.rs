//! Look and feel: a calm dark theme with one accent colour, larger type and
//! rounded controls, plus a red "night" variant that keeps dark adaptation.

use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle};
use std::sync::atomic::{AtomicBool, Ordering};

static NIGHT: AtomicBool = AtomicBool::new(false);

pub fn night() -> bool {
    NIGHT.load(Ordering::Relaxed)
}

fn pick(day: Color32, red: Color32) -> Color32 {
    if night() {
        red
    } else {
        day
    }
}

/// Brand colours (logo 2b). The accent is defined here and only here.
pub const ACCENT_DAY: Color32 = Color32::from_rgb(0x4d, 0xa3, 0xff);
pub const ACCENT_NIGHT: Color32 = Color32::from_rgb(0xff, 0x3b, 0x30);
pub const HIGHLIGHT: Color32 = Color32::from_rgb(0xff, 0x9a, 0x1f);

/// The one accent colour (buttons, progress, highlights).
pub fn accent() -> Color32 {
    pick(ACCENT_DAY, ACCENT_NIGHT)
}

/// The "turn this one" highlight (orange; red at night).
pub fn highlight() -> Color32 {
    pick(HIGHLIGHT, ACCENT_NIGHT)
}
pub fn good() -> Color32 {
    pick(Color32::from_rgb(70, 205, 120), Color32::from_rgb(200, 70, 50))
}
pub fn warn() -> Color32 {
    pick(Color32::from_rgb(245, 185, 60), Color32::from_rgb(235, 110, 40))
}
pub fn bad() -> Color32 {
    pick(Color32::from_rgb(255, 95, 85), Color32::from_rgb(255, 40, 30))
}
pub fn text() -> Color32 {
    pick(Color32::from_rgb(228, 232, 238), Color32::from_rgb(220, 50, 40))
}
pub fn muted() -> Color32 {
    pick(Color32::from_rgb(140, 148, 160), Color32::from_rgb(140, 30, 25))
}
/// Card / panel background.
pub fn card() -> Color32 {
    pick(Color32::from_rgb(0x1b, 0x1e, 0x24), Color32::from_rgb(0x14, 0x0a, 0x0a))
}
pub fn bg() -> Color32 {
    pick(Color32::from_rgb(15, 17, 21), Color32::from_rgb(6, 0, 0))
}
/// Raised elements inside a card.
pub fn raised() -> Color32 {
    pick(Color32::from_rgb(36, 40, 48), Color32::from_rgb(30, 8, 8))
}
/// Tint for the camera image (red in night mode).
pub fn image_tint() -> Color32 {
    pick(Color32::WHITE, Color32::from_rgb(255, 45, 35))
}

pub fn apply(ctx: &egui::Context, night_mode: bool) {
    NIGHT.store(night_mode, Ordering::Relaxed);
    let mut style = (*ctx.global_style()).clone();
    style.text_styles = [
        (TextStyle::Small, FontId::new(13.0, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(15.5, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(15.5, FontFamily::Proportional)),
        (TextStyle::Heading, FontId::new(26.0, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(14.0, FontFamily::Monospace)),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(10.0, 9.0);
    style.spacing.button_padding = egui::vec2(14.0, 7.0);
    style.spacing.interact_size.y = 30.0;
    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.override_text_color = Some(text());
    v.panel_fill = bg();
    v.window_fill = card();
    v.extreme_bg_color = pick(Color32::from_rgb(10, 11, 14), Color32::BLACK);
    v.faint_bg_color = raised();
    v.hyperlink_color = accent();
    v.selection.bg_fill = accent().gamma_multiply(0.55);
    v.selection.stroke = Stroke::new(1.0, accent());
    let r = CornerRadius::same(8);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = r;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pick(Color32::from_rgb(38, 42, 50), Color32::from_rgb(40, 8, 8)));
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, text());
    v.widgets.inactive.bg_fill = raised();
    v.widgets.inactive.weak_bg_fill = raised();
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, text());
    v.widgets.hovered.bg_fill = raised().gamma_multiply(1.4);
    v.widgets.hovered.weak_bg_fill = raised().gamma_multiply(1.4);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, accent().gamma_multiply(0.6));
    v.widgets.hovered.fg_stroke = Stroke::new(1.5, text());
    v.widgets.active.bg_fill = accent().gamma_multiply(0.7);
    v.widgets.active.weak_bg_fill = accent().gamma_multiply(0.7);
    v.widgets.active.fg_stroke = Stroke::new(1.5, text());
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);
    ctx.set_global_style(style);
}

/// A big full-width accent button: the one main action of a step.
pub fn primary(ui: &mut egui::Ui, text: &str) -> bool {
    let fg = if night() { Color32::BLACK } else { Color32::WHITE };
    let b = egui::Button::new(egui::RichText::new(text).size(17.0).strong().color(fg))
        .fill(accent())
        .corner_radius(CornerRadius::same(10))
        .min_size(egui::vec2(ui.available_width(), 44.0));
    ui.add(b).clicked()
}

/// A quieter full-width button.
pub fn secondary(ui: &mut egui::Ui, text: &str) -> bool {
    let b = egui::Button::new(egui::RichText::new(text).size(15.0))
        .fill(raised())
        .corner_radius(CornerRadius::same(10))
        .min_size(egui::vec2(ui.available_width(), 36.0));
    ui.add(b).clicked()
}

/// A text-only button (Back, Skip, links).
pub fn link(ui: &mut egui::Ui, text: &str) -> bool {
    ui.add(egui::Button::new(egui::RichText::new(text).color(muted())).frame(false)).clicked()
}

/// A soft tinted box with a coloured bar on the left.
pub fn note(ui: &mut egui::Ui, col: Color32, text: impl Into<String>) {
    let fill = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 28);
    let resp = egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin { left: 14, right: 10, top: 8, bottom: 8 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(text.into()).color(col));
        });
    let r = resp.response.rect;
    ui.painter().rect_filled(egui::Rect::from_min_size(r.min, egui::vec2(4.0, r.height())), CornerRadius::same(2), col);
}

/// A small rounded status pill.
pub fn pill(ui: &mut egui::Ui, col: Color32, text: &str) {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 40))
        .corner_radius(CornerRadius::same(20))
        .inner_margin(egui::Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).color(col).size(13.5).strong());
        });
}
