//! Circle detection for collimation images.
//!
//! 1. Downscale, smooth, Sobel, non-maximum suppression -> thin edge list.
//! 2. Every edge pixel votes along its gradient line (both ways) for a centre.
//! 3. At the strongest centre, a radius histogram of edges whose gradient is
//!    radial picks the best radius.
//! 4. The candidate is refined at full resolution by casting rays, locating
//!    the edge with sub-pixel precision and fitting a circle with outlier
//!    rejection (spider vanes, clips, etc. are rejected as outliers).
//! 5. Edges belonging to the accepted circle are removed; repeat.
//!
//! Because each circle is fitted independently, small non-concentricities
//! (which is exactly what collimation is about) are measured precisely.

use serde::{Deserialize, Serialize};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Circle {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    #[serde(default)]
    pub coverage: f32,
    #[serde(default)]
    pub rms: f32,
}

impl Circle {
    pub fn new(x: f32, y: f32, r: f32) -> Self {
        Circle { x, y, r, coverage: 0.0, rms: 0.0 }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DetectSettings {
    pub enabled: bool,
    /// 0..1, higher finds weaker circles (and more false ones).
    pub sensitivity: f32,
    /// Radius limits as % of image height.
    pub min_r_pct: f32,
    pub max_r_pct: f32,
    pub max_circles: usize,
    /// Temporal smoothing 0..0.95.
    pub smoothing: f32,
    pub spot_enabled: bool,
    pub spot_search_pct: f32,
    pub spot_max_r_pct: f32,
    /// Ignore circles whose centre is further than this % of their radius from
    /// the overlay centre (0 = off). Rejects junk from threads and glare.
    pub max_offset_pct: f32,
}

impl Default for DetectSettings {
    fn default() -> Self {
        DetectSettings {
            enabled: true,
            sensitivity: 0.5,
            min_r_pct: 1.5,
            max_r_pct: 55.0,
            max_circles: 6,
            smoothing: 0.6,
            spot_enabled: true,
            spot_search_pct: 12.0,
            spot_max_r_pct: 2.5,
            max_offset_pct: 30.0,
        }
    }
}

/// Log-scale an 8-bit image so edge strength tracks contrast *ratio*, not
/// absolute brightness. Collimation views have a huge dynamic range (a bright
/// primary reflection next to a barely-lit focuser wall); without this the
/// faint outer edges are drowned out by the bright inner ones.
pub fn log_image(g: &[u8]) -> Vec<u8> {
    const K: f32 = 6.0;
    let norm = (1.0 + 255.0 / K).ln();
    let mut lut = [0u8; 256];
    for (i, e) in lut.iter_mut().enumerate() {
        *e = (255.0 * (1.0 + i as f32 / K).ln() / norm).round() as u8;
    }
    g.iter().map(|&v| lut[v as usize]).collect()
}

struct Edge {
    x: f32,
    y: f32,
    ux: f32,
    uy: f32,
}

/// Bilinear sample. Coordinates follow the display convention: pixel i spans
/// [i, i+1], so its centre is at i + 0.5.
fn sample(g: &[u8], w: usize, h: usize, x: f32, y: f32) -> f32 {
    let (x, y) = (x - 0.5, y - 0.5);
    if x < 0.0 || y < 0.0 || x >= (w - 1) as f32 || y >= (h - 1) as f32 {
        return f32::NAN;
    }
    let (x0, y0) = (x as usize, y as usize);
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let p = |xx: usize, yy: usize| g[yy * w + xx] as f32;
    p(x0, y0) * (1.0 - fx) * (1.0 - fy)
        + p(x0 + 1, y0) * fx * (1.0 - fy)
        + p(x0, y0 + 1) * (1.0 - fx) * fy
        + p(x0 + 1, y0 + 1) * fx * fy
}

/// Algebraic (Kåsa) circle fit. Returns (cx, cy, r).
fn fit_circle(pts: &[(f32, f32)]) -> Option<(f32, f32, f32)> {
    let n = pts.len() as f64;
    if n < 5.0 {
        return None;
    }
    let (mx, my) = pts.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0 as f64, a.1 + p.1 as f64));
    let (mx, my) = (mx / n, my / n);
    let (mut suu, mut svv, mut suv, mut suuu, mut svvv, mut suvv, mut svuu) = (0.0f64, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for p in pts {
        let (u, v) = (p.0 as f64 - mx, p.1 as f64 - my);
        suu += u * u;
        svv += v * v;
        suv += u * v;
        suuu += u * u * u;
        svvv += v * v * v;
        suvv += u * v * v;
        svuu += v * u * u;
    }
    let det = suu * svv - suv * suv;
    if det.abs() < 1e-9 {
        return None;
    }
    let b1 = 0.5 * (suuu + suvv);
    let b2 = 0.5 * (svvv + svuu);
    let uc = (b1 * svv - b2 * suv) / det;
    let vc = (suu * b2 - suv * b1) / det;
    let r = (uc * uc + vc * vc + (suu + svv) / n).sqrt();
    Some(((uc + mx) as f32, (vc + my) as f32, r as f32))
}

/// Refine a circle estimate on the full-resolution image.
/// `search` is the radial search half-width in pixels.
pub fn refine(g: &[u8], w: usize, h: usize, init: Circle, search: f32) -> Option<Circle> {
    let mut c = init;
    let n_rays = ((std::f32::consts::TAU * c.r / 3.0) as usize).clamp(48, 360);
    let mut polarity = 0.0f32;
    let mut coverage = 0.0;
    let mut rms = 0.0;
    for pass in 0..4 {
        let dr = if pass == 0 { search } else { (search / 3.0).max(3.0) };
        let mut pts: Vec<(f32, f32, f32)> = Vec::with_capacity(n_rays);
        let mut sum_pos = 0.0;
        let mut sum_neg = 0.0;
        for i in 0..n_rays {
            let a = i as f32 / n_rays as f32 * std::f32::consts::TAU;
            let (ca, sa) = (a.cos(), a.sin());
            let steps = ((2.0 * dr) / 0.5) as usize + 1;
            let d0 = (c.r - dr).max(1.0);
            // radial profile, averaged over 3 tangential offsets
            let mut prof = Vec::with_capacity(steps + 8);
            for k in 0..steps + 8 {
                let d = d0 + (k as f32 - 4.0) * 0.5;
                let (x, y) = (c.x + ca * d, c.y + sa * d);
                let v = sample(g, w, h, x - sa, y + ca) + sample(g, w, h, x, y) + sample(g, w, h, x + sa, y - ca);
                prof.push(v / 3.0);
            }
            let mut best = (0.0f32, 0usize);
            for k in 4..steps + 4 {
                let dv = prof[k + 2] - prof[k - 2];
                if dv.is_nan() {
                    continue;
                }
                let s = if polarity == 0.0 { dv.abs() } else { dv * polarity };
                if s > best.0 {
                    best = (s, k);
                }
            }
            if best.0 <= 0.0 {
                continue;
            }
            let k = best.1;
            // sub-pixel parabola on the derivative
            let der = |k: usize| {
                let dv = prof[k + 2] - prof[k - 2];
                if polarity == 0.0 { dv.abs() } else { dv * polarity }
            };
            let mut off = 0.0;
            if k > 4 && k + 1 < steps + 4 {
                let (a0, a1, a2) = (der(k - 1), der(k), der(k + 1));
                let den = a0 - 2.0 * a1 + a2;
                if den.abs() > 1e-6 {
                    off = (0.5 * (a0 - a2) / den).clamp(-1.0, 1.0);
                }
            }
            let d = d0 + (k as f32 - 4.0 + off) * 0.5;
            let raw = prof[k + 2] - prof[k - 2];
            if raw > 0.0 {
                sum_pos += raw;
            } else {
                sum_neg -= raw;
            }
            pts.push((c.x + ca * d, c.y + sa * d, best.0));
        }
        if pass == 0 {
            polarity = if sum_pos >= sum_neg { 1.0 } else { -1.0 };
        }
        if pts.len() < 12 {
            return None;
        }
        // strength threshold relative to the typical edge
        let mut st: Vec<f32> = pts.iter().map(|p| p.2).collect();
        st.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let med = st[st.len() * 3 / 4];
        let thr = (0.35 * med).max(4.0);
        let mut inl: Vec<(f32, f32)> = pts.iter().filter(|p| p.2 >= thr).map(|p| (p.0, p.1)).collect();
        let mut fit = fit_circle(&inl)?;
        for _ in 0..4 {
            let mut res: Vec<f32> = inl
                .iter()
                .map(|p| (((p.0 - fit.0).powi(2) + (p.1 - fit.1).powi(2)).sqrt() - fit.2).abs())
                .collect();
            let mut sorted = res.clone();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let mad = sorted[sorted.len() / 2] * 1.4826;
            let lim = (2.5 * mad).max(1.0);
            let keep: Vec<(f32, f32)> =
                inl.iter().zip(res.iter_mut()).filter(|(_, r)| **r <= lim).map(|(p, _)| *p).collect();
            if keep.len() < 12 {
                return None;
            }
            inl = keep;
            fit = fit_circle(&inl)?;
        }
        rms = (inl
            .iter()
            .map(|p| (((p.0 - fit.0).powi(2) + (p.1 - fit.1).powi(2)).sqrt() - fit.2).powi(2))
            .sum::<f32>()
            / inl.len() as f32)
            .sqrt();
        coverage = inl.len() as f32 / n_rays as f32;
        if !(fit.2 > 2.0) || (fit.2 - init.r).abs() > init.r * 0.5 + search {
            return None;
        }
        c = Circle { x: fit.0, y: fit.1, r: fit.2, coverage, rms };
    }
    Some(Circle { coverage, rms, ..c })
}

/// Detect up to `max_circles` circles with radius in [rmin, rmax] (full-res px)
/// inside the region of interest.
pub fn detect_in(
    g: &[u8],
    w: usize,
    h: usize,
    roi: (usize, usize, usize, usize),
    rmin: f32,
    rmax: f32,
    max_circles: usize,
    sensitivity: f32,
) -> Vec<Circle> {
    let (rx0, ry0, rx1, ry1) = (roi.0.min(w), roi.1.min(h), roi.2.min(w), roi.3.min(h));
    if rx1 <= rx0 + 8 || ry1 <= ry0 + 8 {
        return Vec::new();
    }
    let lg = log_image(g);
    let g: &[u8] = &lg;
    let (rw, rh) = (rx1 - rx0, ry1 - ry0);
    let scale = ((rw.max(rh) as f32 / 640.0).ceil() as usize).max(1);
    let (dw, dh) = (rw / scale, rh / scale);
    // downscale by box average
    let mut d = vec![0f32; dw * dh];
    for y in 0..dh {
        for x in 0..dw {
            let mut s = 0u32;
            for yy in 0..scale {
                let row = (ry0 + y * scale + yy) * w + rx0 + x * scale;
                for xx in 0..scale {
                    s += g[row + xx] as u32;
                }
            }
            d[y * dw + x] = s as f32 / (scale * scale) as f32;
        }
    }
    box_blur(&mut d, dw, dh, 1, 2);
    // Sobel + NMS
    let mut gx = vec![0f32; dw * dh];
    let mut gy = vec![0f32; dw * dh];
    let mut mag = vec![0f32; dw * dh];
    for y in 1..dh.saturating_sub(1) {
        for x in 1..dw - 1 {
            let p = |xx: usize, yy: usize| d[yy * dw + xx];
            let sx = p(x + 1, y - 1) + 2.0 * p(x + 1, y) + p(x + 1, y + 1)
                - p(x - 1, y - 1)
                - 2.0 * p(x - 1, y)
                - p(x - 1, y + 1);
            let sy = p(x - 1, y + 1) + 2.0 * p(x, y + 1) + p(x + 1, y + 1)
                - p(x - 1, y - 1)
                - 2.0 * p(x, y - 1)
                - p(x + 1, y - 1);
            let i = y * dw + x;
            gx[i] = sx;
            gy[i] = sy;
            mag[i] = (sx * sx + sy * sy).sqrt();
        }
    }
    let mut sorted: Vec<f32> = mag.iter().copied().filter(|&m| m > 0.0).collect();
    if sorted.is_empty() {
        return Vec::new();
    }
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p99 = sorted[(sorted.len() as f32 * 0.995) as usize];
    let thr = (p99 * (0.25 - 0.18 * sensitivity)).max(8.0);
    let mut edges = Vec::new();
    for y in 2..dh.saturating_sub(2) {
        for x in 2..dw - 2 {
            let i = y * dw + x;
            let m = mag[i];
            if m < thr {
                continue;
            }
            let (ux, uy) = (gx[i] / m, gy[i] / m);
            let (ox, oy) = (ux.round() as isize, uy.round() as isize);
            let a = mag[(y as isize + oy) as usize * dw + (x as isize + ox) as usize];
            let b = mag[(y as isize - oy) as usize * dw + (x as isize - ox) as usize];
            if m >= a && m >= b {
                edges.push(Edge { x: x as f32, y: y as f32, ux, uy });
            }
        }
    }
    let (dmin, dmax) = ((rmin / scale as f32).max(2.0), rmax / scale as f32);
    let score_thr = 0.5 - 0.35 * sensitivity;
    let cov_thr = 0.75 - 0.3 * sensitivity;
    let mut found: Vec<Circle> = Vec::new();
    let mut acc = vec![0f32; dw * dh];
    for _attempt in 0..(max_circles * 2 + 2) {
        if found.len() >= max_circles || edges.len() < 20 {
            break;
        }
        acc.iter_mut().for_each(|v| *v = 0.0);
        for e in &edges {
            for sgn in [-1.0f32, 1.0] {
                let mut t = dmin;
                while t <= dmax {
                    let x = e.x + sgn * e.ux * t;
                    let y = e.y + sgn * e.uy * t;
                    if x < 0.0 || y < 0.0 || x >= dw as f32 || y >= dh as f32 {
                        break;
                    }
                    acc[y as usize * dw + x as usize] += 1.0;
                    t += 1.0;
                }
            }
        }
        box_blur(&mut acc, dw, dh, 2, 1);
        let (mut bi, mut bv) = (0usize, 0f32);
        for (i, &v) in acc.iter().enumerate() {
            if v > bv {
                bv = v;
                bi = i;
            }
        }
        if bv <= 0.0 {
            break;
        }
        let (cx, cy) = ((bi % dw) as f32 + 0.5, (bi / dw) as f32 + 0.5);
        // radius histogram
        let nb = dmax as usize + 4;
        let mut hist = vec![0f32; nb];
        for e in &edges {
            let (dx, dy) = (e.x - cx, e.y - cy);
            let dist = (dx * dx + dy * dy).sqrt();
            if dist < dmin || dist > dmax {
                continue;
            }
            if ((dx * e.ux + dy * e.uy) / dist).abs() > 0.9 {
                hist[dist.round() as usize] += 1.0;
            }
        }
        let mut best = (0f32, 0usize);
        for r in (dmin as usize).max(2)..nb - 2 {
            let s: f32 = hist[r - 2..=r + 2].iter().sum::<f32>() / (std::f32::consts::TAU * r as f32);
            if s > best.0 {
                best = (s, r);
            }
        }
        let dbg = std::env::var("BRIGHTCAL_DEBUG").is_ok();
        if dbg {
            eprintln!("attempt: edges={} peak=({:.1},{:.1})x{} votes={:.1} best_r={} score={:.3}", edges.len(), cx, cy, scale, bv, best.1, best.0);
        }
        if best.0 < score_thr {
            break;
        }
        let sc = scale as f32;
        let cand = Circle::new(rx0 as f32 + cx * sc, ry0 as f32 + cy * sc, best.1 as f32 * sc);
        let refined = refine(g, w, h, cand, 4.0 * sc + 0.04 * cand.r);
        if dbg {
            eprintln!("   refined: {:?}", refined);
        }
        let mut dup_hit = false;
        let (rem_c, ok) = match refined {
            Some(c)
                if c.coverage >= cov_thr
                    && c.rms < 0.03 * c.r + 1.0
                    && c.r >= rmin * 0.8
                    && c.r <= rmax * 1.2 =>
            {
                (c, true)
            }
            _ => (cand, false),
        };
        if ok {
            match found.iter().position(|f| same_feature(f, &rem_c)) {
                Some(i) => {
                    // the same edge found again (e.g. another point on a blurred ramp): keep the better fit
                    if quality(&rem_c) > quality(&found[i]) {
                        found[i] = rem_c;
                    }
                    dup_hit = true;
                }
                None => found.push(rem_c),
            }
        }
        // remove the edges explained by this circle, and by the raw candidate
        // (so a near-duplicate edge, e.g. the inside of a rim, can't stall the loop)
        let (ex, ey, er) = ((rem_c.x - rx0 as f32) / sc, (rem_c.y - ry0 as f32) / sc, rem_c.r / sc);
        // A repeat of a known edge means the edge is wide (out of focus): clear a wider band.
        let band = if dup_hit { 3.0 + 0.12 * er } else if ok { 3.0 } else { 3.0 + 0.04 * er };
        let kb = 3.5;
        edges.retain(|e| {
            (((e.x - ex).powi(2) + (e.y - ey).powi(2)).sqrt() - er).abs() > band
                && (((e.x - cx).powi(2) + (e.y - cy).powi(2)).sqrt() - best.1 as f32).abs() > kb
        });
    }
    // Final merge: best fits first, drop any circle that is the same feature as a kept one.
    found.sort_by(|a, b| quality(b).partial_cmp(&quality(a)).unwrap());
    let mut kept: Vec<Circle> = Vec::new();
    for c in found {
        if !kept.iter().any(|k| same_feature(k, &c)) {
            kept.push(c);
        }
    }
    kept.sort_by(|a, b| b.r.partial_cmp(&a.r).unwrap());
    kept
}

/// Two fits describe the same physical edge: similar radius and centre.
/// Tolerances are generous because an out-of-focus edge is a wide ramp that
/// can be fitted anywhere across its width. Distinct collimation features
/// differ in radius by well over 20%.
fn same_feature(a: &Circle, b: &Circle) -> bool {
    let r = a.r.max(b.r);
    let d = ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt();
    (a.r - b.r).abs() < 0.18 * r + 3.0 && d < 0.2 * r + 3.0
}

fn quality(c: &Circle) -> f32 {
    c.coverage - 2.0 * c.rms / c.r.max(1.0)
}

fn box_blur(d: &mut [f32], w: usize, h: usize, r: usize, passes: usize) {
    let mut tmp = vec![0f32; w * h];
    let n = (2 * r + 1) as f32;
    for _ in 0..passes {
        for y in 0..h {
            for x in 0..w {
                let mut s = 0.0;
                for k in 0..=2 * r {
                    let xx = (x + k).saturating_sub(r).min(w - 1);
                    s += d[y * w + xx];
                }
                tmp[y * w + x] = s / n;
            }
        }
        for y in 0..h {
            for x in 0..w {
                let mut s = 0.0;
                for k in 0..=2 * r {
                    let yy = (y + k).saturating_sub(r).min(h - 1);
                    s += tmp[yy * w + x];
                }
                d[y * w + x] = s / n;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Background worker
// ---------------------------------------------------------------------------
pub struct Job {
    pub gray: Vec<u8>,
    pub w: usize,
    pub h: usize,
    pub settings: DetectSettings,
    /// Where to look for the centre spot.
    pub spot_center: (f32, f32),
}

#[derive(Clone, Default)]
#[allow(dead_code)]
pub struct DetectResult {
    pub circles: Vec<Circle>,
    pub spot: Option<Circle>,
    pub ms: f32,
    pub w: usize,
    pub h: usize,
}

pub struct DetectWorker {
    job: Arc<(Mutex<Option<Job>>, Condvar)>,
    result: Arc<Mutex<Option<DetectResult>>>,
    busy: Arc<Mutex<bool>>,
}

impl DetectWorker {
    pub fn new(ctx: egui::Context) -> Self {
        let job: Arc<(Mutex<Option<Job>>, Condvar)> = Arc::new((Mutex::new(None), Condvar::new()));
        let result = Arc::new(Mutex::new(None));
        let busy = Arc::new(Mutex::new(false));
        let (j2, r2, b2) = (job.clone(), result.clone(), busy.clone());
        std::thread::Builder::new()
            .name("detect".into())
            .spawn(move || loop {
                let job = {
                    let (m, cv) = &*j2;
                    let mut g = m.lock().unwrap();
                    while g.is_none() {
                        g = cv.wait(g).unwrap();
                    }
                    *b2.lock().unwrap() = true;
                    g.take().unwrap()
                };
                let t = Instant::now();
                let res = run_job(&job);
                *r2.lock().unwrap() = Some(DetectResult { ms: t.elapsed().as_secs_f32() * 1000.0, ..res });
                *b2.lock().unwrap() = false;
                ctx.request_repaint();
            })
            .expect("spawn detect thread");
        DetectWorker { job, result, busy }
    }

    pub fn busy(&self) -> bool {
        *self.busy.lock().unwrap() || self.job.0.lock().unwrap().is_some()
    }

    pub fn submit(&self, job: Job) {
        let (m, cv) = &*self.job;
        *m.lock().unwrap() = Some(job);
        cv.notify_one();
    }

    pub fn take(&self) -> Option<DetectResult> {
        self.result.lock().unwrap().take()
    }
}

pub fn run_job(j: &Job) -> DetectResult {
    let s = &j.settings;
    let hh = j.h as f32;
    let filter = s.max_offset_pct > 0.0;
    let mut circles = detect_in(
        &j.gray,
        j.w,
        j.h,
        (0, 0, j.w, j.h),
        s.min_r_pct / 100.0 * hh,
        s.max_r_pct / 100.0 * hh,
        if filter { s.max_circles * 3 } else { s.max_circles },
        s.sensitivity,
    );
    if filter {
        let (cx, cy) = j.spot_center;
        circles.retain(|c| ((c.x - cx).powi(2) + (c.y - cy).powi(2)).sqrt() <= (s.max_offset_pct / 100.0 * c.r).max(8.0));
        circles.truncate(s.max_circles);
    }
    let spot = if s.spot_enabled {
        // Search around the scope's centre (largest circle) when we have one,
        // and only for spots smaller than the innermost ring (so the dark
        // secondary reflection isn't mistaken for the centre marker).
        let (cx, cy) = circles.first().map(|c| (c.x, c.y)).unwrap_or(j.spot_center);
        let r = match circles.first() {
            Some(c) => (s.spot_search_pct / 100.0 * hh).min(c.r * 0.6).max(10.0),
            None => (s.spot_search_pct / 100.0 * hh).max(10.0),
        };
        let max_r = match circles.last() {
            Some(c) if circles.len() > 1 => (s.spot_max_r_pct / 100.0 * hh).min(c.r * 0.6),
            _ => s.spot_max_r_pct / 100.0 * hh,
        }
        .max(4.0);
        let roi = (
            (cx - r).max(0.0) as usize,
            (cy - r).max(0.0) as usize,
            (cx + r).max(0.0) as usize,
            (cy + r).max(0.0) as usize,
        );
        detect_in(&j.gray, j.w, j.h, roi, 2.5, max_r, 1, s.sensitivity)
            .into_iter()
            .next()
    } else {
        None
    };
    DetectResult { circles, spot, ms: 0.0, w: j.w, h: j.h }
}
