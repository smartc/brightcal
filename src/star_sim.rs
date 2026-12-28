//! A simulated imaging setup for the star test: a field of stars seen by a
//! big mono camera behind a misaligned RC, with a focuser, filter wheel,
//! rotator and mount. Rays are traced through defocus, coma and astigmatism,
//! so what the app measures behaves like the real thing.

use crate::guided::V2;
use crate::layouts::Mirror;
use crate::star::Raw;
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub struct World {
    pub focuser: i32,
    pub best_focus: f32,
    /// Play in the focuser's gears (steps), and how much of it the drawtube
    /// lags behind right now: all of it after moving up, none after down.
    pub backlash: i32,
    pub lag: i32,
    /// Star radius (px) per focuser step.
    pub px_per_step: f32,
    pub filter: usize,
    pub angle: f64,
    pub ra: f64,
    pub dec: f64,
    pub tracking: bool,
    /// What each mirror's remaining tilt does (arbitrary units; 0 = aligned).
    pub primary: V2,
    pub secondary: V2,
    /// Pointing change caused by turning screws (arcsec east, north).
    pub sag: V2,
    /// Star positions (arcsec east, north of the target) and brightness.
    pub stars: Vec<(f32, f32, f32)>,
    pub seed: u64,
    /// Unsteady air: px of random distortion in a one-second frame.
    pub air: f32,
    /// Camera gain, 0.1 dB as ZWO counts it; 100 is normal.
    pub gain: i32,
    /// Glow and spikes around the bright star, as real optics have them.
    pub glow: f32,
    pub target: (f64, f64),
    pub w: usize,
    pub h: usize,
}

pub type Shared = Arc<Mutex<World>>;

fn rnd(s: &mut u64) -> f32 {
    *s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *s;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
}

/// Arcseconds per pixel of the simulated camera.
pub const SCALE: f32 = 0.956;

impl World {
    pub fn new(seed: u64) -> World {
        let mut s = seed;
        // a sensor half the size of an IMX571, twice as coarse: same field, quick to draw
        let (w, h) = (3112, 2084);
        let mut stars = vec![(0.0, 0.0, 1.0)];
        for _ in 0..60 {
            let (x, y) = ((rnd(&mut s) - 0.5) * 1.3 * w as f32 * SCALE, (rnd(&mut s) - 0.5) * 1.6 * h as f32 * SCALE);
            if x.hypot(y) > 150.0 {
                stars.push((x, y, 0.004 + 0.05 * rnd(&mut s).powi(3)));
            }
        }
        let mut tilt = |k: f32| {
            let a = rnd(&mut s) * std::f32::consts::TAU;
            (k * a.cos(), k * a.sin())
        };
        World {
            focuser: 12_480,
            best_focus: 12_350.0,
            backlash: 0,
            lag: 0,
            px_per_step: 0.021,
            filter: 0,
            angle: 90.0,
            ra: 0.0,
            dec: 0.0,
            tracking: true,
            primary: tilt(1.0),
            secondary: tilt(1.0),
            sag: (0.0, 0.0),
            stars,
            seed: s,
            air: 0.0,
            gain: 100,
            glow: 0.0,
            target: (3.4054, 49.861),
            w,
            h,
        }
    }

    pub fn move_focuser(&mut self, d: i32) {
        self.focuser += d;
        self.lag = (self.lag + d).clamp(0, self.backlash);
    }

    /// Turn a screw. Screws sit 120° apart, and respond a little unequally.
    pub fn turn(&mut self, m: Mirror, idx: usize, n: usize, turns: f32) {
        let a = idx as f32 / n.max(1) as f32 * std::f32::consts::TAU + 0.6;
        let k = [1.0, 0.88, 1.1, 0.95][idx % 4] * 4.2 * turns;
        let d = (k * a.cos(), k * a.sin());
        let (t, p) = match m {
            Mirror::Primary => (&mut self.primary, 220.0),
            Mirror::Secondary => (&mut self.secondary, 160.0),
        };
        t.0 += d.0;
        t.1 += d.1;
        if m == Mirror::Primary {
            // the mirror also moves along the tube, and focus with it
            self.best_focus -= 20.0 * turns / self.px_per_step;
        }
        self.sag.0 += p * d.0;
        self.sag.1 += p * d.1;
    }

    /// Coma (offset, fraction of a 50 px star) and field-linear astigmatism.
    fn aberrations(&self) -> (V2, V2) {
        let (p, s) = (self.primary, self.secondary);
        ((0.13 * p.0 + 0.05 * s.0, 0.13 * p.1 + 0.05 * s.1), (0.02 * p.0 + 0.15 * s.0, 0.02 * p.1 + 0.15 * s.1))
    }

    /// How far from free of coma the telescope really is (percent of a 50 px
    /// star, roughly), for the self-test.
    pub fn coma_pct(&self) -> f32 {
        crate::star::mag(self.aberrations().0) * 100.0 * 13.0 / 50.0
    }

    pub fn shoot(&mut self, roi: Option<(usize, usize, usize, usize)>, bin: usize, exp_s: f64) -> Raw {
        let (x0, y0, w, h) = roi.unwrap_or((0, 0, self.w, self.h));
        let mut seed = self.seed ^ 0xA5A5;
        self.seed = self.seed.wrapping_add(0x1234_5677);
        let mut img = vec![0f32; w * h];
        let d = ((self.focuser - self.lag) as f32 - self.best_focus) * self.px_per_step;
        let (coma, tilt) = self.aberrations();
        let cosd = (self.target.1.to_radians().cos()) as f32;
        let mut dra = (self.ra - self.target.0) as f32;
        if dra > 12.0 {
            dra -= 24.0;
        }
        // pointing (arcsec) relative to the target star
        let point = (dra * 15.0 * 3600.0 * cosd + self.sag.0, ((self.dec - self.target.1) * 3600.0) as f32 + self.sag.1);
        let (sa, ca) = ((self.angle as f32 - 90.0 + 12.0).to_radians()).sin_cos();
        let half = (self.w as f32).hypot(self.h as f32) / 2.0;
        // the air bends the picture: every distortion the mirrors can cause, at random
        let ak = self.air / (exp_s as f32).max(0.05).sqrt().max(0.4);
        let mut g3 = || ak * (rnd(&mut seed) + rnd(&mut seed) + rnd(&mut seed) - 1.5) * 2.0;
        let air = [g3(), g3(), g3() * 0.5, g3() * 0.5, g3(), g3()];
        for &(e, n, flux) in &self.stars {
            // east is left on the sky, then the camera's angle
            let (u, v) = (-(e - point.0) / SCALE, -(n - point.1) / SCALE);
            let wob = (0.6 * (rnd(&mut seed) - 0.5), 0.6 * (rnd(&mut seed) - 0.5));
            let (fx, fy) = (ca * u - sa * v, sa * u + ca * v);
            let (sx, sy) = (fx + self.w as f32 / 2.0 - x0 as f32 + wob.0, fy + self.h as f32 / 2.0 - y0 as f32 + wob.1);
            let reach = d.abs() * 1.5 + 30.0;
            if sx < -reach || sy < -reach || sx > w as f32 + reach || sy > h as f32 + reach {
                continue;
            }
            // astigmatism here: natural part ~ H², misalignment part ~ tilt·H
            let hh = (fx / half, fy / half);
            let nat = (hh.0 * hh.0 - hh.1 * hh.1, 2.0 * hh.0 * hh.1);
            let bh = (tilt.0 * hh.0 - tilt.1 * hh.1, tilt.0 * hh.1 + tilt.1 * hh.0);
            let ast = (3.0 * nat.0 + 12.0 * bh.0 + air[0], 3.0 * nat.1 + 12.0 * bh.1 + air[1]);
            let c = (13.0 * coma.0 + air[2], 13.0 * coma.1 + air[3]);
            let rays = if flux > 0.5 { 150 } else { 60 };
            if self.glow > 0.0 && flux > 0.5 {
                let a = self.glow * flux * 1500.0 * 10f32.powf((self.gain - 100) as f32 / 200.0) * exp_s as f32;
                for (i, v) in img.iter_mut().enumerate() {
                    let (gx, gy) = ((i % w) as f32 - sx, (i / w) as f32 - sy);
                    let q = gx.hypot(gy);
                    if q < 400.0 {
                        let spike = if gx.abs().min(gy.abs()) < 3.0 { 2.0 } else { 0.0 };
                        *v += a * (1.0 + spike) / (1.0 + (q / 70.0).powi(2)).powf(1.5);
                    }
                }
            }
            let light = flux * 2.5e7 * 10f32.powf((self.gain - 100) as f32 / 200.0) * exp_s as f32 / (rays * rays) as f32;
            for i in 0..rays {
                for j in 0..rays {
                    let p = ((i as f32 + rnd(&mut seed)) / rays as f32 * 2.0 - 1.0, (j as f32 + rnd(&mut seed)) / rays as f32 * 2.0 - 1.0);
                    let r2 = p.0 * p.0 + p.1 * p.1;
                    if !(0.22..=1.0).contains(&r2) || p.0.abs().min(p.1.abs()) < 0.015 {
                        continue;
                    }
                    let dot = c.0 * p.0 + c.1 * p.1;
                    let dx = d * p.0 + c.0 * r2 + 2.0 * dot * p.0 + ast.0 * p.0 + ast.1 * p.1;
                    let dy = d * p.1 + c.1 * r2 + 2.0 * dot * p.1 + ast.1 * p.0 - ast.0 * p.1;
                    // three-cornered bending
                    let (px, py) = (p.0 * p.0 - p.1 * p.1, 2.0 * p.0 * p.1);
                    let (dx, dy) = (dx + air[4] * px + air[5] * py, dy - air[4] * py + air[5] * px);
                    // and blur, about 1.5 px
                    let g = |s: &mut u64| (rnd(s) + rnd(s) + rnd(s) - 1.5) * 2.6;
                    let (x, y) = (sx + dx + g(&mut seed), sy + dy + g(&mut seed));
                    if x >= 0.0 && y >= 0.0 && (x as usize) < w && (y as usize) < h {
                        img[y as usize * w + x as usize] += light;
                    }
                }
            }
        }
        let sky = 500.0 + 40.0 * exp_s as f32;
        let b = bin.max(1);
        let (ow, oh) = (w / b, h / b);
        let mut data = vec![0u16; ow * oh];
        for y in 0..oh {
            for x in 0..ow {
                let mut s = 0.0;
                for j in 0..b {
                    for i in 0..b {
                        s += img[(y * b + j) * w + x * b + i];
                    }
                }
                let v = s / (b * b) as f32 + sky;
                let noise = (rnd(&mut seed) + rnd(&mut seed) - 1.0) * (v.sqrt() + 8.0) * 1.7 / b as f32;
                data[y * ow + x] = (v + noise).clamp(0.0, 65535.0) as u16;
            }
        }
        Raw { w: ow, h: oh, x0: x0 / b, y0: y0 / b, full_w: self.w / b, full_h: self.h / b, bin: b, max: 65535, data, t0: Instant::now() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::star::*;

    fn centred(seed: u64) -> World {
        let mut w = World::new(seed);
        (w.ra, w.dec) = w.target;
        w.stars.truncate(1);
        w.focuser = (w.best_focus + 50.0 / w.px_per_step) as i32;
        w
    }
    fn centre_reading(w: &mut World) -> (V2, Donut) {
        let roi = (w.w / 2 - 300, w.h / 2 - 300, 600, 600);
        let mut v = Vec::new();
        let mut last = Donut::default();
        for _ in 0..6 {
            let raw = w.shoot(Some(roi), 1, 1.0);
            let b = find_stars(&raw, 50.0, 3);
            last = measure(&raw, b[0].x, b[0].y, b[0].r).expect("measured");
            v.push(last.offset_pct());
        }
        (average(&v).unwrap().0, last)
    }

    #[test]
    fn an_aligned_star_reads_centred() {
        let mut w = centred(1);
        w.primary = (0.0, 0.0);
        w.secondary = (0.0, 0.0);
        let (v, d) = centre_reading(&mut w);
        assert!(mag(v) < 0.6, "{v:?}");
        assert!((d.r - 50.0).abs() < 2.5, "{d:?}");
        assert!((d.hr / d.r - 0.47).abs() < 0.05, "{d:?}");
        assert!(mag(d.stretch) < 1.5, "{d:?}");
    }

    #[test]
    fn the_glow_around_a_bright_star_is_not_the_star() {
        for (px, bin) in [(50.0, 1), (50.0, 2), (-32.0, 1), (100.0, 2)] {
            let mut w = centred(1);
            w.glow = 0.2;
            w.focuser = (w.best_focus + px / w.px_per_step) as i32;
            let raw = w.shoot(None, bin, 2.0);
            let b = bin as f32;
            for guess in [5.0, 25.0, 60.0, 120.0] {
                let wide = find_stars(&raw, guess / b, 3)[0];
                let t = tighten(&raw, wide);
                println!("ring {px}, bin {bin}, looking for {guess}: {:.0} px, tightened {:.0} px", wide.r * b, t.r * b);
                assert!((t.r * b / px.abs() - 1.0).abs() < 0.3, "{t:?}");
                assert!((t.x * b - w.w as f32 / 2.0).abs() < 12.0, "{t:?}");
            }
        }
    }

    #[test]
    fn coma_reads_the_same_way_on_both_sides_of_focus() {
        let mut w = centred(2);
        w.primary = (1.0, 0.4);
        w.secondary = (0.0, 0.0);
        let (a, _) = centre_reading(&mut w);
        w.focuser = (w.best_focus - 50.0 / w.px_per_step) as i32;
        let (b, _) = centre_reading(&mut w);
        assert!(mag(a) > 3.0, "{a:?}");
        assert!(mag((a.0 - b.0, a.1 - b.1)) < 0.35 * mag(a), "{a:?} {b:?}");
    }

    #[test]
    fn the_reading_follows_the_tilt_in_a_straight_line() {
        let mut w = centred(3);
        w.secondary = (0.0, 0.0);
        w.primary = (0.5, 0.0);
        let (a, _) = centre_reading(&mut w);
        w.primary = (1.0, 0.0);
        let (b, _) = centre_reading(&mut w);
        assert!((mag(b) / mag(a) - 2.0).abs() < 0.35, "{a:?} {b:?}");
    }

    fn field(w: &mut World) -> Field {
        (w.ra, w.dec) = w.target;
        w.focuser = (w.best_focus + 32.0 / w.px_per_step) as i32;
        let raw = w.shoot(None, 1, 6.0);
        let mut s = Vec::new();
        for b in find_stars(&raw, 32.0, 60) {
            if let Some(d) = measure(&raw, b.x, b.y, b.r).filter(|d| (d.r - 32.0).abs() < 8.0 && d.snr > 5.0) {
                s.push((field_pos(d.x, d.y, raw.full_w, raw.full_h), d.stretch));
            }
        }
        fit_field(&s).unwrap()
    }

    #[test]
    fn corners_separate_tilt_from_the_natural_pattern() {
        let mut w = World::new(5);
        w.primary = (0.0, 0.0);
        w.secondary = (0.0, 0.0);
        let f = field(&mut w);
        assert!(mag(f.tilt) < 2.5, "{f:?}");
        assert!(f.natural > 8.0, "{f:?}");
        w.secondary = (1.0, 0.0);
        let a = field(&mut w);
        assert!(mag(a.tilt) > 8.0, "{a:?}");
        w.secondary = (0.0, 1.0);
        let b = field(&mut w);
        // a quarter turn of the tilt is a quarter turn of the reading
        let cos = (a.tilt.0 * b.tilt.0 + a.tilt.1 * b.tilt.1) / (mag(a.tilt) * mag(b.tilt));
        assert!(cos.abs() < 0.25, "{a:?} {b:?}");
    }
}
