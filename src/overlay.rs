//! Collimation overlay: crosshair, concentric reference circles, detected
//! circles, error vectors, centre spot, user circles and calibration marks.
//! Drawn through a small `Pen` trait so the same code renders on screen and
//! into saved snapshots.

use crate::detect::Circle;
use crate::raster::RgbImage;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Debug)]
pub enum RefMode {
    OverlayCenter,
    LargestCircle,
    /// A chosen detected ring (matched by radius), e.g. the drawtube rim.
    FixedRing,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct OverlaySettings {
    /// Overlay centre in image pixels; None = image centre.
    pub center: Option<[f32; 2]>,
    pub crosshair: bool,
    pub crosshair_angle: f32,
    pub crosshair_gap: f32,
    pub crosshair_width: f32,
    pub crosshair_color: [u8; 4],
    pub circles: bool,
    /// Space the circles evenly out to the largest detected circle.
    pub circles_fit: bool,
    pub circle_count: u32,
    pub circle_first_pct: f32,
    pub circle_step_pct: f32,
    pub circle_width: f32,
    pub circle_color: [u8; 4],
    pub center_dot: bool,
    pub show_detected: bool,
    pub detected_color: [u8; 4],
    pub show_labels: bool,
    pub show_vectors: bool,
    pub vector_gain: f32,
    pub vector_color: [u8; 4],
    pub show_spot: bool,
    pub spot_color: [u8; 4],
    pub user_color: [u8; 4],
    pub reference: RefMode,
    /// Radius of the ring used by RefMode::FixedRing.
    pub ref_radius: f32,
    pub tolerance_px: f32,
}

impl Default for OverlaySettings {
    fn default() -> Self {
        OverlaySettings {
            center: None,
            crosshair: true,
            crosshair_angle: 0.0,
            crosshair_gap: 0.0,
            crosshair_width: 1.0,
            crosshair_color: [255, 40, 40, 220],
            circles: true,
            circles_fit: true,
            circle_count: 5,
            circle_first_pct: 4.0,
            circle_step_pct: 10.0,
            circle_width: 1.0,
            circle_color: [255, 210, 0, 200],
            center_dot: false,
            show_detected: true,
            detected_color: [0, 220, 255, 230],
            show_labels: true,
            show_vectors: true,
            vector_gain: 5.0,
            vector_color: [255, 0, 255, 230],
            show_spot: true,
            spot_color: [0, 255, 120, 230],
            user_color: [80, 160, 255, 230],
            reference: RefMode::OverlayCenter,
            ref_radius: 0.0,
            tolerance_px: 2.0,
        }
    }
}

pub trait Pen {
    fn circle(&mut self, x: f32, y: f32, r: f32, width: f32, c: [u8; 4]);
    fn line(&mut self, a: (f32, f32), b: (f32, f32), width: f32, c: [u8; 4]);
    fn dot(&mut self, x: f32, y: f32, r_screen: f32, c: [u8; 4]);
    fn text(&mut self, x: f32, y: f32, s: &str, c: [u8; 4]);
    /// Image pixels per screen pixel (to keep sizes constant on screen).
    fn px(&self) -> f32;
}

pub struct OverlayState<'a> {
    pub w: usize,
    pub h: usize,
    pub center: (f32, f32),
    pub detected: &'a [Circle],
    pub spot: Option<Circle>,
    pub user: &'a [Circle],
    pub draft: Option<Circle>,
    pub marks: &'a [(f32, f32, &'static str)],
}

pub fn reference_point(s: &OverlaySettings, st: &OverlayState) -> (f32, f32) {
    match s.reference {
        RefMode::LargestCircle => st.detected.first().map(|c| (c.x, c.y)).unwrap_or(st.center),
        RefMode::OverlayCenter => st.center,
        RefMode::FixedRing => find_ring(st.detected, s.ref_radius).map(|c| (c.x, c.y)).unwrap_or(st.center),
    }
}

/// The detected circle whose radius is closest to `r` (within 12%).
pub fn find_ring(detected: &[Circle], r: f32) -> Option<Circle> {
    detected
        .iter()
        .filter(|c| (c.r - r).abs() <= 0.12 * r + 2.0)
        .min_by(|a, b| (a.r - r).abs().partial_cmp(&(b.r - r).abs()).unwrap())
        .copied()
}

pub fn draw(p: &mut dyn Pen, s: &OverlaySettings, st: &OverlayState) {
    let (cx, cy) = st.center;
    let diag = ((st.w * st.w + st.h * st.h) as f32).sqrt();
    let hh = st.h as f32;
    let px = p.px();

    if s.circles {
        let fit_r = if s.circles_fit { st.detected.first().map(|c| c.r) } else { None };
        for i in 0..s.circle_count {
            let r = match fit_r {
                Some(big) => big * (i + 1) as f32 / s.circle_count as f32,
                None => (s.circle_first_pct + s.circle_step_pct * i as f32) / 100.0 * hh,
            };
            if r > 0.5 {
                p.circle(cx, cy, r, s.circle_width, s.circle_color);
            }
        }
    }
    if s.crosshair {
        let a = s.crosshair_angle.to_radians();
        for k in 0..4 {
            let ang = a + k as f32 * std::f32::consts::FRAC_PI_2;
            let (dx, dy) = (ang.cos(), ang.sin());
            let g = s.crosshair_gap;
            p.line((cx + dx * g, cy + dy * g), (cx + dx * diag, cy + dy * diag), s.crosshair_width, s.crosshair_color);
        }
    }
    if s.center_dot {
        p.dot(cx, cy, 2.5, s.crosshair_color);
    }

    for c in st.user {
        p.circle(c.x, c.y, c.r, 1.5, s.user_color);
        p.dot(c.x, c.y, 2.0, s.user_color);
    }
    if let Some(c) = st.draft {
        p.circle(c.x, c.y, c.r, 1.0, s.user_color);
        p.dot(c.x, c.y, 2.0, s.user_color);
    }

    let (rx, ry) = reference_point(s, st);
    if s.show_detected {
        for (i, c) in st.detected.iter().enumerate() {
            p.circle(c.x, c.y, c.r, 1.5, s.detected_color);
            // small centre cross
            let k = 6.0 * px;
            p.line((c.x - k, c.y), (c.x + k, c.y), 1.5, s.detected_color);
            p.line((c.x, c.y - k), (c.x, c.y + k), 1.5, s.detected_color);
            if s.show_labels {
                let ang = -0.9 + i as f32 * 0.35;
                p.text(c.x + c.r * ang.cos(), c.y + c.r * ang.sin(), &format!("{}", i + 1), s.detected_color);
            }
        }
    }
    if s.show_vectors {
        let mut pts: Vec<(f32, f32)> = st.detected.iter().map(|c| (c.x, c.y)).collect();
        if let Some(sp) = st.spot {
            pts.push((sp.x, sp.y));
        }
        for (x, y) in pts {
            let (ex, ey) = ((x - rx) * s.vector_gain, (y - ry) * s.vector_gain);
            if (ex * ex + ey * ey).sqrt() < 0.5 * px {
                continue;
            }
            let tip = (rx + ex, ry + ey);
            p.line((rx, ry), tip, 2.0, s.vector_color);
            // arrow head
            let l = (ex * ex + ey * ey).sqrt();
            let (ux, uy) = (ex / l, ey / l);
            let hl = 9.0 * px;
            for sg in [-1.0f32, 1.0] {
                let (hx, hy) = (-ux * 0.866 - sg * uy * 0.5, -uy * 0.866 + sg * ux * 0.5);
                p.line(tip, (tip.0 + hx * hl, tip.1 + hy * hl), 2.0, s.vector_color);
            }
        }
    }
    if s.show_spot {
        if let Some(sp) = st.spot {
            p.circle(sp.x, sp.y, sp.r + 3.0 * px, 1.5, s.spot_color);
            p.dot(sp.x, sp.y, 2.0, s.spot_color);
        }
    }
    for &(x, y, label) in st.marks {
        let k = 10.0 * px;
        let c = [255, 255, 255, 255];
        p.line((x - k, y - k), (x + k, y + k), 2.0, c);
        p.line((x - k, y + k), (x + k, y - k), 2.0, c);
        p.text(x + k, y - k, label, c);
    }
}

// ----- egui painter --------------------------------------------------------
pub struct ScreenPen<'a> {
    pub painter: &'a egui::Painter,
    pub origin: egui::Pos2,
    pub view: (f32, f32),
    pub zoom: f32,
}

impl ScreenPen<'_> {
    fn map(&self, x: f32, y: f32) -> egui::Pos2 {
        egui::pos2(self.origin.x + (x - self.view.0) * self.zoom, self.origin.y + (y - self.view.1) * self.zoom)
    }
}

fn col(c: [u8; 4]) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

impl Pen for ScreenPen<'_> {
    fn circle(&mut self, x: f32, y: f32, r: f32, width: f32, c: [u8; 4]) {
        self.painter.circle_stroke(self.map(x, y), r * self.zoom, egui::Stroke::new(width, col(c)));
    }
    fn line(&mut self, a: (f32, f32), b: (f32, f32), width: f32, c: [u8; 4]) {
        self.painter.line_segment([self.map(a.0, a.1), self.map(b.0, b.1)], egui::Stroke::new(width, col(c)));
    }
    fn dot(&mut self, x: f32, y: f32, r: f32, c: [u8; 4]) {
        self.painter.circle_filled(self.map(x, y), r, col(c));
    }
    fn text(&mut self, x: f32, y: f32, s: &str, c: [u8; 4]) {
        let p = self.map(x, y);
        self.painter.text(p, egui::Align2::LEFT_BOTTOM, s, egui::FontId::proportional(14.0), col(c));
    }
    fn px(&self) -> f32 {
        1.0 / self.zoom
    }
}

// ----- snapshot rasteriser -------------------------------------------------
pub struct ImagePen<'a> {
    pub img: RgbImage<'a>,
    pub scale: f32,
}

impl Pen for ImagePen<'_> {
    fn circle(&mut self, x: f32, y: f32, r: f32, width: f32, c: [u8; 4]) {
        self.img.ring(x, y, r, width * self.scale, c);
    }
    fn line(&mut self, a: (f32, f32), b: (f32, f32), width: f32, c: [u8; 4]) {
        // clip very long lines to the image to keep rasterising cheap
        let (w, h) = (self.img.w as f32, self.img.h as f32);
        let clip = |p: (f32, f32)| (p.0.clamp(-2.0, w + 2.0), p.1.clamp(-2.0, h + 2.0));
        let (a2, b2) = clip_segment(a, b, w, h).unwrap_or((clip(a), clip(a)));
        self.img.line(a2, b2, width * self.scale, c);
    }
    fn dot(&mut self, x: f32, y: f32, r: f32, c: [u8; 4]) {
        self.img.disc(x, y, r * self.scale, c);
    }
    fn text(&mut self, _x: f32, _y: f32, _s: &str, _c: [u8; 4]) {}
    fn px(&self) -> f32 {
        self.scale
    }
}

/// Liang–Barsky clip of a segment to [0,w]x[0,h].
fn clip_segment(a: (f32, f32), b: (f32, f32), w: f32, h: f32) -> Option<((f32, f32), (f32, f32))> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [(-dx, a.0), (dx, w - a.0), (-dy, a.1), (dy, h - a.1)] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                t0 = t0.max(r);
            } else {
                if r < t0 {
                    return None;
                }
                t1 = t1.min(r);
            }
        }
    }
    Some(((a.0 + t0 * dx, a.1 + t0 * dy), (a.0 + t1 * dx, a.1 + t1 * dy)))
}
