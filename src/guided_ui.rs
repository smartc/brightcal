//! Guided Mode: the step-by-step wizard shown in the left panel. The
//! decisions (tolerances, settle detection, knob map, solver, session) live
//! in `crate::guided`; this file is the conversation with the user.

use super::{control_widget, timestamp, App, Calib, Slot, CALIB_SAMPLES};
use crate::guided::{self as g, KnobFlag, Session, Settle, Settler, Step, V2};
use crate::layouts::{self, DiagramStyle, Layout, Mirror};
use crate::overlay::{Pen, RefMode};
use crate::theme;
use egui::{Color32, RichText};
use std::time::{Duration, Instant};


/// Settler slots, one per reading.
const SP: usize = 0; // secondary position
const ST: usize = 1; // secondary tilt
const PT: usize = 2; // primary tilt

/// Largest shift (px) a lock may cause before we warn.
const LOCK_SHIFT_PX: f32 = 1.5;
/// Default test turn for the knob map.
const TEST_TURN: f32 = 0.125;
/// The most a test turn grows to.
const TEST_MAX_TURN: f32 = 0.5;
/// Largest turn of one screw asked for in one step.
const MAX_STEP_TURN: f32 = 0.5;

fn reading_slot(m: Mirror) -> usize {
    match m {
        Mirror::Primary => PT,
        Mirror::Secondary => ST,
    }
}

fn mag(v: V2) -> f32 {
    (v.0 * v.0 + v.1 * v.1).sqrt()
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum KnobPhase {
    Loosen,
    Baseline,
    Turn,
    AfterTurn,
    Undo,
    AfterUndo,
}

struct KnobState {
    /// (mirror, screw index) in the order they are tested.
    order: Vec<(Mirror, usize)>,
    pos: usize,
    phase: KnobPhase,
    before: Option<V2>,
    after: Option<V2>,
    /// Total test turn applied so far (to undo).
    turned: f32,
    next_turn: f32,
    flags: Vec<KnobFlag>,
    /// Waiting for the user to decide what to do about a flagged screw.
    asking: Option<KnobFlag>,
    review: bool,
}

impl KnobState {
    fn new() -> Self {
        KnobState { order: Vec::new(), pos: 0, phase: KnobPhase::Loosen, before: None, after: None, turned: 0.0, next_turn: TEST_TURN, flags: Vec::new(), asking: None, review: false }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum AdjPhase {
    Measure,
    Instruct,
    After,
}

struct AdjState {
    mirror: Mirror,
    phase: AdjPhase,
    plan: Option<g::Plan>,
    before: Option<V2>,
    /// Index of the first log entry made for the current plan.
    log_from: usize,
    steps: u32,
    stalls: u32,
    note: Option<String>,
    fine_tune: bool,
    /// The adjustment pass being worked on (0 = not started).
    pass: usize,
    /// Said with the instruction: why the move is so small.
    hint: Option<String>,
    /// How the last move went ("moved 4.1 px, expected 4.5 px").
    last_result: Option<(String, bool)>,
}

impl AdjState {
    fn new(m: Mirror) -> Self {
        AdjState { mirror: m, phase: AdjPhase::Measure, plan: None, before: None, log_from: 0, steps: 0, stalls: 0, note: None, fine_tune: false, pass: 0, hint: None, last_result: None }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum LockPhase {
    Baseline,
    Snug,
    Result,
}

struct LockState {
    idx: usize,
    phase: LockPhase,
    base: Option<V2>,
    live_max: f32,
    shift: f32,
    results: Vec<(String, f32)>,
}

impl LockState {
    fn new() -> Self {
        LockState { idx: 0, phase: LockPhase::Baseline, base: None, live_max: 0.0, shift: 0.0, results: Vec::new() }
    }
}

pub(crate) struct GuidedUi {
    pub session: Session,
    resume: Option<Session>,
    layouts: Vec<Layout>,
    layouts_err: Option<String>,
    t0: Instant,
    settle: [Settler; 3],
    readings: g::Readings,
    knob: KnobState,
    adj: AdjState,
    lock: LockState,
    camera_override: bool,
    dirty: bool,
    last_save: Instant,
    pub banner: Option<String>,
    /// px the largest ring has moved since the axis was measured.
    camera_moved: Option<f32>,
    entered: Option<Step>,
    /// Simulator autopilot (BRIGHTCAL_GUIDED_AUTOPILOT=1): presses the wizard's
    /// own buttons to test the whole flow.
    pub autopilot: bool,
    auto_next: Instant,
    /// The current step reports success (autopilot may press Next).
    step_ok: bool,
    /// Per named ring (secondary, primary, target): seen in each of the
    /// last detections?
    seen: [std::collections::VecDeque<bool>; 3],
    roles_by_hand: bool,
    flaky: Vec<f32>,
    /// When the current step was entered.
    pub entered_at: Instant,
    /// Screenshot runs: autopilot waits while this is set.
    pub hold: bool,
    /// Rings step: role waiting for a click on the live view.
    pub pick_role: Option<usize>,
    /// The "secondary centring" explanation is open.
    pub show_sec_info: bool,
    /// Help & resources window is open.
    pub show_help: bool,
    /// Step to return to from the camera step ("Adjust exposure").
    return_to: Option<Step>,
    /// Ring radii of the last detections (Name the rings step).
    ring_votes: std::collections::VecDeque<Vec<f32>>,
    /// Report pictures: when collimation started and at the final check.
    before_img: Option<crate::report::Img>,
    after_img: Option<crate::report::Img>,
    /// Report preview, when open.
    pub preview: Option<Preview>,
}

pub(crate) struct Preview {
    pages: Vec<crate::report::Page>,
    tex: Vec<egui::TextureHandle>,
    pdf: Vec<u8>,
    name: String,
    pub opened: Instant,
}

impl GuidedUi {
    pub fn new(s: &crate::settings::Settings) -> Self {
        let resume = Session::load().filter(|x| x.step > Step::Welcome || !x.log.is_empty());
        let (layouts, layouts_err) = layouts::all();
        GuidedUi {
            session: fresh_session(s),
            resume,
            layouts,
            layouts_err,
            t0: Instant::now(),
            settle: [Settler::new(0.5), Settler::new(0.5), Settler::new(0.5)],
            readings: g::Readings::default(),
            knob: KnobState::new(),
            adj: AdjState::new(Mirror::Secondary),
            lock: LockState::new(),
            camera_override: false,
            dirty: false,
            last_save: Instant::now(),
            banner: None,
            camera_moved: None,
            entered: None,
            autopilot: std::env::var("BRIGHTCAL_GUIDED_AUTOPILOT").is_ok(),
            auto_next: Instant::now() + Duration::from_secs(3),
            step_ok: false,
            seen: Default::default(),
            roles_by_hand: false,
            flaky: Vec::new(),
            entered_at: Instant::now(),
            hold: false,
            pick_role: None,
            show_sec_info: false,
            show_help: std::env::var("BRIGHTCAL_SHOW_HELP").is_ok(),
            return_to: None,
            ring_votes: Default::default(),
            before_img: None,
            after_img: None,
            preview: None,
        }
    }

    /// Name of what is on screen, for screenshot runs.
    pub fn shot_label(&self) -> String {
        if self.preview.is_some() {
            "Report".into()
        } else if self.session.step == Step::KnobMap && self.knob.phase == KnobPhase::Loosen && !self.knob.review {
            "KnobLoosen".into()
        } else if self.adj.phase == AdjPhase::Instruct && self.adj.hint.is_some() && matches!(self.session.step, Step::SecTilt | Step::PriTilt) {
            "Touch".into()
        } else {
            format!("{:?}", self.session.step)
        }
    }

    fn now(&self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }

    fn layout(&self) -> Layout {
        self.layouts.iter().find(|l| l.id == self.session.layout_id).cloned().unwrap_or_else(|| layouts::builtin().remove(0))
    }

    fn reset_settle(&mut self, i: usize) {
        self.settle[i].reset();
    }

    /// The picture changed size: votes on the old rings don't count.
    pub fn ring_votes_reset(&mut self) {
        self.ring_votes.clear();
        self.reset_all_settle();
    }

    fn reset_all_settle(&mut self) {
        for s in &mut self.settle {
            s.reset();
        }
    }
}

fn fresh_session(s: &crate::settings::Settings) -> Session {
    let mut x = Session {
        started: timestamp(),
        scope: s.guided_scope,
        layout_id: if s.guided_layout.is_empty() { layouts::DEFAULT_LAYOUT.into() } else { s.guided_layout.clone() },
        ..Default::default()
    };
    x.sync_kind();
    x
}

fn callout(ui: &mut egui::Ui, col: Color32, text: impl Into<String>) {
    theme::note(ui, col, text);
}

/// The step's one instruction, in large type.
pub(crate) fn instruction(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.add_space(2.0);
    ui.label(RichText::new(text.into()).size(19.0).strong());
    ui.add_space(4.0);
}

fn big_button(ui: &mut egui::Ui, text: &str) -> bool {
    theme::primary(ui, text)
}

/// Lead text under the title.
pub(crate) fn lead(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(15.5).color(theme::muted()));
}

/// Help text tucked away.
pub(crate) fn more(ui: &mut egui::Ui, title: &str, body: &str) {
    egui::CollapsingHeader::new(RichText::new(title).color(theme::muted()).size(14.0)).id_salt(title).show(ui, |ui| {
        ui.label(RichText::new(body).size(14.0).color(theme::muted()));
    });
}

/// Bullseye + one big number: where a reading is relative to its target.
fn bullseye(ui: &mut egui::Ui, v: Option<V2>, tol: f32, label: &str) {
    bullseye_in(ui, v, tol, label, "px");
}

pub(crate) fn bullseye_in(ui: &mut egui::Ui, v: Option<V2>, tol: f32, label: &str, unit: &str) {
    let h = 150.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let c = egui::pos2(rect.left() + h / 2.0, rect.center().y);
    let rr = h / 2.0 - 6.0;
    let col = match v {
        Some(v) if mag(v) <= tol => theme::good(),
        Some(v) if mag(v) <= 3.0 * tol => theme::warn(),
        Some(_) => theme::bad(),
        None => theme::muted(),
    };
    p.circle_filled(c, rr, theme::raised());
    for k in [1.0f32, 2.0, 3.0] {
        p.circle_stroke(c, rr * k / 3.0, egui::Stroke::new(1.0, theme::muted().gamma_multiply(0.5)));
    }
    p.circle_filled(c, rr / 3.0, theme::good().gamma_multiply(0.25));
    p.line_segment([c - egui::vec2(rr, 0.0), c + egui::vec2(rr, 0.0)], egui::Stroke::new(1.0, theme::muted().gamma_multiply(0.4)));
    p.line_segment([c - egui::vec2(0.0, rr), c + egui::vec2(0.0, rr)], egui::Stroke::new(1.0, theme::muted().gamma_multiply(0.4)));
    let tx = rect.left() + h + 18.0;
    match v {
        Some(v) => {
            // the inner ring is the tolerance; the edge is 3x it
            let k = rr / (3.0 * tol.max(0.1));
            let mut d = egui::vec2(v.0 * k, v.1 * k);
            if d.length() > rr - 6.0 {
                d = d.normalized() * (rr - 6.0);
            }
            p.circle_filled(c + d, 8.0, col);
            p.circle_stroke(c + d, 8.0, egui::Stroke::new(2.0, theme::bg()));
            p.text(egui::pos2(tx, c.y - 34.0), egui::Align2::LEFT_CENTER, format!("{:.1} {unit}", mag(v)), egui::FontId::proportional(36.0), col);
        }
        None => {
            p.text(egui::pos2(tx, c.y - 34.0), egui::Align2::LEFT_CENTER, "--", egui::FontId::proportional(36.0), col);
        }
    }
    p.text(egui::pos2(tx, c.y + 6.0), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(15.0), theme::text());
    p.text(egui::pos2(tx, c.y + 28.0), egui::Align2::LEFT_CENTER, format!("target: inside {tol:.1} {unit}"), egui::FontId::proportional(13.5), theme::muted());
}

enum Wait {
    Ready(V2),
    Pending,
}

impl App {
    // ---------------------------------------------------------------------
    // per-frame work
    // ---------------------------------------------------------------------
    pub(super) fn guided_tick(&mut self) {
        if self.s.manual_mode {
            return;
        }
        if self.shot.is_some() {
            // screenshot runs must not overwrite the user's session
            self.guided.dirty = false;
        }
        if std::mem::take(&mut self.det_new) {
            let rings = self.guided_rings();
            // a big target ring is the secondary's shadow (half as sensitive)
            let ro = &mut self.guided.session.roles;
            ro.target_shadow = !ro.rc && ro.primary > 0.0 && ro.target > 0.3 * ro.primary;
            let spot = self.spot.as_ref().map(|t| t.c);
            let sc = self.guided.session.scope;
            let use_spot = if sc.rc() { sc.sec_mark } else { sc.centre_spot };
            let r = g::readings(&rings, spot, self.center(), &self.guided.session.roles, use_spot);
            // How still a reading must be counts relative to how precise it
            // has to be: a 9 px tolerance needn't wait for 0.5 px stillness.
            let tol = self.tolerances();
            self.guided.settle[SP].jitter = (tol.sec_position / 4.0).clamp(0.5, 2.5);
            self.guided.settle[ST].jitter = (tol.sec_tilt / 5.0).clamp(0.4, 0.8);
            self.guided.settle[PT].jitter = (tol.pri_tilt / 5.0).clamp(0.4, 0.8);
            let t = self.guided.now();
            for (i, v) in [r.sec_position, r.sec_tilt, r.pri_tilt].into_iter().enumerate() {
                if let Some(v) = v {
                    self.guided.settle[i].push(t, v);
                }
            }
            self.guided.readings = r;
            if self.guided.session.step == Step::Rings {
                let v = &mut self.guided.ring_votes;
                v.push_back(rings.iter().map(|c| c.r).collect());
                while v.len() > 16 {
                    v.pop_front();
                }
            }
            let roles = self.guided.session.roles;
            let watched = if roles.rc { [roles.secondary, roles.baffle, roles.target] } else { [roles.secondary, roles.primary, roles.target] };
            for (i, rr) in watched.into_iter().enumerate() {
                let q = &mut self.guided.seen[i];
                q.push_back(rr > 0.0 && crate::overlay::find_ring(&rings, rr).is_some());
                while q.len() > 20 {
                    q.pop_front();
                }
            }
            // has the camera moved since the axis was measured?
            // Only a ring fixed to the tube can tell: the focuser rim recorded
            // at the axis step. Rings that move with the mirrors are never used.
            self.guided.camera_moved = None;
            if let Some(ax) = &self.guided.session.axis {
                let roles = self.guided.session.roles;
                let moves_with_mirrors = [roles.primary, roles.target, roles.baffle, roles.mark].iter().any(|&r| r > 0.0 && g::same_ring(r, ax.tube_r))
                    || (roles.rc && roles.secondary > 0.0 && g::same_ring(roles.secondary, ax.tube_r));
                if let (Some(tc), true, false) = (ax.tube_centre, ax.tube_r > 0.0, moves_with_mirrors) {
                    if let Some(c) = crate::overlay::find_ring(&rings, ax.tube_r) {
                        self.guided.camera_moved = Some(mag((c.x - tc.0, c.y - tc.1)));
                    }
                }
            }
        }
        let g = &mut self.guided;
        if g.dirty && g.last_save.elapsed() > Duration::from_secs(2) {
            g.session.updated = timestamp();
            g.session.camera = self.connected_name.clone();
            if let Err(e) = g.session.save() {
                crate::log::log(&format!("guided: session save failed: {e}"));
            }
            g.dirty = false;
            g.last_save = Instant::now();
        }
    }

    fn gdirty(&mut self) {
        self.guided.dirty = true;
    }

    /// The detected rings as Guided Mode uses them (a Newtonian's missed
    /// shadow is added from the spot finder).
    fn guided_rings(&self) -> Vec<crate::detect::Circle> {
        if self.guided.session.scope.rc() {
            self.detected()
        } else {
            g::add_dark_disc(&self.detected(), self.spot.as_ref().map(|t| t.c))
        }
    }

    fn rc(&self) -> bool {
        self.guided.session.scope.rc()
    }

    fn tolerances(&self) -> g::Tolerances {
        let r = &self.guided.readings;
        let roles = &self.guided.session.roles;
        let pr = r.primary_r.unwrap_or(roles.primary.max(50.0));
        let sr = r.secondary_r.unwrap_or(roles.secondary.max(pr));
        g::tolerances_for(&self.guided.session.scope, pr, sr, roles.target_shadow)
    }

    /// Share of recent detections in which each named ring was found.
    fn seen_frac(&self) -> [f32; 3] {
        let mut out = [0.0; 3];
        for (i, q) in self.guided.seen.iter().enumerate() {
            if !q.is_empty() {
                out[i] = q.iter().filter(|&&b| b).count() as f32 / q.len() as f32;
            }
        }
        out
    }

    /// Simulator helpers only when the simulator is the connected camera
    /// (never with an ASCOM or USB camera, nor a still image).
    fn is_sim(&self) -> bool {
        let selected = match &self.choice {
            super::SourceChoice::Camera(c) => Some(c.backend),
            super::SourceChoice::Image(_) => None,
        };
        crate::camera::sim_tools_allowed(selected, self.capture.is_some() && self.connected_name == "Simulator")
    }

    /// Autopilot (simulator only): true at most once every 1.2 s.
    fn auto_go(&mut self) -> bool {
        let g = &mut self.guided;
        if !g.autopilot || g.hold || self.connected_name != "Simulator" || Instant::now() < g.auto_next {
            return false;
        }
        if !matches!(&self.choice, super::SourceChoice::Camera(c) if c.backend == crate::camera::BackendKind::Simulator) {
            return false;
        }
        g.auto_next = Instant::now() + Duration::from_millis(1200);
        true
    }

    fn log_turn(&mut self, m: Mirror, screw: &str, turns: f32, purpose: &str, before: Option<V2>) {
        crate::log::log(&format!("guided: {} {screw} {turns:+.4} turn ({purpose})", m.name()));
        self.guided.session.log.push(g::TurnEntry {
            when: timestamp(),
            mirror: m,
            screw: screw.into(),
            turns,
            purpose: purpose.into(),
            before,
            after: None,
            expected: None,
            pass: 0,
        });
        self.gdirty();
    }

    /// Simulator only: what the turn of a screw does to the simulated scope.
    /// The hidden screw model is deliberately not lined up with the diagram
    /// and the screws differ a little, like a real cell.
    fn sim_turn(&mut self, m: Mirror, idx: usize, turns: f32) {
        let Some(cap) = &self.capture else { return };
        let lay = self.guided.layout();
        let Some(s) = lay.mirror(m).screws.get(idx) else { return };
        // the simulator applies its own screw model (backlash and settling
        // included in realistic mode)
        let key = format!("turn:{}:{}:{}", if m == Mirror::Primary { "P" } else { "S" }, idx, s.angle_deg);
        cap.set(&key, turns as f64, false);
    }

    /// Name the rings from what has been found steadily over the last frames,
    /// using brightness (the primary is the bright disc). None while the
    /// picture is not steady (some ring flickers): the user is asked to Pick.
    fn guess_from_votes(&self) -> Option<g::RingRoles> {
        if self.guided.ring_votes.len() < 12 {
            return None;
        }
        let frames: Vec<Vec<f32>> = self.guided.ring_votes.iter().cloned().collect();
        let (stable, steady) = g::vote_rings(&frames);
        // an RC's rings are told apart by size and brightness, so a faint extra
        // ring that comes and goes doesn't matter as long as the steady ones do
        if (!steady && !self.rc()) || stable.len() < 2 {
            return None;
        }
        let rings = self.guided_rings();
        let mut cs: Vec<crate::detect::Circle> = stable.iter().filter_map(|&r| crate::overlay::find_ring(&rings, r)).collect();
        cs.sort_by(|a, b| b.r.partial_cmp(&a.r).unwrap());
        let p = self.last.as_ref()?;
        let lit = g::ring_brightness(&p.gray, p.w, p.h, &cs);
        let roles = g::guess_roles_for(self.guided.session.scope.kind, &cs, self.spot.as_ref().map(|t| t.c), &lit);
        (roles.complete() && roles.conflict().is_none()).then_some(roles)
    }

    /// True while the found rings flicker (naming waits for a steady picture).
    fn rings_unsteady(&self) -> bool {
        let frames: Vec<Vec<f32>> = self.guided.ring_votes.iter().cloned().collect();
        frames.len() >= 12 && !g::vote_rings(&frames).1
    }

    /// Advanced drawer: simulator options (only with the simulator connected).
    pub(super) fn sim_options_ui(&mut self, ui: &mut egui::Ui) {
        if !self.is_sim() {
            return;
        }
        let Some(cap) = &self.capture else { return };
        let specs = cap.specs();
        let get = |k: &str| specs.iter().find(|s| s.key == k).map(|s| s.value).unwrap_or(0.0);
        egui::CollapsingHeader::new("Simulator").default_open(true).show(ui, |ui| {
            let mut real = get("realistic") > 0.5;
            if ui.checkbox(&mut real, "Realistic image").on_hover_text("Noise, glare, faint vanes, backlash, a mirror that settles, a random start").changed() {
                cap.set("realistic", if real { 1.0 } else { 0.0 }, false);
                self.guided.reset_all_settle();
            }
            if real {
                if ui.button("New random start").clicked() {
                    cap.set("new_start", 1.0, false);
                    self.guided.reset_all_settle();
                }
                let mut seed = get("seed");
                ui.horizontal_wrapped(|ui| {
                    ui.label("Seed");
                    if ui.add(egui::DragValue::new(&mut seed).range(0.0..=99999.0).speed(1.0)).changed() {
                        cap.set("seed", seed.round(), false);
                    }
                    ui.label(RichText::new("0 = random each start").size(12.5).color(theme::muted()));
                });
                let mut vanes = get("vanes");
                if ui.add(egui::Slider::new(&mut vanes, 0.0..=1.0).text("spider vanes")).changed() {
                    cap.set("vanes", vanes, false);
                }
                let mut slack = get("backlash");
                if ui.add(egui::Slider::new(&mut slack, 0.0..=0.05).fixed_decimals(3).text("screw backlash (turns)")).changed() {
                    cap.set("backlash", slack, false);
                }
            }
        });
    }

    /// Show the settle state of one reading; Ready once it holds still.
    fn wait_ui(&mut self, ui: &mut egui::Ui, slot: usize, what: &str) -> Wait {
        let now = self.guided.now();
        match self.guided.settle[slot].state(now) {
            Settle::Settled(v) => Wait::Ready(v),
            Settle::Waiting | Settle::Moving => {
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Hands off, measuring...").color(theme::muted()));
                });
                let _ = what;
                let missing = match slot {
                    SP => self.guided.readings.sec_position.is_none(),
                    ST => self.guided.readings.sec_tilt.is_none(),
                    _ => self.guided.readings.pri_tilt.is_none(),
                };
                if missing {
                    let seen = self.seen_frac();
                    let lost: Vec<&str> = ["secondary outline", "primary", "camera reflection"]
                        .iter()
                        .zip(seen)
                        .filter(|(_, f)| *f < 0.5)
                        .map(|(n, _)| *n)
                        .collect();
                    ui.label(
                        RichText::new(format!(
                            "Not detected right now: {}. Check the light and exposure, or rename the rings.",
                            if lost.is_empty() { "a named ring".to_string() } else { lost.join(", ") }
                        ))
                        .color(theme::warn())
                        .small(),
                    );
                    if ui.small_button("Go to Name the rings").clicked() {
                        self.goto(Step::Rings);
                    }
                }
                ui.ctx().request_repaint_after(Duration::from_millis(250));
                Wait::Pending
            }
            Settle::Drifting { rate_px_s } => {
                callout(
                    ui,
                    theme::warn(),
                    format!(
                        "The {what} reading has not settled for 25 s (creeping about {rate_px_s:.2} px/s). \
                         A loose screw, soft springs, or the mirror shifting in its cell can do this. \
                         Make sure nothing is touching the tube, then check the screws are snug."
                    ),
                );
                let mut out = Wait::Pending;
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Keep waiting").clicked() {
                        self.guided.reset_settle(slot);
                    }
                    if ui.button("Use the current reading anyway").clicked() {
                        if let Some(v) = self.guided.settle[slot].last() {
                            out = Wait::Ready(v);
                        }
                    }
                });
                out
            }
        }
    }

    #[allow(dead_code)]
    fn reading_line(&self, ui: &mut egui::Ui, v: Option<V2>, tol: f32, label: &str) {
        match v {
            Some(v) => {
                let d = mag(v);
                let col = if d <= tol { theme::good() } else if d <= 3.0 * tol { theme::warn() } else { theme::bad() };
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{label}:"));
                    ui.label(RichText::new(format!("{d:.1} px")).color(col).strong().size(16.0));
                    ui.label(RichText::new(format!("(dx {:+.1}, dy {:+.1}; pass ≤ {tol:.1} px)", v.0, v.1)).small().weak());
                });
            }
            None => {
                ui.label(RichText::new(format!("{label}: not detected")).color(theme::warn()));
            }
        }
    }

    // ---------------------------------------------------------------------
    // the panel
    // ---------------------------------------------------------------------
    pub(super) fn guided_panel(&mut self, ui: &mut egui::Ui) {
        self.guided.banner = None;
        self.guided.step_ok = false;
        self.s.detect.enabled = true;
        if self.guided.autopilot {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
        if self.is_sim() {
            if let Some(cap) = &self.capture {
                // test hook: BRIGHTCAL_SIM_SEED=7 runs on the realistic simulator
                if let (true, Some(sd)) = (self.shot.is_some(), std::env::var("BRIGHTCAL_SIM_SEED").ok().and_then(|v| v.parse::<f64>().ok())) {
                    if cap.specs().iter().any(|s| s.key == "realistic" && s.value < 0.5) {
                        cap.set("seed", sd, false);
                        cap.set("realistic", 1.0, false);
                    }
                }
                let want = if self.rc() { 0.0 } else { 1.0 };
                let have = cap.specs().iter().find(|s| s.key == "scope").map(|s| s.value);
                if have.map(|h| (h - want).abs() > 0.5).unwrap_or(false) {
                    cap.set("scope", want, false);
                    self.guided.reset_all_settle();
                    self.guided.ring_votes.clear();
                }
            }
        }
        let step = self.guided.session.step;
        if self.guided.entered != Some(step) {
            self.guided.entered = Some(step);
            self.enter_step(step);
        }

        // resume offer
        if let Some(r) = self.guided.resume.clone() {
            egui::Frame::group(ui.style()).stroke(egui::Stroke::new(1.5, theme::accent())).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Unfinished guided session found").strong());
                ui.label(format!(
                    "Started {}, last saved {}, at step \"{}\". {} turns logged.",
                    r.started,
                    r.updated,
                    r.step.title(),
                    r.log.len()
                ));
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Resume it").clicked() {
                        self.guided.session = r.clone();
                        self.s.guided_scope = r.scope;
                        self.s.guided_layout = r.layout_id.clone();
                        if let Some(ax) = &r.axis {
                            self.set_center(ax.x, ax.y);
                            self.s.overlay.reference = RefMode::OverlayCenter;
                        }
                        self.guided.resume = None;
                        self.guided.entered = None;
                        self.guided.knob = KnobState::new();
                        self.guided.reset_all_settle();
                    }
                    if ui.button("Start a new session").on_hover_text("The old session is kept in a dated file, not deleted").clicked() {
                        if let Err(e) = r.archive(&timestamp()) {
                            self.note(format!("Could not keep the old session: {e}"));
                        }
                        self.guided.resume = None;
                        self.gdirty();
                    }
                });
            });
            ui.add_space(6.0);
        }

        let idx = step.number() - 1;
        ui.label(
            RichText::new(format!(
                "STEP {} OF {}  ·  {}",
                idx + 1,
                Step::ALL.len(),
                if step.is_calibration() { "CALIBRATION" } else { "COLLIMATION" }
            ))
            .size(12.5)
            .color(theme::accent())
            .strong(),
        );
        ui.label(RichText::new(step.title_for(self.guided.session.scope.kind)).size(28.0).strong());
        ui.add_space(2.0);
        if let Some(d) = self.guided.camera_moved {
            if d > 5.0 && step > Step::Axis {
                callout(
                    ui,
                    theme::bad(),
                    format!(
                        "The camera seems to have moved by {d:.0} px since the focuser axis was measured. \
                         If it was removed or rotated, redo \"Find the focuser axis\" and \"Learn the screws\"."
                    ),
                );
            }
        }
        ui.add_space(4.0);

        match step {
            Step::Welcome => self.step_welcome(ui),
            Step::Camera => self.step_camera(ui),
            Step::Scope => self.step_scope(ui),
            Step::Layout => self.step_layout(ui),
            Step::Rings => self.step_rings(ui),
            Step::Axis => self.step_axis(ui),
            Step::KnobMap => self.step_knobmap(ui),
            Step::SecPosition => self.goto(Step::SecTilt),
            Step::SecTilt => self.step_adjust(ui, Mirror::Secondary),
            Step::PriTilt => self.step_adjust(ui, Mirror::Primary),
            Step::Lock => self.step_lock(ui),
            Step::Verify => self.step_verify(ui),
            Step::StarTest => self.step_star(ui),
        }

        // one main action: Continue once the step is done
        ui.add_space(12.0);
        let gate = self.next_gate(step);
        let advisory = matches!(step, Step::SecPosition | Step::SecTilt | Step::PriTilt | Step::Lock | Step::Verify);
        let done = if advisory { self.guided.step_ok } else { gate.is_ok() };
        let (mut back, mut forward) = (false, false);
        if step != Step::StarTest && done {
            let label = if step == Step::Welcome { "Start" } else { "Continue" };
            let resume = self.guided.return_to;
            let label = if step == Step::Camera && resume.is_some() { "Back to the rings" } else { label };
            forward = theme::primary(ui, label) || self.auto_go();
        } else if let Err(why) = &gate {
            if matches!(step, Step::Welcome | Step::Camera | Step::Scope | Step::Rings) {
                ui.label(RichText::new(why).size(13.5).color(theme::muted()));
            }
        }
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            back = step != Step::Welcome && theme::link(ui, "< Back");
            if advisory && !done && step != Step::StarTest {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    forward |= theme::link(ui, "Continue anyway >");
                });
            }
        });
        if back {
            // a person is driving: the test autopilot must not push on
            self.guided.autopilot = false;
        }
        if self.guided.session.step == step {
            if let Some(to) = g::navigate(step, back, forward, self.guided.return_to) {
                crate::log::log(&format!("guided: {} from {step:?} to {to:?}", if back { "back" } else { "next" }));
                self.guided.return_to = None;
                self.goto(to);
            }
        }
    }

    /// From Name the rings to the exposure controls and back.
    fn adjust_exposure(&mut self) {
        self.goto(Step::Camera);
        // the rings are looked at afresh with the new exposure
        self.guided.ring_votes_reset();
        self.guided.return_to = Some(Step::Rings);
    }

    /// Rings step: a click on the live view at image point (x, y) names the
    /// ring under it for the role being picked. If detection missed that
    /// ring, it is fitted from the click and detection is widened.
    pub(super) fn guided_pick(&mut self, x: f32, y: f32, px_per_screen: f32) {
        let Some(role) = self.guided.pick_role else { return };
        let rings = self.detected();
        let tol = 14.0 * px_per_screen;
        let best = rings
            .iter()
            .map(|c| (((x - c.x).powi(2) + (y - c.y).powi(2)).sqrt() - c.r).abs())
            .zip(rings.iter())
            .filter(|(e, c)| *e <= tol + 0.03 * c.r)
            .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap())
            .map(|(_, c)| *c);
        let found = match best {
            Some(c) => Some(c),
            None => {
                // not detected: fit a circle through the clicked edge, centred near the axis
                let (cx, cy) = self.center();
                let r = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
                let fit = if r > 4.0 { self.snap(crate::detect::Circle::new(cx, cy, r)) } else { None };
                if fit.is_some() {
                    self.s.detect.max_circles = self.s.detect.max_circles.max(10);
                }
                fit
            }
        };
        match found {
            Some(c) => {
                let mut roles = self.guided.session.roles;
                roles.assign(role, (c.r * 10.0).round() / 10.0);
                self.guided.session.roles = roles;
                self.guided.roles_by_hand = true;
                self.guided.seen = Default::default();
                self.guided.reset_all_settle();
                self.note(format!("{}: ring r = {:.1} px", self.guided.session.roles.name(role), c.r));
                self.gdirty();
            }
            None => self.note("No ring edge found there. Click right on the edge."),
        }
        self.guided.pick_role = None;
    }

    /// The live frame with the guided overlay, cropped to the scope.
    fn capture_picture(&self) -> Option<crate::report::Img> {
        let p = self.last.as_ref()?;
        let mut rgb = p.rgb.clone();
        {
            let mut pen = crate::overlay::ImagePen {
                img: crate::raster::RgbImage { w: p.w, h: p.h, px: &mut rgb },
                scale: (p.h as f32 / 720.0).max(1.0),
            };
            self.guided_overlay(&mut pen);
        }
        let img = crate::report::Img { w: p.w, h: p.h, rgb };
        let (cx, cy, r) = match self.detected().first() {
            Some(c) => (c.x, c.y, c.r * 1.08),
            None => (p.w as f32 / 2.0, p.h as f32 / 2.0, p.w.min(p.h) as f32 / 2.0),
        };
        Some(img.crop_scale(cx, cy, r, 900))
    }

    fn load_picture(name: &str) -> Option<crate::report::Img> {
        use crate::source::Source;
        let mut src = crate::source::ImageSource::open(&g::session_path().with_file_name(name)).ok()?;
        let f = src.read().ok()??;
        let rgb = if f.channels == 3 { f.data } else { f.data.iter().flat_map(|&v| [v, v, v]).collect() };
        Some(crate::report::Img { w: f.w, h: f.h, rgb })
    }

    pub(super) fn report_data(&self) -> crate::report::ReportData {
        let gs = &self.guided.session;
        let tol = self.tolerances();
        let lay = self.guided.layout();
        let when = {
            let t = timestamp(); // 20261220_214112Z
            format!("{}-{}-{} {}:{} UTC", &t[0..4], &t[4..6], &t[6..8], &t[9..11], &t[11..13])
        };
        crate::report::ReportData {
            when,
            camera: if gs.camera.is_empty() { self.connected_name.clone() } else { gs.camera.clone() },
            scope: gs.scope,
            layout: lay.name.clone(),
            axis: gs.axis.as_ref().map(|a| (a.x, a.y, a.angle_deg, a.rms)),
            start: gs.start_readings,
            fin: gs.final_readings,
            tol: [tol.sec_position, tol.sec_tilt, tol.pri_tilt],
            decentre_mm: tol.decentre_mm,
            target_shadow: gs.roles.target_shadow,
            log: gs.log.clone(),
            passes: gs.passes.clone(),
            before: self.guided.before_img.clone().or_else(|| Self::load_picture("guided_before.png")),
            after: self.guided.after_img.clone().or_else(|| Self::load_picture("guided_after.png")),
        }
    }

    fn open_report(&mut self, ctx: &egui::Context) {
        let d = self.report_data();
        let (pages, images) = crate::report::layout(&d);
        let pdf = crate::report::to_pdf(&pages, &images, &format!("BrightCAL collimation report {}", d.when));
        let tex = images
            .iter()
            .enumerate()
            .map(|(i, im)| ctx.load_texture(format!("report_img{i}"), egui::ColorImage::from_rgb([im.w, im.h], &im.rgb), egui::TextureOptions::LINEAR))
            .collect();
        let name = format!("BrightCAL_report_{}.pdf", timestamp());
        self.guided.preview = Some(Preview { pages, tex, pdf, name, opened: Instant::now() });
        self.guided.entered_at = Instant::now();
    }

    /// Show any pages in the report preview (used to check the guide).
    pub(super) fn open_pages(&mut self, ctx: &egui::Context, pages: Vec<crate::report::Page>, images: Vec<crate::report::Img>, name: &str) {
        let pdf = crate::report::to_pdf(&pages, &images, name);
        let tex = images
            .iter()
            .enumerate()
            .map(|(i, im)| ctx.load_texture(format!("pages_img{i}"), egui::ColorImage::from_rgb([im.w, im.h], &im.rgb), egui::TextureOptions::LINEAR))
            .collect();
        self.guided.preview = Some(Preview { pages, tex, pdf, name: name.into(), opened: Instant::now() });
        self.guided.entered_at = Instant::now();
    }

    /// Explanation of the secondary-centring reading (information only).
    pub(super) fn sec_info_window(&mut self, ctx: &egui::Context) {
        if !self.guided.show_sec_info {
            return;
        }
        let mut open = true;
        egui::Window::new(RichText::new("Secondary centring").strong())
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .open(&mut open)
            .show(ctx, |ui| {
                for t in [
                    "This number is how far the outline of the secondary mirror sits from the focuser's axis, in camera pixels.",
                    "A few pixels, even up to about 15, is normal and often intentional: many telescopes, especially fast ones, offset the secondary on purpose. It mostly affects how evenly the edge of the field is lit, not how sharp stars are.",
                    "Collimation itself is set by the secondary's tilt and the primary's tilt. Both are measured and adjusted separately in this guide.",
                    "Changing the secondary's centring means moving the secondary along or around the tube with its centre bolt or the spider. That is part of building or servicing the telescope, so this guide only reports it and never asks you to adjust it.",
                ] {
                    ui.label(RichText::new(t).size(14.5));
                    ui.add_space(4.0);
                }
            });
        if !open {
            self.guided.show_sec_info = false;
        }
    }

    /// The report preview window: rendered pages, Save PDF and Cancel.
    pub(super) fn report_window(&mut self, ctx: &egui::Context) {
        let Some(pv) = &self.guided.preview else { return };
        let mut close = false;
        let mut save = false;
        let screen = ctx.content_rect();
        let h = (screen.height() - 80.0).max(300.0);
        let w = (h * 0.78).min(screen.width() - 60.0);
        egui::Window::new(RichText::new("Report preview").strong())
            .collapsible(false)
            .resizable(false)
            .fixed_size(egui::vec2(w, h))
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("{} page(s)", pv.pages.len())).color(theme::muted()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("Save PDF").strong()).fill(theme::accent())).clicked() {
                            save = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                });
                egui::ScrollArea::vertical().id_salt("report_pages").show(ui, |ui| {
                    let pw = ui.available_width() - 12.0;
                    for page in &pv.pages {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(pw, pw * crate::report::PAGE_H / crate::report::PAGE_W), egui::Sense::hover());
                        crate::report::paint_page(ui.painter(), r, page, &pv.tex);
                        ui.add_space(10.0);
                    }
                });
            });
        // screenshot runs save without a dialog once the preview has been seen
        let auto_out = std::env::var("BRIGHTCAL_REPORT_OUT").ok().filter(|_| self.guided.autopilot && !self.guided.hold);
        if auto_out.is_some() && pv.opened.elapsed() > Duration::from_secs(2) {
            save = true;
        }
        if save {
            let target = match auto_out {
                Some(p) => Some(std::path::PathBuf::from(p)),
                None => {
                    let dir = self.s.snapshot_dir();
                    let _ = std::fs::create_dir_all(&dir);
                    rfd::FileDialog::new().set_directory(&dir).set_file_name(&pv.name).add_filter("PDF", &["pdf"]).save_file()
                }
            };
            if let Some(path) = target {
                match std::fs::write(&path, &pv.pdf) {
                    Ok(()) => self.note(format!("Report saved: {}", path.display())),
                    Err(e) => self.note(format!("Could not save the report: {e}")),
                }
                close = true;
            }
        }
        if close {
            self.guided.preview = None;
        }
    }

    /// Jump list of steps (Advanced drawer).
    pub(super) fn guided_steps_ui(&mut self, ui: &mut egui::Ui) {
        let step = self.guided.session.step;
        for s in Step::ALL {
            let done = s < step;
            let col = if s == step { theme::accent() } else if done { theme::text() } else { theme::muted() };
            let txt = RichText::new(format!("{}{}", if done { "+ " } else if s == step { "> " } else { "   " }, s.title())).color(col);
            if ui.add_enabled(s <= step, egui::Button::new(txt).frame(false)).clicked() && s != step {
                self.goto(s);
            }
        }
    }

    fn goto(&mut self, s: Step) {
        self.guided.session.step = s;
        self.guided.return_to = None;
        self.gdirty();
    }

    fn enter_step(&mut self, s: Step) {
        self.guided.entered_at = Instant::now();
        self.guided.reset_all_settle();
        match s {
            Step::KnobMap => {
                let st = KnobState::new();
                self.guided.knob = st;
                let lay = self.guided.layout();
                let maps = &self.guided.session.knobs;
                let complete = |m: Mirror| {
                    let n = lay.mirror(m).screws.len();
                    maps.get(m).len() == n && maps.get(m).iter().all(|k| k.is_some())
                };
                if complete(Mirror::Secondary) && complete(Mirror::Primary) {
                    self.guided.knob.review = true;
                } else {
                    self.knob_plan(&[Mirror::Secondary, Mirror::Primary]);
                }
            }
            Step::SecTilt => self.guided.adj = AdjState::new(Mirror::Secondary),
            Step::PriTilt => self.guided.adj = AdjState::new(Mirror::Primary),
            Step::Lock => self.guided.lock = LockState::new(),
            Step::Rings => self.guided.seen = Default::default(),
            _ => {}
        }
    }

    fn next_gate(&self, step: Step) -> Result<(), String> {
        let gs = &self.guided.session;
        match step {
            Step::Camera => {
                if self.capture.is_none() {
                    return Err("Connect a camera first.".into());
                }
                if self.guided.camera_override {
                    return Ok(());
                }
                let exp = self.exposure_state().0;
                if exp != g::Exposure::Ok {
                    return Err("Fix the exposure first (see above).".into());
                }
                if self.tracked.len() < 3 {
                    return Err("Waiting until at least 3 rings are detected.".into());
                }
                Ok(())
            }
            Step::Scope if !gs.scope.valid() => Err("Enter a sensible focal length and aperture.".into()),
            Step::Rings => {
                if !gs.roles.complete() {
                    return Err(if gs.scope.rc() {
                        "Name the secondary edge and the camera reflection (or the primary-baffle reflection)."
                    } else {
                        "Name the primary and the camera reflection (or shadow) rings."
                    }
                    .into());
                }
                let seen = self.seen_frac();
                let r = &gs.roles;
                let radii = [r.secondary, if r.rc { r.baffle } else { r.primary }, r.target];
                if self.guided.seen[2].len() < 10 || !g::named_rings_hold(radii, seen) {
                    return Err("Each named ring must be detected steadily (80 % of frames). Pick rings that stay found.".into());
                }
                Ok(())
            }
            Step::Axis if gs.axis.is_none() => Err("Record A and B and accept the axis first.".into()),
            Step::KnobMap => {
                for m in [Mirror::Secondary, Mirror::Primary] {
                    let n = gs.knobs.vectors(m).iter().filter(|v| v.is_some()).count();
                    if n < 2 {
                        return Err(format!("Map at least two {} screws first.", m.name()));
                    }
                }
                if !self.guided.knob.review {
                    return Err("Finish mapping every screw.".into());
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    // ---------------------------------------------------------------------
    // 1. welcome
    // ---------------------------------------------------------------------
    fn step_welcome(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        crate::logo::wordmark(ui, 56.0, theme::night());
        ui.add_space(8.0);
        lead(ui, "Calibrate the app to your telescope, then collimate it one small turn at a time. The app says which screw, which way and how far. About 30-60 minutes the first time.");
        ui.add_space(6.0);
        ui.add_space(6.0);
        ui.label(RichText::new("You'll need").strong());
        for t in [
            "The collimation camera in the focuser instead of an eyepiece, held firmly.",
            "Even light in the tube: a lamp or a white sheet at the front of the tube, not shining into the camera.",
            "The tube at the angle you observe at, or horizontal. Don't bump it during the session.",
            "The right tools for your screws (hex key, screwdriver).",
        ] {
            ui.label(RichText::new(format!("•  {t}")).color(theme::muted()));
        }
        more(ui, "Saving and resuming", "Everything is saved as you go. You can stop and resume later, but if the camera is taken out or rotated, the axis and screw map must be redone.");
    }

    // ---------------------------------------------------------------------
    // 2. camera & exposure
    // ---------------------------------------------------------------------
    fn exposure_state(&self) -> (g::Exposure, u8, f32) {
        let Some(p) = &self.last else { return (g::Exposure::TooDark, 0, 0.0) };
        let (cx, cy, r) = match self.tracked.first() {
            Some(t) => (t.c.x, t.c.y, t.c.r),
            None => (p.w as f32 / 2.0, p.h as f32 / 2.0, p.w.max(p.h) as f32),
        };
        let mut px = Vec::new();
        let r2 = r * r;
        for y in (0..p.h).step_by(2) {
            for x in (0..p.w).step_by(2) {
                let (dx, dy) = (x as f32 - cx, y as f32 - cy);
                if dx * dx + dy * dy <= r2 {
                    px.push(p.gray[y * p.w + x]);
                }
            }
        }
        g::judge_exposure(&px)
    }

    fn step_camera(&mut self, ui: &mut egui::Ui) {
        lead(ui, "Choose the camera that is in the focuser.");
        let ctx = ui.ctx().clone();
        let mut choice = self.choice.clone();
        let cams: Vec<super::SourceChoice> = self.cams.iter().cloned().map(super::SourceChoice::Camera).collect();
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("g_cam_pick")
                .width(ui.available_width() - 90.0)
                .selected_text(choice.label())
                .show_ui(ui, |ui| {
                    for c in cams {
                        let l = c.label();
                        ui.selectable_value(&mut choice, c, l);
                    }
                });
            if ui.button("Rescan").clicked() {
                self.refresh_cameras();
            }
        });
        if choice != self.choice || self.capture.is_none() {
            let changed = choice != self.choice;
            self.choice = choice;
            if changed || theme::primary(ui, "Connect") {
                self.connect(&ctx);
            }
        }
        self.ascom_buttons(ui);
        ui.label(RichText::new("USB (UVC) cameras such as Arducam need nothing extra.").size(13.0).color(theme::muted()));
        let Some(cap) = &self.capture else { return };
        let specs = cap.specs();
        let mut changes = Vec::new();
        egui::CollapsingHeader::new(RichText::new("Adjust exposure by hand").color(theme::muted()).size(14.0)).id_salt("g_exp").show(ui, |ui| {
            for sp in specs.iter().filter(|s| s.key == "exposure" || s.key == "gain") {
                if let Some(c) = control_widget(ui, sp) {
                    changes.push(c);
                }
            }
        });
        for (k, v, a) in changes {
            if k == "exposure" {
                self.s.scope_ae = false;
            }
            if let Some(cap) = &self.capture {
                cap.set(&k, v, a);
            }
            self.s.camera_controls.entry(self.connected_name.clone()).or_default().insert(k, (v, a));
        }
        ui.checkbox(&mut self.s.scope_ae, "Let the app set the exposure (recommended)")
            .on_hover_text("Meters only the scope, not the black surround");
        let (exp, p995, clipped) = self.exposure_state();
        let rings = self.tracked.len();
        match exp {
            g::Exposure::Saturated => {
                callout(ui, theme::bad(), format!("Too bright: {clipped:.1}% of the scope is pure white, so ring edges are lost. Lower the exposure or gain, or dim the light."));
                if ui.button("Halve the exposure").clicked() {
                    self.scale_exposure(0.5);
                }
            }
            g::Exposure::TooDark => {
                callout(ui, theme::warn(), format!("Too dark (brightest parts only {p995}/255). Raise the exposure or gain, or add light at the front of the tube."));
                if ui.button("Double the exposure").clicked() {
                    self.scale_exposure(2.0);
                }
            }
            g::Exposure::Ok => {
                callout(ui, theme::good(), format!("Exposure looks good (brightest parts {p995}/255)."));
            }
        }
        ui.horizontal_wrapped(|ui| {
            theme::pill(ui, if rings >= 3 { theme::good() } else { theme::warn() }, &format!("{rings} rings found"));
        });
        if rings < 3 {
            more(ui, "Rings not showing?", "Expected: the focuser tube's rim, the secondary's outline, the primary seen in it, and the small reflection of the camera itself. Check the lighting and exposure, or reset ring detection below.");
            if ui.button("Reset ring detection to defaults").on_hover_text("Detection settings tuned for another camera can hide rings").clicked() {
                self.s.detect = crate::detect::DetectSettings::default();
            }
            ui.checkbox(&mut self.guided.camera_override, "Continue anyway");
        }
        self.guided.banner = Some(match exp {
            g::Exposure::Saturated => "Too bright — lower the exposure".into(),
            g::Exposure::TooDark => "Too dark — raise the exposure or add light".into(),
            g::Exposure::Ok if rings < 3 => "Waiting for rings to be detected…".into(),
            g::Exposure::Ok => "Camera ready".into(),
        });
    }

    fn scale_exposure(&mut self, k: f64) {
        self.s.scope_ae = false;
        if let Some(cap) = &self.capture {
            if let Some(sp) = cap.specs().into_iter().find(|s| s.key == "exposure") {
                cap.set("exposure", (sp.value * k).clamp(sp.min, sp.max), false);
            }
        }
    }

    // ---------------------------------------------------------------------
    // 3. scope
    // ---------------------------------------------------------------------
    fn step_scope(&mut self, ui: &mut egui::Ui) {
        let before = self.guided.session.scope;
        let sc = &mut self.guided.session.scope;
        ui.label(RichText::new("Telescope type").strong());
        for k in [g::ScopeKind::Rc, g::ScopeKind::Newtonian] {
            ui.radio_value(&mut sc.kind, k, k.name());
        }
        if sc.kind != before.kind {
            // typical figures for the new type
            *sc = match sc.kind {
                g::ScopeKind::Rc => g::ScopeInfo::default(),
                g::ScopeKind::Newtonian => g::ScopeInfo::newtonian(1000.0, 200.0, false),
            };
        }
        ui.add_space(4.0);
        egui::Grid::new("scope").num_columns(2).show(ui, |ui| {
            ui.label("Focal length");
            ui.add(egui::DragValue::new(&mut sc.focal_mm).range(100.0..=10000.0).suffix(" mm").speed(5.0));
            ui.end_row();
            ui.label(if sc.rc() { "Aperture" } else { "Aperture (mirror diameter)" });
            ui.add(egui::DragValue::new(&mut sc.aperture_mm).range(50.0..=1600.0).suffix(" mm").speed(1.0));
            ui.end_row();
        });
        let f = sc.focal_ratio();
        if sc.rc() {
            ui.label(format!("Focal ratio f/{f:.1}."));
            ui.label(
                RichText::new(
                    "On a GSO-style RC the focuser is fixed to the primary's plate, so turning a primary screw also tilts \
                     the focuser and camera. The app sets the secondary by autocollimation (the camera's reflection on the \
                     secondary's centre) and the primary roughly; finish the primary on a defocused star.",
                )
                .small()
                .color(theme::muted()),
            );
            ui.add_space(4.0);
            ui.label(RichText::new("Does your secondary have a centre mark?").strong());
            ui.horizontal_wrapped(|ui| {
                ui.radio_value(&mut sc.sec_mark, true, "Yes (a small ring at its centre)");
                ui.radio_value(&mut sc.sec_mark, false, "No");
            });
            if !sc.sec_mark {
                ui.label(RichText::new("That's fine: the app uses the centre of the secondary's edge instead.").small());
            }
        } else {
            let mm = g::coma_tolerance_mm(f);
            ui.label(RichText::new("Newtonian support is experimental: not yet tested on a real telescope.").small().color(theme::warn()));
            ui.label(format!("Focal ratio f/{f:.1}. The primary may be off by up to about {mm:.2} mm at the focus before coma shows (≈ F³/92)."));
            if f < 4.5 {
                ui.label(RichText::new("Fast scope: tolerances are tight, expect small turns (1/8, or 1/16 when fine-tuning).").small().color(theme::warn()));
            }
            ui.add_space(4.0);
            ui.label(RichText::new("Does your primary mirror have a centre spot?").strong());
            ui.horizontal_wrapped(|ui| {
                ui.radio_value(&mut sc.centre_spot, true, "Yes (a small ring or dot at its centre)");
                ui.radio_value(&mut sc.centre_spot, false, "No");
            });
            if !sc.centre_spot {
                ui.label(
                    RichText::new("That's fine: the app uses the centre of the primary's reflected edge instead (slightly less precise).")
                        .small(),
                );
                egui::CollapsingHeader::new("How to add a centre spot (optional)").show(ui, |ui| {
                    ui.label(
                        "1. Take the primary out of its cell (photograph the clips and the screw positions first).\n\
                         2. Trace the mirror on paper, cut out the circle, fold it in half twice: the fold crossing is the centre. \
                            Cut a tiny hole there.\n\
                         3. Lay the template on the mirror face, aligned with the edge, and mark through the hole with a fine marker.\n\
                         4. Stick a paper hole-reinforcement ring (about 5–6 mm inside) centred on the mark. \
                            The secondary's shadow covers it, so it costs no light.\n\
                         5. Re-install the mirror, snug the clips without pinching it, and restart the guided session.",
                    );
                });
            }
        }
        let sc = *sc;
        if sc != before {
            self.s.guided_scope = sc;
            // the spot finder finds the RC camera reflection and the Newtonian centre spot
            self.s.detect.spot_enabled = sc.rc() || sc.centre_spot || self.s.detect.spot_enabled;
            if sc.kind != before.kind {
                self.guided.session.sync_kind();
                self.guided.ring_votes.clear();
                self.guided.roles_by_hand = false;
                self.guided.reset_all_settle();
            }
            self.gdirty();
        }
    }

    // ---------------------------------------------------------------------
    // 4. layout
    // ---------------------------------------------------------------------
    fn step_layout(&mut self, ui: &mut egui::Ui) {
        let cur = self.guided.layout();
        ui.label("Which looks like your telescope? Pick the closest; the labels are what the app will call each screw.");
        let mut pick = cur.id.clone();
        for l in &self.guided.layouts {
            ui.radio_value(&mut pick, l.id.clone(), RichText::new(&l.name).strong());
        }
        if pick != cur.id {
            self.guided.session.layout_id = pick.clone();
            self.s.guided_layout = pick;
            // screw counts may differ: the old map no longer applies
            self.guided.session.knobs = g::KnobMaps::default();
            self.gdirty();
        }
        if let Some(e) = &self.guided.layouts_err {
            ui.label(RichText::new(format!("layouts.json ignored: {e}")).small().color(theme::warn()));
        }
        let lay = self.guided.layout();
        ui.label(RichText::new(&lay.description).small());
        let w = (ui.available_width() / 2.0 - 6.0).clamp(140.0, 260.0);
        let rot = self.guided.session.label_rotation;
        ui.horizontal_wrapped(|ui| {
            layouts::draw(ui, Mirror::Primary, &lay.primary, &DiagramStyle { rotate_deg: rot[0], ..Default::default() }, w);
            layouts::draw(ui, Mirror::Secondary, &lay.secondary, &DiagramStyle { rotate_deg: rot[1], ..Default::default() }, w);
        });
        ui.label(
            RichText::new(
                "Clockwise is always as YOU see it from that end: primary screws from behind the mirror, secondary screws \
                 from the front of the tube. So the same twist is \"clockwise\" at one end and \"counter-clockwise\" at the other.",
            )
            .small(),
        );
        egui::CollapsingHeader::new("Labels in different places on your scope?").show(ui, |ui| {
            ui.label(RichText::new("Turn the labels to match where your screws sit. The app learns what each screw really does, so this only makes the pictures match.").small());
            let mut r = self.guided.session.label_rotation;
            ui.add(egui::Slider::new(&mut r[0], -180.0..=180.0).text("primary labels °"));
            ui.add(egui::Slider::new(&mut r[1], -180.0..=180.0).text("secondary labels °"));
            if r != self.guided.session.label_rotation {
                self.guided.session.label_rotation = r;
                self.gdirty();
            }
        });
        ui.label(
            RichText::new("Put a small tape label with these letters next to each screw now; every instruction uses them.").small().weak(),
        );
    }

    fn diagram(&self, ui: &mut egui::Ui, m: Mirror, hi: Option<usize>, dir: f32, lock: bool) {
        self.diagram_style(ui, m, DiagramStyle { highlight: hi, turn_dir: dir, highlight_lock: lock, ..Default::default() });
    }

    fn diagram_style(&self, ui: &mut egui::Ui, m: Mirror, mut st: DiagramStyle) {
        let lay = self.guided.layout();
        st.rotate_deg = self.guided.session.label_rotation[if m == Mirror::Primary { 0 } else { 1 }];
        let w = ui.available_width().clamp(160.0, 330.0);
        ui.vertical_centered(|ui| {
            layouts::draw(ui, m, lay.mirror(m), &st, w);
        });
    }

    // ---------------------------------------------------------------------
    // 5. ring roles
    // ---------------------------------------------------------------------
    fn step_rings(&mut self, ui: &mut egui::Ui) {
        let rings = self.detected();
        if !self.guided.session.roles.complete() && rings.len() >= 2 {
            if let Some(r) = self.guess_from_votes() {
                self.guided.session.roles = r;
            }
            self.guided.seen = Default::default();
            self.gdirty();
        }
        // A target that keeps dropping out (often the small camera
        // reflection) is swapped for the next smallest ring, unless the user
        // picked it by hand.
        let seen = self.seen_frac();
        if !self.rc() && !self.guided.roles_by_hand && self.guided.seen[2].len() >= 12 && seen[2] < 0.5 {
            let r = self.guided.session.roles;
            let taken = [r.drawtube, r.secondary, r.primary, r.target];
            self.guided.flaky.push(r.target);
            let flaky = self.guided.flaky.clone();
            let pick = rings
                .iter()
                .rev()
                .map(|c| c.r)
                .find(|&cr| !taken.iter().chain(flaky.iter()).any(|&t| (t - cr).abs() <= 0.12 * t + 2.0));
            if let Some(cr) = pick {
                crate::log::log(&format!("guided: target r={:.1} is flaky, switching to r={cr:.1}", r.target));
                self.guided.session.roles.target = (cr * 10.0).round() / 10.0;
                self.guided.seen = Default::default();
                self.gdirty();
            }
        }
        lead(ui, "Check the coloured labels on the image. To fix one, press Pick and click that ring's edge in the live view.");
        if !self.guided.session.roles.complete() {
            if self.rings_unsteady() {
                callout(ui, theme::warn(), "The rings keep flickering, so they can't be named automatically. Adjust the exposure or light, or name them yourself with Pick.");
            } else if self.guided.ring_votes.len() < 12 {
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Looking at the rings...").color(theme::muted()));
                });
            }
        }
        let r = self.guided.session.roles;
        if !r.complete() && self.guided.ring_votes.len() >= 12 {
            let missing: Vec<&str> = if self.rc() {
                let mut m = Vec::new();
                if r.secondary <= 0.0 { m.push("secondary edge"); }
                if r.target <= 0.0 && r.baffle <= 0.0 { m.push("primary-baffle reflection or camera reflection"); }
                m
            } else {
                let mut m = Vec::new();
                if r.primary <= 0.0 { m.push("primary"); }
                if r.target <= 0.0 { m.push("camera reflection"); }
                m
            };
            callout(
                ui,
                theme::warn(),
                format!("Not found yet: {}. This is usually the exposure: too dark hides faint rings, too bright washes out edges.", missing.join(", ")),
            );
            if theme::secondary(ui, "Adjust exposure") {
                self.adjust_exposure();
                return;
            }
        }
        let roles_before = self.guided.session.roles;
        let mut roles = roles_before;
        let rows: Vec<(&str, Color32, &str)> = if self.rc() {
            vec![
                ("Tube end", Color32::GRAY, "Outermost ring: the end of the tube at the primary. It moves with the camera (the focuser is on the primary's plate), so it shows if the camera is moved. Optional."),
                ("Secondary edge", Color32::from_rgb(255, 220, 60), "The outer edge of the bright annulus: the secondary mirror's edge, with the primary mirror seen inside it."),
                ("Primary-baffle reflection", Color32::from_rgb(0, 220, 255), "The large dark disc inside the bright annulus: the primary baffle seen in the secondary."),
                ("Camera reflection", Color32::from_rgb(255, 80, 255), "The small ring in the dark disc: the camera seen in the secondary. If it isn't found as a ring, the dark disc itself is used instead."),
                ("Secondary mark", Color32::from_rgb(90, 230, 120), "The secondary's centre ring mark, if it shows up as a ring. Optional: without it, the centre of the secondary's edge is used."),
            ]
        } else {
            vec![
                ("Focuser rim", Color32::GRAY, "Outermost ring: the end of the focuser tube. Optional."),
                ("Secondary outline", Color32::from_rgb(255, 220, 60), "The edge of the secondary mirror itself."),
                ("Primary (in secondary)", Color32::from_rgb(0, 220, 255), "The primary mirror's edge seen in the secondary; its clips sit on it."),
                ("Camera reflection", Color32::from_rgb(255, 80, 255), "The small disc near the middle: the camera seen in the primary. The secondary's shadow also works."),
            ]
        };
        let mut pick = self.guided.pick_role;
        egui::Grid::new("roles").num_columns(3).spacing([10.0, 8.0]).show(ui, |ui| {
            for (i, (name, col, help)) in rows.iter().enumerate() {
                ui.label(RichText::new(*name).color(*col)).on_hover_text(*help);
                let mut v = roles.get(i);
                egui::ComboBox::from_id_salt(("role", i))
                    .width(110.0)
                    .selected_text(if v > 0.0 { format!("r = {:.0} px", v) } else { "none".into() })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut v, 0.0, "none");
                        for c in &rings {
                            let r = (c.r * 10.0).round() / 10.0;
                            ui.selectable_value(&mut v, r, format!("r = {:.1} px", c.r));
                        }
                    });
                roles.set(i, v);
                let on = pick == Some(i);
                if ui.selectable_label(on, if on { "click the ring..." } else { "Pick" }).clicked() {
                    pick = if on { None } else { Some(i) };
                }
                ui.end_row();
            }
        });
        if pick != self.guided.pick_role {
            self.guided.pick_role = pick;
        }
        if let Some(i) = self.guided.pick_role {
            self.guided.banner = Some(format!("Click on the edge of the {}", self.guided.session.roles.name(i)));
        }
        let mut guessed = false;
        if theme::link(ui, "Guess again") {
            self.guided.ring_votes.clear();
            roles = g::RingRoles::new(self.rc());
            guessed = true;
        }
        if roles != roles_before && !guessed {
            // whatever changed takes that ring away from any other role
            for i in 0..roles.n() {
                if roles.get(i) != roles_before.get(i) {
                    let r = roles.get(i);
                    roles = roles_before;
                    roles.assign(i, r);
                    break;
                }
            }
        }
        if roles != roles_before {
            self.guided.roles_by_hand = true;
            self.guided.seen = Default::default();
            self.guided.session.roles = roles;
            self.guided.reset_all_settle();
            self.gdirty();
        }
        if self.rc() && self.guided.session.roles.target <= 0.0 {
            let s = self.guided.readings.sec_tilt.is_some();
            ui.label(
                RichText::new(if s {
                    "Camera reflection: not found as a ring, so the dark disc (blue) is used instead."
                } else {
                    "Camera reflection: not found yet. Name it with Pick, or check that Detection > Find centre spot is on."
                })
                .small()
                .color(if s { theme::good() } else { theme::warn() }),
            );
        }
        if !self.rc() && self.guided.session.scope.centre_spot {
            let s = self.spot.is_some();
            ui.label(RichText::new(if s { "Centre spot: found (green)." } else { "Centre spot: not found yet (Detection > Find centre spot)." }).small().color(if s { theme::good() } else { theme::warn() }));
        }
        let seen = self.seen_frac();
        ui.label(RichText::new("How steadily each ring is found:").small());
        let names = if self.rc() { ["secondary edge", "primary-baffle reflection", "camera reflection"] } else { ["secondary", "primary", "camera reflection"] };
        let r = self.guided.session.roles;
        let radii = [r.secondary, if r.rc { r.baffle } else { r.primary }, r.target];
        for ((name, f), _) in names.iter().zip(seen).zip(radii).filter(|(_, r)| *r > 0.0) {
            let col = if f >= 0.8 { theme::good() } else if f >= 0.4 { theme::warn() } else { theme::bad() };
            ui.label(RichText::new(format!("   {name}: {:.0} %", f * 100.0)).small().color(col));
        }
        if !self.rc() && seen[2] < 0.8 && self.guided.seen[2].len() >= 10 {
            ui.label(
                RichText::new(
                    "The camera reflection keeps dropping out. Pick the secondary's shadow instead (the dark disc in the \
                     middle of the primary, with the spider vanes): it works the same way, just half as sensitive.",
                )
                .small()
                .color(theme::warn()),
            );
        }
        if self.guided.pick_role.is_none() {
            self.guided.banner = Some("Check the coloured ring labels".into());
        }
        if let Some(why) = self.guided.session.roles.conflict() {
            callout(ui, theme::bad(), why);
        }
        if self.guided.session.roles.complete() && theme::link(ui, "Ring missing? Adjust exposure") {
            self.adjust_exposure();
        }
    }

    // ---------------------------------------------------------------------
    // 6. focuser axis
    // ---------------------------------------------------------------------
    fn step_axis(&mut self, ui: &mut egui::Ui) {
        ui.label(
            "The camera's lens is never exactly on the focuser's axis. To find the axis, the app records the view, \
             you rotate the camera HOLDER about half a turn in the focuser, and it records again.",
        );
        if self.rc() {
            ui.label(
                RichText::new(
                    "On a GSO-style RC the focuser is fixed to the primary's plate, so this is the axis of the primary's \
                     plate (and focuser). It also tells the app if the camera is later moved in its holder.",
                )
                .small()
                .color(theme::muted()),
            );
        }
        let a_done = self.calib.a.is_some();
        let b_done = self.calib.b.is_some();
        let collecting = self.calib.collecting.as_ref().map(|(s, v)| (*s, v.len()));
        if let Some((slot, n)) = collecting {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(format!("Recording {}: {n}/{CALIB_SAMPLES} — hands off", if slot == Slot::A { "A" } else { "B" }));
            });
            self.guided.banner = Some("Recording — don't touch the telescope".into());
            return;
        }
        if !a_done {
            instruction(ui, "1. Make sure the focuser's thumbscrew holds the camera holder snugly. Then press Record A.");
            if big_button(ui, "Record A") || self.auto_go() {
                self.calib = Calib { a: None, b: None, collecting: Some((Slot::A, Vec::new())), solution: None };
            }
            self.guided.banner = Some("Press Record A".into());
            return;
        }
        if !b_done {
            instruction(
                ui,
                "2. Loosen the focuser thumbscrew and rotate the WHOLE camera holder about half a turn in the focuser \
                 (not the camera inside its holder). Push it fully home, tighten the thumbscrew the same as before, then press Record B.",
            );
            let rotated = self.calib.collecting.is_none() && self.capture.as_ref().map(|c| c.specs().iter().any(|s| s.key == "rot" && s.value != 0.0)).unwrap_or(false);
            if self.is_sim() && (theme::secondary(ui, "Rotate the holder for me (simulator)") || (!rotated && self.auto_go())) {
                if let Some(cap) = &self.capture {
                    let rot = cap.specs().iter().find(|s| s.key == "rot").map(|s| s.value).unwrap_or(0.0);
                    cap.set("rot", (rot + 180.0) % 360.0, false);
                }
            }
            if big_button(ui, "Record B") || (rotated && self.auto_go()) {
                self.calib.collecting = Some((Slot::B, Vec::new()));
            }
            self.guided.banner = Some("Rotate the camera holder ½ turn in the focuser, then Record B".into());
            return;
        }
        let Some(sol) = self.calib.solution.clone() else {
            callout(ui, theme::bad(), "The rings couldn't be matched between A and B, or the image didn't rotate. Redo both.");
            if ui.button("Redo A and B").clicked() {
                self.calib = Calib { a: None, b: None, collecting: None, solution: None };
            }
            return;
        };
        let used = sol.rings.iter().filter(|r| r.used).count();
        let ang_ok = (sol.angle_deg - 180.0).abs() <= 30.0;
        let rms_ok = sol.rms <= 1.5;
        let enough = used >= 2;
        ui.label(format!(
            "Rotation {:.0}° · fit error {:.2} px · {used} of {} rings followed the rotation",
            sol.angle_deg,
            sol.rms,
            sol.rings.len()
        ));
        let clean = ang_ok && rms_ok && enough;
        if !clean {
            let mut why = Vec::new();
            if !ang_ok {
                why.push("the holder was not turned close to half a turn");
            }
            if !rms_ok {
                why.push("the rings didn't move as one rigid rotation (holder not seated the same way, or the camera turned inside the holder)");
            }
            if !enough {
                why.push("too few rings followed the rotation");
            }
            callout(ui, theme::bad(), format!("Not clean enough to trust: {}. Please redo it.", why.join("; ")));
            if big_button(ui, "Redo A and B") {
                self.calib = Calib { a: None, b: None, collecting: None, solution: None };
            }
            return;
        }
        callout(ui, theme::good(), format!("Clean rotation. Focuser axis at ({:.1}, {:.1}).", sol.axis.0, sol.axis.1));
        ui.label(
            RichText::new(
                "From now on every reading is measured in ONE frame from this axis. The average of A and B is not used: \
                 it always falls on the axis whatever the mirrors are doing.",
            )
            .small(),
        );
        let accepted = self.guided.session.axis.as_ref().map(|a| (a.x - sol.axis.0).abs() < 0.01 && (a.y - sol.axis.1).abs() < 0.01).unwrap_or(false);
        if accepted {
            ui.label(RichText::new("Axis saved. Leave the camera exactly as it is now until the end.").color(theme::good()));
        } else if big_button(ui, "Use this axis") || self.auto_go() {
            self.set_center(sol.axis.0, sol.axis.1);
            self.s.overlay.reference = RefMode::OverlayCenter;
            // the outermost ring that followed the rotation: the focuser rim
            let rim = sol.rings.iter().filter(|r| r.used).map(|r| r.r).fold(0.0f32, f32::max);
            let tube = if rim > 0.0 { crate::overlay::find_ring(&self.detected(), rim) } else { None };
            self.guided.session.axis = Some(g::AxisRecord {
                x: sol.axis.0,
                y: sol.axis.1,
                angle_deg: sol.angle_deg,
                rms: sol.rms,
                tube_centre: tube.map(|c| (c.x, c.y)),
                tube_r: tube.map(|c| c.r).unwrap_or(0.0),
            });
            // the image has turned: any old screw map is in the wrong orientation
            self.guided.session.knobs = g::KnobMaps::default();
            self.guided.reset_all_settle();
            self.gdirty();
        }
        if ui.small_button("Redo").clicked() {
            self.calib = Calib { a: None, b: None, collecting: None, solution: None };
        }
    }

    // ---------------------------------------------------------------------
    // 7. knob map
    // ---------------------------------------------------------------------
    fn knob_plan(&mut self, mirrors: &[Mirror]) {
        let lay = self.guided.layout();
        let mut st = KnobState::new();
        for &m in mirrors {
            let n = lay.mirror(m).screws.len();
            let v = self.guided.session.knobs.get_mut(m);
            v.clear();
            v.resize(n, None);
            for i in 0..n {
                st.order.push((m, i));
            }
        }
        st.phase = self.knob_first_phase(&lay, st.order.first().copied());
        self.guided.knob = st;
        self.guided.reset_all_settle();
        self.gdirty();
    }

    /// Locks are all loosened once, before the first screw that has one.
    fn knob_first_phase(&self, lay: &Layout, cur: Option<(Mirror, usize)>) -> KnobPhase {
        match cur {
            Some((m, i)) if lay.mirror(m).screws[i].lock && !lay.mirror(m).screws[..i].iter().any(|s| s.lock) => KnobPhase::Loosen,
            _ => KnobPhase::Baseline,
        }
    }

    fn knob_next_screw(&mut self) {
        let lay = self.guided.layout();
        let k = &mut self.guided.knob;
        k.pos += 1;
        k.before = None;
        k.after = None;
        k.turned = 0.0;
        k.next_turn = TEST_TURN;
        k.flags.clear();
        k.asking = None;
        if k.pos >= k.order.len() {
            k.review = true;
        } else {
            let cur = k.order.get(k.pos).copied();
            let ph = self.knob_first_phase(&lay, cur);
            self.guided.knob.phase = ph;
        }
        self.guided.reset_all_settle();
    }

    fn step_knobmap(&mut self, ui: &mut egui::Ui) {
        if self.guided.knob.review {
            self.knob_review(ui);
            return;
        }
        let lay = self.guided.layout();
        let Some(&(m, i)) = self.guided.knob.order.get(self.guided.knob.pos) else {
            self.guided.knob.review = true;
            return;
        };
        let screw = lay.mirror(m).screws[i].clone();
        let slot = reading_slot(m);
        let total = self.guided.knob.order.len();
        ui.label(
            RichText::new(format!(
                "Screw {} of {total}: {} screw {}. Each screw gets a small test turn so the app learns which way it moves the image.",
                self.guided.knob.pos + 1,
                m.name(),
                screw.label
            ))
            .small(),
        );
        if m == Mirror::Secondary && self.guided.knob.pos == 0 && self.guided.knob.phase == KnobPhase::Baseline {
            ui.label(RichText::new("Leave the secondary's centre bolt as it is. If a tilt screw is stiff, don't force it.").size(13.5).color(theme::muted()));
        }
        let phase = self.guided.knob.phase;
        let (hi_dir, hi_lock) = match phase {
            KnobPhase::Loosen => (-1.0, true),
            KnobPhase::Turn => (self.guided.knob.next_turn.signum(), false),
            KnobPhase::Undo => (-1.0, false),
            _ => (0.0, false),
        };
        if phase == KnobPhase::Loosen {
            // all the lock screws at once
            self.diagram_style(ui, m, DiagramStyle { turn_dir: -1.0, all_locks: true, ..Default::default() });
        } else {
            self.diagram(ui, m, Some(i), hi_dir, hi_lock);
        }
        let reading_name = if m == Mirror::Primary { "primary" } else { "secondary" };
        match phase {
            KnobPhase::Loosen => {
                let locks: Vec<String> = lay.mirror(m).screws.iter().filter(|s| s.lock).map(|s| s.label.clone()).collect();
                instruction(ui, format!("Loosen all {} lock screws ({}) about 1/4 turn counter-clockwise.", locks.len(), locks.join(", ")));
                ui.label(RichText::new(format!("Counter-clockwise as {}. They stay loose until the Lock step.", g::viewpoint(m))).size(13.5).color(theme::muted()));
                if big_button(ui, "Done, they're loose") || self.auto_go() {
                    if self.is_sim() {
                        if let Some(cap) = &self.capture {
                            cap.set("locks", 1.0, false);
                        }
                    }
                    for l in &locks {
                        self.log_turn(m, &format!("{l} lock"), -0.25, "loosen lock", None);
                    }
                    self.guided.knob.phase = KnobPhase::Baseline;
                    self.guided.reset_settle(slot);
                }
                self.guided.banner = Some("Loosen all the lock screws".into());
            }
            KnobPhase::Baseline => {
                self.guided.banner = Some("Hands off — measuring".into());
                if let Wait::Ready(v) = self.wait_ui(ui, slot, reading_name) {
                    self.guided.knob.before = Some(v);
                    if self.guided.knob.turned == 0.0 {
                        // an RC's primary moves the view only ~6 px per turn
                        self.guided.knob.next_turn = if self.rc() && m == Mirror::Primary { 0.25 } else { TEST_TURN };
                    }
                    self.guided.knob.phase = KnobPhase::Turn;
                }
            }
            KnobPhase::Turn => {
                let t = self.guided.knob.next_turn;
                let text = g::turn_short(&screw.label, t);
                instruction(ui, format!("{text}, then let go."));
                ui.label(RichText::new(format!("Clockwise as {}", g::viewpoint(m))).size(13.5).color(theme::muted()));
                let mut done = big_button(ui, "Done, I turned it");
                if self.is_sim() && (theme::secondary(ui, "Turn it for me (simulator)") || self.auto_go()) {
                    self.sim_turn(m, i, t);
                    done = true;
                }
                if done {
                    let before = self.guided.knob.before;
                    self.log_turn(m, &screw.label, t, "knob-map test", before);
                    self.guided.knob.turned += t;
                    self.guided.knob.phase = KnobPhase::AfterTurn;
                    self.guided.reset_settle(slot);
                }
                self.guided.banner = Some(text);
            }
            KnobPhase::AfterTurn => {
                self.guided.banner = Some("Hands off — measuring".into());
                if let Some(flag) = self.guided.knob.asking {
                    let turned = self.guided.knob.turned.abs();
                    let more = flag == KnobFlag::NoMovement && turned < TEST_MAX_TURN - 1e-3;
                    if more {
                        let moved = match (self.guided.knob.before, self.guided.knob.after) {
                            (Some(b), Some(a)) => mag((a.0 - b.0, a.1 - b.1)),
                            _ => 0.0,
                        };
                        callout(
                            ui,
                            theme::warn(),
                            format!(
                                "That moved the image only {moved:.1} px, too little to learn from. Turn it a little more the same way."
                            ),
                        );
                    } else {
                        callout(ui, theme::warn(), flag.advice());
                    }
                    // the main action full width on its own line; the others wrap below it
                    let go_more = more && theme::primary(ui, &format!("Turn {} more", g::fraction(turned)));
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Keep and undo the turn").clicked() {
                            self.guided.knob.asking = None;
                            self.guided.knob.phase = KnobPhase::Undo;
                        }
                        if ui.button("Skip this screw").on_hover_text("It won't be used; undo the test turn next").clicked() {
                            if let Some(Some(r)) = self.guided.session.knobs.get_mut(m).get_mut(i) {
                                if !r.flags.contains(&KnobFlag::NoMovement) {
                                    r.flags.push(KnobFlag::NoMovement);
                                }
                            }
                            self.guided.knob.asking = None;
                            self.guided.knob.phase = KnobPhase::Undo;
                            self.gdirty();
                        }
                    });
                    if more && (go_more || self.auto_go()) {
                        // keep the turn already made; measure the extra turn from here
                        self.guided.knob.before = self.guided.knob.after;
                        // as much again, so the total (and its undo) stays 1/4 or 1/2
                        self.guided.knob.next_turn = self.guided.knob.turned;
                        self.guided.knob.asking = None;
                        self.guided.knob.flags.clear();
                        self.guided.knob.phase = KnobPhase::Turn;
                    } else if !more && self.auto_go() {
                        self.guided.knob.asking = None;
                        self.guided.knob.phase = KnobPhase::Undo;
                    }
                    return;
                }
                let drifting = matches!(self.guided.settle[slot].state(self.guided.now()), Settle::Drifting { .. });
                if let Wait::Ready(v) = self.wait_ui(ui, slot, reading_name) {
                    let before = self.guided.knob.before.unwrap_or(v);
                    let mut resp = g::knob_response(&screw.label, before, v, self.guided.knob.next_turn);
                    if drifting {
                        resp.flags.push(KnobFlag::Drifting);
                    }
                    if let Some(e) = self.guided.session.log.last_mut() {
                        e.after = Some(v);
                    }
                    self.guided.knob.after = Some(v);
                    self.guided.knob.flags = resp.flags.clone();
                    self.guided.session.knobs.get_mut(m)[i] = Some(resp.clone());
                    self.gdirty();
                    self.guided.knob.asking = resp.flags.first().copied();
                    // a small move with room to turn more: ask for more, the same way
                    let moved = mag((v.0 - before.0, v.1 - before.1));
                    if moved < g::TEST_MORE_PX && self.guided.knob.turned.abs() < TEST_MAX_TURN - 1e-3 && self.guided.knob.asking.is_none() {
                        self.guided.knob.asking = Some(KnobFlag::NoMovement);
                    }
                    if self.guided.knob.asking.is_none() {
                        self.guided.knob.phase = KnobPhase::Undo;
                    }
                }
            }
            KnobPhase::Undo => {
                if let Some(r) = self.guided.session.knobs.get(m)[i].clone() {
                    let d = mag(g_scale(r.px_per_turn, r.test_turn));
                    ui.label(format!("Learned: {} turned {} moved the image {d:.1} px.", screw.label, g::fraction(r.test_turn)));
                }
                let t = -self.guided.knob.turned;
                let text = g::turn_short(&screw.label, t);
                instruction(ui, format!("Now undo it: {text}."));
                ui.label(RichText::new(format!("Clockwise as {}", g::viewpoint(m))).size(13.5).color(theme::muted()));
                let mut done = big_button(ui, "Done, I undid it");
                if self.is_sim() && (theme::secondary(ui, "Undo it for me (simulator)") || self.auto_go()) {
                    self.sim_turn(m, i, t);
                    done = true;
                }
                if done {
                    let after = self.guided.knob.after;
                    self.log_turn(m, &screw.label, t, "undo test turn", after);
                    self.guided.knob.phase = KnobPhase::AfterUndo;
                    self.guided.reset_settle(slot);
                }
                self.guided.banner = Some(text);
            }
            KnobPhase::AfterUndo => {
                self.guided.banner = Some("Hands off — measuring".into());
                if let Wait::Ready(v) = self.wait_ui(ui, slot, reading_name) {
                    if let Some(e) = self.guided.session.log.last_mut() {
                        e.after = Some(v);
                    }
                    let (b, a) = (self.guided.knob.before, self.guided.knob.after);
                    if let (Some(b), Some(a)) = (b, a) {
                        let test_move = mag((a.0 - b.0, a.1 - b.1));
                        if test_move >= g::MIN_TEST_MOVE_PX && !g::returned(b, v, test_move) {
                            if let Some(Some(r)) = self.guided.session.knobs.get_mut(m).get_mut(i) {
                                if !r.flags.contains(&KnobFlag::NoReturn) {
                                    r.flags.push(KnobFlag::NoReturn);
                                }
                            }
                            self.note(format!("{}: {}", screw.label, KnobFlag::NoReturn.advice()));
                        }
                    }
                    self.gdirty();
                    self.knob_next_screw();
                }
            }
        }
    }

    fn knob_review(&mut self, ui: &mut egui::Ui) {
        let lay = self.guided.layout();
        ui.label("What one full clockwise turn of each screw does to the image:");
        for m in [Mirror::Secondary, Mirror::Primary] {
            ui.label(RichText::new(format!("{} screws", m.name())).strong());
            let map = self.guided.session.knobs.get(m).clone();
            egui::Grid::new(format!("map_{}", m.name())).striped(true).num_columns(3).show(ui, |ui| {
                for (s, k) in lay.mirror(m).screws.iter().zip(map.iter()) {
                    ui.label(RichText::new(&s.label).strong());
                    match k {
                        Some(k) => {
                            ui.label(format!("{:.1} px/turn", mag(k.px_per_turn)));
                            let flags: Vec<&str> = k.flags.iter().map(|f| match f {
                                KnobFlag::NoMovement => "no movement",
                                KnobFlag::Drifting => "drifting",
                                KnobFlag::NoReturn => "backlash",
                            }).collect();
                            ui.label(if flags.is_empty() { RichText::new("ok").color(theme::good()) } else { RichText::new(flags.join(", ")).color(theme::warn()) });
                        }
                        None => {
                            ui.label("—");
                            ui.label(RichText::new("not mapped").color(theme::bad()));
                        }
                    }
                    ui.end_row();
                }
            });
            let full: Vec<g::KnobResponse> = map.iter().flatten().cloned().collect();
            for w in g::check_map(&full) {
                callout(ui, theme::warn(), w);
            }
            if ui.button(format!("Redo the {} screws", m.name())).clicked() {
                self.knob_plan(&[m]);
                return;
            }
        }
        ui.label(RichText::new("All test turns were undone, so the mirrors are where they started.").small().weak());
    }

    // ---------------------------------------------------------------------
    // 9/10. tilt with the knob map
    // ---------------------------------------------------------------------
    fn step_adjust(&mut self, ui: &mut egui::Ui, m: Mirror) {
        if self.guided.adj.mirror != m {
            self.guided.adj = AdjState::new(m);
        }
        let lay = self.guided.layout();
        let slot = reading_slot(m);
        let tol_all = self.tolerances();
        let tol = if m == Mirror::Primary { tol_all.pri_tilt } else { tol_all.sec_tilt };
        let vectors = self.guided.session.knobs.vectors(m);
        if vectors.iter().filter(|v| v.is_some()).count() < 2 {
            callout(ui, theme::bad(), "This mirror's screws haven't been learned yet. Go back to \"Learn the screws\".");
            if ui.button("Go to Learn the screws").clicked() {
                self.goto(Step::KnobMap);
            }
            return;
        }
        let rc = self.rc();
        match (rc, m) {
            (false, Mirror::Secondary) => lead(ui, "Centre the primary's reflection (blue ring) on the cross."),
            (false, Mirror::Primary) => lead(ui, "Centre the camera's reflection (pink ring) on the primary."),
            (true, Mirror::Secondary) => {
                lead(ui, "Make the secondary face the camera: centre the camera's reflection (pink) on the secondary's centre.");
                ui.label(
                    RichText::new(if self.guided.readings.used_spot {
                        "Measured from the secondary's centre mark (green). This does not depend on the camera axis."
                    } else {
                        "Measured from the centre of the secondary's edge (yellow). This does not depend on the camera axis."
                    })
                    .size(13.5)
                    .color(theme::muted()),
                );
            }
            (true, Mirror::Primary) => {
                lead(ui, "Aim the primary at the secondary: centre the secondary's edge (yellow) on the camera axis (cross).");
                callout(
                    ui,
                    theme::warn(),
                    "A rough setting: on a GSO-style RC the focuser rides on the primary's plate, so this is only as good as \
                     the focuser's squareness to the mirror. A star test has the last word (see the final step).",
                );
            }
        };
        if m == Mirror::Primary && lay.primary.screws.iter().any(|s| s.lock) {
            ui.label(RichText::new("Keep the lock screws loose until the next step.").size(13.5).color(theme::muted()));
        }
        if m == Mirror::Secondary && !rc {
            // the secondary's centring is information only: it is set when the
            // scope is built (spider / centre bolt), never adjusted here
            if let Some(v) = self.guided.readings.sec_position {
                let far = mag(v) > 3.0 * tol_all.sec_position;
                ui.label(
                    RichText::new(if far {
                        format!("Secondary {:.1} px off centre under the focuser: more than usual. That is a spider / centre-bolt matter outside this app; tilt can still be set.", mag(v))
                    } else {
                        format!("Secondary {:.1} px off centre under the focuser: fine.", mag(v))
                    })
                    .size(13.5)
                    .color(if far { theme::warn() } else { theme::muted() }),
                );
                if theme::link(ui, "What is secondary centring?") {
                    self.guided.show_sec_info = true;
                }
            }
        }
        let live = if m == Mirror::Primary { self.guided.readings.pri_tilt } else { self.guided.readings.sec_tilt };
        bullseye(
            ui,
            live,
            tol,
            match (rc, m) {
                (true, Mirror::Primary) => "primary aim error",
                (true, Mirror::Secondary) => "camera reflection off centre",
                (false, Mirror::Primary) => "primary tilt error",
                (false, Mirror::Secondary) => "secondary tilt error",
            },
        );
        if rc {
            ui.label(RichText::new("Limits are provisional for RC telescopes (see the guide).").small().color(theme::muted()));
        }
        if m == Mirror::Primary && !rc {
            if let (Some(v), Some(pr)) = (live, self.guided.readings.primary_r) {
                ui.label(
                    RichText::new(format!(
                        "≈ {:.2} mm off at the focus (limit {:.2} mm for f/{:.1}){}",
                        g::px_to_decentre_mm(mag(v), pr, self.guided.session.scope.aperture_mm),
                        tol_all.decentre_mm,
                        self.guided.session.scope.focal_ratio(),
                        if self.guided.readings.used_spot { ", from the centre spot" } else { ", from the primary's edge" }
                    ))
                    .small(),
                );
            }
        }
        if let Some(why) = self.guided.readings.problem.clone() {
            callout(ui, theme::bad(), format!("Can't measure: {why}"));
            if theme::secondary(ui, "Go to Name the rings") {
                self.goto(Step::Rings);
            }
            return;
        }
        if let Some((txt, ok)) = self.guided.adj.last_result.clone() {
            callout(ui, if ok { theme::good() } else { theme::warn() }, txt);
        }
        if let Some(n) = self.guided.adj.note.clone() {
            callout(ui, theme::warn(), n);
        }
        let phase = self.guided.adj.phase;
        match phase {
            AdjPhase::Measure => {
                self.guided.banner = Some("Hands off — measuring".into());
                if let Wait::Ready(v) = self.wait_ui(ui, slot, m.name()) {
                    if m == Mirror::Secondary && self.guided.session.start_readings.iter().all(|r| r.is_none()) {
                        let r = &self.guided.readings;
                        self.guided.session.start_readings = [r.sec_position, Some(v), r.pri_tilt];
                        self.guided.before_img = self.capture_picture();
                        if let Some(im) = &self.guided.before_img {
                            let _ = crate::settings::write_png(&g::session_path().with_file_name("guided_before.png"), im.w, im.h, &im.rgb);
                        }
                        self.gdirty();
                    }
                    // the first settled reading starts a pass, later ones update it
                    {
                        let gs = &mut self.guided.session;
                        if self.guided.adj.pass == 0 || self.guided.adj.pass > gs.passes.len() {
                            self.guided.adj.pass = g::begin_pass(&mut gs.passes, &gs.log, m, v);
                            self.guided.dirty = true;
                        } else {
                            gs.passes[self.guided.adj.pass - 1].end = v;
                        }
                    }
                    let fine = self.guided.adj.fine_tune;
                    if mag(v) <= tol && !fine {
                        if self.guided.adj.steps == 0 {
                            callout(
                                ui,
                                theme::good(),
                                format!(
                                    "{} already within tolerance ({:.1} px, limit {tol:.1}): no adjustment needed.",
                                    if m == Mirror::Primary { "Primary" } else { "Secondary" },
                                    mag(v)
                                ),
                            );
                        } else {
                            callout(ui, theme::good(), format!("In tolerance: {:.1} px (limit {tol:.1}).", mag(v)));
                        }
                        // the primary is judged through the secondary: check once that
                        // the secondary has not drifted while the primary was adjusted
                        if m == Mirror::Primary {
                            // a settled reading: one noisy frame must not send
                            // the user back for nothing
                            let sv = match self.guided.settle[ST].state(self.guided.now()) {
                                Settle::Settled(sv) => Some(sv),
                                Settle::Drifting { .. } => self.guided.settle[ST].last(),
                                _ if self.guided.readings.sec_tilt.is_some() => {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.label(RichText::new("Checking that the secondary hasn't moved...").color(theme::muted()));
                                    });
                                    ui.ctx().request_repaint_after(Duration::from_millis(250));
                                    return;
                                }
                                _ => None,
                            };
                            if let Some(sv) = sv {
                                if mag(sv) > tol_all.sec_tilt {
                                    callout(ui, theme::warn(), format!("The secondary tilt has drifted to {:.1} px (limit {:.1}). Re-check it first.", mag(sv), tol_all.sec_tilt));
                                    if theme::secondary(ui, "Back to secondary tilt") || self.auto_go() {
                                        self.goto(Step::SecTilt);
                                    }
                                    return;
                                }
                            }
                        }
                        self.guided.step_ok = true;
                        self.guided.banner = Some(match (rc, m) {
                            (true, Mirror::Primary) => "Primary aim in tolerance (rough) - OK".to_string(),
                            (_, m) => format!("{} tilt in tolerance - OK", if m == Mirror::Primary { "Primary" } else { "Secondary" }),
                        });
                        // test hook: the autopilot fine-tunes until a touch is asked for
                        let press = self.guided.autopilot
                            && m == Mirror::Primary
                            && std::env::var("BRIGHTCAL_GUIDED_FINE").is_ok()
                            && !self.guided.session.log.iter().any(|e| g::is_touch(e.turns));
                        self.guided.step_ok &= !press;
                        if theme::link(ui, "Fine-tune anyway") || (press && self.auto_go()) {
                            self.guided.adj.fine_tune = true;
                            self.guided.adj.note = None;
                        }
                        return;
                    }
                    // one screw at a time, so each move can be checked on its own;
                    // under 1/16 turn it becomes "just a touch"
                    let plan = g::next_move(&vectors, v, MAX_STEP_TURN, tol, fine);
                    self.guided.adj.hint = plan.moves.first().filter(|mv| g::is_touch(mv.turns)).map(|_| {
                        format!(
                            "{:.1} px is about as close as a 1/16 turn can get, so just nudge the screw. The app measures what it did.",
                            mag(v)
                        )
                    });
                    if plan.moves.is_empty() {
                        // say so where it stays visible, instead of flashing for one frame
                        self.guided.adj.note = Some(format!("{:.1} px: nothing left to adjust.", mag(v)));
                        self.guided.adj.fine_tune = false;
                        if mag(v) <= tol {
                            self.guided.step_ok = true;
                        }
                        return;
                    }
                    crate::log::log(&format!("guided: {} at {:.2} px, plan {:?}", m.name(), mag(v), plan.moves));
                    self.guided.adj.plan = Some(plan);
                    self.guided.adj.before = Some(v);
                    self.guided.adj.phase = AdjPhase::Instruct;
                }
            }
            AdjPhase::Instruct => {
                let plan = self.guided.adj.plan.clone().unwrap();
                let first = plan.moves.first().copied();
                let lines: Vec<String> = plan
                    .moves
                    .iter()
                    .enumerate()
                    .map(|(k, mv)| {
                        let t = g::turn_short(&lay.mirror(m).screws[mv.screw].label, mv.turns);
                        if k == 0 { t } else { format!("then t{}", &t[1..]) }
                    })
                    .collect();
                instruction(ui, lines.join("\n"));
                ui.label(RichText::new(format!("Clockwise as {}", g::viewpoint(m))).size(13.5).color(theme::muted()));
                if let Some(h) = &self.guided.adj.hint {
                    ui.label(RichText::new(h).size(13.5).color(theme::muted()));
                }
                let before = self.guided.adj.before.unwrap_or((0.0, 0.0));
                let shift = mag((plan.predicted.0 - before.0, plan.predicted.1 - before.1));
                ui.label(
                    RichText::new(format!("The image should move about {shift:.1} px, to about {:.1} px off.", mag(plan.predicted)))
                        .size(13.5)
                        .color(theme::muted()),
                );
                let mut done = big_button(ui, "Done, I turned it");
                if self.is_sim() && (theme::secondary(ui, "Do it for me (simulator)") || self.auto_go()) {
                    for mv in &plan.moves {
                        self.sim_turn(m, mv.screw, mv.turns);
                    }
                    done = true;
                }
                if theme::link(ui, "Measure again") {
                    self.guided.adj.phase = AdjPhase::Measure;
                    self.guided.reset_settle(slot);
                }
                if mag(before) <= tol && theme::link(ui, "Good enough, leave it") {
                    // already in tolerance: back out of fine-tuning
                    self.guided.adj.fine_tune = false;
                    self.guided.adj.phase = AdjPhase::Measure;
                }
                self.diagram(ui, m, first.map(|mv| mv.screw), first.map(|mv| mv.turns.signum()).unwrap_or(0.0), false);
                if done {
                    self.guided.adj.log_from = self.guided.session.log.len();
                    let before = self.guided.adj.before;
                    let exp = before.map(|b| mag((plan.predicted.0 - b.0, plan.predicted.1 - b.1)));
                    for mv in &plan.moves {
                        let label = lay.mirror(m).screws[mv.screw].label.clone();
                        self.log_turn(m, &label, mv.turns, "collimation", before);
                        if let Some(e) = self.guided.session.log.last_mut() {
                            e.expected = exp;
                            e.pass = self.guided.adj.pass;
                        }
                    }
                    self.guided.adj.phase = AdjPhase::After;
                    self.guided.reset_settle(slot);
                }
                self.guided.banner = Some(lines.join(", "));
            }
            AdjPhase::After => {
                self.guided.banner = Some("Hands off — measuring".into());
                if let Wait::Ready(v) = self.wait_ui(ui, slot, m.name()) {
                    let plan = self.guided.adj.plan.clone().unwrap();
                    let before = self.guided.adj.before.unwrap_or(v);
                    let observed = (v.0 - before.0, v.1 - before.1);
                    let predicted = (plan.predicted.0 - before.0, plan.predicted.1 - before.1);
                    let touch = plan.moves.first().map(|mv| g::is_touch(mv.turns)).unwrap_or(false);
                    self.guided.adj.note = if touch { g::check_touch(predicted, observed) } else { g::check_prediction(predicted, observed) };
                    let (om, pm) = (mag(observed), mag(predicted));
                    let as_expected = self.guided.adj.note.is_none();
                    let mv = plan.moves[0];
                    self.guided.adj.last_result = Some((
                        format!(
                            "{} {}: the image moved {om:.1} px (expected {pm:.1} px){}. Now {:.1} px off.",
                            lay.mirror(m).screws[mv.screw].label,
                            g::fraction(mv.turns),
                            if as_expected && !touch { ", as expected" } else { "" },
                            mag(v)
                        ),
                        as_expected,
                    ));
                    if plan.moves.len() == 1 {
                        let mv = plan.moves[0];
                        if let Some(Some(k)) = self.guided.session.knobs.get_mut(m).get_mut(mv.screw) {
                            k.px_per_turn = g::refine(k.px_per_turn, mv.turns, observed);
                        }
                    }
                    let from = self.guided.adj.log_from;
                    for e in self.guided.session.log.iter_mut().skip(from) {
                        e.after = Some(v);
                    }
                    let a = &mut self.guided.adj;
                    a.steps += 1;
                    if touch {
                        // a touch near the limit says nothing about the map
                    } else if mag(v) > 0.85 * mag(before) {
                        a.stalls += 1;
                    } else {
                        a.stalls = 0;
                    }
                    if a.stalls >= 3 {
                        a.note = Some(
                            "Three moves in a row barely helped. The screws may not be behaving like the map: redo \
                             \"Learn the screws\" for this mirror, and check nothing is loose."
                                .into(),
                        );
                    }
                    a.phase = AdjPhase::Measure;
                    a.fine_tune = false;
                    self.gdirty();
                }
            }
        }
    }

    // ---------------------------------------------------------------------
    // 11. lock up
    // ---------------------------------------------------------------------
    fn lock_items(&self) -> Vec<(Mirror, Option<usize>, String)> {
        let lay = self.guided.layout();
        let locks: Vec<String> = lay.primary.screws.iter().filter(|s| s.lock).map(|s| s.label.clone()).collect();
        if locks.is_empty() {
            return Vec::new();
        }
        // all locks together, evenly, so no single one tips the mirror
        vec![(
            Mirror::Primary,
            None,
            format!(
                "Snug all {} lock screws ({}) together: a little on each in turn, going round, until all are just firm.",
                locks.len(),
                locks.join(", ")
            ),
        )]
    }

    fn step_lock(&mut self, ui: &mut egui::Ui) {
        let items = self.lock_items();
        let lay = self.guided.layout();
        if items.is_empty() {
            callout(ui, theme::good(), "This layout has no lock screws: nothing to do here.");
            self.guided.step_ok = true;
            return;
        }
        lead(ui, "Locking can tip the mirror. The app watches while you snug the locks and warns if the image moves.");
        for (name, shift) in &self.guided.lock.results {
            ui.label(RichText::new(format!("{name}: moved {shift:.1} px")).color(if *shift <= LOCK_SHIFT_PX { theme::good() } else { theme::warn() }).small());
        }
        let li = self.guided.lock.idx;
        let Some((m, screw, text)) = items.get(li).cloned() else {
            callout(ui, theme::good(), "Locked.");
            self.guided.step_ok = true;
            self.guided.banner = Some("Locked - OK".into());
            return;
        };
        let slot = reading_slot(m);
        let name = match screw {
            Some(i) => format!("{} lock", lay.primary.screws[i].label),
            None => "the locks".to_string(),
        };
        match self.guided.lock.phase {
            LockPhase::Baseline => {
                self.guided.banner = Some("Hands off — measuring".into());
                if let Wait::Ready(v) = self.wait_ui(ui, slot, m.name()) {
                    self.guided.lock.base = Some(v);
                    self.guided.lock.live_max = 0.0;
                    self.guided.lock.phase = LockPhase::Snug;
                }
            }
            LockPhase::Snug => {
                instruction(ui, &text);
                let base = self.guided.lock.base.unwrap_or((0.0, 0.0));
                let live = if m == Mirror::Primary { self.guided.readings.pri_tilt } else { self.guided.readings.sec_tilt };
                if let Some(v) = live {
                    let d = mag((v.0 - base.0, v.1 - base.1));
                    self.guided.lock.live_max = self.guided.lock.live_max.max(d);
                    let col = if d <= LOCK_SHIFT_PX { theme::good() } else { theme::bad() };
                    ui.label(RichText::new(format!("Moved {d:.1} px so far (keep under {LOCK_SHIFT_PX} px)")).color(col).strong().size(17.0));
                    if d > LOCK_SHIFT_PX {
                        callout(ui, theme::bad(), "The image is moving: stop tightening. Back it off a little and snug it more gently.");
                        self.guided.banner = Some(format!("STOP — the image moved {d:.1} px"));
                    } else {
                        self.guided.banner = Some(format!("Snug {name} gently — watching"));
                    }
                }
                ui.ctx().request_repaint_after(Duration::from_millis(200));
                let mut done = big_button(ui, "Done, they're snug");
                if self.is_sim() && (theme::secondary(ui, "Snug it for me (simulator)") || self.auto_go()) {
                    if let Some(cap) = &self.capture {
                        cap.set("snug", 1.0, false);
                    }
                    done = true;
                }
                if done {
                    for s in lay.primary.screws.iter().filter(|s| s.lock) {
                        self.log_turn(m, &format!("{} lock", s.label), 0.0, "snug lock", self.guided.lock.base);
                    }
                    self.guided.lock.phase = LockPhase::Result;
                    self.guided.reset_settle(slot);
                }
                self.diagram(ui, m, None, 0.0, false);
            }
            LockPhase::Result => {
                if let Wait::Ready(v) = self.wait_ui(ui, slot, m.name()) {
                    let base = self.guided.lock.base.unwrap_or(v);
                    let shift = mag((v.0 - base.0, v.1 - base.1));
                    self.guided.lock.shift = shift;
                    let tol = self.tolerances();
                    let limit = if m == Mirror::Primary { tol.pri_tilt } else { tol.sec_tilt };
                    if shift <= LOCK_SHIFT_PX {
                        self.guided.lock.results.push((name.clone(), shift));
                        self.guided.lock.idx += 1;
                        self.guided.lock.phase = LockPhase::Baseline;
                        self.gdirty();
                    } else {
                        callout(
                            ui,
                            theme::warn(),
                            format!(
                                "Snugging {name} moved the image {shift:.1} px (now {:.1} px off, limit {limit:.1}).",
                                mag(v)
                            ),
                        );
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Loosen slightly and try again").clicked() {
                                self.guided.lock.phase = LockPhase::Baseline;
                                self.guided.reset_settle(slot);
                            }
                            if mag(v) <= limit && ui.button("Still in tolerance: accept").clicked() {
                                self.guided.lock.results.push((name.clone(), shift));
                                self.guided.lock.idx += 1;
                                self.guided.lock.phase = LockPhase::Baseline;
                            }
                            if ui.button("Re-adjust the tilt").clicked() {
                                self.goto(if m == Mirror::Primary { Step::PriTilt } else { Step::SecTilt });
                            }
                        });
                    }
                }
            }
        }
    }

    // ---------------------------------------------------------------------
    // 12. final check
    // ---------------------------------------------------------------------
    fn step_verify(&mut self, ui: &mut egui::Ui) {
        lead(ui, "Hands off while the app takes steady readings.");
        let r = self.guided.readings.clone();
        let rc = self.rc();
        let missing_names = if rc { [("camera reflection", r.sec_tilt), ("secondary edge", r.pri_tilt)] } else { [("primary", r.sec_tilt), ("camera reflection", r.pri_tilt)] };
        let missing: Vec<&str> = missing_names
            .iter()
            .filter(|(_, v)| v.is_none())
            .map(|(n, _)| *n)
            .collect();
        if r.problem.is_some() || !missing.is_empty() {
            callout(
                ui,
                theme::bad(),
                format!(
                    "Can't check: {}",
                    r.problem.clone().unwrap_or_else(|| format!("not detected right now: {}.", missing.join(", ")))
                ),
            );
            if theme::secondary(ui, "Go to Name the rings") {
                self.goto(Step::Rings);
            }
            return;
        }
        let tol = self.tolerances();
        let now = self.guided.now();
        let names = if rc {
            ["", "Secondary (faces the camera)", "Primary aim"]
        } else {
            ["Secondary position", "Secondary tilt", "Primary tilt"]
        };
        let tols = [tol.sec_position, tol.sec_tilt, tol.pri_tilt];
        // RC has no secondary-position reading
        let rows: Vec<usize> = if rc { vec![ST, PT] } else { vec![SP, ST, PT] };
        let mut vals: [Option<V2>; 3] = [None; 3];
        let mut pending = false;
        for &i in &rows {
            match self.guided.settle[i].state(now) {
                Settle::Settled(v) => vals[i] = Some(v),
                Settle::Drifting { .. } => vals[i] = self.guided.settle[i].last(),
                _ => pending = true,
            }
        }
        if pending {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label("Waiting for steady readings…");
            });
            ui.ctx().request_repaint_after(Duration::from_millis(250));
            self.guided.banner = Some("Hands off — final check".into());
            return;
        }
        let mut all = true;
        for &i in &rows {
            // the secondary's centring is information only (never adjusted)
            let info = i == SP;
            let (txt, col) = match vals[i] {
                Some(v) if info => (format!("{:.1} px", mag(v)), if mag(v) > 3.0 * tols[i] { theme::warn() } else { theme::muted() }),
                Some(v) if mag(v) <= tols[i] => (format!("{:.1} px", mag(v)), theme::good()),
                Some(v) => {
                    all = false;
                    (format!("{:.1} px", mag(v)), theme::bad())
                }
                None => {
                    all &= info;
                    ("not seen".to_string(), theme::warn())
                }
            };
            egui::Frame::new().fill(theme::raised()).corner_radius(egui::CornerRadius::same(10)).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(names[i]).strong());
                        let sub = if info {
                            "information only".to_string()
                        } else if rc {
                            format!("target: inside {:.1} px (provisional)", tols[i])
                        } else {
                            format!("target: inside {:.1} px", tols[i])
                        };
                        ui.label(RichText::new(sub).size(13.0).color(theme::muted()));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if info {
                            if ui.add(egui::Button::new(RichText::new("INFO  ?").color(col).strong().size(13.5)).corner_radius(egui::CornerRadius::same(20))).on_hover_text("What does this mean?").clicked() {
                                self.guided.show_sec_info = true;
                            }
                        } else {
                            theme::pill(ui, col, if col == theme::good() { "PASS" } else { "FAIL" });
                        }
                        ui.label(RichText::new(txt).size(22.0).strong().color(col));
                    });
                });
            });
        }
        if rc {
            if let (Some(a), Some(e), Some(b)) = (r.annulus, r.secondary_r, r.baffle_r) {
                ui.label(
                    RichText::new(format!(
                        "Bright annulus: about {:.0} % uneven (information; RCOS judges the primary by this, but on a GSO it barely changes with the primary screws).",
                        g::annulus_unevenness_pct(a, e, b)
                    ))
                    .small()
                    .color(theme::muted()),
                );
            }
            ui.label(
                RichText::new("On a GSO-style RC the camera can only set the primary roughly, so a star has the last word (next step).")
                    .small()
                    .color(theme::muted()),
            );
        }
        if let (false, Some(v), Some(pr)) = (rc, vals[PT], self.guided.readings.primary_r) {
            ui.label(format!(
                "Primary: about {:.2} mm off at the focus; the limit for f/{:.1} is {:.2} mm.",
                g::px_to_decentre_mm(mag(v), pr, self.guided.session.scope.aperture_mm),
                self.guided.session.scope.focal_ratio(),
                tol.decentre_mm
            ));
        }
        let summary = if rc {
            format!(
                "{} — secondary {:.1}/{:.1} px, primary aim {:.1}/{:.1} px",
                if all { "PASS" } else { "FAIL" },
                vals[1].map(mag).unwrap_or(f32::NAN),
                tols[1],
                vals[2].map(mag).unwrap_or(f32::NAN),
                tols[2]
            )
        } else {
            format!(
                "{} — sec pos {:.1}/{:.1} px, sec tilt {:.1}/{:.1} px, primary {:.1}/{:.1} px",
                if all { "PASS" } else { "FAIL" },
                vals[0].map(mag).unwrap_or(f32::NAN),
                tols[0],
                vals[1].map(mag).unwrap_or(f32::NAN),
                tols[1],
                vals[2].map(mag).unwrap_or(f32::NAN),
                tols[2]
            )
        };
        if all {
            callout(
                ui,
                theme::good(),
                if rc {
                    "Both mirrors within tolerance. Save a snapshot, then finish on a star."
                } else {
                    "Collimated within tolerance. Save a snapshot for your records, then do a star test."
                },
            );
            self.guided.step_ok = true;
            self.guided.banner = Some("Collimated - within tolerance".into());
        } else {
            callout(ui, theme::warn(), "Not everything is within tolerance yet.");
            ui.horizontal_wrapped(|ui| {
                if vals[ST].map(|v| mag(v) > tols[ST]).unwrap_or(false) && ui.button("Back to secondary tilt").clicked() {
                    self.goto(Step::SecTilt);
                }
                if vals[PT].map(|v| mag(v) > tols[PT]).unwrap_or(false) && ui.button(if rc { "Back to primary aim" } else { "Back to primary tilt" }).clicked() {
                    self.goto(Step::PriTilt);
                }
            });
        }
        if self.guided.session.final_readings != vals || self.guided.after_img.is_none() {
            self.guided.session.final_readings = vals;
            self.guided.after_img = self.capture_picture();
            if let Some(im) = &self.guided.after_img {
                let _ = crate::settings::write_png(&g::session_path().with_file_name("guided_after.png"), im.w, im.h, &im.rgb);
            }
            self.gdirty();
        }
        if all && (theme::secondary(ui, "Create report") || (self.guided.autopilot && self.guided.preview.is_none() && self.auto_go())) {
            self.open_report(ui.ctx());
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Save snapshot").clicked() {
                self.snapshot();
            }
            if ui.button("Re-measure").clicked() {
                self.guided.reset_all_settle();
                self.guided.after_img = None;
            }
        });
        if self.guided.session.verified.as_deref() != Some(summary.as_str()) {
            self.guided.session.verified = Some(summary);
            self.gdirty();
        }
    }

    // ---------------------------------------------------------------------
    // 13. star test
    // ---------------------------------------------------------------------
    fn step_star(&mut self, ui: &mut egui::Ui) {
        ui.label("The camera check is done. The last word belongs to a star, on a steady night:");
        let rc_steps = [
            "Let the telescope cool to the outside temperature (30–60 min).",
            "Defocus a star in the CENTRE of the field. Adjust the PRIMARY until its rings, and the secondary's shadow, are concentric. \
             Use 1/16 turn or less at a time, and re-centre the star after each touch.",
            "Then check stars in the CORNERS. If they are unequal, balance them with small SECONDARY adjustments, also 1/16 turn or less.",
            "Changing one upsets the other a little: go back and forth if needed. If the stars already look good, change nothing.",
        ];
        let newt_steps = [
            "Let the telescope cool to the outside temperature (30–60 min).",
            "Centre a medium-bright star at high power (or in your imaging camera).",
            "Defocus slightly: the rings should be round and evenly lit, with the secondary's shadow in the middle.",
            "If the shadow sits off-centre in the same direction on both sides of focus, touch up the PRIMARY only, \
             a tiny bit, re-centring the star after each touch.",
        ];
        for t in if self.rc() { rc_steps } else { newt_steps } {
            ui.label(format!("•  {t}"));
        }
        if self.rc() && theme::secondary(ui, "Do the guided star test") {
            self.open_star();
            return;
        }
        if let Some(v) = &self.guided.session.verified {
            ui.label(RichText::new(format!("Final check: {v}")).small());
        }
        ui.add_space(6.0);
        if theme::secondary(ui, "Create report") {
            self.open_report(ui.ctx());
        }
        if big_button(ui, "Finish and start fresh next time") {
            match self.guided.session.archive(&timestamp()) {
                Ok(p) => self.note(format!("Session kept as {}", p.display())),
                Err(e) => self.note(format!("Could not keep the session: {e}")),
            }
            let mut next = fresh_session(&self.s);
            // the camera and scope stay the same: keep what was learned
            next.roles = self.guided.session.roles;
            next.label_rotation = self.guided.session.label_rotation;
            self.guided.session = next;
            self.guided.before_img = None;
            self.guided.after_img = None;
            self.gdirty();
        }
    }

    // ---------------------------------------------------------------------
    // turn log
    // ---------------------------------------------------------------------
    pub(super) fn turn_log_ui(&mut self, ui: &mut egui::Ui) {
        let n = self.guided.session.log.len();
        egui::CollapsingHeader::new(format!("Turn log ({n})")).default_open(false).show(ui, |ui| {
            if n == 0 {
                ui.label(RichText::new("Every turn you make is listed here with how to undo it.").small().weak());
                return;
            }
            if let Some(last) = self.guided.session.log.iter().rev().find(|e| e.turns != 0.0).cloned() {
                ui.label(RichText::new(format!("To undo the last turn: {}", last.undo_hint())).small());
                if ui.small_button("I undid it (log it)").clicked() {
                    self.log_turn(last.mirror, &last.screw, -last.turns, "undo", None);
                    if self.is_sim() {
                        let lay = self.guided.layout();
                        if let Some(i) = lay.mirror(last.mirror).screws.iter().position(|s| s.label == last.screw) {
                            self.sim_turn(last.mirror, i, -last.turns);
                        }
                    }
                    self.guided.reset_all_settle();
                }
            }
            egui::ScrollArea::vertical().max_height(220.0).id_salt("turnlog").show(ui, |ui| {
                egui::Grid::new("turnlog_grid").striped(true).num_columns(3).show(ui, |ui| {
                    for e in self.guided.session.log.iter().rev() {
                        ui.label(RichText::new(e.when.get(9..15).map(|t| format!("{}:{}", &t[0..2], &t[2..4])).unwrap_or_default()).small().weak());
                        let what = if e.turns == 0.0 { format!("{} snugged", e.screw) } else { e.describe() };
                        ui.label(RichText::new(what).small());
                        let res = match (e.before, e.after) {
                            (Some(b), Some(a)) => format!("{:.1} → {:.1} px", mag(b), mag(a)),
                            _ => e.purpose.clone(),
                        };
                        ui.label(RichText::new(res).small().weak()).on_hover_text(format!("{}; undo: {}", e.purpose, e.undo_hint()));
                        ui.end_row();
                    }
                });
            });
        });
    }

    // ---------------------------------------------------------------------
    // image overlay
    // ---------------------------------------------------------------------
    pub(super) fn guided_overlay(&self, pen: &mut dyn Pen) {
        let rings = self.detected();
        let roles = &self.guided.session.roles;
        let px = pen.px();
        let step = self.guided.session.step;
        let show_roles = step >= Step::Rings;
        let find = |r: f32| if r > 0.0 { crate::overlay::find_ring(&rings, r) } else { None };
        if show_roles {
            let list: Vec<(f32, [u8; 4], &str)> = if roles.rc {
                vec![
                    (roles.drawtube, [170, 170, 170, 220], "tube end"),
                    (roles.secondary, [255, 220, 60, 240], "secondary edge"),
                    (roles.baffle, [0, 220, 255, 240], "primary-baffle reflection"),
                    (roles.target, [255, 80, 255, 240], "camera reflection"),
                    (roles.mark, [90, 230, 120, 240], "secondary mark"),
                ]
            } else {
                vec![
                    (roles.drawtube, [170, 170, 170, 220], "focuser rim"),
                    (roles.secondary, [255, 220, 60, 240], "secondary"),
                    (roles.primary, [0, 220, 255, 240], "primary"),
                    (roles.target, [255, 80, 255, 240], "camera reflection"),
                ]
            };
            for (r, col, name) in list {
                if let Some(c) = find(r) {
                    pen.circle(c.x, c.y, c.r, 2.5, col);
                    let a = -0.8f32;
                    pen.text(c.x + c.r * a.cos(), c.y + c.r * a.sin() - 4.0 * px, name, col);
                }
            }
        }
        // the axis
        if let Some(ax) = &self.guided.session.axis {
            let s = 14.0 * px;
            let col = [255, 255, 255, 230];
            pen.line((ax.x - s, ax.y), (ax.x + s, ax.y), 1.5, col);
            pen.line((ax.x, ax.y - s), (ax.x, ax.y + s), 1.5, col);
        }
        // arrow for the reading being worked on (magnified)
        let gain = self.s.overlay.vector_gain.max(1.0);
        if roles.rc {
            // RC: the secondary step measures from the secondary's centre (its
            // mark, or its edge); the primary step from the camera axis
            let sec_c = find(roles.mark).or(find(roles.secondary)).map(|c| (c.x, c.y));
            let (base, v, col) = match step {
                Step::SecTilt => (sec_c.unwrap_or(self.center()), self.guided.readings.sec_tilt, [255, 80, 255, 255]),
                Step::PriTilt | Step::Lock | Step::Verify => (self.center(), self.guided.readings.pri_tilt, [255, 220, 60, 255]),
                _ => return,
            };
            if let Some(v) = v {
                let tip = (base.0 + v.0 * gain, base.1 + v.1 * gain);
                pen.line(base, tip, 3.0, col);
                pen.dot(tip.0, tip.1, 5.0, col);
                pen.dot(base.0, base.1, 3.0, [255, 255, 255, 255]);
            }
            return;
        }
        let (base, v, col) = match step {
            Step::SecPosition => (self.center(), self.guided.readings.sec_position, [255, 220, 60, 255]),
            Step::SecTilt => (self.center(), self.guided.readings.sec_tilt, [0, 220, 255, 255]),
            Step::PriTilt | Step::Lock | Step::Verify => {
                let c = match (self.guided.session.scope.centre_spot, self.spot.as_ref()) {
                    (true, Some(s)) => Some((s.c.x, s.c.y)),
                    _ => find(roles.primary).map(|c| (c.x, c.y)),
                };
                (c.unwrap_or(self.center()), self.guided.readings.pri_tilt, [255, 80, 255, 255])
            }
            _ => return,
        };
        if let Some(v) = v {
            let tip = (base.0 + v.0 * gain, base.1 + v.1 * gain);
            pen.line(base, tip, 3.0, col);
            pen.dot(tip.0, tip.1, 5.0, col);
            pen.dot(base.0, base.1, 3.0, [255, 255, 255, 255]);
        }
    }
}

fn g_scale(v: V2, k: f32) -> V2 {
    (v.0 * k, v.1 * k)
}
