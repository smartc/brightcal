//! Draws egui's output into a plain picture, without a graphics card: NINA's
//! panel is a WPF one, and shows the result like any other image.

use egui::epaint::{ImageData, Mesh, Primitive, Vertex, WHITE_UV};
use egui::{ClippedPrimitive, Color32, Rect, TextureId, TexturesDelta};
use std::collections::HashMap;

struct Texture {
    w: usize,
    h: usize,
    px: Vec<Color32>,
}

#[derive(Default)]
pub struct Painter {
    tex: HashMap<TextureId, Texture>,
    pub w: usize,
    pub h: usize,
    /// Blue, green, red, 255.
    pub px: Vec<[u8; 4]>,
}

impl Painter {
    pub fn textures(&mut self, d: &TexturesDelta) {
        for (id, x) in d.set.iter().flat_map(|(id, all)| all.iter().map(move |x| (id, x))) {
            let ImageData::Color(im) = &x.image;
            let [w, h] = im.resolution();
            match x.pos {
                None => {
                    self.tex.insert(*id, Texture { w, h, px: im.pixels().to_vec() });
                }
                Some([x0, y0]) => {
                    if let Some(t) = self.tex.get_mut(id) {
                        for y in 0..h.min(t.h.saturating_sub(y0)) {
                            let n = w.min(t.w.saturating_sub(x0));
                            let at = (y0 + y) * t.w + x0;
                            t.px[at..at + n].copy_from_slice(&im.pixels()[y * w..y * w + n]);
                        }
                    }
                }
            }
        }
    }
    pub fn forget(&mut self, d: &TexturesDelta) {
        for id in &d.free {
            self.tex.remove(id);
        }
    }

    pub fn paint(&mut self, w: usize, h: usize, ppp: f32, back: Color32, shapes: &[ClippedPrimitive]) {
        (self.w, self.h) = (w, h);
        self.px.clear();
        self.px.resize(w * h, [back.b(), back.g(), back.r(), 255]);
        for s in shapes {
            if let Primitive::Mesh(m) = &s.primitive {
                let clip = pixels(s.clip_rect, ppp, w, h);
                self.mesh(m, clip, ppp);
            }
        }
    }

    fn mesh(&mut self, m: &Mesh, clip: [usize; 4], ppp: f32) {
        let Some(t) = self.tex.get(&m.texture_id) else { return };
        if clip[0] >= clip[2] || clip[1] >= clip[3] {
            return;
        }
        for i in m.indices.chunks_exact(3) {
            let v = [&m.vertices[i[0] as usize], &m.vertices[i[1] as usize], &m.vertices[i[2] as usize]];
            triangle(&mut self.px, self.w, t, v, clip, ppp);
        }
    }
}

fn pixels(r: Rect, ppp: f32, w: usize, h: usize) -> [usize; 4] {
    let f = |v: f32, max: usize| (v * ppp).round().clamp(0.0, max as f32) as usize;
    [f(r.min.x, w), f(r.min.y, h), f(r.max.x, w), f(r.max.y, h)]
}

/// Where the edge from `a` to `b` is at height `y`. The same for both
/// triangles that share the edge, so there is no seam and no overlap.
fn cross(a: (f32, f32), b: (f32, f32), y: f32) -> Option<f32> {
    let (a, b) = if (a.1, a.0) <= (b.1, b.0) { (a, b) } else { (b, a) };
    (a.1 <= y && y < b.1).then(|| a.0 + (b.0 - a.0) * ((y - a.1) / (b.1 - a.1)))
}

fn triangle(px: &mut [[u8; 4]], stride: usize, t: &Texture, v: [&Vertex; 3], clip: [usize; 4], ppp: f32) {
    let p = v.map(|v| (v.pos.x * ppp, v.pos.y * ppp));
    let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
    if area == 0.0 || !area.is_finite() {
        return;
    }
    let (lo, hi) = (p.iter().map(|q| q.1).fold(f32::MAX, f32::min), p.iter().map(|q| q.1).fold(f32::MIN, f32::max));
    let first = |x: f32| (x - 0.5).ceil().max(0.0) as usize;
    let plain = v.iter().all(|a| a.uv == WHITE_UV);
    let flat = v[0].color == v[1].color && v[0].color == v[2].color;
    if plain && flat && v[0].color == Color32::TRANSPARENT {
        return;
    }
    // how a value changes from one pixel to the next, across and down
    let slope = |a: [f32; 3]| {
        let (d1, d2) = (a[1] - a[0], a[2] - a[0]);
        let gx = (d1 * (p[2].1 - p[0].1) - d2 * (p[1].1 - p[0].1)) / area;
        let gy = (d2 * (p[1].0 - p[0].0) - d1 * (p[2].0 - p[0].0)) / area;
        (a[0] - gx * p[0].0 - gy * p[0].1, gx, gy)
    };
    let col = |f: fn(&Color32) -> u8| slope([f(&v[0].color) as f32, f(&v[1].color) as f32, f(&v[2].color) as f32]);
    let c = [col(Color32::r), col(Color32::g), col(Color32::b), col(Color32::a)];
    let (tu, tv) = (slope([v[0].uv.x * t.w as f32, v[1].uv.x * t.w as f32, v[2].uv.x * t.w as f32]), slope([v[0].uv.y * t.h as f32, v[1].uv.y * t.h as f32, v[2].uv.y * t.h as f32]));
    for y in first(lo).max(clip[1])..first(hi).min(clip[3]) {
        let fy = y as f32 + 0.5;
        let (mut a, mut b) = (f32::MAX, f32::MIN);
        for (i, j) in [(0, 1), (1, 2), (2, 0)] {
            if let Some(x) = cross(p[i], p[j], fy) {
                (a, b) = (a.min(x), b.max(x));
            }
        }
        if a > b {
            continue;
        }
        let (xa, xb) = (first(a).max(clip[0]), first(b).min(clip[2]));
        if xa >= xb {
            continue;
        }
        let row = &mut px[y * stride + xa..y * stride + xb];
        if plain && flat {
            let k = v[0].color;
            let s = [k.r() as f32, k.g() as f32, k.b() as f32, k.a() as f32];
            if k.a() == 255 {
                row.fill([k.b(), k.g(), k.r(), 255]);
            } else {
                row.iter_mut().for_each(|d| over(d, s));
            }
            continue;
        }
        for (i, d) in row.iter_mut().enumerate() {
            let fx = (xa + i) as f32 + 0.5;
            let mut s = if flat { [v[0].color.r() as f32, v[0].color.g() as f32, v[0].color.b() as f32, v[0].color.a() as f32] } else { c.map(|q| (q.0 + q.1 * fx + q.2 * fy).clamp(0.0, 255.0)) };
            if !plain {
                let k = sample(t, tu.0 + tu.1 * fx + tu.2 * fy, tv.0 + tv.1 * fx + tv.2 * fy);
                for (s, k) in s.iter_mut().zip(k) {
                    *s *= k / 255.0;
                }
            }
            over(d, s);
        }
    }
}

/// Colours are already multiplied by their opacity.
#[inline]
fn over(d: &mut [u8; 4], s: [f32; 4]) {
    if s[3] <= 0.0 && s[0] + s[1] + s[2] <= 0.0 {
        return;
    }
    let k = 1.0 - s[3] / 255.0;
    let m = |s: f32, d: u8| (s + d as f32 * k + 0.5).min(255.0) as u8;
    *d = [m(s[2], d[0]), m(s[1], d[1]), m(s[0], d[2]), 255];
}

/// Between the four nearest texels.
#[inline]
fn sample(t: &Texture, u: f32, v: f32) -> [f32; 4] {
    let (u, v) = ((u - 0.5).clamp(0.0, (t.w - 1) as f32), (v - 0.5).clamp(0.0, (t.h - 1) as f32));
    let (x, y) = (u as usize, v as usize);
    let (fx, fy) = (u - x as f32, v - y as f32);
    let (x1, y1) = ((x + 1).min(t.w - 1), (y + 1).min(t.h - 1));
    let g = |x: usize, y: usize| t.px[y * t.w + x].to_array().map(|c| c as f32);
    if fx < 0.004 && fy < 0.004 {
        return g(x, y);
    }
    let (a, b, c, d) = (g(x, y), g(x1, y), g(x, y1), g(x1, y1));
    std::array::from_fn(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Stroke};

    fn draw(f: impl Fn(&egui::Painter)) -> Painter {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(80.0, 60.0));
        let o = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| f(ui.painter()));
        let mut p = Painter::default();
        p.textures(&o.textures_delta);
        p.paint(80, 60, 1.0, Color32::BLACK, &ctx.tessellate(o.shapes, 1.0));
        p
    }

    #[test]
    fn shapes_have_no_seams_and_the_right_colours() {
        let half = Color32::from_rgba_premultiplied(100, 0, 0, 128);
        let p = draw(|p| {
            p.rect_filled(Rect::from_min_max(pos2(10.0, 10.0), pos2(50.0, 40.0)), 0.0, Color32::from_rgb(0, 200, 50));
            p.circle_filled(pos2(30.0, 25.0), 9.0, half);
        });
        let at = |x: usize, y: usize| p.px[y * 80 + x];
        assert_eq!(at(5, 5), [0, 0, 0, 255]);
        assert_eq!(at(12, 38), [50, 200, 0, 255]);
        // every pixel well inside the disc was blended exactly once
        for y in 19..31 {
            for x in 24..36 {
                assert_eq!(at(x, y), [25, 100, 100, 255], "{x} {y}");
            }
        }
    }

    #[test]
    fn text_and_lines_are_drawn() {
        let p = draw(|p| {
            p.text(pos2(5.0, 5.0), egui::Align2::LEFT_TOP, "HM", egui::FontId::proportional(24.0), Color32::WHITE);
            p.line_segment([pos2(0.0, 50.0), pos2(80.0, 50.0)], Stroke::new(2.0, Color32::RED));
        });
        let bright = p.px[..35 * 80].iter().filter(|c| c[1] > 200).count();
        assert!((60..500).contains(&bright), "{bright}");
        // letters, not the same empty box twice
        let shape = |t: &str| draw(|p| { p.text(pos2(5.0, 5.0), egui::Align2::LEFT_TOP, t, egui::FontId::proportional(24.0), Color32::WHITE); }).px;
        assert_ne!(shape("L"), shape("T"), "the font is missing");
        assert_eq!(p.px[50 * 80 + 40], [0, 0, 255, 255]);
    }
}
