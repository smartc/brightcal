//! The BrightCAL logo ("2b"): a mirror cell with three adjustment screws and
//! concentric collimation rings around an orange centre dot. One geometry,
//! drawn on screen, into the PDF report and rasterised for the app icon.
//! `assets/logo-2b.svg` is the same drawing.

use crate::report::Op;

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: [u8; 3],
    pub ring: [u8; 3],
    pub screw: [u8; 3],
    pub r1: [u8; 3],
    pub r2: [u8; 3],
    pub r3: [u8; 3],
    pub dot: [u8; 3],
}

pub const DAY: Palette = Palette {
    bg: [0x1b, 0x1e, 0x24],
    ring: [0x4d, 0xa3, 0xff],
    screw: [0xc9, 0xcc, 0xd2],
    r1: [0x6b, 0x70, 0x78],
    r2: [0xc9, 0xcc, 0xd2],
    r3: [0xc9, 0xcc, 0xd2],
    dot: [0xff, 0x9a, 0x1f],
};

/// All red, for a red display.
pub const RED: Palette = Palette {
    bg: [0x14, 0x0a, 0x0a],
    ring: [0xff, 0x3b, 0x30],
    screw: [0xb3, 0x26, 0x2b],
    r1: [0x5a, 0x13, 0x16],
    r2: [0x8a, 0x1d, 0x21],
    r3: [0xb3, 0x26, 0x2b],
    dot: [0xff, 0x3b, 0x30],
};

/// One shape in the 248×248 design: centre, radius, fill, stroke (colour, width).
pub struct Shape {
    pub c: (f32, f32),
    pub r: f32,
    pub fill: Option<[u8; 3]>,
    pub stroke: Option<([u8; 3], f32)>,
}

pub const VIEW: f32 = 248.0;

pub fn shapes(p: &Palette) -> Vec<Shape> {
    let c = (124.0, 124.0);
    let mut v = vec![Shape { c, r: 120.0, fill: Some(p.bg), stroke: Some((p.ring, 7.0)) }];
    for deg in [210.0f32, 330.0, 90.0] {
        let a = deg.to_radians();
        v.push(Shape { c: (124.0 + 95.0 * a.cos(), 124.0 + 95.0 * a.sin()), r: 15.0, fill: Some(p.screw), stroke: None });
    }
    v.push(Shape { c, r: 70.0, fill: None, stroke: Some((p.r1, 3.0)) });
    v.push(Shape { c, r: 48.0, fill: None, stroke: Some((p.r2, 4.0)) });
    v.push(Shape { c, r: 26.0, fill: None, stroke: Some((p.r3, 5.0)) });
    v.push(Shape { c, r: 7.0, fill: Some(p.dot), stroke: None });
    v
}

fn col(c: [u8; 3]) -> egui::Color32 {
    egui::Color32::from_rgb(c[0], c[1], c[2])
}

/// Draw the logo centred at `centre`, `size` points across.
pub fn paint(p: &egui::Painter, centre: egui::Pos2, size: f32, red: bool) {
    let k = size / VIEW;
    for s in shapes(if red { &RED } else { &DAY }) {
        let at = centre + egui::vec2((s.c.0 - 124.0) * k, (s.c.1 - 124.0) * k);
        if let Some(f) = s.fill {
            p.circle_filled(at, s.r * k, col(f));
        }
        if let Some((c, w)) = s.stroke {
            p.circle_stroke(at, s.r * k, egui::Stroke::new((w * k).max(0.6), col(c)));
        }
    }
}

/// Logo + "BrightCAL" wordmark ("CAL" in the accent colour).
pub fn wordmark(ui: &mut egui::Ui, size: f32) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
        paint(ui.painter(), r.center(), size, crate::theme::red());
        ui.add_space(size * 0.15);
        let t = if crate::theme::hosted() { crate::theme::text() } else { egui::Color32::from_rgb(0xe8, 0xea, 0xee) };
        let fs = size * 0.62;
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.label(egui::RichText::new("Bright").size(fs).strong().color(t));
        ui.label(egui::RichText::new("CAL").size(fs).strong().color(crate::theme::accent()));
    });
}

/// Report ops: the logo at (x, y) top-left, `size` mm across.
pub fn pdf_ops(x: f32, y: f32, size: f32) -> Vec<Op> {
    let k = size / VIEW;
    shapes(&DAY)
        .into_iter()
        .map(|s| Op::Circle { cx: x + s.c.0 * k, cy: y + s.c.1 * k, r: s.r * k, fill: s.fill, stroke: s.stroke.map(|(c, w)| (c, w * k)) })
        .collect()
}

/// RGBA pixels of the logo, `n`×`n` (anti-aliased), for the window icon.
pub fn rgba(n: usize, red: bool) -> Vec<u8> {
    let shapes = shapes(if red { &RED } else { &DAY });
    let k = n as f32 / VIEW;
    let mut out = vec![0u8; n * n * 4];
    const SS: usize = 4; // supersamples per axis
    for y in 0..n {
        for x in 0..n {
            let mut acc = [0f32; 4];
            for sy in 0..SS {
                for sx in 0..SS {
                    let px = (x as f32 + (sx as f32 + 0.5) / SS as f32) / k;
                    let py = (y as f32 + (sy as f32 + 0.5) / SS as f32) / k;
                    let mut c: Option<[u8; 3]> = None;
                    for s in &shapes {
                        let d = ((px - s.c.0).powi(2) + (py - s.c.1).powi(2)).sqrt();
                        if let Some(f) = s.fill {
                            if d <= s.r {
                                c = Some(f);
                            }
                        }
                        if let Some((sc, w)) = s.stroke {
                            if (d - s.r).abs() <= w / 2.0 {
                                c = Some(sc);
                            }
                        }
                    }
                    if let Some(c) = c {
                        for i in 0..3 {
                            acc[i] += c[i] as f32;
                        }
                        acc[3] += 255.0;
                    }
                }
            }
            let n2 = (SS * SS) as f32;
            let a = acc[3] / n2;
            let o = (y * n + x) * 4;
            if a > 0.0 {
                for i in 0..3 {
                    // colour averaged over covered samples (straight alpha)
                    out[o + i] = (acc[i] / (acc[3] / 255.0)).round().min(255.0) as u8;
                }
            }
            out[o + 3] = a.round() as u8;
        }
    }
    out
}

/// A Windows .ico (PNG entries) with the given sizes.
pub fn ico(sizes: &[usize]) -> Vec<u8> {
    let pngs: Vec<Vec<u8>> = sizes
        .iter()
        .map(|&n| {
            let mut buf = Vec::new();
            {
                let mut enc = png::Encoder::new(&mut buf, n as u32, n as u32);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                let mut w = enc.write_header().unwrap();
                w.write_image_data(&rgba(n, false)).unwrap();
            }
            buf
        })
        .collect();
    let mut out = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut off = 6 + 16 * sizes.len();
    for (n, p) in sizes.iter().zip(&pngs) {
        let b = if *n >= 256 { 0 } else { *n as u8 };
        out.extend([b, b, 0, 0, 1, 0, 32, 0]);
        out.extend((p.len() as u32).to_le_bytes());
        out.extend((off as u32).to_le_bytes());
        off += p.len();
    }
    for p in pngs {
        out.extend(p);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_matches_the_design() {
        let s = shapes(&DAY);
        // three screws: upper left, upper right, bottom
        let screws: Vec<(f32, f32)> = s.iter().filter(|x| x.r == 15.0).map(|x| x.c).collect();
        assert_eq!(screws.len(), 3);
        assert!((screws[0].0 - 41.7).abs() < 0.1 && (screws[0].1 - 76.5).abs() < 0.1);
        assert!((screws[1].0 - 206.3).abs() < 0.1 && (screws[1].1 - 76.5).abs() < 0.1);
        assert!((screws[2].0 - 124.0).abs() < 0.1 && (screws[2].1 - 219.0).abs() < 0.1);
        assert_eq!(s.last().unwrap().fill, Some([0xff, 0x9a, 0x1f]));
    }

    #[test]
    fn icon_raster_and_ico() {
        let px = rgba(248, false);
        assert_eq!(px.len(), 248 * 248 * 4);
        let c = (124 * 248 + 124) * 4; // centre: orange dot, opaque
        assert_eq!(&px[c..c + 4], &[0xff, 0x9a, 0x1f, 255]);
        assert_eq!(px[3], 0); // corner transparent
        let red = rgba(248, true);
        assert_eq!(&red[c..c + 3], &[0xff, 0x3b, 0x30]);
        let ico = ico(&[16, 32, 48, 256]);
        assert_eq!(&ico[0..6], &[0, 0, 1, 0, 4, 0]);
        assert_eq!(&ico[6 + 16 * 4 + 1..6 + 16 * 4 + 4], b"PNG");
    }
}
