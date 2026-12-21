//! The how-to guide: `--guide docs/guide` writes the labelled camera views
//! (PNG + SVG with labels) for a Ritchey-Chretien and (experimental) a
//! Newtonian, and renders docs/guide/GUIDE.md to BrightCAL-Guide.pdf with the
//! report's PDF writer.

use crate::report::{self, Img, Op, Page, PAGE_H, PAGE_W};
use crate::sim::Simulator;
use crate::sim_real;
use crate::source::Source;
use std::path::Path;

pub struct Label {
    pub name: &'static str,
    /// Point in the picture (px).
    pub at: (f32, f32),
}

const SEED: u64 = 42;

/// A labelled view: the picture and where each part is.
pub type View = (Img, Vec<Label>);

/// The realistic simulator's view of a GSO-style Ritchey-Chretien (fixed
/// seed), cropped to the scope, with the rings BrightCAL uses drawn in its
/// colours, and where each part is. The parts follow a real GSO RC frame.
pub fn labelled_view_rc() -> View {
    let mut sim = Simulator::new();
    sim.set_control("scope", 0.0, false).unwrap();
    sim.set_control("seed", SEED as f64, false).unwrap();
    sim.set_control("realistic", 1.0, false).unwrap();
    // brighter than needed for measuring, so the faint parts show in print
    sim.set_control("exposure", 20.0, false).unwrap();
    sim.set_control("vanes", 0.6, false).unwrap();
    let f = sim.read().unwrap().unwrap();
    let (sc, g) = sim.real_info().unwrap();
    let r = sc.tube_r;
    let half = 1.25 * r;
    let (ox, oy) = ((g.tube.0 - half).max(0.0), (g.tube.1 - half).max(0.0));
    let full = Img { w: f.w, h: f.h, rgb: f.data.clone() };
    let size = (2.0 * half) as usize;
    let mut img = full.crop_scale(g.tube.0, g.tube.1, half, size);
    let to = |p: (f32, f32)| (p.0 - ox, p.1 - oy);
    let [baf_r, sbaf_r, sec_r, refl_r, cam_r, mark_r] = sim_real::RC_RADII.map(|k| k * r);
    {
        let mut rgb = crate::raster::RgbImage { w: img.w, h: img.h, px: &mut img.rgb };
        let ring = |rgb: &mut crate::raster::RgbImage, c: (f32, f32), rr: f32, col: [u8; 4]| {
            let c = to(c);
            rgb.ring(c.0, c.1, rr, 1.4, col);
        };
        ring(&mut rgb, g.sec, sec_r, [255, 220, 60, 230]);
        ring(&mut rgb, g.shadow, refl_r, [77, 163, 255, 230]);
        ring(&mut rgb, g.cam, cam_r, [255, 80, 255, 230]);
        ring(&mut rgb, g.sec, mark_r, [90, 230, 120, 230]);
    }
    let pol = |c: (f32, f32), d: f32, deg: f32| {
        let a = deg.to_radians();
        to((c.0 + d * a.cos(), c.1 + d * a.sin()))
    };
    let gd = sc.glare_dir.to_degrees();
    let pd = sc.patch.1.max(0.78) * sec_r;
    let patch = (g.sec.0 + pd * sc.patch.0.cos(), g.sec.1 + pd * sc.patch.0.sin());
    let (vc, vs) = (sc.vane_angle.cos(), sc.vane_angle.sin());
    let vane = (g.sec.0 + vc * 0.88 * sec_r, g.sec.1 + vs * 0.88 * sec_r);
    let w = img.w as f32;
    let labels = vec![
        Label { name: "Tube end at the primary", at: pol(g.tube, r, gd + 215.0) },
        Label { name: "Inside the primary baffle tube", at: pol(g.tube, 0.62 * r, gd) },
        Label { name: "Edge in the primary baffle tube", at: pol(g.tube, baf_r, gd + 150.0) },
        Label { name: "Secondary baffle (dark band)", at: pol(g.sec, 0.5 * (sbaf_r + sec_r), gd + 90.0) },
        Label { name: "Secondary edge (yellow)", at: pol(g.sec, sec_r, gd - 70.0) },
        Label { name: "Primary seen in the secondary", at: pol(g.sec, 0.5 * (sec_r + refl_r), gd + 140.0) },
        Label { name: "Spider vane (faint)", at: to(vane) },
        Label { name: "Primary baffle reflection (blue)", at: pol(g.shadow, refl_r, 100.0) },
        Label { name: "Camera reflection (magenta)", at: pol(g.cam, cam_r, -30.0) },
        Label { name: "Secondary centre mark (green)", at: pol(g.sec, mark_r, 200.0) },
        Label { name: "Room light, seen via the primary", at: to(patch) },
        Label { name: "Sensor noise and hot pixels", at: (0.1 * w, 0.1 * w) },
        Label { name: "Dark surround (lens vignetting)", at: (0.03 * w, 0.97 * w) },
    ];
    (img, labels)
}

/// The realistic simulator's view of a Newtonian (experimental; fixed
/// seed), cropped to the scope, with the rings BrightCAL uses drawn in its
/// colours, and where each part is.
pub fn labelled_view() -> View {
    let mut sim = Simulator::new();
    sim.set_control("scope", 1.0, false).unwrap();
    sim.set_control("seed", SEED as f64, false).unwrap();
    sim.set_control("realistic", 1.0, false).unwrap();
    // brighter than needed for measuring, so the faint parts show in print
    sim.set_control("exposure", 20.0, false).unwrap();
    sim.set_control("vanes", 0.6, false).unwrap();
    let f = sim.read().unwrap().unwrap();
    let (sc, g) = sim.real_info().unwrap();
    let r = sc.tube_r;
    let half = 1.55 * r;
    let (ox, oy) = ((g.tube.0 - half).max(0.0), (g.tube.1 - half).max(0.0));
    let full = Img { w: f.w, h: f.h, rgb: f.data.clone() };
    let size = (2.0 * half) as usize;
    let mut img = full.crop_scale(g.tube.0, g.tube.1, half, size);
    let to = |p: (f32, f32)| (p.0 - ox, p.1 - oy);
    let (sec_r, pri_r, sh_r, cam_r) = (0.70 * r, 0.39 * r, 0.19 * r, 0.085 * r);
    {
        let mut rgb = crate::raster::RgbImage { w: img.w, h: img.h, px: &mut img.rgb };
        let ring = |rgb: &mut crate::raster::RgbImage, c: (f32, f32), rr: f32, col: [u8; 4]| {
            let c = to(c);
            rgb.ring(c.0, c.1, rr, 1.6, col);
        };
        ring(&mut rgb, g.sec, sec_r, [255, 220, 60, 230]);
        ring(&mut rgb, g.pri, pri_r, [77, 163, 255, 230]);
        ring(&mut rgb, g.cam, cam_r, [255, 80, 255, 230]);
    }
    let pol = |c: (f32, f32), d: f32, deg: f32| {
        let a = deg.to_radians();
        to((c.0 + d * a.cos(), c.1 + d * a.sin()))
    };
    let gd = sc.glare_dir.to_degrees();
    let patch = (g.pri.0 + sc.patch.1 * pri_r * sc.patch.0.cos(), g.pri.1 + sc.patch.1 * pri_r * sc.patch.0.sin());
    let (vc, vs) = (sc.vane_angle.cos(), sc.vane_angle.sin());
    let vane = (g.shadow.0 + vc * 0.75 * pri_r, g.shadow.1 + vs * 0.75 * pri_r);
    let w = img.w as f32;
    let labels = vec![
        Label { name: "Drawtube wall (focuser edge)", at: pol(g.tube, 1.03 * r, gd + 180.0 + 35.0) },
        Label { name: "Glare on the wall", at: pol(g.tube, 0.88 * r, gd) },
        Label { name: "Tube interior", at: pol(g.tube, 0.86 * r, gd + 180.0 - 30.0) },
        Label { name: "Secondary holder edge", at: pol(g.sec, 1.035 * sec_r, gd + 90.0) },
        Label { name: "Secondary mirror outline (yellow)", at: pol(g.sec, sec_r, gd - 70.0) },
        Label { name: "Primary mirror reflection (blue)", at: pol(g.pri, pri_r, gd + 140.0) },
        Label { name: "Spider vane (faint)", at: to(vane) },
        Label { name: "Secondary's reflection (dark disc)", at: pol(g.shadow, 0.7 * sh_r, 100.0) },
        Label { name: "Camera lens reflection (magenta)", at: pol(g.cam, cam_r, -30.0) },
        Label { name: "Room-light patch", at: to(patch) },
        Label { name: "Sensor noise and hot pixels", at: (0.14 * w, 0.14 * w) },
        Label { name: "Dark surround (lens vignetting)", at: (0.03 * w, 0.97 * w) },
    ];
    (img, labels)
}

/// Spread label rows so they don't overlap: returns y per label.
fn spread(ys: &mut [(usize, f32)], gap: f32, lo: f32, hi: f32) {
    ys.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
    for i in 1..ys.len() {
        if ys[i].1 < ys[i - 1].1 + gap {
            ys[i].1 = ys[i - 1].1 + gap;
        }
    }
    if let Some(last) = ys.last() {
        let over = last.1 - hi;
        if over > 0.0 {
            for y in ys.iter_mut() {
                y.1 = (y.1 - over).max(lo);
            }
        }
    }
}

/// Label layout: (label index, left side?, text y) in picture px, with side
/// columns `margin` wide.
fn layout_labels(labels: &[Label], w: f32, h: f32, gap: f32) -> Vec<(usize, bool, f32)> {
    let mut left: Vec<(usize, f32)> = Vec::new();
    let mut right: Vec<(usize, f32)> = Vec::new();
    for (i, l) in labels.iter().enumerate() {
        if l.at.0 < w / 2.0 {
            left.push((i, l.at.1));
        } else {
            right.push((i, l.at.1));
        }
    }
    spread(&mut left, gap, gap, h - gap / 2.0);
    spread(&mut right, gap, gap, h - gap / 2.0);
    left.into_iter().map(|(i, y)| (i, true, y)).chain(right.into_iter().map(|(i, y)| (i, false, y))).collect()
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len() * 4 / 3 + 4);
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for k in 0..4 {
            if k <= c.len() {
                s.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// SVG with the picture embedded and the labels around it.
pub fn labelled_svg(img: &Img, png: &[u8], labels: &[Label]) -> String {
    // shown 1.6x larger than the crop
    let k = 1.6;
    let (w, h) = (img.w as f32 * k, img.h as f32 * k);
    let m = 300.0;
    let scaled: Vec<Label> = labels.iter().map(|l| Label { name: l.name, at: (l.at.0 * k, l.at.1 * k) }).collect();
    let labels = &scaled[..];
    let rows = layout_labels(labels, w, h, 30.0);
    let mut s = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {tw} {h}" width="{tw}" height="{h}" font-family="Segoe UI, Helvetica, Arial, sans-serif" font-size="15">
<rect width="{tw}" height="{h}" fill="#0f1115"/>
<image x="{m}" y="0" width="{w}" height="{h}" href="data:image/png;base64,{b64}"/>
"##,
        tw = w + 2.0 * m,
        b64 = base64(png)
    );
    for (i, left, y) in rows {
        let l = &labels[i];
        let (px, py) = (l.at.0 + m, l.at.1);
        let (tx, anchor, lx) = if left { (m - 14.0, "end", m - 8.0) } else { (m + w + 14.0, "start", m + w + 8.0) };
        s += &format!(
            r##"<polyline points="{lx},{y} {px},{py}" fill="none" stroke="#ff9a1f" stroke-width="1.3"/>
<circle cx="{px}" cy="{py}" r="3.5" fill="#ff9a1f"/>
<text x="{tx}" y="{ty}" fill="#e4e8ee" text-anchor="{anchor}">{n}</text>
"##,
            ty = y + 5.0,
            n = l.name.replace('\'', "&#39;")
        );
    }
    s += "</svg>\n";
    s
}

fn png_bytes(img: &Img) -> Vec<u8> {
    let mut buf = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut buf, img.w as u32, img.h as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&img.rgb).unwrap();
    }
    buf
}

// ---------------------------------------------------------------------------
// Markdown -> pages
// ---------------------------------------------------------------------------
const M: f32 = 18.0;
const INK: [u8; 3] = [30, 34, 40];
const ACCENT: [u8; 3] = [0x2f, 0x86, 0xe6];
const MUTED: [u8; 3] = [110, 116, 126];

struct Flow {
    pages: Vec<Page>,
    y: f32,
}

impl Flow {
    fn page(&mut self) -> &mut Page {
        self.pages.last_mut().unwrap()
    }
    fn need(&mut self, h: f32) {
        if self.y + h > PAGE_H - M {
            self.pages.push(Page::default());
            self.y = M + 4.0;
        }
    }
    fn text(&mut self, x: f32, size: f32, bold: bool, rgb: [u8; 3], t: &str) {
        let y = self.y;
        self.page().ops.push(Op::Text { x, y, size, bold, rgb, text: t.to_string() });
    }
    /// Wrapped paragraph; `**bold**` runs are drawn bold. Each line is set
    /// as whole runs of text so the PDF spaces words itself.
    fn para(&mut self, x: f32, width: f32, size: f32, rgb: [u8; 3], text: &str) {
        let lh = size * 0.3528 * 1.45;
        // tokens: (word, bold, space before)
        let mut toks: Vec<(String, bool, bool)> = Vec::new();
        let mut trail = false;
        for (k, part) in text.split("**").enumerate() {
            let bold = k % 2 == 1;
            let lead = part.starts_with(char::is_whitespace) || trail;
            trail = part.ends_with(char::is_whitespace);
            for (j, w) in part.split_whitespace().enumerate() {
                let sp = if j == 0 { lead && !toks.is_empty() } else { true };
                toks.push((w.replace('*', ""), bold, sp));
            }
        }
        // a word wider than the line (a long web address) is cut to fit
        let toks: Vec<(String, bool, bool)> = toks
            .into_iter()
            .flat_map(|(w, b, sp)| {
                let mut parts = vec![String::new()];
                for ch in w.chars() {
                    let last = parts.last_mut().unwrap();
                    if !last.is_empty() && report::text_w_bold(&format!("{last}{ch}"), size) > width {
                        parts.push(ch.to_string());
                    } else {
                        last.push(ch);
                    }
                }
                parts.into_iter().enumerate().map(move |(i, p)| (p, b, sp && i == 0)).collect::<Vec<_>>()
            })
            .collect();
        let space = report::text_w(" ", size);
        let width_of = |t: &(String, bool, bool)| if t.1 { report::text_w_bold(&t.0, size) } else { report::text_w(&t.0, size) };
        let mut lines: Vec<Vec<(String, bool, bool)>> = vec![Vec::new()];
        let mut lw = 0.0;
        for t in toks {
            let add = width_of(&t) + if t.2 { space } else { 0.0 };
            if lw + add > width && !lines.last().unwrap().is_empty() {
                lines.push(Vec::new());
                lw = 0.0;
            }
            lw += add;
            lines.last_mut().unwrap().push(t);
        }
        for line in lines.into_iter().filter(|l| !l.is_empty()) {
            self.need(lh);
            self.y += lh;
            // group same-weight words into runs
            let mut cx = x;
            let mut run = String::new();
            let mut run_bold = line[0].1;
            let mut first = true;
            for (w, b, sp) in line.iter() {
                if *b != run_bold && !run.is_empty() {
                    let rw = if run_bold { report::text_w_bold(&run, size) } else { report::text_w(&run, size) };
                    self.text(cx, size, run_bold, rgb, &run);
                    cx += rw;
                    run.clear();
                }
                if *sp && !first {
                    if run.is_empty() {
                        cx += space;
                    } else {
                        run.push(' ');
                    }
                }
                run_bold = *b;
                run.push_str(w);
                first = false;
            }
            if !run.is_empty() {
                self.text(cx, size, run_bold, rgb, &run);
            }
        }
    }
}

/// Render the guide Markdown (headings, paragraphs, bullets, numbered
/// lists, images) to PDF pages. `dir` is where images are looked up.
/// The guide's pages. `views`: labelled views by file name (an image line
/// naming one is drawn as the picture with vector labels).
pub fn guide_pages(md: &str, dir: &Path, views: &[(&str, &View)]) -> (Vec<Page>, Vec<Img>) {
    let mut f = Flow { pages: vec![Page::default()], y: M };
    let mut images: Vec<Img> = Vec::new();
    let width = PAGE_W - 2.0 * M;
    // header with the logo
    f.page().ops.extend(crate::logo::pdf_ops(M, M - 2.0, 14.0));
    f.y = M + 8.5;
    f.text(M + 18.0, 18.0, true, INK, "Bright");
    let bw = report::text_w_bold("Bright", 18.0);
    f.text(M + 18.0 + bw, 18.0, true, ACCENT, "CAL");
    f.y = M + 14.0;
    let mut first_h1 = true;
    for raw in md.lines() {
        let line = raw.trim_end();
        if line.is_empty() {
            f.y += 2.0;
            continue;
        }
        if let Some(t) = line.strip_prefix("# ") {
            if first_h1 {
                first_h1 = false;
                f.y = M + 6.0;
                let x = M + 18.0 + bw + report::text_w_bold("CAL", 18.0) + 4.0;
                let y = f.y;
                f.y = M + 8.5;
                f.text(x, 12.0, false, MUTED, t.trim_start_matches("BrightCAL ").trim());
                f.y = y + 12.0;
                continue;
            }
            f.need(14.0);
            f.y += 9.0;
            f.text(M, 16.0, true, INK, t);
            f.y += 2.0;
        } else if let Some(t) = line.strip_prefix("## ") {
            f.need(16.0);
            f.y += 8.0;
            f.text(M, 13.0, true, ACCENT, t);
            f.y += 2.0;
            let y = f.y;
            f.page().ops.push(Op::Line { a: (M, y), b: (PAGE_W - M, y), w: 0.3, rgb: [215, 220, 228] });
        } else if line.starts_with("![") {
            let alt = line[2..line.find("](").unwrap_or(2)].to_string();
            let src = line[line.find("](").map(|i| i + 2).unwrap_or(0)..line.len().saturating_sub(1)].to_string();
            if let Some((_, (img, labels))) = views.iter().find(|(n, _)| src.ends_with(n)) {
                // the picture with vector labels in the side columns
                let pw = 82.0;
                let ph = pw * img.h as f32 / img.w as f32;
                f.need(ph + 10.0);
                let (x0, y0) = ((PAGE_W - pw) / 2.0, f.y + 2.0);
                images.push(img.clone());
                let idx = images.len() - 1;
                f.page().ops.push(Op::Rect { x: M - 2.0, y: y0 - 2.0, w: width + 4.0, h: ph + 4.0, rgb: [15, 17, 21] });
                f.page().ops.push(Op::Image { x: x0, y: y0, w: pw, h: ph, idx });
                let k = pw / img.w as f32;
                for (i, left, ty) in layout_labels(labels, img.w as f32, img.h as f32, 4.6 / k) {
                    let l = &labels[i];
                    let (px, py) = (x0 + l.at.0 * k, y0 + l.at.1 * k);
                    let ty = y0 + ty * k;
                    let (lx, tx) = if left { (x0 - 2.0, x0 - 3.0 - report::text_w(l.name, 7.0)) } else { (x0 + pw + 2.0, x0 + pw + 3.0) };
                    f.page().ops.push(Op::Line { a: (lx, ty - 1.0), b: (px, py), w: 0.25, rgb: [255, 154, 31] });
                    f.page().ops.push(Op::Circle { cx: px, cy: py, r: 0.6, fill: Some([255, 154, 31]), stroke: None });
                    f.page().ops.push(Op::Text { x: tx, y: ty, size: 7.0, bold: false, rgb: [228, 232, 238], text: l.name.to_string() });
                }
                f.y = y0 + ph + 3.0;
            } else if let Ok(mut s) = crate::source::ImageSource::open(&dir.join(&src)) {
                let fr = s.read().unwrap().unwrap();
                let rgb = if fr.channels == 3 { fr.data } else { fr.data.iter().flat_map(|&v| [v, v, v]).collect() };
                let img = Img { w: fr.w, h: fr.h, rgb };
                let pw = width.min(120.0);
                let ph = pw * img.h as f32 / img.w as f32;
                f.need(ph + 8.0);
                images.push(img);
                let idx = images.len() - 1;
                let y = f.y + 2.0;
                f.page().ops.push(Op::Image { x: (PAGE_W - pw) / 2.0, y, w: pw, h: ph, idx });
                f.y = y + ph + 2.0;
            }
            if !alt.is_empty() {
                f.y += 3.0;
                f.para(M, width, 8.5, MUTED, &alt);
            }
        } else if let Some(t) = line.strip_prefix("- ") {
            f.need(6.0);
            // the first line fits on this page (see `need`), so its bullet is
            // here even if the rest of the item runs on to the next page
            let first_y = f.y + 10.0 * 0.3528 * 1.45;
            let page = f.pages.len() - 1;
            f.para(M + 5.0, width - 5.0, 10.0, INK, t);
            f.pages[page].ops.push(Op::Circle { cx: M + 1.6, cy: first_y - 1.2, r: 0.7, fill: Some(ACCENT), stroke: None });
            f.y += 0.8;
        } else if let Some((num, rest)) = line.split_once(". ").filter(|(n, _)| n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty()) {
            f.need(6.0);
            let y = f.y + 10.0 * 0.3528 * 1.45;
            let n = format!("{num}.");
            let page = f.pages.len() - 1;
            f.para(M + 7.0, width - 7.0, 10.0, INK, rest);
            f.pages[page].ops.push(Op::Text { x: M, y, size: 10.0, bold: true, rgb: ACCENT, text: n });
            f.y += 0.8;
        } else {
            f.para(M, width, 10.0, INK, line);
            f.y += 1.0;
        }
    }
    let n = f.pages.len();
    for (i, p) in f.pages.iter_mut().enumerate() {
        let t = format!("BrightCAL how-to guide  ·  page {} of {}", i + 1, n);
        let w = report::text_w(&t, 8.0);
        p.ops.push(Op::Text { x: PAGE_W - M - w, y: PAGE_H - 8.0, size: 8.0, bold: false, rgb: MUTED, text: t });
    }
    (f.pages, images)
}

/// `--guide <dir>`: write view.png, view_labelled.svg and BrightCAL-Guide.pdf
/// next to <dir>/GUIDE.md.
/// Both labelled views by the file names the guide uses.
pub fn views() -> (View, View) {
    (labelled_view_rc(), labelled_view())
}

pub fn write(dir: &Path) -> Result<(), String> {
    let (rc, newt) = views();
    for (name, v) in [("view_rc", &rc), ("view_newtonian", &newt)] {
        let png = png_bytes(&v.0);
        std::fs::write(dir.join(format!("{name}.png")), &png).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(format!("{name}_labelled.svg")), labelled_svg(&v.0, &png, &v.1)).map_err(|e| e.to_string())?;
    }
    let md = std::fs::read_to_string(dir.join("GUIDE.md")).map_err(|e| e.to_string())?;
    let (pages, images) = guide_pages(&md, dir, &[("view_rc_labelled.svg", &rc), ("view_newtonian_labelled.svg", &newt)]);
    let pdf = report::to_pdf(&pages, &images, "BrightCAL how-to guide");
    std::fs::write(dir.join("BrightCAL-Guide.pdf"), pdf).map_err(|e| e.to_string())?;
    println!(
        "wrote view_rc.png, view_rc_labelled.svg, view_newtonian.png, view_newtonian_labelled.svg, BrightCAL-Guide.pdf ({} pages) in {}",
        pages.len(),
        dir.display()
    );
    let _ = sim_real::W;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_reference() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }

    #[test]
    fn guide_markdown_renders() {
        let md = "# BrightCAL how-to guide\n\nIntro **bold** text.\n\n## Section\n\n- a bullet\n1. **Step**: one\n2. two\n";
        let view = (Img { w: 10, h: 10, rgb: vec![0; 300] }, vec![]);
        let (pages, _) = guide_pages(md, Path::new("."), &[("x.svg", &view)]);
        let texts: Vec<String> = pages.iter().flat_map(|p| p.ops.iter()).filter_map(|o| if let Op::Text { text, .. } = o { Some(text.clone()) } else { None }).collect();
        for want in ["Section", "a bullet", "1.", "Step", ": one", "two", "bold", "Intro"] {
            assert!(texts.iter().any(|t| t.contains(want)), "{want} missing: {texts:?}");
        }
    }

    #[test]
    fn long_addresses_wrap_and_bullets_stay_with_their_item() {
        let item = "- An article about something or other, with quite a long description to fill the line: https://example.com/a/very/long/path/that/goes/on/and/on/without/any/space/until/it/is/wider/than/the/page/itself/so/it/has/to/be/cut\n";
        let md = item.repeat(40);
        let (pages, _) = guide_pages(&md, Path::new("."), &[]);
        assert!(pages.len() >= 2);
        let mut bullets = 0;
        for p in &pages {
            let mut lines = Vec::new();
            for o in &p.ops {
                if let Op::Text { x, y, size, text, .. } = o {
                    assert!(x + report::text_w(text, *size) <= PAGE_W - M + 1.0, "too wide: {text}");
                    if text.contains("An article") {
                        lines.push(*y);
                    }
                }
            }
            for o in &p.ops {
                if let Op::Circle { cy, r, .. } = o {
                    if (*r - 0.7).abs() < 1e-6 {
                        bullets += 1;
                        assert!(lines.iter().any(|y| (y - 1.2 - cy).abs() < 0.01), "stray bullet at {cy}");
                    }
                }
            }
        }
        assert_eq!(bullets, 40);
    }

    #[test]
    fn labels_do_not_overlap() {
        let labels: Vec<Label> = (0..6).map(|i| Label { name: "x", at: (10.0, 100.0 + i as f32) }).collect();
        let rows = layout_labels(&labels, 400.0, 400.0, 20.0);
        let mut ys: Vec<f32> = rows.iter().map(|r| r.2).collect();
        ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert!(ys.windows(2).all(|w| w[1] - w[0] >= 19.99));
    }
}
