//! Collimation simulator: renders what an on-axis collimation camera sees
//! looking down the focuser, with adjustable misalignments, for two kinds of
//! telescope (the "scope" control):
//!
//! * Ritchey-Chretien, GSO style (the default): the tube end at the primary
//!   and a baffle edge, both fixed to the primary's plate and so to the
//!   camera; then, on the secondary: its baffle (a dark band), its edge with
//!   the primary seen inside it (a bright annulus with the spider), the
//!   primary baffle's reflection (dark disc), the camera's own reflection and
//!   the secondary's centre mark. The focuser rides on the primary's plate,
//!   so a primary tilt shifts the whole view of the secondary.
//! * Newtonian: focuser drawtube edge, secondary mirror outline, primary
//!   mirror reflected in the secondary (with clips), spider vanes, the
//!   secondary's reflection in the primary, the reflection of the camera
//!   itself, and the primary's centre donut.
//!
//! The "camera off-axis" and "camera rotation" controls let you test the
//! 180-degree calibration: the true axis stays put while the image of it moves.

use crate::raster::{disc_cov, Canvas};
use crate::sim_real::{self, Rng, Scene};
use crate::source::{ControlSpec, Frame, Source};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// The simulator's hidden screw model, used by Guided Mode's "do it for me"
/// buttons and the guided self-test: which two controls a screw moves and by
/// how much per turn. Deliberately not lined up with the diagram, and the
/// screws differ a little, like a real cell.
pub fn screw_effect(primary: bool, angle_deg: f32, idx: usize, turns: f32) -> [(&'static str, f32); 2] {
    let gains = [1.0f32, 0.85, 1.15, 0.95];
    let (keys, off, per_turn) = if primary { (("pri_tx", "pri_ty"), 35.0f32, 14.0f32) } else { (("sec_tx", "sec_ty"), 200.0, 18.0) };
    let a = (angle_deg + off).to_radians();
    let k = turns * per_turn * gains[idx % 4];
    [(keys.0, k * a.cos()), (keys.1, k * a.sin())]
}

pub struct Simulator {
    specs: Vec<ControlSpec>,
    scene: Option<(Vec<f64>, Vec<f32>)>,
    rng: u64,
    last: Instant,
    seq: u64,
    /// "Realistic" mode state (None = the plain simulator).
    real: Option<Real>,
}

/// Realistic mode: a randomised scene plus the mechanical imperfections of a
/// real telescope.
struct Real {
    scene: Scene,
    rng: Rng,
    /// Last turn direction per (primary?, screw): reversing loses some turn (backlash).
    last_dir: HashMap<(bool, usize), f32>,
    /// Primary movement still to come (the mirror settling in its cell while
    /// the locks are loose), in simulator units.
    creep: (f32, f32),
    locks_loose: bool,
}

/// Default turn lost when a screw changes direction (realistic mode; the
/// "backlash" control changes it).
pub const BACKLASH_TURNS: f32 = 0.01;
/// Realistic screws move the (smaller) image about as many pixels per turn
/// as the plain simulator's.
const REAL_GAIN: f32 = 3.0;
/// Exposure the realistic picture starts with: bright parts near 150-230 of
/// 255, faint rings still visible.
const REAL_EXPOSURE_MS: f32 = 11.0;

const W: usize = 1280;
const H: usize = 960;

/// RC: image px per simulator unit of primary tilt (× u/8). The focuser and
/// camera ride on the primary's plate, so a primary tilt moves the whole
/// view of the secondary: about 6-7 px per screw turn in the realistic
/// image, as measured on a GSO RC.
const RC_PRI: f32 = 0.4;
/// RC: px per unit of secondary tilt (× u/8) for the reflections.
const RC_SEC: f32 = 0.5;
/// RC: px per unit of secondary decentre (× u/10).
const RC_DECENTRE: f32 = 0.3;

/// RC geometry in scope offsets (before the camera's rotation), px:
/// (secondary centre, primary-baffle reflection centre, camera reflection centre).
fn rc_offsets(v: &dyn Fn(&str) -> f32, u: f32) -> ((f32, f32), (f32, f32), (f32, f32)) {
    let p = (v("pri_tx") * RC_PRI * u / 8.0, v("pri_ty") * RC_PRI * u / 8.0);
    let t = (v("sec_tx") * RC_SEC * u / 8.0, v("sec_ty") * RC_SEC * u / 8.0);
    let d = (v("sec_x") * RC_DECENTRE * u / 10.0, v("sec_y") * RC_DECENTRE * u / 10.0);
    // the secondary's centre: where the primary (and the camera with it)
    // points, its decentre, and a little from its tilt about the centre bolt
    let g = (p.0 + d.0 + 0.1 * t.0, p.1 + d.1 + 0.1 * t.1);
    // reflections move with the secondary's tilt, and a little with the
    // primary's (the camera tilts with it)
    let b = (g.0 + t.0 + 0.07 * p.0, g.1 + t.1 + 0.07 * p.1);
    let c = (g.0 + 1.2 * t.0 + 0.22 * p.0, g.1 + 1.2 * t.1 + 0.22 * p.1);
    (g, b, c)
}

impl Simulator {
    pub fn new() -> Self {
        let mut exp = ControlSpec::new("exposure", "Exposure (ms)", 0.1, 1000.0, 20.0);
        exp.log_scale = true;
        exp.decimals = 2;
        let specs = vec![
            exp,
            ControlSpec::new("gain", "Gain", 0.0, 100.0, 40.0),
            ControlSpec::new("sec_x", "Sim: secondary position X", -100.0, 100.0, 12.0),
            ControlSpec::new("sec_y", "Sim: secondary position Y", -100.0, 100.0, -6.0),
            ControlSpec::new("sec_tx", "Sim: secondary tilt X", -100.0, 100.0, -16.0),
            ControlSpec::new("sec_ty", "Sim: secondary tilt Y", -100.0, 100.0, 12.0),
            ControlSpec::new("pri_tx", "Sim: primary tilt X", -100.0, 100.0, 9.0),
            ControlSpec::new("pri_ty", "Sim: primary tilt Y", -100.0, 100.0, 14.0),
            ControlSpec::new("cam_x", "Sim: camera off-axis X", -60.0, 60.0, 25.0),
            ControlSpec::new("cam_y", "Sim: camera off-axis Y", -60.0, 60.0, -18.0),
            ControlSpec::new("rot", "Sim: camera rotation (deg)", 0.0, 359.0, 0.0),
            {
                let mut c = ControlSpec::new("scope", "Sim: telescope", 0.0, 1.0, 0.0);
                c.choices = Some(vec!["Ritchey-Chretien".into(), "Newtonian".into()]);
                c
            },
            {
                let mut c = ControlSpec::new("realistic", "Sim: realistic image", 0.0, 1.0, 0.0);
                c.choices = Some(vec!["Plain".into(), "Realistic".into()]);
                c
            },
            ControlSpec::new("seed", "Sim: start seed (0 = random)", 0.0, 99999.0, 0.0),
            {
                let mut c = ControlSpec::new("vanes", "Sim: spider vane visibility", 0.0, 1.0, 0.5);
                c.decimals = 2;
                c
            },
            {
                let mut c = ControlSpec::new("backlash", "Sim: screw backlash (turns)", 0.0, 0.1, BACKLASH_TURNS as f64);
                c.decimals = 3;
                c
            },
        ];
        Simulator { specs, scene: None, rng: 0x9E3779B97F4A7C15, last: Instant::now(), seq: 0, real: None }
    }

    fn setv(&mut self, key: &str, v: f32) {
        if let Some(s) = self.specs.iter_mut().find(|s| s.key == key) {
            s.value = (v as f64).clamp(s.min, s.max);
        }
    }

    /// A new random starting point (realistic mode): camera offset, secondary
    /// position, both tilts clearly out of collimation, brightness, glare,
    /// room-light patch. A non-zero seed repeats the same start.
    pub fn new_start(&mut self) {
        let seed = self.v("seed") as u64;
        let seed = if seed > 0 {
            seed.wrapping_mul(0x9E3779B97F4A7C15) | 1
        } else {
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7) | 1
        };
        let mut rng = Rng(seed);
        let scene = Scene::random(&mut rng);
        let u = scene.u();
        let ang = |rng: &mut Rng| rng.uni(0.0, std::f32::consts::TAU);
        let (cam_a, cam_d) = (ang(&mut rng), rng.uni(5.0, 25.0));
        self.setv("cam_x", cam_d * cam_a.cos());
        self.setv("cam_y", cam_d * cam_a.sin());
        if self.rc() {
            // RC: the readings start 6-15 px off; a little secondary decentre
            let (a, d) = (ang(&mut rng), rng.uni(1.0, 4.0) / (RC_DECENTRE * u / 10.0));
            self.setv("sec_x", d * a.cos());
            self.setv("sec_y", d * a.sin());
            let (a, d) = (ang(&mut rng), rng.uni(6.0, 15.0) / (RC_SEC * u / 8.0));
            self.setv("sec_tx", d * a.cos());
            self.setv("sec_ty", d * a.sin());
            let (a, d) = (ang(&mut rng), rng.uni(6.0, 15.0) / (RC_PRI * u / 8.0));
            self.setv("pri_tx", d * a.cos());
            self.setv("pri_ty", d * a.sin());
            self.setv("rot", 0.0);
            self.real = Some(Real { scene, rng, last_dir: HashMap::new(), creep: (0.0, 0.0), locks_loose: false });
            self.scene = None;
            return;
        }
        let (a, d) = (ang(&mut rng), rng.uni(2.0, 15.0) / (u / 10.0));
        self.setv("sec_x", d * a.cos());
        self.setv("sec_y", d * a.sin());
        // tilts: the readings start 12-30 px off (well outside tolerance)
        let (a, d) = (ang(&mut rng), rng.uni(12.0, 30.0) / (u / 8.0));
        self.setv("sec_tx", d * a.cos());
        self.setv("sec_ty", d * a.sin());
        // the shadow must stay inside the primary's image, or no ring is left
        // to measure (about 40 % of the primary's radius at most)
        let pri_r = 0.39 * scene.tube_r;
        let (a, d) = (ang(&mut rng), rng.uni(12.0f32.min(0.3 * pri_r), (0.4 * pri_r).min(30.0)) / (u / 8.0));
        self.setv("pri_tx", d * a.cos());
        self.setv("pri_ty", d * a.sin());
        self.setv("rot", 0.0);
        self.real = Some(Real { scene, rng, last_dir: HashMap::new(), creep: (0.0, 0.0), locks_loose: false });
        self.scene = None;
    }

    /// Turn a simulated screw: `turns` (+ = clockwise from that mirror's end).
    fn turn(&mut self, primary: bool, idx: usize, angle_deg: f32, turns: f32) {
        let mut t = turns;
        let backlash = self.v("backlash");
        let mut gain = 1.0;
        let mut creep = false;
        if let Some(r) = &mut self.real {
            gain = REAL_GAIN;
            // backlash: reversing a screw first takes up the slack
            if let Some(&prev) = r.last_dir.get(&(primary, idx)) {
                if prev * t < 0.0 {
                    t = if t.abs() <= backlash { 0.0 } else { t - backlash * t.signum() };
                }
            }
            if turns != 0.0 {
                r.last_dir.insert((primary, idx), turns.signum());
            }
            creep = primary && r.locks_loose;
        }
        let eff = screw_effect(primary, angle_deg, idx, t);
        for (k, (key, d)) in eff.iter().enumerate() {
            let d = d * gain;
            // with the locks loose the mirror keeps settling a little afterwards
            let now = if creep { d * 0.92 } else { d };
            let cur = self.v(key);
            self.setv(key, cur + now);
            if creep {
                if let Some(r) = &mut self.real {
                    if k == 0 { r.creep.0 += d * 0.08 } else { r.creep.1 += d * 0.08 }
                }
            }
        }
    }

    fn v(&self, key: &str) -> f32 {
        self.specs.iter().find(|s| s.key == key).map(|s| s.value as f32).unwrap_or(0.0)
    }

    /// Simulating a Ritchey-Chretien (the default) rather than a Newtonian.
    pub fn rc(&self) -> bool {
        self.v("scope") < 0.5
    }

    /// RC: the true readings in image px: (camera reflection − secondary
    /// centre, secondary centre − camera axis). None for a Newtonian.
    pub fn rc_truth(&self) -> Option<((f32, f32), (f32, f32))> {
        if !self.rc() {
            return None;
        }
        let (w, h, u) = match &self.real {
            Some(r) => (sim_real::W as f32, sim_real::H as f32, r.scene.u()),
            None => (W as f32, H as f32, H as f32 / 100.0),
        };
        let ang = self.v("rot").to_radians();
        let (ca, sa) = (ang.cos(), ang.sin());
        let ax = w / 2.0 + self.v("cam_x");
        let ay = h / 2.0 + self.v("cam_y");
        let p = |dx: f32, dy: f32| (ax + dx * ca - dy * sa, ay + dx * sa + dy * ca);
        let (g, _, c) = rc_offsets(&|k| self.v(k), u);
        let (gi, ci) = (p(g.0, g.1), p(c.0, c.1));
        Some(((ci.0 - gi.0, ci.1 - gi.1), (gi.0 - ax, gi.1 - ay)))
    }

    /// The plain RC picture (see the module notes).
    fn render_rc(&self) -> Vec<f32> {
        let mut c = Canvas::new(W, H, 6.0);
        let ang = self.v("rot").to_radians();
        let (ca, sa) = (ang.cos(), ang.sin());
        let ax = W as f32 / 2.0 + self.v("cam_x");
        let ay = H as f32 / 2.0 + self.v("cam_y");
        let p = |dx: f32, dy: f32| (ax + dx * ca - dy * sa, ay + dx * sa + dy * ca);
        let u = H as f32 / 100.0;
        let (g, b, cam) = rc_offsets(&|k| self.v(k), u);
        // fixed to the primary's plate (and so to the camera): the tube end
        // at the primary and an edge inside the primary baffle tube
        let (tx, ty) = p(0.0, 0.0);
        c.disc(tx, ty, 46.0 * u, 14.0);
        c.ring(tx, ty, 46.0 * u, 4.0, 90.0);
        c.ring(tx, ty, 48.5 * u, 3.0, 55.0);
        c.disc(tx, ty, 33.7 * u, 30.0);
        c.ring(tx, ty, 33.7 * u, 2.5, 60.0);
        // the secondary: its baffle (dark band), then the primary seen in it
        let (gx, gy) = p(g.0, g.1);
        c.disc(gx, gy, 22.5 * u, 8.0);
        let sec_r = 19.0 * u;
        let in_sec = move |x: f32, y: f32| disc_cov(gx, gy, sec_r, x, y);
        c.disc_masked(gx, gy, sec_r, 170.0, |_, _| 1.0);
        // the spider: four vanes through the secondary's centre
        for a_deg in [20.0f32, 110.0] {
            let a = a_deg.to_radians();
            let (dx, dy) = (a.cos() * 30.0 * u, a.sin() * 30.0 * u);
            c.segment_masked(p(g.0 - dx, g.1 - dy), p(g.0 + dx, g.1 + dy), 0.5 * u, 120.0, in_sec);
        }
        // the primary baffle's reflection (dark disc)
        let (bx, by) = p(b.0, b.1);
        c.disc(bx, by, 9.4 * u, 20.0);
        // the camera's reflection: a lighter rim around the dark lens
        let (cx, cy) = p(cam.0, cam.1);
        c.ring(cx, cy, 3.6 * u, 2.0, 95.0);
        c.disc(cx, cy, 2.7 * u, 6.0);
        // the secondary's centre mark
        c.ring(gx, gy, 1.6 * u, 0.6 * u, 150.0);
        c.blur(2);
        c.px
    }

    fn render(&self) -> Vec<f32> {
        if self.rc() {
            return self.render_rc();
        }
        let mut c = Canvas::new(W, H, 6.0);
        let ang = self.v("rot").to_radians();
        let (ca, sa) = (ang.cos(), ang.sin());
        let ax = W as f32 / 2.0 + self.v("cam_x");
        let ay = H as f32 / 2.0 + self.v("cam_y");
        // scene offset relative to the optical axis -> image position
        let p = |dx: f32, dy: f32| (ax + dx * ca - dy * sa, ay + dx * sa + dy * ca);
        let u = H as f32 / 100.0;

        // focuser drawtube
        let (tx, ty) = p(0.0, 0.0);
        c.disc(tx, ty, 46.0 * u, 30.0);
        c.ring(tx, ty, 46.0 * u, 5.0, 85.0);

        // secondary mirror outline
        let (sx, sy) = (self.v("sec_x") * u / 10.0, self.v("sec_y") * u / 10.0);
        let (scx, scy) = p(sx, sy);
        let sec_r = 31.0 * u;
        c.disc(scx, scy, sec_r, 55.0);

        // primary reflection, clipped by the secondary
        let px = sx * 0.4 + self.v("sec_tx") * u / 8.0;
        let py = sy * 0.4 + self.v("sec_ty") * u / 8.0;
        let (pcx, pcy) = p(px, py);
        let pri_r = 25.0 * u;
        let in_sec = move |x: f32, y: f32| disc_cov(scx, scy, sec_r - 1.2 * u, x, y);
        c.disc_masked(pcx, pcy, pri_r, 150.0, in_sec);
        c.ring(scx, scy, sec_r, 3.0, 140.0);

        // mirror clips: three dark tabs on the edge of the primary reflection
        for k in 0..3 {
            let a = k as f32 * std::f32::consts::TAU / 3.0 + 0.3;
            let (x, y) = p(px + 24.5 * u * a.cos(), py + 24.5 * u * a.sin());
            c.disc_masked(x, y, 1.6 * u, 25.0, in_sec);
        }

        // secondary reflected in the primary
        let shx = px + self.v("pri_tx") * u / 8.0;
        let shy = py + self.v("pri_ty") * u / 8.0;
        let (hx, hy) = p(shx, shy);
        let in_pri = move |x: f32, y: f32| disc_cov(pcx, pcy, pri_r, x, y) * in_sec(x, y);
        c.disc_masked(hx, hy, 10.0 * u, 18.0, in_pri);
        // spider vanes
        for a_deg in [0.0f32, 90.0] {
            let a = a_deg.to_radians();
            let (dx, dy) = (a.cos() * 46.0 * u, a.sin() * 46.0 * u);
            let a1 = p(shx - dx, shy - dy);
            let b1 = p(shx + dx, shy + dy);
            c.segment_masked(a1, b1, 0.6 * u, 15.0, in_pri);
        }

        // reflection of the collimation camera (tilt doubled on the return trip)
        let (cx, cy) = p(px + 2.0 * self.v("pri_tx") * u / 8.0, py + 2.0 * self.v("pri_ty") * u / 8.0);
        c.ring(cx, cy, 4.5 * u, 2.0, 70.0);
        c.disc(cx, cy, 3.2 * u, 4.0);

        // centre donut on the primary
        c.ring(pcx, pcy, 1.4 * u, 0.7 * u, 235.0);

        c.blur(2);
        c.px
    }

    /// Image geometry for realistic mode (same optics as the plain render).
    /// Realistic mode: the scene and where everything is in the image.
    pub fn real_info(&self) -> Option<(Scene, sim_real::Geo)> {
        let r = self.real.as_ref()?;
        Some((r.scene.clone(), self.real_geo(&r.scene)))
    }

    fn real_geo(&self, sc: &Scene) -> sim_real::Geo {
        let ang = self.v("rot").to_radians();
        let (ca, sa) = (ang.cos(), ang.sin());
        let ax = sim_real::W as f32 / 2.0 + self.v("cam_x");
        let ay = sim_real::H as f32 / 2.0 + self.v("cam_y");
        let p = |dx: f32, dy: f32| (ax + dx * ca - dy * sa, ay + dx * sa + dy * ca);
        let u = sc.u();
        if self.rc() {
            // RC: sec = secondary centre (and its mark), shadow = primary
            // baffle reflection, cam = camera reflection
            let (g, b, c) = rc_offsets(&|k| self.v(k), u);
            return sim_real::Geo { tube: p(0.0, 0.0), sec: p(g.0, g.1), pri: p(g.0, g.1), shadow: p(b.0, b.1), cam: p(c.0, c.1) };
        }
        let (sx, sy) = (self.v("sec_x") * u / 10.0, self.v("sec_y") * u / 10.0);
        let px = sx * 0.4 + self.v("sec_tx") * u / 8.0;
        let py = sy * 0.4 + self.v("sec_ty") * u / 8.0;
        let (tx, ty) = (self.v("pri_tx") * u / 8.0, self.v("pri_ty") * u / 8.0);
        sim_real::Geo { tube: p(0.0, 0.0), sec: p(sx, sy), pri: p(px, py), shadow: p(px + tx, py + ty), cam: p(px + 2.0 * tx, py + 2.0 * ty) }
    }

    fn read_real(&mut self) -> Result<Option<Frame>, String> {
        // the mirror finishes settling over a few frames
        let creep = self.real.as_ref().map(|r| r.creep).unwrap_or((0.0, 0.0));
        if creep.0.abs() + creep.1.abs() > 1e-4 {
            let step = (creep.0 * 0.15, creep.1 * 0.15);
            let (x, y) = (self.v("pri_tx"), self.v("pri_ty"));
            self.setv("pri_tx", x + step.0);
            self.setv("pri_ty", y + step.1);
            if let Some(r) = &mut self.real {
                r.creep = (creep.0 - step.0, creep.1 - step.1);
                if r.creep.0.abs() + r.creep.1.abs() < 0.02 {
                    let rest = r.creep;
                    r.creep = (0.0, 0.0);
                    let (x, y) = (self.v("pri_tx"), self.v("pri_ty"));
                    self.setv("pri_tx", x + rest.0);
                    self.setv("pri_ty", y + rest.1);
                }
            }
        }
        let key: Vec<f64> = self.specs.iter().filter(|s| s.key != "exposure" && s.key != "gain").map(|s| s.value).collect();
        if self.scene.as_ref().map(|(k, _)| k != &key).unwrap_or(true) {
            let r = self.real.as_ref().unwrap();
            let geo = self.real_geo(&r.scene);
            let lin = if self.rc() { sim_real::render_rc(&r.scene, &geo, self.v("vanes")) } else { sim_real::render(&r.scene, &geo, self.v("vanes")) };
            self.scene = Some((key, lin));
        }
        let (exp, gain) = (self.v("exposure"), self.v("gain"));
        let r = self.real.as_mut().unwrap();
        let data = sim_real::expose(&self.scene.as_ref().unwrap().1, &r.scene, exp, gain, &mut r.rng);
        let period = Duration::from_secs_f32((1.0 / 20.0f32).max(exp / 1000.0));
        let el = self.last.elapsed();
        if el < period {
            std::thread::sleep(period - el);
        }
        self.last = Instant::now();
        self.seq += 1;
        Ok(Some(Frame { w: sim_real::W, h: sim_real::H, channels: 3, data, seq: self.seq }))
    }

    fn gauss(&mut self) -> f32 {
        // xorshift64* + sum of 4 uniforms ≈ normal (mean 0, sd 1)
        let mut s = 0.0f32;
        for _ in 0..4 {
            self.rng ^= self.rng >> 12;
            self.rng ^= self.rng << 25;
            self.rng ^= self.rng >> 27;
            let r = self.rng.wrapping_mul(0x2545F4914F6CDD1D);
            s += (r >> 40) as f32 / (1u64 << 24) as f32;
        }
        (s - 2.0) * 1.732
    }
}

impl Source for Simulator {
    fn name(&self) -> String {
        "Simulator".into()
    }
    fn controls(&self) -> Vec<ControlSpec> {
        self.specs.clone()
    }
    fn set_control(&mut self, key: &str, value: f64, auto: bool) -> Result<(), String> {
        // commands from Guided Mode's simulator helpers
        if let Some(rest) = key.strip_prefix("turn:") {
            // turn:P|S:index:angle
            let parts: Vec<&str> = rest.split(':').collect();
            if parts.len() == 3 {
                let idx = parts[1].parse().unwrap_or(0);
                let ang = parts[2].parse().unwrap_or(0.0);
                self.turn(parts[0] == "P", idx, ang, value as f32);
            }
            return Ok(());
        }
        match key {
            "new_start" => {
                if self.real.is_some() {
                    self.new_start();
                }
                return Ok(());
            }
            "locks" => {
                if let Some(r) = &mut self.real {
                    r.locks_loose = value > 0.5;
                }
                return Ok(());
            }
            "snug" => {
                // snugging the locks nudges the primary; now and then too much
                let shift = match &mut self.real {
                    Some(r) => {
                        r.locks_loose = false;
                        let u = r.scene.u();
                        let px = if r.rng.uni(0.0, 1.0) < 0.2 { r.rng.uni(1.6, 2.6) } else { r.rng.uni(0.2, 1.0) };
                        let a = r.rng.uni(0.0, std::f32::consts::TAU);
                        (px / (u / 8.0) * a.cos(), px / (u / 8.0) * a.sin())
                    }
                    None => (0.12, 0.0),
                };
                let (x, y) = (self.v("pri_tx"), self.v("pri_ty"));
                self.setv("pri_tx", x + shift.0);
                self.setv("pri_ty", y + shift.1);
                return Ok(());
            }
            _ => {}
        }
        let old_rot = self.v("rot");
        if let Some(s) = self.specs.iter_mut().find(|s| s.key == key) {
            s.value = value;
            s.auto = auto;
        }
        if key == "scope" && self.real.is_some() {
            // a new start that suits the telescope
            self.new_start();
        }
        if key == "realistic" {
            if value > 0.5 && self.real.is_none() {
                self.new_start();
                // its bright parts would clip at the plain picture's exposure
                self.setv("exposure", REAL_EXPOSURE_MS);
            } else if value <= 0.5 {
                self.real = None;
                self.scene = None;
            }
        }
        if key == "rot" && (value as f32 - old_rot).abs() > 1.0 {
            // re-seating the holder never lands in exactly the same place
            if let Some(r) = &mut self.real {
                let (dx, dy) = (r.rng.signed(0.2, 1.2), r.rng.signed(0.2, 1.2));
                let (x, y) = (self.v("cam_x"), self.v("cam_y"));
                self.setv("cam_x", x + dx);
                self.setv("cam_y", y + dy);
            }
        }
        Ok(())
    }
    fn read(&mut self) -> Result<Option<Frame>, String> {
        if self.real.is_some() {
            return self.read_real();
        }
        let key: Vec<f64> = self
            .specs
            .iter()
            .filter(|s| s.key != "exposure" && s.key != "gain")
            .map(|s| s.value)
            .collect();
        if self.scene.as_ref().map(|(k, _)| k != &key).unwrap_or(true) {
            self.scene = Some((key, self.render()));
        }
        if self.scene.as_ref().map(|(_, v)| v.len() != W * H).unwrap_or(false) {
            self.scene = Some((Vec::new(), self.render()));
        }
        let exp = self.v("exposure");
        let gain = 10f32.powf(self.v("gain") / 100.0);
        let scale = exp / 20.0 * gain / 2.5;
        let sigma = 1.0 + 0.4 * gain;
        let scene = self.scene.as_ref().unwrap().1.clone();
        let mut data = vec![0u8; W * H * 3];
        let tint = [0.9f32, 1.0, 1.05];
        for (i, v) in scene.iter().enumerate() {
            let base = v * scale + self.gauss() * sigma;
            for k in 0..3 {
                data[i * 3 + k] = (base * tint[k]).clamp(0.0, 255.0) as u8;
            }
        }
        let period = Duration::from_secs_f32((1.0 / 30.0f32).max(exp / 1000.0));
        let el = self.last.elapsed();
        if el < period {
            std::thread::sleep(period - el);
        }
        self.last = Instant::now();
        self.seq += 1;
        Ok(Some(Frame { w: W, h: H, channels: 3, data, seq: self.seq }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// px the RC's secondary reading moves for a turn after one the other way.
    fn reversed_eighth(backlash: Option<f64>) -> f32 {
        let mut sim = Simulator::new();
        sim.set_control("seed", 7.0, false).unwrap();
        sim.set_control("realistic", 1.0, false).unwrap();
        if let Some(b) = backlash {
            sim.set_control("backlash", b, false).unwrap();
        }
        sim.set_control("turn:S:0:0", 0.125, false).unwrap();
        let a = sim.rc_truth().unwrap().0;
        sim.set_control("turn:S:0:0", -0.125, false).unwrap();
        let b = sim.rc_truth().unwrap().0;
        ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
    }

    #[test]
    fn realistic_starts_are_well_exposed() {
        for scope in [0.0, 1.0] {
            for seed in 101..113 {
                let mut sim = Simulator::new();
                sim.set_control("scope", scope, false).unwrap();
                sim.set_control("exposure", 40.0, false).unwrap();
                sim.set_control("seed", seed as f64, false).unwrap();
                sim.set_control("realistic", 1.0, false).unwrap();
                let f = sim.read().unwrap().unwrap();
                let (sc, g) = sim.real_info().unwrap();
                // the part the app meters: inside the outer ring
                let px: Vec<u8> = (0..f.h * f.w)
                    .filter(|i| {
                        let (x, y) = ((i % f.w) as f32 - g.tube.0, (i / f.w) as f32 - g.tube.1);
                        x * x + y * y <= sc.tube_r * sc.tube_r
                    })
                    .map(|i| f.data[i * 3 + 1])
                    .collect();
                let e = crate::guided::judge_exposure(&px);
                assert_eq!(e.0, crate::guided::Exposure::Ok, "scope {scope} seed {seed}: {e:?}");
            }
        }
    }

    #[test]
    fn backlash_is_small_and_adjustable() {
        let none = reversed_eighth(Some(0.0));
        let normal = reversed_eighth(None);
        let heavy = reversed_eighth(Some(0.05));
        // a reversed 1/8 turn keeps at least 90 % of its movement
        assert!(normal >= 0.9 * none && normal < none, "{normal} of {none}");
        assert!((heavy / none - 0.6).abs() < 0.02, "{heavy} of {none}");
    }
}
