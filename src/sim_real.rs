//! "Realistic" simulator image: what a small colour collimation camera with a
//! short lens really sees down the focuser of a GSO-style Ritchey-Chretien
//! (`render_rc`) or a Newtonian (`render`). Modelled on the look of
//! real ASI290 frames (never using them as image data):
//!
//! * the scope is a small bright patch in a mostly black 1936x1096 frame,
//! * a warm glow around the focuser tube, two faint thin rim lines,
//! * a dim secondary outline, a very bright (often clipped) primary disc
//!   with a light patch from the room, faint thin spider vanes,
//! * the dark secondary shadow, the camera's own small reflection and the
//!   centre spot inside it,
//! * soft edges, lens vignetting, shot and read noise, hot pixels.
//!
//! No adjustment screws or mirror clips: they are not visible in real views.

pub const W: usize = 1936;
pub const H: usize = 1096;

/// Everything randomised per start (see `Scene::random`).
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    /// Radius of the focuser tube's end in the image (px).
    pub tube_r: f32,
    /// Overall brightness of the primary disc (linear, 1 = just clipping at 20 ms).
    pub bright: f32,
    /// Direction (rad) the drawtube glare comes from.
    pub glare_dir: f32,
    pub glare: f32,
    /// Room-light patch on the primary: angle (rad), distance (0..1 of radius), strength.
    pub patch: (f32, f32, f32),
    /// Spider orientation (rad).
    pub vane_angle: f32,
    /// Hot pixels: (index, channel, DN).
    pub hot: Vec<(usize, usize, u8)>,
}

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545F4914F6CDD1D)
    }
    /// Uniform in [a, b).
    pub fn uni(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * ((self.next() >> 40) as f32 / (1u64 << 24) as f32)
    }
    /// Random sign times a value in [a, b).
    pub fn signed(&mut self, a: f32, b: f32) -> f32 {
        let v = self.uni(a, b);
        if self.next() & 1 == 0 { v } else { -v }
    }
}

impl Scene {
    pub fn random(rng: &mut Rng) -> Scene {
        let n_hot = 260;
        let hot = (0..n_hot)
            .map(|_| ((rng.next() % (W * H) as u64) as usize, (rng.next() % 3) as usize, rng.uni(25.0, 110.0) as u8))
            .collect();
        Scene {
            tube_r: rng.uni(135.0, 170.0),
            bright: rng.uni(0.85, 1.25),
            glare_dir: rng.uni(0.0, std::f32::consts::TAU),
            glare: rng.uni(0.3, 1.0),
            patch: (rng.uni(0.0, std::f32::consts::TAU), rng.uni(0.3, 0.75), rng.uni(0.2, 0.9)),
            vane_angle: rng.uni(0.0, std::f32::consts::FRAC_PI_2),
            hot,
        }
    }
    /// Image px per simulator unit (the plain simulator's u).
    pub fn u(&self) -> f32 {
        self.tube_r / 46.0
    }
}

/// The geometry for one frame, in image coordinates.
pub struct Geo {
    pub tube: (f32, f32),
    pub sec: (f32, f32),
    pub pri: (f32, f32),
    pub shadow: (f32, f32),
    pub cam: (f32, f32),
}

#[inline]
fn soft(d: f32, r: f32, w: f32) -> f32 {
    // 1 inside, 0 outside, a smooth edge `w` px wide
    ((r - d) / w + 0.5).clamp(0.0, 1.0)
}

#[inline]
fn dist(p: (f32, f32), q: (f32, f32)) -> f32 {
    ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt()
}

/// Linear RGB radiance of the scene (before exposure and noise).
pub fn render(s: &Scene, g: &Geo, vane_vis: f32) -> Vec<f32> {
    let mut img = vec![0f32; W * H * 3];
    let r = s.tube_r;
    let (sec_r, pri_r, sh_r, cam_r, spot_r) = (0.70 * r, 0.39 * r, 0.19 * r, 0.085 * r, 0.03 * r);
    let warm = [1.0f32, 0.82, 0.62];
    let (fx, fy) = (W as f32 / 2.0, H as f32 / 2.0);
    let diag = (fx * fx + fy * fy).sqrt();
    // vanes through the shadow centre (the spider holds the secondary)
    let (vc, vs) = (s.vane_angle.cos(), s.vane_angle.sin());
    let patch_c = (g.pri.0 + s.patch.1 * pri_r * s.patch.0.cos(), g.pri.1 + s.patch.1 * pri_r * s.patch.0.sin());
    let bbox = (r * 1.9) as i32;
    for y in 0..H {
        for x in 0..W {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            let dt = dist(p, g.tube);
            // background with a warm glow around the tube
            // a smooth halo (no edge the ring finder could mistake for a ring)
            let glow = 0.03 * (-((dt / r) / 1.15).powi(2)).exp() * (0.7 + 0.3 * s.glare);
            let mut c = [0.0025 + glow * warm[0], 0.0025 + glow * warm[1], 0.0025 + glow * warm[2]];
            if (x as i32 - g.tube.0 as i32).abs() < bbox && (y as i32 - g.tube.1 as i32).abs() < bbox {
                // inside the drawtube: dark wall, brighter towards the glare side
                let in_tube = soft(dt, r, 3.0);
                if in_tube > 0.0 {
                    let ang = (p.1 - g.tube.1).atan2(p.0 - g.tube.0);
                    let wall = 0.008 + 0.018 * (dt / r) * (1.0 + 0.8 * s.glare * (ang - s.glare_dir).cos()).max(0.0);
                    for k in 0..3 {
                        c[k] = c[k] * (1.0 - in_tube) + wall * warm[k] * in_tube;
                    }
                }
                // two faint rim lines: the tube's end and the edge of the focuser
                let rim = 0.05 * (-((dt - r) / 1.2).powi(2)).exp() + 0.035 * (-((dt - 1.065 * r) / 1.8).powi(2)).exp();
                for k in 0..3 {
                    c[k] += rim * (0.8 + 0.2 * warm[k]);
                }
                // secondary: dim grey disc
                let ds = dist(p, g.sec);
                // the secondary holder: a darker band just outside the mirror
                let holder = 0.55 * (-((ds - 1.035 * sec_r) / 1.8).powi(2)).exp();
                for k in 0..3 {
                    c[k] *= 1.0 - holder;
                }
                let in_sec = soft(ds, sec_r, 1.6);
                if in_sec > 0.0 {
                    // barely lighter than the tube: real secondaries show little here
                    let v = 0.022;
                    for k in 0..3 {
                        c[k] = c[k] * (1.0 - in_sec) + v * in_sec;
                    }
                    // the primary seen in it: bright, a little darker to the edge
                    let dp = dist(p, g.pri);
                    let in_pri = soft(dp, pri_r, 1.4) * soft(ds, sec_r - 1.5, 1.2);
                    if in_pri > 0.0 {
                        let limb = 1.0 - 0.22 * (dp / pri_r).powi(2);
                        // the room seen through the tube: a bright window patch and
                        // softer bands of furniture/walls
                        let dpatch = dist(p, patch_c) / (0.45 * pri_r);
                        let band = ((p.1 - g.pri.1) / pri_r * 5.0 + s.patch.0).sin() * 0.08
                            + ((p.0 - g.pri.0) / pri_r * 3.0 - s.vane_angle).cos() * 0.05;
                        let room = s.patch.2 * (-dpatch * dpatch).exp() + band;
                        let mut v = s.bright * (limb + room);
                        // faint thin spider vanes (about 2 px, ~20 % darker)
                        let (qx, qy) = (p.0 - g.shadow.0, p.1 - g.shadow.1);
                        for (ax, ay) in [(vc, vs), (-vs, vc)] {
                            let d = (qx * ay - qy * ax).abs();
                            v *= 1.0 - 0.2 * vane_vis * soft(d, 1.0, 1.2);
                        }
                        // the secondary's shadow
                        let dsh = dist(p, g.shadow);
                        let in_sh = soft(dsh, sh_r, 1.3);
                        v = v * (1.0 - in_sh) + 0.03 * in_sh;
                        // the camera's reflection: a lighter ring with the dark lens inside
                        let dc = dist(p, g.cam);
                        v += 0.05 * in_sh * (-((dc - cam_r) / 1.2).powi(2)).exp();
                        v = v * (1.0 - soft(dc, cam_r * 0.75, 1.0) * in_sh * 0.6);
                        // the centre spot on the primary (inside the shadow)
                        let dspot = dist(p, g.pri);
                        v += 0.07 * in_sh * (-((dspot - spot_r) / 0.9).powi(2)).exp();
                        let tint = [1.0f32, 0.97, 0.9];
                        for k in 0..3 {
                            c[k] = c[k] * (1.0 - in_pri) + v * tint[k] * in_pri;
                        }
                    }
                }
            }
            // lens vignetting (cos^4-like falloff to the frame corners)
            let dv = dist(p, (fx, fy)) / diag;
            let vig = 1.0 - 0.35 * dv * dv;
            let i = (y * W + x) * 3;
            for k in 0..3 {
                img[i + k] = c[k] * vig;
            }
        }
    }
    img
}

/// RC ring radii as fractions of the tube end's radius, from a real GSO RC
/// frame (rings at 142, 104, 59, 29 and 11 px): baffle edge, secondary
/// baffle, secondary edge, primary-baffle reflection, camera reflection,
/// secondary centre mark.
pub const RC_RADII: [f32; 6] = [0.73, 0.49, 0.415, 0.205, 0.077, 0.04];

/// Linear RGB radiance of an RC view (GSO style). `g.sec` is the secondary's
/// centre (and its mark), `g.shadow` the primary baffle's reflection,
/// `g.cam` the camera's reflection.
pub fn render_rc(s: &Scene, g: &Geo, vane_vis: f32) -> Vec<f32> {
    let mut img = vec![0f32; W * H * 3];
    let r = s.tube_r;
    let [baf_r, sbaf_r, sec_r, refl_r, cam_r, mark_r] = RC_RADII.map(|k| k * r);
    let warm = [1.0f32, 0.82, 0.62];
    let (fx, fy) = (W as f32 / 2.0, H as f32 / 2.0);
    let diag = (fx * fx + fy * fy).sqrt();
    // the spider: four vanes through the secondary's centre
    let (vc, vs) = (s.vane_angle.cos(), s.vane_angle.sin());
    let patch_c = (g.sec.0 + s.patch.1 * sec_r * s.patch.0.cos(), g.sec.1 + s.patch.1 * sec_r * s.patch.0.sin());
    let bbox = (r * 1.9) as i32;
    for y in 0..H {
        for x in 0..W {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            let dt = dist(p, g.tube);
            let glow = 0.03 * (-((dt / r) / 1.15).powi(2)).exp() * (0.7 + 0.3 * s.glare);
            let mut c = [0.0025 + glow * warm[0], 0.0025 + glow * warm[1], 0.0025 + glow * warm[2]];
            if (x as i32 - g.tube.0 as i32).abs() < bbox && (y as i32 - g.tube.1 as i32).abs() < bbox {
                let ang = (p.1 - g.tube.1).atan2(p.0 - g.tube.0);
                let lit = (1.0 + 0.8 * s.glare * (ang - s.glare_dir).cos()).max(0.0);
                // the tube end at the primary: a dark wall
                let in_tube = soft(dt, r, 3.0);
                if in_tube > 0.0 {
                    let wall = 0.006 + 0.012 * (dt / r) * lit;
                    for k in 0..3 {
                        c[k] = c[k] * (1.0 - in_tube) + wall * warm[k] * in_tube;
                    }
                }
                // two faint thin rims at the tube end
                let rim = 0.05 * (-((dt - r) / 1.2).powi(2)).exp() + 0.035 * (-((dt - 1.065 * r) / 1.8).powi(2)).exp();
                // inside the primary baffle tube: a dim grey wall, a faint edge
                let in_baf = soft(dt, baf_r, 2.0);
                let wall = 0.016 + 0.01 * lit * (dt / baf_r);
                let edge = 0.02 * (-((dt - baf_r) / 1.5).powi(2)).exp();
                for k in 0..3 {
                    c[k] = c[k] * (1.0 - in_baf) + wall * warm[k] * in_baf + rim * (0.8 + 0.2 * warm[k]) + edge;
                }
                // the secondary's baffle: a dark band around it
                let ds = dist(p, g.sec);
                let in_sbaf = soft(ds, sbaf_r, 2.0);
                for k in 0..3 {
                    c[k] = c[k] * (1.0 - in_sbaf) + 0.004 * in_sbaf;
                }
                // the primary seen in the secondary: bright, with the room
                let in_sec = soft(ds, sec_r, 1.4);
                if in_sec > 0.0 {
                    let limb = 1.0 - 0.18 * (ds / sec_r).powi(2);
                    let dpatch = dist(p, patch_c) / (0.45 * sec_r);
                    let band = ((p.1 - g.sec.1) / sec_r * 5.0 + s.patch.0).sin() * 0.08
                        + ((p.0 - g.sec.0) / sec_r * 3.0 - s.vane_angle).cos() * 0.05;
                    let room = s.patch.2 * (-dpatch * dpatch).exp() + band;
                    let mut v = s.bright * (limb + room);
                    let (qx, qy) = (p.0 - g.sec.0, p.1 - g.sec.1);
                    for (ax, ay) in [(vc, vs), (-vs, vc)] {
                        let d = (qx * ay - qy * ax).abs();
                        v *= 1.0 - 0.2 * vane_vis * soft(d, 1.0, 1.2);
                    }
                    // the primary baffle's reflection: the large dark disc
                    let dr = dist(p, g.shadow);
                    let in_refl = soft(dr, refl_r, 1.3);
                    v = v * (1.0 - in_refl) + 0.025 * in_refl;
                    // the camera's reflection: a lighter ring, dark lens inside
                    let dc = dist(p, g.cam);
                    v += 0.15 * in_refl * (-((dc - cam_r) / 1.3).powi(2)).exp();
                    v = v * (1.0 - soft(dc, cam_r * 0.75, 1.0) * in_refl * 0.6);
                    // the secondary's centre mark
                    let dm = dist(p, g.sec);
                    v += 0.12 * (-((dm - mark_r) / 1.0).powi(2)).exp();
                    let tint = [1.0f32, 0.97, 0.9];
                    for k in 0..3 {
                        c[k] = c[k] * (1.0 - in_sec) + v * tint[k] * in_sec;
                    }
                }
            }
            let dv = dist(p, (fx, fy)) / diag;
            let vig = 1.0 - 0.35 * dv * dv;
            let i = (y * W + x) * 3;
            for k in 0..3 {
                img[i + k] = c[k] * vig;
            }
        }
    }
    img
}

/// Exposure, noise, clipping and hot pixels: linear radiance -> 8-bit RGB.
pub fn expose(lin: &[f32], s: &Scene, exp_ms: f32, gain: f32, rng: &mut Rng) -> Vec<u8> {
    let g = 10f32.powf(gain / 100.0) / 2.5;
    let k = 235.0 * exp_ms / 20.0 * g;
    let mut out = vec![0u8; lin.len()];
    for (i, v) in lin.iter().enumerate() {
        let dn = v * k;
        // shot noise ~ sqrt(signal), read noise ~ 1.3 DN, scaled by gain
        let sigma = (0.12 * dn.max(0.0) + 1.7 * g * g).sqrt();
        let n = rng.uni(-1.0, 1.0) + rng.uni(-1.0, 1.0) + rng.uni(-1.0, 1.0);
        out[i] = (dn + n * sigma).clamp(0.0, 255.0) as u8;
    }
    for &(px, ch, dn) in &s.hot {
        let j = px * 3 + ch;
        out[j] = out[j].saturating_add(dn);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_is_repeatable_from_a_seed() {
        let a = Scene::random(&mut Rng(1234));
        let b = Scene::random(&mut Rng(1234));
        let c = Scene::random(&mut Rng(99));
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a.tube_r >= 135.0 && a.tube_r < 170.0);
    }

    #[test]
    fn looks_like_a_real_view() {
        let s = Scene::random(&mut Rng(7));
        let c = (W as f32 / 2.0, H as f32 / 2.0);
        let g = Geo { tube: c, sec: c, pri: c, shadow: c, cam: c };
        let lin = render(&s, &g, 1.0);
        let px = expose(&lin, &s, 20.0, 40.0, &mut Rng(3));
        let at = |x: f32, y: f32| px[((y as usize) * W + x as usize) * 3 + 1];
        // mostly black frame, bright primary, dark shadow in the middle
        assert!(at(40.0, 40.0) < 25);
        let pri = at(c.0 + 0.3 * s.tube_r, c.1);
        assert!(pri > 150, "primary {pri}");
        let shadow = at(c.0 + 0.13 * s.tube_r, c.1 + 0.05 * s.tube_r);
        assert!(shadow < 60, "shadow {shadow}");
        // the tube annulus is dim
        assert!(at(c.0, c.1 + 0.85 * s.tube_r) < 60);
    }
}
