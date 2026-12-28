//! Look and feel: a calm dark theme with one accent colour, larger type and
//! rounded controls. Inside another program (NINA) it takes that one's colours.

use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle};
use std::sync::RwLock;

/// Colours of the program BrightCAL runs inside (NINA), so that it looks like
/// a part of it. The app itself never sets them.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Palette {
    pub bg: Color32,
    pub text: Color32,
    pub button: Color32,
    pub button_text: Color32,
    pub selected: Color32,
    pub border: Color32,
}

static HOST: RwLock<Option<Palette>> = RwLock::new(None);

pub fn set_host(p: Option<Palette>) {
    *HOST.write().unwrap() = p;
}

/// The host's colours, if there is one.
fn host() -> Option<Palette> {
    *HOST.read().unwrap()
}

pub fn hosted() -> bool {
    host().is_some()
}

impl Palette {
    /// A dark theme with red text only: made to keep dark adaptation.
    fn red(&self) -> bool {
        let t = self.text;
        luminance(self.bg) < 0.05 && t.r() as u32 > 2 * t.g().max(t.b()) as u32
    }
}

fn luminance(c: Color32) -> f32 {
    let l = |v: u8| (v as f32 / 255.0).powf(2.2);
    0.2126 * l(c.r()) + 0.7152 * l(c.g()) + 0.0722 * l(c.b())
}

pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// `c`, changed as little as needed to be readable on `on`.
fn readable(p: &Palette, c: Color32, on: Color32, want: f32) -> Color32 {
    // red themes are dim on purpose
    let (end, want) = if p.red() {
        (Color32::from_rgb(255, 50, 40), want * 0.5)
    } else if luminance(on) < 0.18 {
        (Color32::WHITE, want)
    } else {
        (Color32::BLACK, want)
    };
    (0..=20).map(|i| blend(c, end, i as f32 / 20.0)).find(|c| contrast(*c, on) >= want).unwrap_or(end)
}

/// Has the host a red display, to keep dark adaptation?
pub fn red() -> bool {
    host().is_some_and(|p| p.red())
}

/// One of BrightCAL's own signal colours, fitted to the host's background.
fn signal(day: Color32, red: Color32) -> Color32 {
    match host() {
        Some(p) => readable(&p, if p.red() { blend(p.bg, red, 0.7) } else { day }, p.bg, 3.6),
        None => day,
    }
}

/// Brand colours (logo 2b). The accent is defined here and only here.
pub const ACCENT: Color32 = Color32::from_rgb(0x4d, 0xa3, 0xff);
pub const ACCENT_RED: Color32 = Color32::from_rgb(0xff, 0x3b, 0x30);
pub const HIGHLIGHT: Color32 = Color32::from_rgb(0xff, 0x9a, 0x1f);

/// The one accent colour (buttons, progress, highlights).
pub fn accent() -> Color32 {
    if let Some(p) = host() {
        return readable(&p, p.selected, p.bg, 3.6);
    }
    ACCENT
}

/// The "turn this one" highlight (orange; red in a red host).
pub fn highlight() -> Color32 {
    signal(HIGHLIGHT, ACCENT_RED)
}
pub fn good() -> Color32 {
    signal(Color32::from_rgb(70, 205, 120), Color32::from_rgb(200, 70, 50))
}
pub fn warn() -> Color32 {
    signal(Color32::from_rgb(245, 185, 60), Color32::from_rgb(235, 110, 40))
}
pub fn bad() -> Color32 {
    signal(Color32::from_rgb(255, 95, 85), Color32::from_rgb(255, 40, 30))
}
pub fn text() -> Color32 {
    if let Some(p) = host() {
        return readable(&p, p.text, p.bg, 4.5);
    }
    Color32::from_rgb(228, 232, 238)
}
pub fn muted() -> Color32 {
    if let Some(p) = host() {
        return readable(&p, blend(p.text, p.bg, 0.35), p.bg, 3.6);
    }
    Color32::from_rgb(140, 148, 160)
}
/// Card / panel background.
pub fn card() -> Color32 {
    if let Some(p) = host() {
        return p.bg;
    }
    Color32::from_rgb(0x1b, 0x1e, 0x24)
}
pub fn bg() -> Color32 {
    if let Some(p) = host() {
        return blend(p.bg, p.text, 0.05);
    }
    Color32::from_rgb(15, 17, 21)
}
/// Raised elements inside a card.
pub fn raised() -> Color32 {
    if let Some(p) = host() {
        return blend(p.bg, p.text, 0.12);
    }
    Color32::from_rgb(36, 40, 48)
}
/// A neutral grey of the drawings, 0 (dark) to 255.
pub fn grey(v: u8) -> Color32 {
    match host() {
        Some(p) => blend(p.bg, text(), v as f32 / 255.0),
        None => Color32::from_gray(v),
    }
}
/// Behind the camera image, and with nothing to show yet.
pub fn stage(empty: bool) -> Color32 {
    match host() {
        Some(p) if empty => p.bg,
        Some(p) if p.red() => Color32::BLACK,
        _ => Color32::from_rgb(5, 7, 10),
    }
}
/// `c` for writing on the camera image, which is dark in every theme.
pub fn on_stage(c: Color32) -> Color32 {
    match host() {
        Some(p) => readable(&p, c, Color32::BLACK, 9.0),
        None => c,
    }
}
/// Corner radius: hosts have square corners.
pub fn round(r: u8) -> CornerRadius {
    CornerRadius::same(if host().is_some() { 0 } else { r })
}
/// Fill of a small main button with ordinary writing.
pub fn selected_fill() -> Color32 {
    match host() {
        Some(p) => blend(p.bg, p.selected, 0.35),
        None => accent(),
    }
}
/// The main button: its colour and its writing.
fn main_button() -> (Color32, Color32) {
    match host() {
        Some(p) => (p.button, readable(&p, p.button_text, p.button, 4.5)),
        None => (accent(), Color32::WHITE),
    }
}
/// Tint for the camera image (red in a red host).
pub fn image_tint() -> Color32 {
    if host().is_some_and(|p| p.red()) {
        return Color32::from_rgb(170, 30, 24);
    }
    Color32::WHITE
}

pub fn apply(ctx: &egui::Context) {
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
    v.extreme_bg_color = Color32::from_rgb(10, 11, 14);
    v.faint_bg_color = raised();
    v.hyperlink_color = accent();
    v.selection.bg_fill = accent().gamma_multiply(0.55);
    v.selection.stroke = Stroke::new(1.0, accent());
    let r = round(8);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = r;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(38, 42, 50));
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
    v.window_corner_radius = round(12);
    v.menu_corner_radius = round(10);
    if let Some(p) = host() {
        if luminance(p.bg) > 0.18 {
            v.dark_mode = false;
        }
        v.extreme_bg_color = blend(p.bg, text(), 0.06);
        let chosen = blend(p.bg, p.selected, 0.35);
        v.selection.bg_fill = chosen;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
        for w in [&mut v.widgets.inactive, &mut v.widgets.open] {
            w.bg_stroke = Stroke::new(1.0, p.border);
        }
        v.widgets.open.bg_fill = raised();
        v.widgets.open.weak_bg_fill = raised();
        let over = blend(p.bg, p.text, 0.2);
        v.widgets.hovered.bg_fill = over;
        v.widgets.hovered.weak_bg_fill = over;
        v.widgets.active.bg_fill = chosen;
        v.widgets.active.weak_bg_fill = chosen;
        v.window_stroke = Stroke::new(1.0, p.border);
    }
    ctx.set_global_style(style);
}

/// A big full-width accent button: the one main action of a step.
pub fn primary(ui: &mut egui::Ui, text: &str) -> bool {
    let (fill, fg) = main_button();
    let b = egui::Button::new(egui::RichText::new(text).size(17.0).strong().color(fg))
        .fill(fill)
        .corner_radius(round(10))
        .min_size(egui::vec2(ui.available_width(), 44.0));
    ui.add(b).clicked()
}

/// A quieter full-width button.
pub fn secondary(ui: &mut egui::Ui, text: &str) -> bool {
    let b = egui::Button::new(egui::RichText::new(text).size(15.0))
        .fill(raised())
        .corner_radius(round(10))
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
        .corner_radius(round(8))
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
        .corner_radius(round(20))
        .inner_margin(egui::Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).color(col).size(13.5).strong());
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NINA's own themes: background, text, button, its text, selected.
    const NINA: [(&str, [u32; 5]); 17] = [
        ("Light", [0xffffff, 0x000000, 0x0b3c5d, 0xffffff, 0x2190db]),
        ("Classic", [0xffffff, 0x000000, 0xdddddd, 0x000000, 0xb8e0f3]),
        ("Dark", [0x02010a, 0x550c18, 0x550c18, 0x02010a, 0x96031a]),
        ("Seance", [0xffffff, 0x000000, 0x663399, 0xffffff, 0x9a12b3]),
        ("Persian", [0x263238, 0xecf0f1, 0x00796b, 0xffffff, 0x00a592]),
        ("Persian Faint", [0x263238, 0xbdc3c7, 0x007063, 0xffffff, 0x00bca6]),
        ("High Contrast", [0x000000, 0xffffff, 0xff0000, 0xffffff, 0x00b7b1]),
        ("Black Coral", [0x545e75, 0xdedee8, 0x99261a, 0xf7f7ff, 0xe5a859]),
        ("Arsenic", [0x394648, 0xffffff, 0x406a79, 0xf8e9e9, 0x64a6bd]),
        ("Vivid Malachite", [0x34403a, 0xecf0f1, 0x138a36, 0xffffff, 0x04e824]),
        ("Shark", [0x36393e, 0xededed, 0x2a2c31, 0xffffff, 0x24252a]),
        ("Slate", [0x1e2129, 0xb0b3b9, 0x163647, 0xffffff, 0x32555e]),
        ("Wisteria", [0x2d0d25, 0xecf0f1, 0x8e44ad, 0xecf0f1, 0x9b59b6]),
        ("Navy", [0x0c141f, 0x6fc3df, 0x1c314f, 0xbfeeff, 0x488093]),
        ("Dark Nebula", [0x191a1c, 0xf5f4fa, 0x34373d, 0x6495ed, 0x696c70]),
        ("Dichromacy", [0x191a1c, 0xeaf430, 0x34373d, 0xeaf430, 0x106ce6]),
        ("Alternative", [0x02010a, 0x550c18, 0x550c18, 0x02010a, 0x96031a]),
    ];

    #[test]
    fn every_nina_theme_is_readable() {
        for (name, c) in NINA {
            let c = c.map(|v| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8));
            let p = Palette { bg: c[0], text: c[1], button: c[2], button_text: c[3], selected: c[4], border: c[1] };
            // red ones are dim on purpose
            let k = if p.red() { 0.5 } else { 1.0 };
            assert_eq!(p.red(), matches!(name, "Dark" | "Alternative"), "{name}");
            let q = |c, on, want: f32| {
                let r = contrast(readable(&p, c, on, want), on);
                assert!(r >= want * k - 0.01, "{name}: {r}");
            };
            for x in [p.text, p.selected, Color32::from_rgb(70, 205, 120), Color32::from_rgb(245, 185, 60), HIGHLIGHT] {
                q(x, p.bg, 3.6);
                q(x, Color32::BLACK, if p.red() { 7.0 } else { 9.0 });
            }
            q(p.button_text, p.button, 4.5);
        }
    }
}
