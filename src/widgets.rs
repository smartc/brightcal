//! Pieces of screen that the bench guide, the star test and the NINA plugin
//! share.

use crate::theme;
use egui::RichText;
use std::time::Instant;

type V2 = (f32, f32);

fn mag(v: V2) -> f32 {
    v.0.hypot(v.1)
}

/// The step's one instruction, in large type.
pub fn instruction(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.add_space(2.0);
    ui.label(RichText::new(text.into()).size(19.0).strong());
    ui.add_space(4.0);
}

/// Lead text under the title.
pub fn lead(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(15.5).color(theme::muted()));
}

/// Help text tucked away.
pub fn more(ui: &mut egui::Ui, title: &str, body: &str) {
    egui::CollapsingHeader::new(RichText::new(title).color(theme::muted()).size(14.0)).id_salt(title).show(ui, |ui| {
        ui.label(RichText::new(body).size(14.0).color(theme::muted()));
    });
}

/// Bullseye + one big number: where a reading is relative to its target.
pub fn bullseye_in(ui: &mut egui::Ui, v: Option<V2>, tol: f32, label: &str, unit: &str) {
    let h = 150.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let c = egui::pos2(rect.left() + h / 2.0, rect.center().y);
    let rr = h / 2.0 - 6.0;
    let col = match v {
        Some(v) if mag(v) <= tol => theme::good(),
        Some(v) if mag(v) <= 3.0 * tol => theme::warn(),
        Some(_) => theme::bad(),
        None => theme::muted(),
    };
    p.circle_filled(c, rr, theme::raised());
    for k in [1.0f32, 2.0, 3.0] {
        p.circle_stroke(c, rr * k / 3.0, egui::Stroke::new(1.0, theme::muted().gamma_multiply(0.5)));
    }
    p.circle_filled(c, rr / 3.0, theme::good().gamma_multiply(0.25));
    p.line_segment([c - egui::vec2(rr, 0.0), c + egui::vec2(rr, 0.0)], egui::Stroke::new(1.0, theme::muted().gamma_multiply(0.4)));
    p.line_segment([c - egui::vec2(0.0, rr), c + egui::vec2(0.0, rr)], egui::Stroke::new(1.0, theme::muted().gamma_multiply(0.4)));
    let tx = rect.left() + h + 18.0;
    match v {
        Some(v) => {
            // the inner ring is the tolerance; the edge is 3x it
            let k = rr / (3.0 * tol.max(0.1));
            let mut d = egui::vec2(v.0 * k, v.1 * k);
            if d.length() > rr - 6.0 {
                d = d.normalized() * (rr - 6.0);
            }
            p.circle_filled(c + d, 8.0, col);
            p.circle_stroke(c + d, 8.0, egui::Stroke::new(2.0, theme::bg()));
            p.text(egui::pos2(tx, c.y - 34.0), egui::Align2::LEFT_CENTER, format!("{:.1} {unit}", mag(v)), egui::FontId::proportional(36.0), col);
        }
        None => {
            p.text(egui::pos2(tx, c.y - 34.0), egui::Align2::LEFT_CENTER, "--", egui::FontId::proportional(36.0), col);
        }
    }
    p.text(egui::pos2(tx, c.y + 6.0), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(15.0), theme::text());
    p.text(egui::pos2(tx, c.y + 28.0), egui::Align2::LEFT_CENTER, format!("target: inside {tol:.1} {unit}"), egui::FontId::proportional(13.5), theme::muted());
}

/// A report on screen before it is saved.
pub struct Preview {
    pub pages: Vec<crate::report::Page>,
    pub tex: Vec<egui::TextureHandle>,
    pub pdf: Vec<u8>,
    pub name: String,
    pub opened: Instant,
}

impl Preview {
    pub fn new(ctx: &egui::Context, pages: Vec<crate::report::Page>, images: &[crate::report::Img], name: &str) -> Preview {
        let pdf = crate::report::to_pdf(&pages, images, name);
        let tex = images
            .iter()
            .enumerate()
            .map(|(i, im)| ctx.load_texture(format!("pages_img{i}"), egui::ColorImage::from_rgb([im.w, im.h], &im.rgb), egui::TextureOptions::LINEAR))
            .collect();
        Preview { pages, tex, pdf, name: name.into(), opened: Instant::now() }
    }

    /// Rendered pages, Save PDF and Cancel. Returns (save, close).
    pub fn window(&self, ctx: &egui::Context) -> (bool, bool) {
        let mut close = false;
        let mut save = false;
        let screen = ctx.content_rect();
        let h = (screen.height() - 80.0).max(300.0);
        let w = (h * 0.78).min(screen.width() - 60.0);
        egui::Window::new(RichText::new("Report preview").strong())
            .collapsible(false)
            .resizable(false)
            .fixed_size(egui::vec2(w, h))
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("{} page(s)", self.pages.len())).color(theme::muted()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("Save PDF").strong()).fill(theme::selected_fill())).clicked() {
                            save = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
                egui::ScrollArea::vertical().id_salt("report_pages").show(ui, |ui| {
                    let pw = ui.available_width() - 12.0;
                    for page in &self.pages {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(pw, pw * crate::report::PAGE_H / crate::report::PAGE_W), egui::Sense::hover());
                        crate::report::paint_page(ui.painter(), r, page, &self.tex);
                        ui.add_space(10.0);
                    }
                });
            });
        (save, close)
    }
}
