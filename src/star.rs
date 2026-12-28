//! Star test, the measuring part: find defocused stars in a camera frame,
//! fit each one's outer edge and the secondary's shadow, and turn that into
//! two readings a screw can be judged by.
//!
//! * Centre star (primary): how far the shadow's centre is from the star's
//!   centre, in percent of the star's radius. Coma does this.
//! * Corner stars (secondary): how each star is stretched, as a direction and
//!   a percentage. Over the field the stretch S at position H (complex, from
//!   the frame centre) is a·H² + b·H + c. An aligned RC has only the
//!   symmetric a·H² part; a tilted mirror adds b·H, which makes opposite
//!   corners differ by 2·b·H. The reading is 2·b at the corners.
//!
//! Everything here is pure arithmetic on pixels, so it is tested without a
//! camera or a sky.

use crate::guided::V2;
use std::time::Instant;

/// One exposure, 16-bit, as the sensor delivered it.
#[derive(Clone, Debug)]
pub struct Raw {
    pub w: usize,
    pub h: usize,
    /// Where this crop starts on the full sensor, in binned pixels.
    pub x0: usize,
    pub y0: usize,
    /// The full sensor at this binning.
    pub full_w: usize,
    pub full_h: usize,
    pub bin: usize,
    pub max: u16,
    pub data: Vec<u16>,
    /// When the exposure started.
    pub t0: Instant,
}

/// A measured defocused star. Positions are in the raw frame's own pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Donut {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    /// The secondary's shadow.
    pub hx: f32,
    pub hy: f32,
    pub hr: f32,
    /// Stretch: percent (long radius minus short, over the mean) times the
    /// unit vector of twice the long axis' angle.
    pub stretch: V2,
    /// The same for the shadow's outline.
    pub hole_stretch: V2,
    /// Share of directions in which the edges were found.
    pub coverage: f32,
    /// Ring brightness over the background noise.
    pub snr: f32,
    /// Brightest smoothed pixel (raw units) and whether pixels are clipped.
    pub peak: f32,
    pub clipped: bool,
}

impl Donut {
    /// The outlines as fitted: radius towards angle `t` (star, shadow).
    pub fn edge(&self, t: f32) -> f32 {
        self.r * (1.0 + (self.stretch.0 * (2.0 * t).cos() + self.stretch.1 * (2.0 * t).sin()) / 200.0)
    }
    pub fn hole_edge(&self, t: f32) -> f32 {
        self.hr * (1.0 + (self.hole_stretch.0 * (2.0 * t).cos() + self.hole_stretch.1 * (2.0 * t).sin()) / 200.0)
    }
    /// Shadow offset in percent of the star's radius.
    pub fn offset_pct(&self) -> V2 {
        if self.r <= 0.0 {
            return (0.0, 0.0);
        }
        ((self.hx - self.x) / self.r * 100.0, (self.hy - self.y) / self.r * 100.0)
    }
}

pub fn mag(v: V2) -> f32 {
    v.0.hypot(v.1)
}

/// Median and noise (from the median absolute deviation) of a sample of pixels.
pub fn background(data: &[u16]) -> (f32, f32) {
    if data.is_empty() {
        return (0.0, 1.0);
    }
    let step = (data.len() / 60_000).max(1);
    // an odd step avoids sampling only one column of the sensor
    let step = if step > 1 { step | 1 } else { 1 };
    let mut v: Vec<u16> = data.iter().step_by(step).copied().collect();
    let k = v.len() / 2;
    let med = *v.select_nth_unstable(k).1 as f32;
    let mut d: Vec<f32> = v.iter().map(|&x| (x as f32 - med).abs()).collect();
    let mad = *d.select_nth_unstable_by(k, |a, b| a.partial_cmp(b).unwrap()).1;
    (med, (mad * 1.4826).max(0.5))
}

/// Box-average by `k`, subtracting `bg`.
fn shrink(raw: &Raw, k: usize, bg: f32) -> (Vec<f32>, usize, usize) {
    let (w, h) = (raw.w / k, raw.h / k);
    let mut out = vec![0f32; w * h];
    let norm = 1.0 / (k * k) as f32;
    for y in 0..h {
        for sy in y * k..(y + 1) * k {
            let row = &raw.data[sy * raw.w..sy * raw.w + w * k];
            for (o, px) in out[y * w..(y + 1) * w].iter_mut().zip(row.chunks_exact(k)) {
                *o += px.iter().map(|&v| v as u32).sum::<u32>() as f32;
            }
        }
    }
    for v in &mut out {
        *v = *v * norm - bg;
    }
    (out, w, h)
}

/// Something bright: centre, rough radius and summed light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blob {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub flux: f32,
}

/// A blob reaches as far as any light above the noise. Around a bright star
/// that includes the glow and the spikes: a ring of 50 px once passed for one
/// of 245 px. This finds the star proper, from its bright part alone.
pub fn tighten(raw: &Raw, b: Blob) -> Blob {
    let half = b.r * 1.1 + 2.0;
    let (x0, y0) = ((b.x - half).max(0.0) as usize, (b.y - half).max(0.0) as usize);
    let (x1, y1) = (((b.x + half).max(0.0) as usize + 1).min(raw.w), ((b.y + half).max(0.0) as usize + 1).min(raw.h));
    // blocks: a hot pixel must not count as the star
    let k = ((b.r / 20.0).round() as usize).clamp(1, 12);
    let (bg, _) = background(&raw.data);
    let mut cells: Vec<(f32, f32, f32)> = Vec::new();
    for y in (y0..y1.saturating_sub(k - 1)).step_by(k) {
        for x in (x0..x1.saturating_sub(k - 1)).step_by(k) {
            let sum: f32 = (0..k).map(|j| raw.data[(y + j) * raw.w + x..][..k].iter().map(|&v| v as f32).sum::<f32>()).sum();
            let c = (k as f32 - 1.0) / 2.0;
            cells.push((x as f32 + c, y as f32 + c, sum / (k * k) as f32 - bg));
        }
    }
    let top = cells.iter().map(|c| c.2).fold(0.0, f32::max);
    cells.retain(|c| c.2 >= 0.3 * top);
    if top <= 0.0 || cells.len() < 6 {
        return b;
    }
    let n = cells.len() as f32;
    let (x, y) = (cells.iter().map(|c| c.0).sum::<f32>() / n, cells.iter().map(|c| c.1).sum::<f32>() / n);
    let rms = (cells.iter().map(|c| (c.0 - x).powi(2) + (c.1 - y).powi(2)).sum::<f32>() / n).sqrt();
    // an even ring with a hole of 0.47 has its edge at 1.28 times this
    let r = 1.28 * rms;
    if r < 0.75 * b.r { Blob { x, y, r: r.max(1.0), ..b } } else { b }
}

/// Find stars, sharp or defocused, brightest first. `expect_r` is the radius
/// (px) a star is likely to have; it sets how coarsely to look.
pub fn find_stars(raw: &Raw, expect_r: f32, max: usize) -> Vec<Blob> {
    let k = ((expect_r / 5.0).round() as usize).clamp(1, 12);
    let (bg, noise) = background(&raw.data);
    let (img, w, h) = shrink(raw, k, bg);
    if w < 5 || h < 5 {
        return Vec::new();
    }
    // 3x3 mean, then a threshold on what is left of the noise
    let mut sm = vec![0f32; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            let mut s = 0.0;
            for j in [i - w, i, i + w] {
                s += img[j - 1] + img[j] + img[j + 1];
            }
            sm[i] = s / 9.0;
        }
    }
    // measured on the smoothed picture, as real noise is not all independent
    let mut d: Vec<f32> = sm.iter().step_by((sm.len() / 40_000).max(1) | 1).map(|v| v.abs()).collect();
    let mid = d.len() / 2;
    let spread = *d.select_nth_unstable_by(mid, |a, b| a.partial_cmp(b).unwrap()).1 * 1.4826;
    let cut = 6.0 * spread.max(noise / (3 * k) as f32).max(0.3);
    let mut seen = vec![false; w * h];
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for i0 in 0..w * h {
        if seen[i0] || sm[i0] < cut {
            continue;
        }
        // a ring's faint side may dip below the cut, so join over small gaps
        seen[i0] = true;
        stack.push(i0);
        let (mut n, mut sum) = (0usize, 0f64);
        let (mut x0, mut x1, mut y0, mut y1) = (w, 0, h, 0);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            n += 1;
            sum += sm[i] as f64;
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
            for yy in y.saturating_sub(2)..(y + 3).min(h) {
                for xx in x.saturating_sub(2)..(x + 3).min(w) {
                    let j = yy * w + xx;
                    if !seen[j] && sm[j] >= cut {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        if n < 3 {
            continue;
        }
        let (bw, bh) = ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
        // long thin things are trails and reflections
        if bw.max(bh) > 2.6 * bw.min(bh) {
            continue;
        }
        let kf = k as f32;
        out.push(Blob {
            x: (x0 as f32 + bw / 2.0) * kf - 0.5,
            y: (y0 as f32 + bh / 2.0) * kf - 0.5,
            // the 3x3 mean widens a blob by about a pixel on each side
            r: ((bw + bh) / 4.0 - 0.75).max(0.5) * kf,
            flux: (sum as f32) * kf * kf,
        });
    }
    out.sort_by(|a, b| b.flux.partial_cmp(&a.flux).unwrap());
    out.truncate(max);
    out
}

/// Least squares for the 5 harmonic terms r(θ) = c0 + c1 cosθ + c2 sinθ +
/// c3 cos2θ + c4 sin2θ, dropping outliers (spider vanes, neighbours).
fn harmonics(pts: &[(f32, f32)]) -> Option<([f32; 5], usize)> {
    let mut keep: Vec<(f32, f32)> = pts.to_vec();
    let mut c = [0f32; 5];
    for pass in 0..4 {
        if keep.len() < 16 {
            return None;
        }
        let mut a = [[0f64; 6]; 5];
        for &(t, r) in &keep {
            let b = basis(t);
            for i in 0..5 {
                for j in 0..5 {
                    a[i][j] += b[i] as f64 * b[j] as f64;
                }
                a[i][5] += b[i] as f64 * r as f64;
            }
        }
        c = solve5(a)?;
        if pass == 3 {
            break;
        }
        let res = |&(t, r): &(f32, f32)| (r - eval(&c, t)).abs();
        let mut d: Vec<f32> = keep.iter().map(res).collect();
        let k = d.len() / 2;
        let med = *d.select_nth_unstable_by(k, |a, b| a.partial_cmp(b).unwrap()).1;
        let lim = (3.5 * 1.4826 * med).max(0.25);
        keep = pts.iter().copied().filter(|p| res(p) <= lim).collect();
    }
    Some((c, keep.len()))
}

fn basis(t: f32) -> [f32; 5] {
    [1.0, t.cos(), t.sin(), (2.0 * t).cos(), (2.0 * t).sin()]
}

fn eval(c: &[f32; 5], t: f32) -> f32 {
    basis(t).iter().zip(c).map(|(b, c)| b * c).sum()
}

fn solve5(mut a: [[f64; 6]; 5]) -> Option<[f32; 5]> {
    for i in 0..5 {
        let p = (i..5).max_by(|&x, &y| a[x][i].abs().partial_cmp(&a[y][i].abs()).unwrap())?;
        a.swap(i, p);
        if a[i][i].abs() < 1e-9 {
            return None;
        }
        for r in 0..5 {
            if r != i {
                let f = a[r][i] / a[i][i];
                for k in i..6 {
                    a[r][k] -= f * a[i][k];
                }
            }
        }
    }
    let mut o = [0f32; 5];
    for i in 0..5 {
        o[i] = (a[i][5] / a[i][i]) as f32;
    }
    Some(o)
}

/// Frames of one star laid on top of each other, each shifted so the star
/// stays put. Unsteady air averages out; what the mirrors do stays.
#[derive(Clone, Default)]
pub struct Stack {
    half: usize,
    pub frames: u32,
    data: Vec<f32>,
    max: u16,
    clipped: u32,
}

impl Stack {
    /// Add a frame whose star is near (x, y) with radius `r`. With `keep`,
    /// older frames fade once there are that many (for a live picture).
    pub fn add(&mut self, raw: &Raw, x: f32, y: f32, r: f32, keep: u32) {
        let half = ((r * 2.4) as usize).clamp(24, 700);
        if self.frames == 0 || half * 4 < self.half * 3 || half * 3 > self.half * 4 {
            *self = Stack { half, frames: 0, data: vec![0.0; (2 * half + 1) * (2 * half + 1)], max: raw.max, clipped: 0 };
        }
        let (bg, noise) = background(&raw.data);
        let (cx, cy) = centroid(raw, x, y, r, bg + 5.0 * noise);
        let (cx, cy) = (cx.round() as isize, cy.round() as isize);
        let w = 1.0 / (self.frames + 1).min(keep.max(1)) as f32;
        let n = 2 * self.half + 1;
        let clip = (raw.max as f32 * 0.97) as u16;
        let mut full = 0;
        for j in 0..n {
            let sy = cy + j as isize - self.half as isize;
            for i in 0..n {
                let sx = cx + i as isize - self.half as isize;
                let v = if sx >= 0 && sy >= 0 && (sx as usize) < raw.w && (sy as usize) < raw.h {
                    let v = raw.data[sy as usize * raw.w + sx as usize];
                    full += (v >= clip) as u32;
                    v as f32
                } else {
                    bg
                };
                let d = &mut self.data[j * n + i];
                *d += (v - *d) * w;
            }
        }
        self.clipped += (full > 4) as u32;
        self.frames += 1;
    }

    /// The averaged picture, star in the middle. `like` is one of its frames.
    pub fn picture(&self, like: &Raw) -> Raw {
        let n = 2 * self.half + 1;
        Raw { w: n, h: n, x0: 0, y0: 0, full_w: n, full_h: n, bin: like.bin, max: self.max, data: self.data.iter().map(|v| v.round().clamp(0.0, 65535.0) as u16).collect(), t0: like.t0 }
    }

    pub fn measure(&self, like: &Raw, r: f32) -> Option<Donut> {
        if self.frames == 0 {
            return None;
        }
        let c = self.half as f32;
        measure(&self.picture(like), c, c, r).map(|d| Donut { clipped: self.clipped * 4 > self.frames, ..d })
    }
}

/// Centre of the light above `level` around (x, y).
fn centroid(raw: &Raw, x: f32, y: f32, r: f32, level: f32) -> V2 {
    let (mut cx, mut cy) = (x, y);
    for _ in 0..3 {
        let lim = 1.7 * r;
        let (x0, x1) = ((cx - lim).max(0.0) as usize, ((cx + lim) as usize + 1).min(raw.w));
        let (y0, y1) = ((cy - lim).max(0.0) as usize, ((cy + lim) as usize + 1).min(raw.h));
        let (mut s, mut sx, mut sy) = (0f64, 0f64, 0f64);
        for j in y0..y1 {
            for i in x0..x1 {
                let v = raw.data[j * raw.w + i] as f32 - level;
                if v > 0.0 && (i as f32 - cx).hypot(j as f32 - cy) < lim {
                    s += v as f64;
                    sx += v as f64 * i as f64;
                    sy += v as f64 * j as f64;
                }
            }
        }
        if s <= 0.0 {
            return (cx, cy);
        }
        (cx, cy) = ((sx / s) as f32, (sy / s) as f32);
    }
    (cx, cy)
}

const RAYS: usize = 120;

/// Measure the defocused star near (x, y), about `r0` in radius. The edges
/// are where the light along each ray falls to half of that ray's own ring
/// brightness, so a ring that is brighter on one side (coma does that) is not
/// mistaken for one that is bigger there.
pub fn measure(raw: &Raw, x: f32, y: f32, r0: f32) -> Option<Donut> {
    let (bg_all, noise) = background(&raw.data);
    let clip_at = raw.max as f32 * 0.97;
    let (mut cx, mut cy, mut r) = (x, y, r0.max(3.0));
    let mut out: Option<Donut> = None;
    for _ in 0..4 {
        let half = (r * 1.7 + 6.0).ceil();
        let (ix0, iy0) = ((cx - half).floor().max(0.0) as usize, (cy - half).floor().max(0.0) as usize);
        let (ix1, iy1) = (((cx + half) as usize + 2).min(raw.w), ((cy + half) as usize + 2).min(raw.h));
        if ix1 <= ix0 + 8 || iy1 <= iy0 + 8 {
            return None;
        }
        let (w, h) = (ix1 - ix0, iy1 - iy0);
        let mut img = vec![0f32; w * h];
        let mut clipped = 0usize;
        for j in 0..h {
            for i in 0..w {
                let v = raw.data[(iy0 + j) * raw.w + ix0 + i] as f32;
                clipped += (v >= clip_at) as usize;
                img[j * w + i] = v;
            }
        }
        // local sky: the frame's corners outside the star
        let mut sky: Vec<f32> = Vec::new();
        for j in (0..h).step_by(2) {
            for i in (0..w).step_by(2) {
                let d = ((ix0 + i) as f32 - cx).hypot((iy0 + j) as f32 - cy);
                if d > 1.4 * r + 3.0 {
                    sky.push(img[j * w + i]);
                }
            }
        }
        let bg = if sky.len() > 40 {
            let k = sky.len() * 2 / 5;
            *sky.select_nth_unstable_by(k, |a, b| a.partial_cmp(b).unwrap()).1
        } else {
            bg_all
        };
        for v in &mut img {
            *v -= bg;
        }
        let blur = ((r * 0.045).round() as usize).clamp(1, 4);
        box_blur(&mut img, w, h, blur);
        let at = |px: f32, py: f32| -> f32 {
            let (fx, fy) = (px - ix0 as f32, py - iy0 as f32);
            if fx < 0.0 || fy < 0.0 || fx >= (w - 1) as f32 || fy >= (h - 1) as f32 {
                return f32::NAN;
            }
            let (i, j) = (fx as usize, fy as usize);
            let (u, v) = (fx - i as f32, fy - j as f32);
            let a = img[j * w + i] * (1.0 - u) + img[j * w + i + 1] * u;
            let b = img[(j + 1) * w + i] * (1.0 - u) + img[(j + 1) * w + i + 1] * u;
            a * (1.0 - v) + b * v
        };
        let step = (r / 80.0).clamp(0.2, 1.0);
        let n = ((r * 1.6 + 4.0) / step) as usize;
        let mut prof = vec![0f32; n];
        let (mut outer, mut inner) = (Vec::with_capacity(RAYS), Vec::with_capacity(RAYS));
        let mut tops = Vec::with_capacity(RAYS);
        for a in 0..RAYS {
            let t = a as f32 / RAYS as f32 * std::f32::consts::TAU;
            let (s, c) = t.sin_cos();
            for (i, p) in prof.iter_mut().enumerate() {
                *p = at(cx + c * i as f32 * step, cy + s * i as f32 * step);
            }
            if prof.iter().take((1.25 * r / step) as usize).any(|v| v.is_nan()) {
                continue; // off the edge of the picture
            }
            // the ring's own level on this ray: high, but not the one brightest pixel
            let (lo, hi) = ((0.3 * r / step) as usize, ((1.25 * r / step) as usize).min(n));
            let mut seg: Vec<f32> = prof[lo..hi].to_vec();
            let k = seg.len() * 4 / 5;
            let top = *seg.select_nth_unstable_by(k, |a, b| a.partial_cmp(b).unwrap()).1;
            if top < 3.0 * noise / blur as f32 {
                continue;
            }
            tops.push(top);
            let half = 0.5 * top;
            // outwards from the ring, and inwards from it
            let Some(start) = (lo..hi).filter(|&i| prof[i] >= top).min_by_key(|&i| ((i as f32 * step - 0.75 * r).abs() * 100.0) as i32) else { continue };
            if let Some(i) = (start..n - 1).find(|&i| prof[i + 1] < half) {
                let f = (prof[i] - half) / (prof[i] - prof[i + 1]).max(1e-6);
                outer.push((t, (i as f32 + f) * step));
            }
            if let Some(i) = (1..=start).rev().find(|&i| prof[i - 1] < half) {
                let f = (prof[i] - half) / (prof[i] - prof[i - 1]).max(1e-6);
                inner.push((t, (i as f32 - f) * step));
            }
        }
        let (o, no) = harmonics(&outer)?;
        let (i, ni) = harmonics(&inner)?;
        if o[0] < 2.0 || i[0] < 0.1 * o[0] || i[0] > 0.9 * o[0] {
            return None;
        }
        tops.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let ring = tops[tops.len() / 2];
        let d = Donut {
            x: cx + o[1],
            y: cy + o[2],
            r: o[0],
            hx: cx + i[1],
            hy: cy + i[2],
            hr: i[0],
            stretch: (200.0 * o[3] / o[0], 200.0 * o[4] / o[0]),
            hole_stretch: (200.0 * i[3] / i[0], 200.0 * i[4] / i[0]),
            coverage: no.min(ni) as f32 / RAYS as f32,
            snr: ring / noise,
            peak: tops[tops.len() * 9 / 10] + bg,
            clipped: clipped > 4,
        };
        let moved = (d.x - cx).hypot(d.y - cy) + (d.r - r).abs();
        cx = d.x;
        cy = d.y;
        r = d.r;
        out = Some(d);
        if moved < 0.02 {
            break;
        }
    }
    out.filter(|d| d.coverage >= 0.55)
}

fn box_blur(img: &mut [f32], w: usize, h: usize, rad: usize) {
    let mut tmp = vec![0f32; w.max(h)];
    let norm = 1.0 / (2 * rad + 1) as f32;
    let mut line = |get: &dyn Fn(usize) -> usize, n: usize, img: &mut [f32]| {
        let v = |img: &[f32], i: isize| img[get(i.clamp(0, n as isize - 1) as usize)];
        let mut s: f32 = (-(rad as isize)..=rad as isize).map(|i| v(img, i)).sum();
        for (i, t) in tmp.iter_mut().enumerate().take(n) {
            *t = s * norm;
            s += v(img, i as isize + rad as isize + 1) - v(img, i as isize - rad as isize);
        }
        for i in 0..n {
            img[get(i)] = tmp[i];
        }
    };
    for y in 0..h {
        line(&|i| y * w + i, w, img);
    }
    for x in 0..w {
        line(&|i| i * w + x, h, img);
    }
}

/// Mean of repeated readings and how sure it is (standard error).
pub fn average(v: &[V2]) -> Option<(V2, f32)> {
    if v.is_empty() {
        return None;
    }
    let med = |f: fn(&V2) -> f32| {
        let mut x: Vec<f32> = v.iter().map(f).collect();
        x.sort_by(|a, b| a.partial_cmp(b).unwrap());
        x[x.len() / 2]
    };
    let m = (med(|p| p.0), med(|p| p.1));
    let mut d: Vec<f32> = v.iter().map(|p| mag((p.0 - m.0, p.1 - m.1))).collect();
    d.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let lim = (3.0 * d[d.len() / 2]).max(0.3);
    let good: Vec<&V2> = v.iter().filter(|p| mag((p.0 - m.0, p.1 - m.1)) <= lim).collect();
    let n = good.len() as f32;
    let mean = (good.iter().map(|p| p.0).sum::<f32>() / n, good.iter().map(|p| p.1).sum::<f32>() / n);
    if good.len() < 2 {
        return Some((mean, f32::INFINITY));
    }
    let var = good.iter().map(|p| (p.0 - mean.0).powi(2) + (p.1 - mean.1).powi(2)).sum::<f32>() / (n - 1.0);
    Some((mean, (var / n).sqrt()))
}

// ---------------------------------------------------------------------------
// Corners
// ---------------------------------------------------------------------------
type C = (f64, f64);
fn mul(a: C, b: C) -> C {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}
fn conj(a: C) -> C {
    (a.0, -a.1)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Field {
    /// Difference in stretch between opposite corners (percent), as a vector.
    pub tilt: V2,
    /// The symmetric part at the corners (percent): normal for an RC.
    pub natural: f32,
    pub stars: usize,
    /// How well the stars agree with the fit (percent, rms).
    pub rms: f32,
}

/// Field position with the corners at length 1.
pub fn field_pos(x: f32, y: f32, full_w: usize, full_h: usize) -> V2 {
    let k = 2.0 / (full_w as f32).hypot(full_h as f32);
    ((x - full_w as f32 / 2.0) * k, (y - full_h as f32 / 2.0) * k)
}

/// Fit S(H) = a·H² + b·H + c to stars (field position, stretch). Needs
/// stars in at least three corners, else the answer means nothing.
pub fn fit_field(stars: &[(V2, V2)]) -> Result<Field, String> {
    let mut quad = [0; 4];
    for (h, _) in stars {
        if mag(*h) > 0.4 {
            quad[(h.0 > 0.0) as usize + 2 * (h.1 > 0.0) as usize] += 1;
        }
    }
    let empty = quad.iter().filter(|&&n| n == 0).count();
    if stars.len() < 6 || empty > 1 || (empty == 1 && stars.len() < 10) {
        return Err(format!(
            "Only {} usable stars{}. Try a longer exposure or a field with more stars.",
            stars.len(),
            if empty > 0 { format!(", and none in {empty} of the 4 corners") } else { String::new() }
        ));
    }
    let mut keep: Vec<(V2, V2)> = stars.to_vec();
    let mut x = [(0.0, 0.0); 3];
    let mut rms = 0.0;
    for pass in 0..3 {
        // normal equations, complex 3x3
        let mut m = [[(0f64, 0f64); 4]; 3];
        for (h, s) in &keep {
            let h: C = (h.0 as f64, h.1 as f64);
            let row = [mul(h, h), h, (1.0, 0.0)];
            for i in 0..3 {
                for j in 0..3 {
                    let v = mul(conj(row[i]), row[j]);
                    m[i][j].0 += v.0;
                    m[i][j].1 += v.1;
                }
                let v = mul(conj(row[i]), (s.0 as f64, s.1 as f64));
                m[i][3].0 += v.0;
                m[i][3].1 += v.1;
            }
        }
        for i in 0..3 {
            let d = m[i][i].0 * m[i][i].0 + m[i][i].1 * m[i][i].1;
            if d < 1e-9 {
                return Err("The stars are too close together to judge the corners.".into());
            }
            let inv = (m[i][i].0 / d, -m[i][i].1 / d);
            for k in i..4 {
                m[i][k] = mul(m[i][k], inv);
            }
            for r in 0..3 {
                if r != i {
                    let f = m[r][i];
                    for k in i..4 {
                        let v = mul(f, m[i][k]);
                        m[r][k].0 -= v.0;
                        m[r][k].1 -= v.1;
                    }
                }
            }
        }
        x = [m[0][3], m[1][3], m[2][3]];
        let res = |h: &V2, s: &V2| {
            let h: C = (h.0 as f64, h.1 as f64);
            let (p, q) = (mul(mul(h, h), x[0]), mul(h, x[1]));
            (p.0 + q.0 + x[2].0 - s.0 as f64).hypot(p.1 + q.1 + x[2].1 - s.1 as f64)
        };
        rms = (keep.iter().map(|(h, s)| res(h, s).powi(2)).sum::<f64>() / keep.len() as f64).sqrt();
        if pass < 2 {
            let mut d: Vec<f64> = stars.iter().map(|(h, s)| res(h, s)).collect();
            d.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let lim = (3.5 * d[d.len() / 2]).max(1.5);
            let next: Vec<(V2, V2)> = stars.iter().copied().filter(|(h, s)| res(h, s) <= lim).collect();
            if next.len() >= 6 {
                keep = next;
            }
        }
    }
    Ok(Field {
        tilt: (2.0 * x[1].0 as f32, 2.0 * x[1].1 as f32),
        natural: x[0].0.hypot(x[0].1) as f32,
        stars: keep.len(),
        rms: rms as f32,
    })
}

// ---------------------------------------------------------------------------
// Focus
// ---------------------------------------------------------------------------
/// Star radius grows in a straight line with distance from focus, so two
/// clearly defocused measurements on the same side give the focus position
/// and the px per focuser step.
pub fn focus_from(p1: f32, r1: f32, p2: f32, r2: f32) -> Option<(f32, f32)> {
    let k = (r2 - r1) / (p2 - p1);
    if !k.is_finite() || k.abs() < 1e-5 || (r2 - r1).abs() < 1.5 {
        return None;
    }
    Some((p1 - r1 / k, k))
}

// ---------------------------------------------------------------------------
// Stars to aim at
// ---------------------------------------------------------------------------
/// name, right ascension (hours), declination (degrees), J2000, magnitude
pub const BRIGHT: &[(&str, f64, f64, f32)] = &[
    ("Mirfak", 3.40540, 49.8610, 1.8),
    ("Algol", 3.13615, 40.9556, 2.1),
    ("Schedar", 0.67517, 56.5371, 2.2),
    ("Caph", 0.15348, 59.1484, 2.3),
    ("Mirach", 1.16231, 35.6197, 2.1),
    ("Alpheratz", 0.13987, 29.0892, 2.1),
    ("Hamal", 2.11966, 23.4613, 2.0),
    ("Elnath", 5.43821, 28.6061, 1.6),
    ("Alnilam", 5.60356, -1.2019, 1.7),
    ("Bellatrix", 5.41885, 6.3496, 1.6),
    ("Alhena", 6.62853, 16.3988, 1.9),
    ("Dubhe", 11.06199, 61.7508, 1.8),
    ("Merak", 11.03076, 56.3827, 2.3),
    ("Alioth", 12.90059, 55.9598, 1.8),
    ("Alkaid", 13.79225, 49.3131, 1.9),
    ("Kochab", 14.84503, 74.1556, 2.1),
    ("Regulus", 10.13940, 11.9672, 1.4),
    ("Denebola", 11.81740, 14.5712, 2.1),
    ("Alphecca", 15.57820, 26.7140, 2.2),
    ("Rasalhague", 17.58230, 12.5584, 2.1),
    ("Eltanin", 17.94343, 51.4887, 2.2),
    ("Deneb", 20.69053, 45.2803, 1.2),
    ("Sadr", 20.37047, 40.2567, 2.2),
    ("Alderamin", 21.30982, 62.5859, 2.5),
    ("Enif", 21.73645, 9.8750, 2.4),
    ("Markab", 23.07938, 15.2049, 2.5),
    ("Diphda", 0.72661, -17.9864, 2.0),
    ("Alphard", 9.45978, -8.6584, 2.0),
    ("Spica", 13.41986, -11.1616, 1.0),
    ("Nunki", 18.92110, -26.2971, 2.0),
    ("Fomalhaut", 22.96104, -29.6235, 1.2),
];

/// Altitude (degrees) of a sky position.
pub fn altitude(ra_h: f64, dec: f64, sidereal_h: f64, lat: f64) -> f64 {
    let ha = ((sidereal_h - ra_h) * 15.0).to_radians();
    let (d, l) = (dec.to_radians(), lat.to_radians());
    (d.sin() * l.sin() + d.cos() * l.cos() * ha.cos()).clamp(-1.0, 1.0).asin().to_degrees()
}

/// J2000 to the equinox of date (`years` since 2000). Good to a few
/// arcseconds away from the pole, plenty to land a star on the sensor.
pub fn precess(ra_h: f64, dec: f64, years: f64) -> (f64, f64) {
    let t = years / 100.0;
    let sec = |s: f64| (s / 3600.0).to_radians();
    let zeta = sec(2306.2181 * t + 0.30188 * t * t);
    let z = sec(2306.2181 * t + 1.09468 * t * t);
    let theta = sec(2004.3109 * t - 0.42665 * t * t);
    let (a, d) = ((ra_h * 15.0).to_radians(), dec.to_radians());
    let aa = d.cos() * (a + zeta).sin();
    let bb = theta.cos() * d.cos() * (a + zeta).cos() - theta.sin() * d.sin();
    let cc = theta.sin() * d.cos() * (a + zeta).cos() + theta.cos() * d.sin();
    ((aa.atan2(bb) + z).to_degrees().rem_euclid(360.0) / 15.0, cc.clamp(-1.0, 1.0).asin().to_degrees())
}

/// Bright stars well placed now, best first: high (steadier air), but not so
/// close to overhead that a mount has trouble following.
pub fn candidates(sidereal_h: f64, lat: f64) -> Vec<(&'static str, f64, f64, f32, f64)> {
    let mut v: Vec<_> = BRIGHT
        .iter()
        .map(|&(n, ra, dec, m)| (n, ra, dec, m, altitude(ra, dec, sidereal_h, lat)))
        .filter(|s| (35.0..=82.0).contains(&s.4))
        .collect();
    // Mirfak and Sadr sit in rich fields, which the corner step needs
    let score = |s: &(&str, f64, f64, f32, f64)| s.4 + if matches!(s.0, "Mirfak" | "Sadr" | "Deneb" | "Schedar" | "Caph") { 15.0 } else { 0.0 };
    v.sort_by(|a, b| score(b).partial_cmp(&score(a)).unwrap());
    v
}

/// Which filter to start with: red steadies the picture a little (longer
/// wavelengths shimmer less).
pub fn red_filter(names: &[String]) -> Option<usize> {
    let norm: Vec<String> = names.iter().map(|n| n.trim().to_lowercase()).collect();
    norm.iter().position(|n| n == "r" || n == "red").or_else(|| norm.iter().position(|n| n.starts_with("red") || n.ends_with(" red") || n.ends_with(" r")))
}

// ---------------------------------------------------------------------------
// Camera to sky
// ---------------------------------------------------------------------------
/// How the star moves on the sensor when the mount moves: px per arcsecond
/// east and north. Learned with two small moves, so camera angle, mirror
/// flips and focal length don't matter.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SkyMap {
    pub east: V2,
    pub north: V2,
}

impl SkyMap {
    pub fn learn(d_east: V2, east_as: f32, d_north: V2, north_as: f32) -> Result<SkyMap, String> {
        let m = SkyMap { east: (d_east.0 / east_as, d_east.1 / east_as), north: (d_north.0 / north_as, d_north.1 / north_as) };
        let (a, b) = (mag(m.east), mag(m.north));
        let sin = (m.east.0 * m.north.1 - m.east.1 * m.north.0).abs() / (a * b).max(1e-9);
        if a < 1e-3 || b < 1e-3 || sin < 0.8 || a.max(b) > 1.6 * a.min(b) {
            return Err("The star did not follow the mount's test moves as expected.".into());
        }
        Ok(m)
    }
    /// Mount move (arcsec east, north) that shifts the star by `d` px.
    pub fn move_for(&self, d: V2) -> V2 {
        let det = self.east.0 * self.north.1 - self.east.1 * self.north.0;
        ((d.0 * self.north.1 - d.1 * self.north.0) / det, (self.east.0 * d.1 - self.east.1 * d.0) / det)
    }
}

/// Exposure (s) that puts the ring's brightness at a third of the camera's
/// range, never clipping and never shorter than useful.
pub fn next_exposure(now_s: f64, peak: f32, bg: f32, max: f32, clipped: bool, min_s: f64, max_s: f64) -> f64 {
    let want = 0.33 * (max - bg).max(1.0);
    let k = if clipped { 0.25 } else { (want / (peak - bg).max(1.0)).clamp(0.1, 8.0) as f64 };
    let next = now_s * k as f64;
    if !clipped && (0.6..1.6).contains(&(next / now_s)) {
        return now_s.clamp(min_s, max_s);
    }
    next.clamp(min_s, max_s)
}

/// 8-bit picture for the screen, stretched so faint rings show.
pub fn stretch(raw: &Raw, x0: usize, y0: usize, w: usize, h: usize, k: usize) -> (usize, usize, Vec<u8>) {
    let (bg, noise) = background(&raw.data);
    let k = k.max(1);
    let (ow, oh) = (w / k, h / k);
    let mut v = vec![0f32; ow * oh];
    for y in 0..oh {
        for x in 0..ow {
            let mut s = 0u32;
            for j in 0..k {
                let i = (y0 + y * k + j) * raw.w + x0 + x * k;
                s += raw.data[i..i + k].iter().map(|&v| v as u32).sum::<u32>();
            }
            v[y * ow + x] = s as f32 / (k * k) as f32 - bg;
        }
    }
    let mut top: Vec<f32> = v.iter().step_by((v.len() / 50_000).max(1) | 1).copied().collect();
    let i = top.len().saturating_sub(1) * 995 / 1000;
    let hi = if top.is_empty() { 1.0 } else { *top.select_nth_unstable_by(i, |a, b| a.partial_cmp(b).unwrap()).1 }.max(12.0 * noise);
    let lo = -1.0 * noise;
    let rgb = v
        .iter()
        .flat_map(|&p| {
            let g = (((p - lo) / (hi * 1.15 - lo)).clamp(0.0, 1.0).powf(0.6) * 255.0) as u8;
            [g, g, g]
        })
        .collect();
    (ow, oh, rgb)
}
