//! Image pipeline: flips, lens undistortion, frame stacking, display levels.

use crate::source::Frame;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ProcSettings {
    pub flip_h: bool,
    pub flip_v: bool,
    /// Remove isolated hot pixels.
    pub hot_pixels: bool,
    /// Radial distortion correction for wide lenses (negative = barrel).
    pub undistort_k1: f32,
    /// Running average over roughly this many frames (1 = off).
    pub stack: u32,
    pub grayscale: bool,
    pub auto_stretch: bool,
    /// Logarithmic display: faint and bright features visible together.
    pub log_display: bool,
    pub brightness: f32,
    pub contrast: f32,
    pub gamma: f32,
    pub invert: bool,
    pub false_color: bool,
}

impl Default for ProcSettings {
    fn default() -> Self {
        ProcSettings {
            flip_h: false,
            flip_v: false,
            hot_pixels: true,
            undistort_k1: 0.0,
            stack: 1,
            grayscale: false,
            auto_stretch: false,
            log_display: true,
            brightness: 0.0,
            contrast: 1.0,
            gamma: 1.0,
            invert: false,
            false_color: false,
        }
    }
}

pub struct Processed {
    pub w: usize,
    pub h: usize,
    /// Display image, RGB.
    pub rgb: Vec<u8>,
    /// Geometry-corrected, stacked luminance (before cosmetic levels) for analysis.
    pub gray: Vec<u8>,
    /// Same geometry, RGB, before levels (for raw snapshots).
    pub raw_rgb: Vec<u8>,
}

#[derive(Default)]
pub struct Processor {
    acc: Vec<f32>,
    acc_dims: (usize, usize, usize),
    acc_n: u32,
    map: Option<((usize, usize, i32), Vec<(f32, f32)>)>,
}

impl Processor {
    pub fn reset_stack(&mut self) {
        self.acc_n = 0;
    }

    pub fn process(&mut self, f: &Frame, s: &ProcSettings) -> Processed {
        let (w, h, ch) = (f.w, f.h, f.channels);
        // 1. to float with flips
        let mut img = vec![0f32; w * h * ch];
        for y in 0..h {
            let sy = if s.flip_v { h - 1 - y } else { y };
            for x in 0..w {
                let sx = if s.flip_h { w - 1 - x } else { x };
                let si = (sy * w + sx) * ch;
                let di = (y * w + x) * ch;
                for k in 0..ch {
                    img[di + k] = f.data[si + k] as f32;
                }
            }
        }
        // 1b. hot pixels: a pixel far brighter than all 8 neighbours
        if s.hot_pixels {
            remove_hot_pixels(&mut img, w, h, ch);
        }
        // 2. undistort
        if s.undistort_k1.abs() > 1e-4 {
            img = self.undistort(&img, w, h, ch, s.undistort_k1);
        }
        // 3. stacking (exponential running mean)
        if s.stack > 1 {
            if self.acc_dims != (w, h, ch) || self.acc.len() != img.len() {
                self.acc_dims = (w, h, ch);
                self.acc_n = 0;
            }
            if self.acc_n == 0 {
                self.acc = img.clone();
            } else {
                let a = 1.0 / (self.acc_n.min(s.stack) as f32 + 1.0);
                for (p, v) in self.acc.iter_mut().zip(img.iter()) {
                    *p += (v - *p) * a;
                }
            }
            self.acc_n += 1;
            img.copy_from_slice(&self.acc);
        } else {
            self.acc_n = 0;
        }
        // 4. luminance + raw RGB
        let mut gray = vec![0u8; w * h];
        let mut raw_rgb = vec![0u8; w * h * 3];
        for i in 0..w * h {
            let (r, g, b) = if ch == 3 {
                (img[i * 3], img[i * 3 + 1], img[i * 3 + 2])
            } else {
                (img[i], img[i], img[i])
            };
            let l = 0.299 * r + 0.587 * g + 0.114 * b;
            gray[i] = l.clamp(0.0, 255.0) as u8;
            raw_rgb[i * 3] = r.clamp(0.0, 255.0) as u8;
            raw_rgb[i * 3 + 1] = g.clamp(0.0, 255.0) as u8;
            raw_rgb[i * 3 + 2] = b.clamp(0.0, 255.0) as u8;
        }
        // 5. display levels via a 256-entry LUT
        let (mut lo, mut hi) = (0.0f32, 255.0f32);
        if s.auto_stretch {
            let mut hist = [0u32; 256];
            for &g in &gray {
                hist[g as usize] += 1;
            }
            let n = (w * h) as u32;
            let (plo, phi) = (n / 200, n - n / 200);
            let mut acc = 0;
            let mut found_lo = false;
            for (i, c) in hist.iter().enumerate() {
                acc += c;
                if !found_lo && acc >= plo {
                    lo = i as f32;
                    found_lo = true;
                }
                if acc >= phi {
                    hi = (i as f32).max(lo + 8.0);
                    break;
                }
            }
        }
        let mut lut = [0u8; 256];
        for (i, e) in lut.iter_mut().enumerate() {
            let mut v = ((i as f32 - lo) / (hi - lo)).clamp(0.0, 1.0);
            if s.log_display {
                const K: f32 = 40.0;
                v = (1.0 + K * v).ln() / (1.0 + K).ln();
            }
            v = ((v - 0.5) * s.contrast + 0.5 + s.brightness).clamp(0.0, 1.0);
            v = v.powf(1.0 / s.gamma.max(0.05));
            if s.invert {
                v = 1.0 - v;
            }
            *e = (v * 255.0).round() as u8;
        }
        let mut rgb = vec![0u8; w * h * 3];
        if s.false_color {
            for i in 0..w * h {
                let c = turbo(lut[gray[i] as usize]);
                rgb[i * 3..i * 3 + 3].copy_from_slice(&c);
            }
        } else if s.grayscale || ch == 1 {
            for i in 0..w * h {
                let v = lut[gray[i] as usize];
                rgb[i * 3..i * 3 + 3].copy_from_slice(&[v, v, v]);
            }
        } else {
            for i in 0..w * h * 3 {
                rgb[i] = lut[raw_rgb[i] as usize];
            }
        }
        Processed { w, h, rgb, gray, raw_rgb }
    }

    fn undistort(&mut self, img: &[f32], w: usize, h: usize, ch: usize, k1: f32) -> Vec<f32> {
        let key = (w, h, (k1 * 10000.0) as i32);
        if self.map.as_ref().map(|(k, _)| *k != key).unwrap_or(true) {
            let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
            let norm = (cx * cx + cy * cy).sqrt();
            let mut m = Vec::with_capacity(w * h);
            for y in 0..h {
                for x in 0..w {
                    let (dx, dy) = ((x as f32 - cx) / norm, (y as f32 - cy) / norm);
                    let r2 = dx * dx + dy * dy;
                    let f = 1.0 + k1 * r2;
                    m.push((cx + dx * f * norm, cy + dy * f * norm));
                }
            }
            self.map = Some((key, m));
        }
        let map = &self.map.as_ref().unwrap().1;
        let mut out = vec![0f32; w * h * ch];
        for (i, &(sx, sy)) in map.iter().enumerate() {
            if sx < 0.0 || sy < 0.0 || sx > (w - 1) as f32 || sy > (h - 1) as f32 {
                continue;
            }
            let (x0, y0) = (sx as usize, sy as usize);
            let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
            let (fx, fy) = (sx - x0 as f32, sy - y0 as f32);
            for k in 0..ch {
                let p = |x: usize, y: usize| img[(y * w + x) * ch + k];
                out[i * ch + k] = p(x0, y0) * (1.0 - fx) * (1.0 - fy)
                    + p(x1, y0) * fx * (1.0 - fy)
                    + p(x0, y1) * (1.0 - fx) * fy
                    + p(x1, y1) * fx * fy;
            }
        }
        out
    }
}

fn remove_hot_pixels(img: &mut [f32], w: usize, h: usize, ch: usize) {
    let src = img.to_vec();
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            for k in 0..ch {
                let i = (y * w + x) * ch + k;
                let v = src[i];
                let mut m = 0f32;
                for (dx, dy) in [(-1i32, -1i32), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
                    let j = (((y as i32 + dy) as usize) * w + (x as i32 + dx) as usize) * ch + k;
                    m = m.max(src[j]);
                }
                if v > m + 25.0 {
                    img[i] = m;
                }
            }
        }
    }
}

/// Compact approximation of the "turbo" colormap.
fn turbo(v: u8) -> [u8; 3] {
    let x = v as f32 / 255.0;
    let r = 34.61 + x * (1172.33 - x * (10793.56 - x * (33300.12 - x * (38394.49 - x * 14825.05))));
    let g = 23.31 + x * (557.33 + x * (1225.33 - x * (3574.96 - x * (1073.77 + x * 707.56))));
    let b = 27.2 + x * (3211.1 - x * (15327.97 - x * (27814.0 - x * (22569.18 - x * 6838.66))));
    [r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8]
}
