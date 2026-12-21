//! `--selftest-guided [--newtonian]`: run the whole Guided Mode flow
//! headlessly against the simulator (a GSO-style Ritchey-Chretien unless
//! `--newtonian`), with the same logic the wizard uses: find the axis from
//! two camera positions, name the rings, learn every screw with test turns,
//! then collimate with the solver until the final check passes.
//!
//! The simulator's screws (`sim::screw_effect`) are unknown to the solver; it
//! only sees what the test turns did to the image.

use crate::detect::{self, Circle, DetectSettings, Job};
use crate::guided::{self as g, V2};
use crate::imgproc::{ProcSettings, Processor};
use crate::layouts::{self, Layout, Mirror};
use crate::sim::Simulator;
use crate::source::Source;
use crate::twopos;

fn sim_real_centre() -> (f32, f32) {
    (crate::sim_real::W as f32 / 2.0, crate::sim_real::H as f32 / 2.0)
}

struct Rig {
    sim: Simulator,
    proc: Processor,
    ds: DetectSettings,
    axis: V2,
    roles: g::RingRoles,
    turns: usize,
    log: Vec<g::TurnEntry>,
    passes: Vec<g::Pass>,
    realistic: bool,
    rc: bool,
    /// Use the centre spot (Newtonian) or the secondary's mark (RC).
    use_spot: bool,
}

fn mag(v: V2) -> f32 {
    (v.0 * v.0 + v.1 * v.1).sqrt()
}

impl Rig {
    /// A processed grey frame (for ring brightness).
    fn gray(&mut self) -> (Vec<u8>, usize, usize) {
        let f = self.sim.read().unwrap().unwrap();
        let p = self.proc.process(&f, &ProcSettings::default());
        (p.gray, p.w, p.h)
    }

    /// The current view with the rings drawn on, cropped to the scope.
    fn picture(&mut self) -> crate::report::Img {
        let f = self.sim.read().unwrap().unwrap();
        let p = self.proc.process(&f, &ProcSettings::default());
        let r = detect::run_job(&Job { gray: p.gray.clone(), w: p.w, h: p.h, settings: self.ds.clone(), spot_center: self.axis });
        let mut rgb = p.rgb.clone();
        {
            let st = crate::overlay::OverlayState { w: p.w, h: p.h, center: self.axis, detected: &r.circles, spot: r.spot, user: &[], draft: None, marks: &[] };
            let mut pen = crate::overlay::ImagePen { img: crate::raster::RgbImage { w: p.w, h: p.h, px: &mut rgb }, scale: 1.4 };
            crate::overlay::draw(&mut pen, &crate::overlay::OverlaySettings::default(), &st);
        }
        let big = r.circles.first().map(|c| (c.x, c.y, c.r * 1.08)).unwrap_or((p.w as f32 / 2.0, p.h as f32 / 2.0, 480.0));
        crate::report::Img { w: p.w, h: p.h, rgb }.crop_scale(big.0, big.1, big.2, 900)
    }

    fn shot(&mut self) -> (Vec<Circle>, Option<Circle>) {
        let f = self.sim.read().unwrap().unwrap();
        let p = self.proc.process(&f, &ProcSettings::default());
        let r = detect::run_job(&Job { gray: p.gray, w: p.w, h: p.h, settings: self.ds.clone(), spot_center: self.axis });
        if self.rc {
            (r.circles, r.spot)
        } else {
            (g::add_dark_disc(&r.circles, r.spot), r.spot)
        }
    }
    /// What the step for this mirror measures.
    fn what(&self, m: Mirror) -> &'static str {
        match (self.rc, m) {
            (true, Mirror::Secondary) => "secondary (autocollimation)",
            (true, Mirror::Primary) => "primary aim",
            (false, Mirror::Secondary) => "secondary tilt",
            (false, Mirror::Primary) => "primary tilt",
        }
    }
    fn get(&self, k: &str) -> f64 {
        self.sim.controls().iter().find(|s| s.key == k).map(|s| s.value).unwrap_or(0.0)
    }
    fn turn(&mut self, lay: &Layout, m: Mirror, i: usize, turns: f32) {
        let s = &lay.mirror(m).screws[i];
        let key = format!("turn:{}:{}:{}", if m == Mirror::Primary { "P" } else { "S" }, i, s.angle_deg);
        self.sim.set_control(&key, turns as f64, false).unwrap();
        self.proc.reset_stack();
        self.turns += 1;
    }
    /// Settled reading: the mean of a few frames (the app waits for the
    /// settle detector instead).
    fn readings(&mut self, n: usize) -> g::Readings {
        let mut acc = [(0.0f32, 0.0f32, 0u32); 3];
        let mut last = g::Readings::default();
        for _ in 0..n {
            let (c, spot) = self.shot();
            let r = g::readings(&c, spot, self.axis, &self.roles, self.use_spot);
            for (i, v) in [r.sec_position, r.sec_tilt, r.pri_tilt].into_iter().enumerate() {
                if let Some(v) = v {
                    acc[i].0 += v.0;
                    acc[i].1 += v.1;
                    acc[i].2 += 1;
                }
            }
            last = r;
        }
        let avg = |a: (f32, f32, u32)| (a.2 > 0).then(|| (a.0 / a.2 as f32, a.1 / a.2 as f32));
        g::Readings { sec_position: avg(acc[0]), sec_tilt: avg(acc[1]), pri_tilt: avg(acc[2]), ..last }
    }
    fn reading(&mut self, m: Mirror) -> V2 {
        if self.realistic {
            // let the mirror finish settling, as the app's settle detector waits
            for _ in 0..14 {
                let _ = self.sim.read();
            }
        }
        let mut r = self.readings(4);
        for _ in 0..6 {
            let ok = match m {
                Mirror::Primary => r.pri_tilt.is_some(),
                Mirror::Secondary => r.sec_tilt.is_some(),
            };
            if ok {
                break;
            }
            let (c, _) = self.shot();
            println!("    (reading lost: rings {:?}; problem {:?})", c.iter().map(|c| (c.r.round(), c.x.round(), c.y.round())).collect::<Vec<_>>(), r.problem);
            r = self.readings(4);
        }
        match m {
            Mirror::Primary => r.pri_tilt,
            Mirror::Secondary => r.sec_tilt,
        }
        .expect("reading lost")
    }
}

fn tilt(rig: &mut Rig, lay: &Layout, maps: &g::KnobMaps, m: Mirror, t: f32) -> bool {
    let vec = maps.vectors(m);
    let mut ok = false;
    for step in 1..=12 {
        let v = rig.reading(m);
        let pass = g::begin_pass(&mut rig.passes, &rig.log, m, v);
        if mag(v) <= t {
            println!("  {} in tolerance after {} moves: {:.2} px (limit {t:.2})", rig.what(m), step - 1, mag(v));
            ok = true;
            break;
        }
        let plan = g::next_move(&vec, v, 0.5, t, false); // one screw per move, like the app
        if plan.moves.is_empty() {
            println!("  {}: solver has no move at {:.2} px", m.name(), mag(v));
            break;
        }
        let txt: Vec<String> =
            plan.moves.iter().map(|mv| g::turn_text(m, &lay.mirror(m).screws[mv.screw].label, mv.turns)).collect();
        println!("  step {step}: {:.1} px -> {}", mag(v), txt.join("; "));
        for mv in &plan.moves {
            rig.turn(&lay, m, mv.screw, mv.turns);
        }
        let after = rig.reading(m);
        let exp = mag((plan.predicted.0 - v.0, plan.predicted.1 - v.1));
        for mv in &plan.moves {
            rig.log.push(g::TurnEntry {
                when: "20261220_120000Z".into(),
                mirror: m,
                screw: lay.mirror(m).screws[mv.screw].label.clone(),
                turns: mv.turns,
                purpose: "collimation".into(),
                before: Some(v),
                after: Some(after),
                expected: Some(exp),
                pass,
            });
        }
        let pred = (plan.predicted.0 - v.0, plan.predicted.1 - v.1);
        if let Some(w) = g::check_prediction(pred, (after.0 - v.0, after.1 - v.1)) {
            println!("    note: {w}");
        }
    }
    if !ok {
        println!("FAIL: {} did not converge", rig.what(m));
        return false;
    }
    true
}

/// `seed`: run on the realistic simulator with this start seed. `rc`: a
/// GSO-style Ritchey-Chretien (else a Newtonian).
pub fn run(report: Option<&std::path::Path>, seed: Option<u64>, rc: bool) -> bool {
    let lay = layouts::builtin().remove(0);
    let scope = if rc { g::ScopeInfo::default() } else { g::ScopeInfo::newtonian(1000.0, 200.0, true) };
    let mut rig = Rig {
        sim: Simulator::new(),
        proc: Processor::default(),
        // start from manual settings that hide the big rings (max radius 16 %),
        // as tuned for a small scope image: Guided Mode must still find them
        ds: g::guided_detect(&DetectSettings { max_r_pct: 16.0, max_offset_pct: 60.0, ..Default::default() }, false, rc),
        axis: (640.0, 480.0),
        roles: g::RingRoles::new(rc),
        turns: 0,
        log: Vec::new(),
        passes: Vec::new(),
        realistic: seed.is_some(),
        rc,
        use_spot: if rc { scope.sec_mark } else { scope.centre_spot },
    };
    rig.sim.set_control("scope", if rc { 0.0 } else { 1.0 }, false).unwrap();
    println!("telescope: {}", scope.kind.name());
    if let Some(sd) = seed {
        rig.sim.set_control("seed", sd as f64, false).unwrap();
        rig.sim.set_control("realistic", 1.0, false).unwrap();
        rig.axis = (sim_real_centre().0, sim_real_centre().1);
        println!("realistic simulator, seed {sd}");
    }
    println!("layout: {}", lay.name);

    // --- axis from two camera positions -------------------------------
    let record = |rig: &mut Rig| {
        let s: Vec<Vec<Circle>> = (0..6)
            .map(|_| {
                let (mut c, spot) = rig.shot();
                c.extend(spot);
                c
            })
            .collect();
        twopos::average(&s)
    };
    let (fw, fh) = if rig.realistic { sim_real_centre() } else { (640.0, 480.0) };
    let expect = (fw + rig.get("cam_x") as f32, fh + rig.get("cam_y") as f32);
    let a = record(&mut rig);
    rig.sim.set_control("rot", 180.0, false).unwrap();
    rig.proc.reset_stack();
    let b = record(&mut rig);
    let Some(sol) = twopos::solve(&a, &b) else {
        println!("FAIL: no axis");
        return false;
    };
    let clean = (sol.angle_deg - 180.0).abs() <= 30.0 && sol.rms <= 1.5 && sol.rings.iter().filter(|r| r.used).count() >= 2;
    println!("axis ({:.2}, {:.2}) expected ({:.1}, {:.1}); rotation {:.1}°, rms {:.2} px, clean={clean}", sol.axis.0, sol.axis.1, expect.0, expect.1, sol.angle_deg, sol.rms);
    // a re-seated holder lands up to ~1.7 px off in the realistic simulator
    let lim = if rig.realistic { 3.0 } else { 2.0 };
    if !clean || mag((sol.axis.0 - expect.0, sol.axis.1 - expect.1)) > lim {
        println!("FAIL: axis");
        return false;
    }
    rig.axis = sol.axis;
    rig.ds = g::guided_detect(&DetectSettings { max_r_pct: 16.0, max_offset_pct: 60.0, ..Default::default() }, true, rc);

    // --- ring roles ------------------------------------------------------
    // name the rings as the app does: vote over 16 frames, then use
    // brightness (the primary is the bright disc). If a ring flickers the app
    // asks the user to Pick; here that is the flickering ring inside the primary.
    let mut frames: Vec<Vec<f32>> = Vec::new();
    let mut spot = None;
    let mut last: Vec<Circle> = Vec::new();
    for _ in 0..16 {
        let (cs, sp) = rig.shot();
        spot = sp.or(spot);
        frames.push(cs.iter().map(|c| c.r).collect());
        for c in cs {
            if !last.iter().any(|l| g::same_ring(l.r, c.r)) {
                last.push(c);
            }
        }
    }
    let (stable, steady) = g::vote_rings(&frames);
    if std::env::var("BRIGHTCAL_DEBUG").is_ok() {
        let seen: Vec<(f32, usize)> = last.iter().map(|l| (l.r.round(), frames.iter().filter(|f| f.iter().any(|&r| g::same_ring(r, l.r))).count())).collect();
        println!("debug: all rings seen (r, frames of 16) {seen:?}; spot {:?}; truth {:?}", spot.map(|s| (s.x.round(), s.y.round(), s.r.round())), rig.sim.real_info().map(|(_, g)| (g.sec, g.shadow, g.cam)));
    }
    let mut c: Vec<Circle> = stable.iter().filter_map(|&r| last.iter().find(|l| g::same_ring(l.r, r)).copied()).collect();
    c.sort_by(|a, b| b.r.partial_cmp(&a.r).unwrap());
    let (gray, gw, gh) = rig.gray();
    let lit = g::ring_brightness(&gray, gw, gh, &c);
    rig.roles = g::guess_roles_for(scope.kind, &c, spot, &lit);
    println!("stable rings {:?} brightness {:?} steady={steady}", c.iter().map(|c| c.r.round()).collect::<Vec<_>>(), lit.iter().map(|l| l.round()).collect::<Vec<_>>());
    if !steady {
        println!("rings flicker: the app would ask to Pick");
        if !rc && rig.roles.target <= 0.0 {
            // the user picks the (flickering) ring inside the primary
            let pr = rig.roles.primary;
            if let Some(t) = last.iter().filter(|l| l.r < 0.8 * pr && !g::is_spot(l, spot)).map(|l| l.r).fold(None, |a: Option<f32>, r| Some(a.map_or(r, |a| a.min(r)))) {
                rig.roles.target = t;
                rig.roles.target_shadow = t > 0.3 * pr;
            }
        }
    }
    if c.len() < 3 || !rig.roles.complete() || rig.roles.conflict().is_some() {
        println!("FAIL: only {} rings found, or roles conflict: {:?}", c.len(), rig.roles.conflict());
        let seen: Vec<(f32, f32, f32, usize)> = last.iter().map(|l| (l.r.round(), l.x.round(), l.y.round(), frames.iter().filter(|f| f.iter().any(|&r| g::same_ring(r, l.r))).count())).collect();
        println!("  all rings seen (r, x, y, frames of 16): {seen:?}; spot {spot:?}; roles {:?}", rig.roles);
        if let Some((sc, geo)) = rig.sim.real_info() {
            println!("  truth: tube {:?} sec {:?} pri {:?} shadow {:?} cam {:?}; tube_r {:.0}", geo.tube, geo.sec, geo.pri, geo.shadow, geo.cam, sc.tube_r);
        }
        return false;
    }
    println!(
        "rings {:?}\nroles: {}",
        c.iter().map(|c| c.r.round()).collect::<Vec<_>>(),
        (0..rig.roles.n()).map(|i| format!("{} {:.0}", rig.roles.name(i), rig.roles.get(i))).collect::<Vec<_>>().join(", ")
    );
    let r0 = rig.readings(4);
    let tol = g::tolerances_for(&scope, r0.primary_r.unwrap_or(240.0), r0.secondary_r.unwrap_or(300.0), rig.roles.target_shadow);
    if !rc {
        println!("target is the {}", if rig.roles.target_shadow { "secondary's shadow (half the sensitivity)" } else { "camera's reflection" });
    }
    println!(
        "tolerances: sec position {:.1} px, sec tilt {:.1} px, primary {:.1} px ({:.2} mm at f/{:.1})",
        tol.sec_position,
        tol.sec_tilt,
        tol.pri_tilt,
        tol.decentre_mm,
        scope.focal_ratio()
    );
    println!(
        "start: sec position {:.1}, {} {:.1}, {} {:.1} px (spot/mark used: {})",
        r0.sec_position.map(mag).unwrap_or(f32::NAN),
        rig.what(Mirror::Secondary),
        r0.sec_tilt.map(mag).unwrap_or(f32::NAN),
        rig.what(Mirror::Primary),
        r0.pri_tilt.map(mag).unwrap_or(f32::NAN),
        r0.used_spot
    );
    if r0.sec_tilt.is_none() || r0.pri_tilt.is_none() {
        println!("FAIL: no reading at the start (problem: {:?})", r0.problem);
        return false;
    }

    // --- knob map ----------------------------------------------------------
    let mut maps = g::KnobMaps::default();
    for m in [Mirror::Secondary, Mirror::Primary] {
        let n = lay.mirror(m).screws.len();
        maps.get_mut(m).resize(n, None);
        for i in 0..n {
            let label = lay.mirror(m).screws[i].label.clone();
            // a 1/8 test turn, bigger if the image hardly moves (as the app does)
            let before = rig.reading(m);
            let mut tt = if rc && m == Mirror::Primary { 0.25 } else { 0.125 };
            let mut after;
            loop {
                rig.turn(&lay, m, i, tt);
                after = rig.reading(m);
                if mag((after.0 - before.0, after.1 - before.1)) >= g::TEST_MORE_PX || tt >= 0.5 {
                    break;
                }
                rig.turn(&lay, m, i, -tt);
                tt *= 2.0;
            }
            rig.turn(&lay, m, i, -tt);
            let back = rig.reading(m);
            let k = g::knob_response(&label, before, after, tt);
            let d = mag((after.0 - before.0, after.1 - before.1));
            println!(
                "  map {} {label}: {:.1} px per turn ({:+.1}, {:+.1}), test moved {d:.1} px, returned {}",
                m.name(),
                mag(k.px_per_turn),
                k.px_per_turn.0,
                k.px_per_turn.1,
                g::returned(before, back, d)
            );
            maps.get_mut(m)[i] = Some(k);
        }
        let full: Vec<g::KnobResponse> = maps.get(m).iter().flatten().cloned().collect();
        for w in g::check_map(&full) {
            println!("  warning: {w}");
        }
        if maps.vectors(m).iter().filter(|v| v.is_some()).count() < 2 {
            println!("FAIL: the {} screws don't move the measured ring (wrong ring named?)", m.name());
            return false;
        }
    }

    // secondary position is information only (never adjusted)
    if !rc {
        println!("secondary position (info): {:.1} px", rig.readings(3).sec_position.map(mag).unwrap_or(f32::NAN));
    }

    let start = rig.readings(4);
    let start = [start.sec_position, start.sec_tilt, start.pri_tilt];
    let before = rig.picture();

    // --- adjust with the solver: secondary, then primary, then re-check the
    // secondary (the primary moves it a little), as the app does
    for pass in 0..3 {
        for (m, t) in [(Mirror::Secondary, tol.sec_tilt), (Mirror::Primary, tol.pri_tilt)] {
            if !tilt(&mut rig, &lay, &maps, m, t) {
                return false;
            }
        }
        let r = rig.readings(4);
        if r.sec_tilt.map(|v| mag(v) <= tol.sec_tilt).unwrap_or(false) {
            break;
        }
        println!("  pass {}: the secondary drifted to {:.2} px while the primary was adjusted: again", pass + 1, r.sec_tilt.map(mag).unwrap_or(f32::NAN));
    }


    // --- locks: snugging shifts the mirror a little ----------------------
    if lay.primary.screws.iter().any(|s| s.lock) {
        let before = rig.reading(Mirror::Primary);
        rig.sim.set_control("snug", 1.0, false).unwrap();
        rig.proc.reset_stack();
        let after = rig.reading(Mirror::Primary);
        let shift = mag((after.0 - before.0, after.1 - before.1));
        println!("  locks snugged together: shifted {shift:.2} px ({})", if shift <= 1.5 { "ok" } else { "warn: the app would ask to retry or re-adjust" });
        if mag(after) > tol.pri_tilt {
            println!("  primary out of tolerance after locking: touching up");
            if !tilt(&mut rig, &lay, &maps, Mirror::Primary, tol.pri_tilt) {
                return false;
            }
        }
        if rig.readings(4).sec_tilt.map(|v| mag(v) > tol.sec_tilt).unwrap_or(true) {
            println!("  secondary out of tolerance after locking: touching up");
            if !tilt(&mut rig, &lay, &maps, Mirror::Secondary, tol.sec_tilt) {
                return false;
            }
        }
    }

    // --- final check --------------------------------------------------------
    let mut r = rig.readings(6);
    // out by a hair after the locks: the app says FAIL and sends the user back
    for _ in 0..2 {
        let out = |v: Option<V2>, l: f32| v.map(|v| mag(v) > l).unwrap_or(false);
        let (s, p) = (out(r.sec_tilt, tol.sec_tilt), out(r.pri_tilt, tol.pri_tilt));
        if !s && !p {
            break;
        }
        println!("  final check: back to the {}", if s { "secondary" } else { "primary" });
        let (m, t) = if s { (Mirror::Secondary, tol.sec_tilt) } else { (Mirror::Primary, tol.pri_tilt) };
        if !tilt(&mut rig, &lay, &maps, m, t) {
            return false;
        }
        r = rig.readings(6);
    }
    let vals = [r.sec_position.map(mag), r.sec_tilt.map(mag), r.pri_tilt.map(mag)];
    let lim = [tol.sec_position, tol.sec_tilt, tol.pri_tilt];
    // secondary position is information only
    let pass = vals.iter().zip(lim).skip(1).all(|(v, l)| v.map(|v| v <= l).unwrap_or(false));
    println!(
        "final: sec position {:.2}/{:.2}, {} {:.2}/{:.2}, {} {:.2}/{:.2} px{} -> {}",
        vals[0].unwrap_or(f32::NAN),
        lim[0],
        rig.what(Mirror::Secondary),
        vals[1].unwrap_or(f32::NAN),
        lim[1],
        rig.what(Mirror::Primary),
        vals[2].unwrap_or(f32::NAN),
        lim[2],
        match (r.annulus, r.secondary_r, r.baffle_r) {
            (Some(a), Some(e), Some(b)) => format!(", annulus uneven {:.0} % (info)", g::annulus_unevenness_pct(a, e, b)),
            _ => String::new(),
        },
        if pass { "PASS" } else { "FAIL" }
    );
    println!(
        "simulator controls now: sec tilt ({:.2}, {:.2}), primary tilt ({:.2}, {:.2}) [0 = perfect]; {} screw turns",
        rig.get("sec_tx"),
        rig.get("sec_ty"),
        rig.get("pri_tx"),
        rig.get("pri_ty"),
        rig.turns
    );
    // the readings must agree with the simulator's real mirror tilts
    let truth_ok = match rig.sim.rc_truth() {
        Some((ts, tp)) => {
            // RC: what was measured must be what the simulator really did
            let es = r.sec_tilt.map(|v| mag((v.0 - ts.0, v.1 - ts.1))).unwrap_or(f32::INFINITY);
            let ep = r.pri_tilt.map(|v| mag((v.0 - tp.0, v.1 - tp.1))).unwrap_or(f32::INFINITY);
            println!("truth: secondary {:.2} px (measured off by {es:.2}), primary aim {:.2} px (off by {ep:.2})", mag(ts), mag(tp));
            let ok = es <= 1.0 && ep <= 1.5 && mag(ts) <= 1.5 * tol.sec_tilt && mag(tp) <= 1.5 * tol.pri_tilt;
            if !ok {
                println!("FAIL: the readings disagree with the simulated mirrors");
            }
            ok
        }
        None => {
            let ok = rig.get("pri_tx").abs() < 3.0 && rig.get("pri_ty").abs() < 3.0;
            if !ok {
                println!("FAIL: readings passed but the simulated primary is still tilted");
            }
            ok
        }
    };
    if let Some(path) = report {
        let d = crate::report::ReportData {
            when: "simulator self-test".into(),
            camera: "Simulator".into(),
            scope,
            layout: lay.name.clone(),
            axis: Some((sol.axis.0, sol.axis.1, sol.angle_deg, sol.rms)),
            start,
            fin: [r.sec_position, r.sec_tilt, r.pri_tilt],
            tol: lim,
            decentre_mm: tol.decentre_mm,
            target_shadow: rig.roles.target_shadow,
            log: rig.log.clone(),
            passes: rig.passes.clone(),
            before: Some(before),
            after: Some(rig.picture()),
        };
        match std::fs::write(path, crate::report::build_pdf(&d)) {
            Ok(()) => println!("report written to {}", path.display()),
            Err(e) => println!("report: {e}"),
        }
    }
    pass && truth_ok
}
