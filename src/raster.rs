//! Tiny anti-aliased rasteriser used by the simulator and for burning the
//! overlay into saved snapshots.

#[inline]
fn cov(edge: f32) -> f32 {
    edge.clamp(0.0, 1.0)
}

/// Visit every pixel touched by a shape with its coverage (0..1).
fn visit(w: usize, h: usize, x0: f32, y0: f32, x1: f32, y1: f32, mut f: impl FnMut(usize, usize, f32, f32)) {
    let xa = (x0.floor().max(0.0)) as usize;
    let ya = (y0.floor().max(0.0)) as usize;
    let xb = (x1.ceil().min(w as f32 - 1.0)).max(-1.0);
    let yb = (y1.ceil().min(h as f32 - 1.0)).max(-1.0);
    if xb < 0.0 || yb < 0.0 {
        return;
    }
    for y in ya..=(yb as usize) {
        for x in xa..=(xb as usize) {
            f(x, y, x as f32 + 0.5, y as f32 + 0.5);
        }
    }
}

/// Coverage of a filled disc at pixel centre (px,py).
#[inline]
pub fn disc_cov(cx: f32, cy: f32, r: f32, px: f32, py: f32) -> f32 {
    let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
    cov(r + 0.5 - d)
}

/// Coverage of a circular ring of the given thickness.
#[inline]
pub fn ring_cov(cx: f32, cy: f32, r: f32, thick: f32, px: f32, py: f32) -> f32 {
    let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
    cov(thick * 0.5 + 0.5 - (d - r).abs())
}

#[inline]
pub fn seg_cov(ax: f32, ay: f32, bx: f32, by: f32, thick: f32, px: f32, py: f32) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 { (((px - ax) * dx + (py - ay) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    let (qx, qy) = (ax + t * dx, ay + t * dy);
    let d = ((px - qx).powi(2) + (py - qy).powi(2)).sqrt();
    cov(thick * 0.5 + 0.5 - d)
}

// ----- single-channel f32 canvas (simulator) -------------------------------
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub px: Vec<f32>,
}

impl Canvas {
    pub fn new(w: usize, h: usize, v: f32) -> Self {
        Canvas { w, h, px: vec![v; w * h] }
    }
    fn blend(&mut self, x: usize, y: usize, a: f32, v: f32) {
        if a > 0.0 {
            let p = &mut self.px[y * self.w + x];
            *p = *p * (1.0 - a) + v * a;
        }
    }
    pub fn disc(&mut self, cx: f32, cy: f32, r: f32, v: f32) {
        let (w, h) = (self.w, self.h);
        let mut hits = Vec::new();
        visit(w, h, cx - r - 1.0, cy - r - 1.0, cx + r + 1.0, cy + r + 1.0, |x, y, px, py| {
            hits.push((x, y, disc_cov(cx, cy, r, px, py)))
        });
        for (x, y, a) in hits {
            self.blend(x, y, a, v);
        }
    }
    /// Disc whose coverage is multiplied by `mask(px,py)`.
    pub fn disc_masked(&mut self, cx: f32, cy: f32, r: f32, v: f32, mask: impl Fn(f32, f32) -> f32) {
        let (w, h) = (self.w, self.h);
        let mut hits = Vec::new();
        visit(w, h, cx - r - 1.0, cy - r - 1.0, cx + r + 1.0, cy + r + 1.0, |x, y, px, py| {
            hits.push((x, y, disc_cov(cx, cy, r, px, py) * mask(px, py)))
        });
        for (x, y, a) in hits {
            self.blend(x, y, a, v);
        }
    }
    pub fn ring(&mut self, cx: f32, cy: f32, r: f32, thick: f32, v: f32) {
        let (w, h) = (self.w, self.h);
        let e = r + thick + 1.0;
        let mut hits = Vec::new();
        visit(w, h, cx - e, cy - e, cx + e, cy + e, |x, y, px, py| {
            hits.push((x, y, ring_cov(cx, cy, r, thick, px, py)))
        });
        for (x, y, a) in hits {
            self.blend(x, y, a, v);
        }
    }
    pub fn segment_masked(
        &mut self,
        a: (f32, f32),
        b: (f32, f32),
        thick: f32,
        v: f32,
        mask: impl Fn(f32, f32) -> f32,
    ) {
        let (w, h) = (self.w, self.h);
        let e = thick + 1.0;
        let mut hits = Vec::new();
        visit(w, h, a.0.min(b.0) - e, a.1.min(b.1) - e, a.0.max(b.0) + e, a.1.max(b.1) + e, |x, y, px, py| {
            hits.push((x, y, seg_cov(a.0, a.1, b.0, b.1, thick, px, py) * mask(px, py)))
        });
        for (x, y, c) in hits {
            self.blend(x, y, c, v);
        }
    }
    /// Separable box blur, radius 1, applied `passes` times (≈ Gaussian).
    pub fn blur(&mut self, passes: usize) {
        let (w, h) = (self.w, self.h);
        let mut tmp = vec![0.0f32; w * h];
        for _ in 0..passes {
            for y in 0..h {
                let row = &self.px[y * w..(y + 1) * w];
                for x in 0..w {
                    let a = row[x.saturating_sub(1)];
                    let c = row[(x + 1).min(w - 1)];
                    tmp[y * w + x] = (a + row[x] + c) / 3.0;
                }
            }
            for y in 0..h {
                let ya = y.saturating_sub(1) * w;
                let yc = (y + 1).min(h - 1) * w;
                for x in 0..w {
                    self.px[y * w + x] = (tmp[ya + x] + tmp[y * w + x] + tmp[yc + x]) / 3.0;
                }
            }
        }
    }
}

// ----- RGB u8 image (snapshots) --------------------------------------------
pub struct RgbImage<'a> {
    pub w: usize,
    pub h: usize,
    pub px: &'a mut [u8],
}

impl RgbImage<'_> {
    fn blend(&mut self, x: usize, y: usize, a: f32, c: [u8; 4]) {
        let a = a * c[3] as f32 / 255.0;
        if a <= 0.0 {
            return;
        }
        let i = (y * self.w + x) * 3;
        for k in 0..3 {
            let p = &mut self.px[i + k];
            *p = (*p as f32 * (1.0 - a) + c[k] as f32 * a).round() as u8;
        }
    }
    pub fn ring(&mut self, cx: f32, cy: f32, r: f32, thick: f32, c: [u8; 4]) {
        let e = r + thick + 1.0;
        let (w, h) = (self.w, self.h);
        let mut hits = Vec::new();
        visit(w, h, cx - e, cy - e, cx + e, cy + e, |x, y, px, py| {
            let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            if (d - r).abs() <= thick + 1.0 {
                hits.push((x, y, ring_cov(cx, cy, r, thick, px, py)));
            }
        });
        for (x, y, a) in hits {
            self.blend(x, y, a, c);
        }
    }
    pub fn disc(&mut self, cx: f32, cy: f32, r: f32, c: [u8; 4]) {
        let (w, h) = (self.w, self.h);
        let mut hits = Vec::new();
        visit(w, h, cx - r - 1.0, cy - r - 1.0, cx + r + 1.0, cy + r + 1.0, |x, y, px, py| {
            hits.push((x, y, disc_cov(cx, cy, r, px, py)))
        });
        for (x, y, a) in hits {
            self.blend(x, y, a, c);
        }
    }
    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), thick: f32, c: [u8; 4]) {
        let e = thick + 1.0;
        let (w, h) = (self.w, self.h);
        let mut hits = Vec::new();
        visit(w, h, a.0.min(b.0) - e, a.1.min(b.1) - e, a.0.max(b.0) + e, a.1.max(b.1) + e, |x, y, px, py| {
            let v = seg_cov(a.0, a.1, b.0, b.1, thick, px, py);
            if v > 0.0 {
                hits.push((x, y, v));
            }
        });
        for (x, y, v) in hits {
            self.blend(x, y, v, c);
        }
    }
}
