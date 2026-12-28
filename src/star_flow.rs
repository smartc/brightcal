//! Star test, the thinking part: which step comes next, which screw to turn,
//! and whether a turn did what was expected. No drawing here, so the whole
//! thing can be run against the simulated sky.

use crate::guided::{self as g, KnobMaps, KnobResponse, Pass, TurnEntry, V2};
use crate::layouts::{Layout, Mirror};
use crate::star::mag;
use crate::star_engine::{Answer, Engine, Focus, Job, Learned, Reading, CENTRE_R, RING_OK};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Step {
    #[default]
    Equipment,
    Find,
    Learn,
    Centre,
    Lock,
    Corners,
    Check,
}

impl Step {
    pub const ALL: [Step; 7] = [Step::Equipment, Step::Find, Step::Learn, Step::Centre, Step::Lock, Step::Corners, Step::Check];
    pub fn number(self) -> usize {
        Step::ALL.iter().position(|s| *s == self).unwrap() + 1
    }
    pub fn title(self) -> &'static str {
        match self {
            Step::Equipment => "Equipment",
            Step::Find => "Find and defocus a star",
            Step::Learn => "Learn the screws",
            Step::Centre => "Centre star",
            Step::Lock => "Lock the primary",
            Step::Corners => "Corner stars",
            Step::Check => "Final check",
        }
    }
}

/// What is done with which mirror. Other telescope types get their own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recipe {
    /// The mirror that centres the shadow in the middle of the field.
    pub centre: Mirror,
    /// The mirror that evens out the corners.
    pub corners: Mirror,
}

pub const RC: Recipe = Recipe { centre: Mirror::Primary, corners: Mirror::Secondary };

/// Limits, in percent of the star's size. Working values until enough real
/// telescopes have been measured.
pub const CENTRE_TOL: f32 = 3.0;
pub const CORNER_TOL: f32 = 5.0;
/// The most one step turns a screw: more could push the star out of the frame.
const MAX_TURN: f32 = 0.125;
/// Fine-tuning aims for this (percent), with turns of 1/16 at most.
const CENTRE_GOAL: f32 = 1.0;
const CORNER_GOAL: f32 = 2.0;
const FINE_TURN: f32 = 1.0 / 16.0;
/// Fine-tuning gives up after this many turns in a row that gained nothing.
const FINE_TRIES: u8 = 3;
const TEST_TURN: f32 = 1.0 / 16.0;
const TEST_MAX: f32 = 0.25;
/// All screws of a mirror are loosened this much at a time to gain room.
pub const ROOM_TURN: f32 = 0.125;
pub const ROOM_MAX: u32 = 4;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Session {
    pub step: Step,
    pub started: String,
    pub updated: String,
    pub camera: String,
    pub star: String,
    pub filter: String,
    pub knobs: KnobMaps,
    /// Layout and rotator angle the screw maps belong to.
    pub maps_for: (String, Option<f64>),
    pub log: Vec<TurnEntry>,
    pub passes: Vec<Pass>,
    /// Shadow offset that belongs to the telescope, not to the mirrors' aim:
    /// it flips from one side of focus to the other. Taken out of readings.
    pub own: Option<V2>,
    pub start_centre: Option<V2>,
    pub start_corners: Option<V2>,
    pub centre: Option<Reading>,
    pub corners: Option<Reading>,
    pub corner_stars: usize,
    /// Centre star, corners: a screw was turned after the last reading.
    pub old: [bool; 2],
    /// Centre star, corners: the person left the step before it was done.
    pub skipped: [bool; 2],
    /// Reading on the other side of focus at the final check.
    pub other_side: Option<V2>,
    /// Only one side of focus is looked at, by choice or for lack of travel:
    /// `own` is not known.
    pub one_side: bool,
    pub learned: Learned,
    /// Which way each screw (primary, secondary) was turned when it was last
    /// learned: next time goes the other way, so that the turns don't pile up.
    pub learn_dirs: [Vec<f32>; 2],
    /// The focuser that `learned` belongs to.
    pub focuser: String,
    /// Stretch of the centre star on this and the other side of focus.
    pub stretch: [Option<V2>; 2],
}

pub fn path() -> PathBuf {
    // NINA may deliver pictures the other way up than the ASCOM driver, and
    // what was learned belongs to one orientation: keep the two apart
    let name = if crate::host::active() { "star_session_nina.json" } else { "star_session.json" };
    crate::settings::config_path().with_file_name(name)
}

impl Session {
    pub fn load() -> Option<Session> {
        serde_json::from_str(&std::fs::read_to_string(path()).ok()?).ok()
    }
    pub fn save(&self) -> Result<(), String> {
        let p = path();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(&p, serde_json::to_string_pretty(self).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }
}

/// A turn the person is asked to make.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub mirror: Mirror,
    pub screw: usize,
    pub label: String,
    pub turns: f32,
    /// Reading change expected (None while learning).
    pub expected: Option<V2>,
}

/// Learning one screw: its index, the turning done so far and the reading before.
#[derive(Clone, Copy, Debug)]
struct Lesson {
    screw: usize,
    turned: f32,
    from: Reading,
    /// +1 = clockwise.
    dir: f32,
}

/// A screw that got too tight one way, and how far it can go that way by now.
#[derive(Clone, Copy, Debug)]
struct Limit {
    mirror: Mirror,
    screw: usize,
    dir: f32,
    left: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Wait {
    /// A job of the queue (find, defocus...).
    Chore,
    Read(Mirror),
    /// The other side of focus.
    Other,
    /// A focuser move by hand: the step goes on where it was.
    Hand,
}

/// How far the Find step has come.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Stage {
    /// No star yet.
    #[default]
    Star,
    /// The star is found and centred. Nothing was defocused.
    Centred,
    /// Looked for a ring: there is none, or not of a useful size (radius, px).
    NoRing(Option<f32>),
}

/// Why fine-tuning has nothing more to ask.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FineEnd {
    /// The goal is reached.
    Goal,
    /// What is left is too small to tell from the scatter of the readings.
    Noise,
    /// The last turns gained nothing.
    Stuck,
}

/// Going on inside the limit because the person wants it better still.
#[derive(Clone, Copy, Debug)]
struct Fine {
    /// Best reading so far, and turns since then.
    best: f32,
    idle: u8,
    end: Option<FineEnd>,
}

pub struct Flow {
    pub s: Session,
    pub recipe: Recipe,
    pub layout: Layout,
    chores: VecDeque<Job>,
    wait: Option<(u64, Wait)>,
    last: Option<Wait>,
    lesson: Option<Lesson>,
    pub ask: Option<Ask>,
    fine: Option<Fine>,
    limits: Vec<Limit>,
    /// Loosening all screws of this mirror: times done so far.
    pub backing: Option<u32>,
    /// Only a reading was asked for: no turns until the person says so.
    pub look_only: bool,
    /// Read this mirror when the queued jobs are done.
    then_read: Option<Mirror>,
    /// The latest settled reading of the mirror being worked on.
    pub now: Option<(Mirror, Reading)>,
    pub error: Option<String>,
    pub warn: Option<String>,
    /// Why the last focuser move by hand failed.
    pub hand_error: Option<String>,
    /// The turn was confirmed and its reading is still to come.
    turned: Option<(Ask, Option<V2>)>,
    pub ready: bool,
    pub stage: Stage,
    /// The last look at the centre star was skipped.
    pub no_look: bool,
    /// The queued jobs find and centre the star.
    finding: bool,
    /// Radius (px) of the ring the test goes on with.
    pub ring: Option<f32>,
    pub dirty: bool,
    pub stamp: fn() -> String,
}

impl Flow {
    pub fn new(s: Session, layout: Layout, stamp: fn() -> String) -> Flow {
        Flow {
            s,
            recipe: RC,
            layout,
            chores: VecDeque::new(),
            wait: None,
            last: None,
            lesson: None,
            ask: None,
            fine: None,
            limits: Vec::new(),
            backing: None,
            look_only: false,
            then_read: None,
            now: None,
            error: None,
            warn: None,
            hand_error: None,
            turned: None,
            ready: false,
            stage: Stage::Star,
            no_look: false,
            finding: false,
            ring: None,
            dirty: false,
            stamp,
        }
    }

    pub fn busy(&self) -> bool {
        self.wait.is_some()
    }
    pub fn tol(&self, m: Mirror) -> f32 {
        if m == self.recipe.centre { CENTRE_TOL } else { CORNER_TOL }
    }
    /// What fine-tuning aims for.
    pub fn goal(&self, m: Mirror) -> f32 {
        if m == self.recipe.centre { CENTRE_GOAL } else { CORNER_GOAL }
    }
    /// Fine-tuning is on; Some(why) once it has nothing more to ask.
    pub fn fine(&self) -> Option<Option<FineEnd>> {
        self.fine.map(|f| f.end)
    }
    /// Ask for more turns although the reading is inside the limit.
    pub fn fine_tune(&mut self) {
        if let (true, Some((_, r))) = (self.passed(), self.now) {
            self.fine = Some(Fine { best: mag(r.v), idle: 0, end: None });
            self.warn = None;
            self.plan();
        }
    }
    pub fn stop_fine(&mut self) {
        self.fine = None;
        self.plan();
    }
    /// The mirror this step works on.
    pub fn mirror(&self) -> Option<Mirror> {
        match self.s.step {
            Step::Learn | Step::Centre | Step::Lock => Some(self.recipe.centre),
            Step::Corners => Some(self.recipe.corners),
            _ => None,
        }
    }
    /// Which screw is being learned: (number, of).
    pub fn learning(&self) -> Option<(usize, usize)> {
        let n = self.layout.mirror(self.mirror()?).screws.len();
        self.lesson.map(|l| (l.screw + 1, n))
    }
    pub fn passed(&self) -> bool {
        match (self.mirror(), &self.now) {
            (Some(m), Some((n, r))) => *n == m && self.lesson.is_none() && mag(r.v) <= self.tol(m) && !self.unsure(),
            _ => false,
        }
    }

    /// The readings scatter so much that a turn would be a guess.
    pub fn unsure(&self) -> bool {
        match self.now {
            Some((m, r)) => r.err > 0.4 * mag(r.v).max(self.tol(m)),
            None => false,
        }
    }

    /// Do some jobs, one after the other.
    pub fn run(&mut self, e: &mut Engine, jobs: &[Job]) {
        self.chores = jobs.iter().cloned().collect();
        self.error = None;
        self.finding = false;
        self.then_read = None;
        self.next_chore(e);
    }
    /// Move the focuser because the person says so. Nothing else changes: an
    /// error on screen and the turn asked for stay as they are.
    pub fn by_hand(&mut self, e: &mut Engine, j: Job) {
        self.hand_error = None;
        self.wait = Some((e.ask(j), Wait::Hand));
    }
    /// The person says where focus is (None: forget it).
    pub fn set_focus(&mut self, e: &Engine, pos: Option<f32>) {
        let mut l = e.learned.lock().unwrap();
        l.best_focus = pos.map(|pos| Focus { pos, px: None, by_hand: true });
        crate::log::log(&format!("star: focus set by hand: {pos:?}"));
        self.s.learned = *l;
        self.dirty = true;
    }
    /// Find and centre the star. Then the person is asked how to go on.
    pub fn find_star(&mut self, e: &mut Engine, jobs: &[Job]) {
        self.stage = Stage::Star;
        self.run(e, jobs);
        self.finding = true;
    }
    /// Go on with the star as it is, if it is a ring.
    pub fn check_ring(&mut self, e: &mut Engine) {
        self.run(e, &[Job::Look]);
    }
    /// Let the app make the star a ring.
    pub fn defocus(&mut self, e: &mut Engine) {
        self.run(e, &[Job::Defocus(CENTRE_R), Job::Look]);
    }
    fn next_chore(&mut self, e: &mut Engine) {
        if let Some(j) = self.chores.pop_front() {
            self.wait = Some((e.ask(j), Wait::Chore));
        }
    }
    fn read(&mut self, e: &mut Engine, m: Mirror) {
        self.error = None;
        let j = if m == self.recipe.centre { Job::Measure } else { Job::Corners };
        self.wait = Some((e.ask(j), Wait::Read(m)));
    }
    /// After an error: do the last thing again.
    pub fn retry(&mut self, e: &mut Engine) {
        self.error = None;
        match self.last {
            Some(Wait::Read(m)) => self.read(e, m),
            // the first of the two sides failed: that one again
            Some(Wait::Other) if self.now.is_none() => self.wait = Some((e.ask(Job::Measure), Wait::Other)),
            Some(Wait::Other) => self.wait = Some((e.ask(Job::OtherSide), Wait::Other)),
            _ => {}
        }
    }
    pub fn can_retry(&self) -> bool {
        matches!(self.last, Some(Wait::Read(_) | Wait::Other))
    }

    /// Can the look at the other side of focus be left out after an error?
    pub fn can_skip(&self) -> bool {
        self.error.is_some() && self.last == Some(Wait::Other) && self.now.is_some()
    }
    /// Go on with this side of focus only.
    pub fn skip_other(&mut self) {
        self.error = None;
        self.s.one_side = true;
        self.dirty = true;
        if self.s.step == Step::Check {
            return;
        }
        if let Some((m, r)) = self.now.take() {
            self.s.stretch = [Some(r.stretch), None];
            self.s.centre = Some(r);
            self.s.start_centre.get_or_insert(r.v);
            self.reading(m, r);
        }
    }

    /// Go to a step and start what it needs.
    pub fn goto(&mut self, step: Step, e: Option<&mut Engine>) {
        self.s.step = step;
        self.ask = None;
        self.fine = None;
        self.lesson = None;
        self.backing = None;
        self.look_only = false;
        self.then_read = None;
        self.turned = None;
        self.error = None;
        self.warn = None;
        self.now = None;
        self.last = None;
        self.ready = false;
        self.stage = Stage::Star;
        self.no_look = false;
        self.finding = false;
        if step == Step::Find {
            self.ring = None;
        }
        self.chores.clear();
        self.wait = None;
        self.dirty = true;
        if let (Step::Centre | Step::Corners, Some(e)) = (step, e) {
            self.begin(e);
        }
    }

    /// Are these screws known, with the camera at this angle?
    pub fn knows(&self, m: Mirror, angle: Option<f64>) -> bool {
        let maps: Vec<KnobResponse> = self.s.knobs.get(m).iter().flatten().cloned().collect();
        let turned = turned_since(self.s.maps_for.1, angle);
        maps.len() == self.layout.mirror(m).screws.len() && !turned && self.s.maps_for.0 == self.layout.id && maps.iter().filter(|k| k.usable()).count() >= 2
    }

    /// Look at one side of focus or at both. Say so before `begin` or `relearn`.
    pub fn choose_sides(&mut self, both: bool) {
        self.s.one_side = !both;
        if !both {
            self.s.own = None;
            self.s.other_side = None;
        }
        self.dirty = true;
    }

    /// Throw away what is known about a mirror's screws and learn them.
    pub fn relearn(&mut self, e: &mut Engine, m: Mirror, angle: Option<f64>) {
        // a rotator's reading wobbles a little: that is not a new angle
        if self.s.maps_for.0 != self.layout.id || turned_since(self.s.maps_for.1, angle) {
            self.s.knobs = KnobMaps::default();
            self.s.maps_for = (self.layout.id.clone(), angle);
        }
        *self.s.knobs.get_mut(m) = vec![None; self.layout.mirror(m).screws.len()];
        self.look_only = false;
        self.lesson = Some(self.lesson_for(m, 0, Reading::default()));
        self.ask = None;
        self.fine = None;
        self.ready = true;
        self.dirty = true;
        self.start_reading(e, m);
    }

    /// Measure this step's mirror without asking for any turn.
    pub fn measure_only(&mut self, e: &mut Engine) {
        if self.s.step == Step::Learn {
            self.s.step = Step::Centre;
        }
        let Some(m) = self.mirror() else { return };
        self.ready = true;
        self.look_only = true;
        self.lesson = None;
        self.s.skipped[(m != self.recipe.centre) as usize] = false;
        self.read(e, m);
    }
    /// The reading is in, and the person wants to turn screws after all.
    pub fn adjust_now(&mut self, e: &mut Engine, angle: Option<f64>) {
        let Some(m) = self.mirror() else { return };
        self.look_only = false;
        if m == self.recipe.centre {
            // the locks come first
            self.goto(Step::Learn, None);
        } else if self.knows(m, angle) {
            self.plan();
        } else {
            self.relearn(e, m, angle);
        }
    }

    // -- screws at the end of their travel ----------------------------------
    /// Can this screw be turned that far?
    fn can_turn(&self, m: Mirror, screw: usize, turns: f32) -> bool {
        self.limits.iter().all(|l| l.mirror != m || l.screw != screw || l.dir != turns.signum() || turns.abs() <= l.left + 1e-4)
    }
    /// A screw was turned: that uses up or gives back room.
    fn moved(&mut self, m: Mirror, screw: usize, turns: f32) {
        for l in self.limits.iter_mut().filter(|l| l.mirror == m && l.screw == screw) {
            l.left = (l.left - turns * l.dir).max(0.0);
        }
    }
    /// Has a screw of this mirror been too tight?
    pub fn had_tight(&self, m: Mirror) -> bool {
        self.limits.iter().any(|l| l.mirror == m)
    }
    /// Loosening all screws is no way out where a bolt in the middle holds the
    /// mirror against them: it would come loose.
    pub fn can_back_out(&self, m: Mirror) -> bool {
        !self.layout.mirror(m).centre_bolt
    }
    /// How to learn this screw: the other way round than last time, if it can.
    fn lesson_for(&self, m: Mirror, screw: usize, from: Reading) -> Lesson {
        let last = self.s.learn_dirs[(m == Mirror::Secondary) as usize].get(screw).copied().unwrap_or(0.0);
        let mut dir = if last > 0.0 { -1.0 } else { 1.0 };
        if !self.can_turn(m, screw, dir * TEST_TURN) {
            dir = -dir;
        }
        Lesson { screw, turned: 0.0, from, dir }
    }
    /// The turn asked for can't be made: the screw is too tight (and is where
    /// it was before). Find another way.
    pub fn too_tight(&mut self) {
        let Some(a) = self.ask.take() else { return };
        let (m, dir) = (a.mirror, a.turns.signum());
        crate::log::log(&format!("star: {} too tight {}", a.label, if dir > 0.0 { "clockwise" } else { "counter-clockwise" }));
        self.limits.retain(|l| l.mirror != m || l.screw != a.screw || l.dir != dir);
        self.limits.push(Limit { mirror: m, screw: a.screw, dir, left: 0.0 });
        self.warn = None;
        self.dirty = true;
        let Some(mut l) = self.lesson else { return self.plan() };
        let Some((_, r)) = self.now else { return };
        if self.can_turn(m, a.screw, -dir * TEST_TURN) {
            // the same lesson, the other way, starting from here
            l = Lesson { turned: 0.0, from: r, dir: -dir, ..l };
        } else {
            let mut k = g::knob_response(&a.label, r.v, r.v, TEST_TURN);
            k.screw = a.label.clone();
            self.s.knobs.get_mut(m)[a.screw] = Some(k);
            self.warn = Some(format!("{} can't be turned either way, so the app works with the other screws. Is its lock loose?", a.label));
            l = self.lesson_for(m, a.screw + 1, r);
        }
        if !self.next_lesson(m, l) {
            self.end_reading(m, r);
        }
    }
    /// All screws of this mirror were loosened by `ROOM_TURN`.
    pub fn backed_out(&mut self) {
        let Some(m) = self.mirror() else { return };
        let Some(n) = self.backing.as_mut() else { return };
        *n += 1;
        let labels: Vec<String> = self.layout.mirror(m).screws.iter().map(|s| s.label.clone()).collect();
        for (i, screw) in labels.into_iter().enumerate() {
            self.moved(m, i, -ROOM_TURN);
            let pass = if self.lesson.is_some() { 0 } else { self.s.passes.len() };
            self.s.log.push(TurnEntry { when: (self.stamp)(), mirror: m, screw, turns: -ROOM_TURN, purpose: "more room".into(), before: None, after: None, expected: None, pass });
        }
        self.outdate(m);
        self.dirty = true;
    }
    /// Enough room: go on where it was. The mirror moved along the tube, and
    /// focus with it, so it is measured again if `refocus`.
    pub fn back_out_done(&mut self, e: &mut Engine, refocus: bool) {
        let Some(m) = self.mirror() else { return };
        if self.backing.take().unwrap_or(0) == 0 {
            return;
        }
        // no reading from before still holds
        self.now = None;
        self.ask = None;
        self.warn = None;
        if let Some(l) = &mut self.lesson {
            l.turned = 0.0;
        }
        if !refocus {
            return self.read(e, m);
        }
        {
            let mut l = e.learned.lock().unwrap();
            l.best_focus = None;
        }
        let mut jobs = prepare_jobs(e, None);
        jobs.push(Job::LearnFocus);
        self.run(e, &jobs);
        self.then_read = Some(m);
    }

    /// Start working on this step's mirror with the screws already known.
    pub fn begin(&mut self, e: &mut Engine) {
        let Some(m) = self.mirror() else { return };
        self.ready = true;
        self.start_reading(e, m);
    }

    fn start_reading(&mut self, e: &mut Engine, m: Mirror) {
        self.s.skipped[(m != self.recipe.centre) as usize] = false;
        // once per star test, see how much of the shadow's offset is the
        // telescope's own (needs a focuser to go through focus)
        if m == self.recipe.centre && self.s.own.is_none() && !self.s.one_side && e.device(crate::rig::Kind::Focuser).is_some() {
            self.chores.clear();
            self.now = None;
            self.wait = Some((e.ask(Job::Measure), Wait::Other));
        } else {
            self.read(e, m);
        }
    }

    /// The person made the turn that was asked for.
    pub fn confirm(&mut self, e: &mut Engine) {
        let Some(a) = self.ask.take() else { return };
        let before = self.now.map(|n| n.1.v);
        let m = a.mirror;
        self.moved(m, a.screw, a.turns);
        self.outdate(m);
        self.warn = None;
        self.turned = Some((a, before));
        self.read(e, m);
    }

    /// A screw of this mirror was turned: which readings no longer hold.
    pub fn outdate(&mut self, m: Mirror) {
        // the secondary moves the centre star too
        self.s.old[0] = true;
        self.s.old[1] |= m == self.recipe.corners;
    }

    /// Leave this step as it is and go on towards the report. `touched`: the
    /// centre mirror's locks or screws were touched, so they need tightening.
    pub fn skip(&mut self, touched: bool) {
        // a turn that was made but not measured still belongs in the log
        if let Some((a, before)) = self.turned.take() {
            let purpose = if self.lesson.is_some() { "learning" } else { "star test" };
            self.s.log.push(TurnEntry {
                when: (self.stamp)(),
                mirror: a.mirror,
                screw: a.label,
                turns: a.turns,
                purpose: purpose.into(),
                before,
                after: None,
                expected: a.expected.map(mag),
                pass: if self.lesson.is_some() { 0 } else { self.s.passes.len() },
            });
        }
        let corners_done = self.s.corners.is_some() || self.s.skipped[1];
        let next = match self.s.step {
            Step::Learn | Step::Centre => {
                self.s.skipped[0] = true;
                if touched {
                    Step::Lock
                } else if corners_done {
                    Step::Check
                } else {
                    Step::Corners
                }
            }
            Step::Corners => {
                self.s.skipped[1] = true;
                // the corners can come first: then the centre star is next
                if self.s.centre.is_some() || self.s.skipped[0] { Step::Check } else { Step::Learn }
            }
            Step::Check => {
                self.no_look = true;
                self.error = None;
                self.dirty = true;
                return;
            }
            _ => return,
        };
        self.goto(next, None);
    }

    /// Look again without a turn.
    pub fn again(&mut self, e: &mut Engine) {
        if let Some(m) = self.mirror() {
            self.read(e, m);
        }
    }

    pub fn stop(&mut self, e: &Engine) {
        self.chores.clear();
        e.stop();
    }

    pub fn check_other_side(&mut self, e: &mut Engine) {
        self.error = None;
        self.wait = Some((e.ask(Job::OtherSide), Wait::Other));
    }

    /// Look at the centre star (final check).
    pub fn check_centre(&mut self, e: &mut Engine) {
        self.read(e, self.recipe.centre);
    }

    /// Collect finished work. Call often.
    pub fn tick(&mut self, e: &mut Engine) {
        let Some((id, w)) = self.wait else { return };
        let Some(r) = e.answer(id) else { return };
        self.wait = None;
        if w != Wait::Hand {
            self.last = Some(w);
        }
        self.dirty = true;
        self.s.learned = *e.learned.lock().unwrap();
        match (w, r) {
            (Wait::Hand, r) => self.hand_error = r.err().filter(|t| t != crate::rig::STOPPED),
            (_, Err(t)) => {
                self.chores.clear();
                self.finding = false;
                self.then_read = None;
                self.error = Some(t);
            }
            (Wait::Chore, Ok(Answer::Ring(r))) => match r.filter(|r| RING_OK.contains(r)) {
                Some(r) => {
                    self.goto(Step::Learn, None);
                    self.ring = Some(r);
                }
                None => self.stage = Stage::NoRing(r),
            },
            (Wait::Chore, Ok(_)) => {
                self.next_chore(e);
                if let (Some(m), true) = (self.then_read, self.wait.is_none()) {
                    self.then_read = None;
                    self.read(e, m);
                }
                if self.finding && self.wait.is_none() {
                    self.finding = false;
                    self.stage = Stage::Centred;
                }
            }
            (Wait::Other, Ok(Answer::NoRoom { need, max })) => {
                self.skip_other();
                self.warn = Some(format!("The focuser can't reach the other side of focus: it would have to go to {need}, but it can only go from 0 to {max}. Going on with this side only. A small offset of the telescope's own can't be told apart from the mirrors' aim this way."));
            }
            (Wait::Other, Ok(Answer::Reading(r))) => self.other(e, r),
            (Wait::Read(m), Ok(Answer::Reading(mut r))) => {
                let own = self.s.own.unwrap_or_default();
                r.v = (r.v.0 - own.0, r.v.1 - own.1);
                self.s.centre = Some(r);
                self.s.old[0] = false;
                self.s.start_centre.get_or_insert(r.v);
                self.reading(m, r);
            }
            (Wait::Read(m), Ok(Answer::Corners(f))) => {
                // half the difference between opposite corners, in percent
                let r = Reading { v: f.tilt, err: f.rms, stretch: (0.0, 0.0) };
                self.s.corner_stars = f.stars;
                self.s.corners = Some(r);
                self.s.old[1] = false;
                self.s.start_corners.get_or_insert(r.v);
                self.reading(m, r);
            }
            _ => {}
        }
    }

    fn other(&mut self, e: &mut Engine, r: Reading) {
        if self.s.step == Step::Check {
            let own = self.s.own.unwrap_or_default();
            // the telescope's own part has the other sign over there
            self.s.other_side = Some((r.v.0 + own.0, r.v.1 + own.1));
            return;
        }
        match self.now.take() {
            None => {
                // first this side, now the other
                self.now = Some((self.recipe.centre, r));
                self.wait = Some((e.ask(Job::OtherSide), Wait::Other));
            }
            Some((m, a)) => {
                self.s.stretch = [Some(a.stretch), Some(r.stretch)];
                let own = ((a.v.0 - r.v.0) / 2.0, (a.v.1 - r.v.1) / 2.0);
                self.s.own = Some(own);
                // a first look from before this was known still has it in
                if let Some(v) = &mut self.s.start_centre {
                    *v = (v.0 - own.0, v.1 - own.1);
                }
                crate::log::log(&format!("star: this side {:?}, other side {:?}, own offset {:?}", a.v, r.v, self.s.own));
                self.read(e, m);
            }
        }
    }

    fn reading(&mut self, m: Mirror, r: Reading) {
        let before = self.now.filter(|n| n.0 == m).map(|n| n.1);
        let mut r = r;
        if let (Some(b), None, None) = (before, &self.turned, &self.lesson) {
            // measured again with nothing turned: both readings count
            let (p, q) = (1.0 / (b.err * b.err + 0.05), 1.0 / (r.err * r.err + 0.05));
            let mix = |x: f32, y: f32| (x * p + y * q) / (p + q);
            let apart = mag((r.v.0 - b.v.0, r.v.1 - b.v.1));
            if apart < 3.0 * (r.err + b.err) {
                r = Reading { v: (mix(b.v.0, r.v.0), mix(b.v.1, r.v.1)), err: (1.0 / (p + q)).sqrt(), stretch: (mix(b.stretch.0, r.stretch.0), mix(b.stretch.1, r.stretch.1)) };
                if m == self.recipe.centre {
                    self.s.centre = Some(r);
                } else {
                    self.s.corners = Some(r);
                }
            }
        }
        self.now = Some((m, r));
        if self.s.step == Step::Check || self.s.step == Step::Lock {
            return;
        }
        let turned = self.turned.take();
        if let Some((a, _)) = &turned {
            let pass = if self.lesson.is_some() { 0 } else { self.s.passes.len() };
            self.s.log.push(TurnEntry {
                when: (self.stamp)(),
                mirror: a.mirror,
                screw: a.label.clone(),
                turns: a.turns,
                purpose: if self.lesson.is_some() { "learning" } else { "star test" }.into(),
                before: before.map(|b| b.v),
                after: Some(r.v),
                expected: a.expected.map(mag),
                pass,
            });
        }
        if let Some(mut l) = self.lesson {
            match &turned {
                None => l.from = r,
                Some((a, _)) => {
                    l.turned += a.turns;
                    let d = (r.v.0 - l.from.v.0, r.v.1 - l.from.v.1);
                    // clearly more than the noise of the two readings
                    let need = (3.0 * (r.err + l.from.err)).clamp(0.8, 6.0);
                    if mag(d) >= need || l.turned.abs() >= TEST_MAX - 1e-3 {
                        let k = g::knob_response(&a.label, l.from.v, r.v, l.turned);
                        if !k.usable() {
                            self.warn = Some(format!("{} hardly moved the star's shadow. Is its lock loose, and does the screw touch the mirror cell?", a.label));
                        }
                        self.s.knobs.get_mut(m)[l.screw] = Some(k);
                        let dirs = &mut self.s.learn_dirs[(m == Mirror::Secondary) as usize];
                        dirs.resize(self.layout.mirror(m).screws.len(), 0.0);
                        dirs[l.screw] = l.dir;
                        l = self.lesson_for(m, l.screw + 1, r);
                    }
                }
            }
            if self.next_lesson(m, l) {
                return;
            }
        } else if let (Some((a, _)), Some(b)) = (&turned, before) {
            let seen = (r.v.0 - b.v.0, r.v.1 - b.v.1);
            if let Some(x) = a.expected {
                // only call it odd when it stands out from the noise
                if mag((seen.0 - x.0, seen.1 - x.1)) > 3.0 * (r.err + b.err) {
                    self.warn = if g::is_touch(a.turns) { g::check_touch(x, seen) } else { g::check_prediction(x, seen) }.map(|t| t.replace("The image", "The shadow"));
                }
            }
            if let Some(k) = self.s.knobs.get_mut(m)[a.screw].as_mut() {
                k.px_per_turn = g::refine(k.px_per_turn, a.turns, seen);
            }
        }
        if let (Some(f), true) = (self.fine.as_mut(), turned.is_some()) {
            if mag(r.v) < f.best - r.err.max(0.1) {
                (f.best, f.idle) = (mag(r.v), 0);
            } else {
                f.idle += 1;
            }
        }
        self.end_reading(m, r);
    }

    /// Ask for the lesson's next turn. False if all screws are done.
    fn next_lesson(&mut self, m: Mirror, l: Lesson) -> bool {
        let screws = &self.layout.mirror(m).screws;
        if l.screw < screws.len() {
            self.lesson = Some(l);
            self.ask = Some(Ask { mirror: m, screw: l.screw, label: screws[l.screw].label.clone(), turns: l.dir * TEST_TURN, expected: None });
            return true;
        }
        self.lesson = None;
        let maps: Vec<KnobResponse> = self.s.knobs.get(m).iter().flatten().cloned().collect();
        if let Some(w) = g::check_map(&maps).into_iter().next() {
            self.warn = Some(w);
        }
        if self.s.step == Step::Learn {
            // carry on in the next step without another reading
            self.s.step = Step::Centre;
        }
        false
    }

    fn end_reading(&mut self, m: Mirror, r: Reading) {
        let n = g::begin_pass(&mut self.s.passes, &self.s.log, m, r.v);
        self.s.passes[n - 1].end = r.v;
        self.plan();
    }

    /// Work out the next turn, if one is needed.
    pub fn plan(&mut self) {
        self.ask = None;
        let Some((m, r)) = self.now else { return };
        if self.unsure() || self.look_only {
            return;
        }
        let (now, tol, goal) = (mag(r.v), self.tol(m), self.goal(m));
        if let Some(f) = &mut self.fine {
            f.end = if now <= goal {
                Some(FineEnd::Goal)
            } else if now < 2.5 * r.err {
                Some(FineEnd::Noise)
            } else if f.idle >= FINE_TRIES {
                Some(FineEnd::Stuck)
            } else {
                None
            };
            if f.end.is_some() && now > tol {
                // it got worse: back to the normal turns
                self.fine = None;
            }
        }
        let (aim, max_turn) = match self.fine {
            Some(Fine { end: Some(_), .. }) => return,
            Some(_) => (goal, FINE_TURN),
            None => (tol, MAX_TURN),
        };
        if now <= aim {
            return;
        }
        let map = self.s.knobs.vectors(m);
        let mut p = g::next_move(&map, r.v, max_turn, aim, true);
        if p.moves.first().is_some_and(|mv| !self.can_turn(m, mv.screw, mv.turns)) {
            match g::next_move_within(&map, r.v, max_turn, |i, t| self.can_turn(m, i, t)) {
                Some(q) => p = q,
                None => {
                    self.warn = Some("No screw that still turns can bring it closer. Give the screws more room, or go on as it is.".into());
                    return;
                }
            }
        }
        if let Some(mv) = p.moves.first() {
            self.ask = Some(Ask {
                mirror: m,
                screw: mv.screw,
                label: self.layout.mirror(m).screws[mv.screw].label.clone(),
                turns: mv.turns,
                expected: Some((p.predicted.0 - r.v.0, p.predicted.1 - r.v.1)),
            });
        }
    }

    /// A star that is clearly longer than wide, on average: what that means.
    pub fn stretched(&self) -> Option<String> {
        let [a, b] = self.s.stretch;
        let a = a?;
        let (n, b) = (mag(a), b?);
        if n.max(mag(b)) < 12.0 {
            return None;
        }
        let cos = (a.0 * b.0 + a.1 * b.1) / (n * mag(b)).max(1e-3);
        Some(if cos < -0.5 && mag(b) > 0.4 * n {
            format!("The averaged star is stretched by {n:.0} %, and the other way on the other side of focus. That is astigmatism, not the air: often the secondary's aim, else a pinched or tilted mirror. See if it shrinks after the corner step.")
        } else if cos > 0.5 && mag(b) > 0.4 * n {
            format!("The averaged star is stretched by {n:.0} % the same way on both sides of focus. That points to movement: wind, tracking or a cable, not the mirrors.")
        } else {
            format!("The averaged star is stretched by {n:.0} %, but not the same on both sides of focus. The air may be too unsteady tonight.")
        })
    }

    /// The last turn on record, to undo by hand.
    pub fn undo_last(&mut self, e: &mut Engine) -> Option<TurnEntry> {
        let t = self.s.log.iter().rev().find(|t| t.turns != 0.0)?.clone();
        self.s.log.push(TurnEntry { when: (self.stamp)(), turns: -t.turns, purpose: "undo".into(), before: None, after: None, expected: None, ..t.clone() });
        self.turned = None;
        if let Some(i) = self.layout.mirror(t.mirror).screws.iter().position(|s| s.label == t.screw) {
            self.moved(t.mirror, i, -t.turns);
        }
        self.outdate(t.mirror);
        if self.lesson.is_none() {
            // the mirror moved: the last reading must not be averaged in
            self.now = None;
            self.ask = None;
            self.again(e);
        }
        Some(t)
    }

    /// The final numbers: (what, reading, limit).
    pub fn results(&self) -> Vec<(&'static str, Option<f32>, f32)> {
        vec![
            ("Centre star", self.s.centre.map(|r| mag(r.v)), CENTRE_TOL),
            ("Corners", self.s.corners.map(|r| mag(r.v)), CORNER_TOL),
        ]
    }
    pub fn all_good(&self) -> bool {
        self.good(0) && self.good(1)
    }
    /// Centre star (0) or corners (1): inside the limit, and still true.
    pub fn good(&self, i: usize) -> bool {
        let (_, v, t) = self.results()[i];
        !self.s.old[i] && v.is_some_and(|v| v <= t)
    }
}

/// Has the camera been turned since the screws were learned?
fn turned_since(then: Option<f64>, now: Option<f64>) -> bool {
    match (then, now) {
        (Some(a), Some(b)) => ((a - b + 540.0).rem_euclid(360.0) - 180.0).abs() > 1.0,
        (None, None) => false,
        _ => true,
    }
}

/// The usual way to a centred star. The focuser is left alone.
pub fn prepare_jobs(e: &Engine, filter: Option<usize>) -> Vec<Job> {
    let mut v = Vec::new();
    if let (Some(f), Some(_)) = (filter, e.device(crate::rig::Kind::FilterWheel)) {
        v.push(Job::Filter(f));
    }
    v.push(Job::Find);
    if e.device(crate::rig::Kind::Mount).is_some() {
        v.push(Job::Centre);
    }
    v
}

/// `--selftest-star [seed]` and the tests: the whole star test on the
/// simulated sky, doing every turn that is asked for. Returns what happened.
pub fn selftest(seed: u64, air: f32, secondary_first: bool, both: bool, fine: bool, say: &mut dyn FnMut(String)) -> Result<(), String> {
    selftest_with(seed, air, secondary_first, both, fine, None, say)
}

/// `stop`: the primary's screws can go this far clockwise and no further (turns).
fn selftest_with(seed: u64, air: f32, secondary_first: bool, both: bool, fine: bool, stop: Option<f32>, say: &mut dyn FnMut(String)) -> Result<(), String> {
    use crate::rig::{Kind, SIM};
    use crate::star_sim::World;
    use std::sync::{Arc, Mutex};
    let world = Arc::new(Mutex::new(World::new(seed)));
    world.lock().unwrap().air = air;
    let all: Vec<_> = Kind::ALL.iter().map(|k| (*k, SIM.to_string(), "Simulator".to_string())).collect();
    let mut e = Engine::start(&all, Learned::default(), 1624.0, world.clone(), false, || {});
    e.live.store(false, std::sync::atomic::Ordering::Relaxed);
    let t0 = std::time::Instant::now();
    while Kind::ALL.iter().skip(1).any(|k| e.state(*k).is_none()) {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let lay = crate::layouts::builtin().remove(0);
    let mut f = Flow::new(Session::default(), lay.clone(), || "20261222_000000Z".into());
    let mut turns = 0;
    let mut hand = seed;
    let mut net = [0f32; 3];
    let mut settle = |f: &mut Flow, e: &mut Engine, say: &mut dyn FnMut(String)| -> Result<(), String> {
        // work through a step until it has nothing left to ask
        loop {
            while f.busy() {
                f.tick(e);
                if t0.elapsed().as_secs() > 600 {
                    return Err("too slow".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            if let Some(x) = &f.error {
                return Err(x.clone());
            }
            if let Some((m, r)) = f.now {
                say(format!("  {} {:.1} % ± {:.1}", m.name(), mag(r.v), r.err));
            }
            if f.unsure() && f.ask.is_none() && f.mirror().is_some() {
                say("  too unsteady, measuring again".into());
                turns += 1;
                if turns > 60 {
                    return Err("never steady".into());
                }
                f.again(e);
                continue;
            }
            let Some(a) = f.ask.clone() else { return Ok(()) };
            // nobody turns a screw by exactly 1/16
            hand = hand.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let k = 0.85 + 0.3 * ((hand >> 40) as f32 / (1 << 24) as f32);
            if let (Some(stop), Mirror::Primary) = (stop, a.mirror) {
                if net[a.screw] + a.turns > stop + 0.01 {
                    say(format!("  {} is too tight", a.label));
                    f.too_tight();
                    if f.ask.as_ref() == Some(&a) {
                        return Err("the same turn was asked for again".into());
                    }
                    continue;
                }
                net[a.screw] += a.turns;
            }
            say(format!("{:?}: {}", f.s.step, g::turn_text(a.mirror, &a.label, a.turns)));
            world.lock().unwrap().turn(a.mirror, a.screw, lay.mirror(a.mirror).screws.len(), a.turns * k);
            turns += 1;
            if turns > 100 {
                return Err("did not get there in 100 turns".into());
            }
            f.confirm(e);
        }
    };
    let t = world.lock().unwrap().target;
    let mut jobs = vec![Job::GoTo { ra: t.0, dec: t.1 }];
    jobs.extend(prepare_jobs(&e, Some(3)));
    f.goto(Step::Find, None);
    f.find_star(&mut e, &jobs);
    settle(&mut f, &mut e, say)?;
    f.check_ring(&mut e);
    settle(&mut f, &mut e, say)?;
    if f.s.step == Step::Find {
        f.defocus(&mut e);
        settle(&mut f, &mut e, say)?;
    }
    if f.s.step != Step::Learn {
        return Err("no ring after defocusing".into());
    }
    if secondary_first {
        f.goto(Step::Corners, None);
        f.relearn(&mut e, Mirror::Secondary, Some(90.0));
        settle(&mut f, &mut e, say)?;
    }
    f.goto(Step::Learn, None);
    f.choose_sides(both);
    f.relearn(&mut e, Mirror::Primary, Some(90.0));
    settle(&mut f, &mut e, say)?;
    for round in 0..4 {
        if f.s.step != Step::Centre {
            f.goto(Step::Centre, Some(&mut e));
            settle(&mut f, &mut e, say)?;
        }
        f.goto(Step::Lock, None);
        f.goto(Step::Corners, None);
        if f.knows(Mirror::Secondary, Some(90.0)) {
            f.begin(&mut e);
        } else {
            f.relearn(&mut e, Mirror::Secondary, Some(90.0));
        }
        settle(&mut f, &mut e, say)?;
        f.goto(Step::Check, None);
        f.check_centre(&mut e);
        settle(&mut f, &mut e, say)?;
        say(format!("round {}: {:?}", round + 1, f.results()));
        if f.all_good() {
            break;
        }
    }
    if fine {
        for step in [Step::Corners, Step::Centre] {
            f.goto(step, Some(&mut e));
            settle(&mut f, &mut e, say)?;
            let (m, a) = f.now.ok_or("no reading")?;
            let true_before = world.lock().unwrap().coma_pct();
            f.fine_tune();
            if f.ask.as_ref().is_some_and(|a| a.turns.abs() > FINE_TURN + 1e-3) {
                return Err("fine-tuning asked for a big turn".into());
            }
            settle(&mut f, &mut e, say)?;
            let b = f.now.ok_or("no reading")?.1;
            say(format!("fine-tuned {}: {:.1} to {:.1} %, {:?}; true coma {true_before:.1} to {:.1} %", m.name(), mag(a.v), mag(b.v), f.fine(), world.lock().unwrap().coma_pct()));
            if !f.passed() || mag(b.v) > mag(a.v).max(f.goal(m)) + 3.0 * (a.err + b.err) {
                return Err("fine-tuning made it worse".into());
            }
        }
        f.goto(Step::Check, None);
        f.check_centre(&mut e);
        settle(&mut f, &mut e, say)?;
    }
    if both {
        f.check_other_side(&mut e);
        settle(&mut f, &mut e, say)?;
    } else if f.s.own.is_some() || f.s.other_side.is_some() {
        return Err("looked at the other side of focus unasked".into());
    }
    let w = world.lock().unwrap();
    say(format!("{turns} turns, {:.0} s; left over: primary {:.2}, secondary {:.2} (started near 1)", t0.elapsed().as_secs_f32(), mag(w.primary), mag(w.secondary)));
    if !f.all_good() {
        return Err(format!("not collimated: {:?}", f.results()));
    }
    if mag(w.secondary) > 0.45 || w.coma_pct() > 5.0 {
        return Err("the readings say good, the simulated telescope is not".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_star_test_ends_collimated() {
        let mut log = Vec::new();
        let r = super::selftest(11, 0.0, false, true, false, &mut |s| log.push(s));
        assert!(r.is_ok(), "{r:?}\n{}", log.join("\n"));
    }

    /// The first night on a real telescope: the star was a ring already, and
    /// the focuser had no room on the other side of focus.
    #[test]
    fn a_ring_without_room_on_the_other_side_goes_on() {
        use crate::rig::{Kind, SIM};
        use crate::star_sim::World;
        use std::sync::{Arc, Mutex};
        use std::time::Duration;
        let mut w = World::new(11);
        (w.ra, w.dec) = w.target;
        w.best_focus = 1_000.0;
        w.focuser = (1_000.0 + 50.0 / w.px_per_step) as i32;
        let start = w.focuser;
        let world = Arc::new(Mutex::new(w));
        let all: Vec<_> = Kind::ALL.iter().map(|k| (*k, SIM.to_string(), "Simulator".to_string())).collect();
        let mut e = Engine::start(&all, Learned::default(), 1624.0, world.clone(), false, || {});
        e.live.store(false, std::sync::atomic::Ordering::Relaxed);
        while Kind::ALL.iter().skip(1).any(|k| e.state(*k).is_none()) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let wait = |f: &mut Flow, e: &mut Engine| {
            let t = std::time::Instant::now();
            while f.busy() {
                f.tick(e);
                assert!(t.elapsed().as_secs() < 60, "too slow");
                std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(f.error, None);
        };
        let mut f = Flow::new(Session::default(), crate::layouts::builtin().remove(0), || "20261227_000000Z".into());
        f.goto(Step::Find, None);
        let jobs = prepare_jobs(&e, None);
        f.find_star(&mut e, &jobs);
        wait(&mut f, &mut e);
        assert_eq!(f.stage, Stage::Centred);
        f.check_ring(&mut e);
        wait(&mut f, &mut e);
        assert_eq!(f.s.step, Step::Learn);
        assert_eq!(world.lock().unwrap().focuser, start);
        // one side by choice: a reading, and the focuser is left alone
        f.choose_sides(false);
        f.relearn(&mut e, Mirror::Primary, Some(90.0));
        wait(&mut f, &mut e);
        assert!(f.ask.is_some() && f.warn.is_none() && f.s.own.is_none());
        assert_eq!(world.lock().unwrap().focuser, start);
        assert_eq!(e.learned.lock().unwrap().best_focus, None);
        // both sides, but there is no room
        f.goto(Step::Learn, None);
        f.choose_sides(true);
        f.relearn(&mut e, Mirror::Primary, Some(90.0));
        wait(&mut f, &mut e);
        assert!(f.s.one_side && f.s.own.is_none());
        assert!(f.warn.as_ref().unwrap().contains("other side of focus"), "{:?}", f.warn);
        assert!(f.ask.is_some(), "the first screw is asked for");
    }

    #[test]
    fn the_secondary_can_go_first() {
        let mut log = Vec::new();
        let r = super::selftest(5, 1.0, true, true, false, &mut |s| log.push(s));
        assert!(r.is_ok(), "{r:?}\n{}", log.join("\n"));
    }

    #[test]
    fn one_side_of_focus_is_enough_to_collimate() {
        let mut log = Vec::new();
        let r = super::selftest(11, 0.0, false, false, false, &mut |s| log.push(s));
        assert!(r.is_ok(), "{r:?}\n{}", log.join("\n"));
    }

    fn at(v: V2, err: f32) -> Flow {
        let mut f = Flow::new(Session::default(), crate::layouts::builtin().remove(0), || "20261227_000000Z".into());
        f.goto(Step::Centre, None);
        f.s.knobs.primary = [(30.0, 0.0), (-15.0, 26.0), (-15.0, -26.0)].iter().zip(["A", "B", "C"]).map(|(d, l)| Some(g::knob_response(l, (0.0, 0.0), *d, 1.0))).collect();
        f.now = Some((Mirror::Primary, Reading { v, err, stretch: (0.0, 0.0) }));
        f.plan();
        f
    }

    #[test]
    fn fine_tuning_goes_on_inside_the_limit_and_knows_when_to_stop() {
        let mut f = at((2.8, 0.4), 0.1);
        assert!(f.passed() && f.ask.is_none() && f.fine().is_none());
        f.fine_tune();
        assert!(f.ask.as_ref().unwrap().turns.abs() <= FINE_TURN + 1e-4);
        // good enough: straight back to a plain pass
        f.stop_fine();
        assert!(f.passed() && f.ask.is_none());
        // the goal, and too much scatter
        for (v, err, end) in [((0.8, 0.0), 0.1, FineEnd::Goal), ((2.0, 0.0), 0.9, FineEnd::Noise)] {
            let mut f = at(v, err);
            f.fine_tune();
            assert_eq!(f.fine(), Some(Some(end)));
            assert!(f.ask.is_none() && f.passed());
        }
        // turns that gain nothing
        let mut f = at((2.8, 0.4), 0.1);
        f.fine_tune();
        for _ in 0..FINE_TRIES {
            let a = f.ask.take().expect("another try");
            f.turned = Some((a, None));
            f.reading(Mirror::Primary, Reading { v: (2.8, 0.4), err: 0.1, stretch: (0.0, 0.0) });
        }
        assert_eq!(f.fine(), Some(Some(FineEnd::Stuck)));
        assert!(f.ask.is_none() && f.passed());
        // outside the limit there is nothing to fine-tune, only normal turns
        let mut f = at((6.0, 0.0), 0.1);
        f.fine_tune();
        assert!(f.fine().is_none() && f.ask.is_some());
    }

    #[test]
    fn steps_can_be_skipped_all_the_way_to_the_report() {
        let r = Reading { v: (2.0, 0.0), err: 0.1, stretch: (0.0, 0.0) };
        // screws were turned: lock first, then on to the end
        let mut f = at((6.0, 0.0), 0.1);
        f.s.centre = Some(Reading { v: (6.0, 0.0), ..r });
        f.skip(true);
        assert_eq!((f.s.step, f.s.skipped), (Step::Lock, [true, false]));
        f.goto(Step::Corners, None);
        f.skip(false);
        assert_eq!((f.s.step, f.s.skipped), (Step::Check, [true, true]));
        assert!(!f.no_look);
        f.skip(false);
        assert!(f.no_look && f.s.step == Step::Check && !f.all_good());
        // nothing touched: no lock step
        let mut f = at((6.0, 0.0), 0.1);
        f.goto(Step::Learn, None);
        f.skip(false);
        assert_eq!(f.s.step, Step::Corners);
        // corners first: the centre star has not had its turn yet
        let mut f = at((6.0, 0.0), 0.1);
        f.goto(Step::Corners, None);
        f.skip(false);
        assert_eq!(f.s.step, Step::Learn);
        f.skip(false);
        assert_eq!(f.s.step, Step::Check);
    }

    #[test]
    fn screws_at_the_end_of_their_travel_are_worked_around() {
        for (seed, stop) in [(11, 0.0), (5, 0.03), (2, 0.07)] {
            let mut log = Vec::new();
            let r = selftest_with(seed, 0.3, false, false, false, Some(stop), &mut |s| log.push(s));
            assert!(r.is_ok(), "{r:?}\n{}", log.join("\n"));
            assert!(log.iter().any(|l| l.contains("too tight")));
        }
    }

    #[test]
    fn a_tight_screw_is_learned_the_other_way_and_never_forced() {
        let r = Reading { v: (6.0, 0.0), err: 0.1, stretch: (0.0, 0.0) };
        let mut f = at((6.0, 0.0), 0.1);
        f.s.step = Step::Learn;
        f.now = Some((Mirror::Primary, r));
        let l = f.lesson_for(Mirror::Primary, 0, r);
        assert!(f.next_lesson(Mirror::Primary, l));
        assert_eq!(f.ask.as_ref().unwrap().turns, TEST_TURN);
        f.too_tight();
        assert_eq!((f.ask.as_ref().unwrap().screw, f.ask.as_ref().unwrap().turns), (0, -TEST_TURN));
        // neither way: on to the next screw
        f.too_tight();
        assert_eq!((f.ask.as_ref().unwrap().screw, f.ask.as_ref().unwrap().turns), (1, TEST_TURN));
        assert!(!f.s.knobs.primary[0].as_ref().unwrap().usable());
        // next time the screws are learned the other way
        f.s.learn_dirs[0] = vec![1.0, 1.0, -1.0];
        assert_eq!((f.lesson_for(Mirror::Primary, 1, r).dir, f.lesson_for(Mirror::Primary, 2, r).dir), (-1.0, 1.0));

        // adjusting: another way to the same place, and the room is counted
        let mut f = at((6.0, 0.0), 0.1);
        let a = f.ask.clone().unwrap();
        f.too_tight();
        let b = f.ask.clone().expect("another turn");
        assert!(b.screw != a.screw || b.turns.signum() != a.turns.signum());
        assert!(!f.can_turn(a.mirror, a.screw, a.turns));
        f.moved(a.mirror, a.screw, -a.turns);
        assert!(f.can_turn(a.mirror, a.screw, a.turns) && !f.can_turn(a.mirror, a.screw, 1.5 * a.turns));
        // loosening all of them gives room, but not where a bolt holds it
        f.backing = Some(0);
        f.backed_out();
        assert_eq!((f.backing, f.s.log.len()), (Some(1), 3));
        assert!(f.can_back_out(Mirror::Primary) && !f.can_back_out(Mirror::Secondary));
    }

    #[test]
    fn measuring_only_asks_for_no_turn() {
        let mut f = at((6.0, 0.0), 0.1);
        assert!(f.ask.is_some());
        f.look_only = true;
        f.plan();
        assert!(f.ask.is_none());
        f.look_only = false;
        f.plan();
        assert!(f.ask.is_some());
    }

    /// Loosening all screws moves focus; it is found again and the work goes on.
    #[test]
    fn backing_out_finds_focus_again() {
        use crate::rig::{Kind, SIM};
        use crate::star_sim::World;
        use std::sync::{Arc, Mutex};
        let mut w = World::new(11);
        (w.ra, w.dec) = w.target;
        w.focuser = (w.best_focus + 50.0 / w.px_per_step) as i32;
        let world = Arc::new(Mutex::new(w));
        let all: Vec<_> = Kind::ALL.iter().map(|k| (*k, SIM.to_string(), "Simulator".to_string())).collect();
        let mut e = Engine::start(&all, Learned::default(), 1624.0, world.clone(), false, || {});
        e.live.store(false, std::sync::atomic::Ordering::Relaxed);
        while Kind::ALL.iter().skip(1).any(|k| e.state(*k).is_none()) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let mut f = at((6.0, 0.0), 0.1);
        f.s.one_side = true;
        f.set_focus(&e, Some(12_350.0));
        f.backing = Some(0);
        for _ in 0..2 {
            for i in 0..3 {
                world.lock().unwrap().turn(Mirror::Primary, i, 3, -ROOM_TURN);
            }
            f.backed_out();
        }
        f.back_out_done(&mut e, true);
        let t = std::time::Instant::now();
        while f.busy() {
            f.tick(&mut e);
            assert!(t.elapsed().as_secs() < 60, "too slow");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(f.error, None);
        assert!(f.now.is_some());
        let (p0, best) = (e.learned.lock().unwrap().best_focus.unwrap().pos, world.lock().unwrap().best_focus);
        assert!((best - 12_350.0).abs() > 300.0 && (p0 - best).abs() < 150.0, "focus {p0}, really {best}");
    }

    #[test]
    fn a_reading_from_before_a_turn_is_no_pass() {
        let mut f = at((2.0, 0.0), 0.1);
        let r = f.now.unwrap().1;
        (f.s.centre, f.s.corners) = (Some(r), Some(r));
        assert!(f.all_good());
        // the primary leaves the corners alone, the secondary moves both
        f.outdate(Mirror::Primary);
        assert_eq!(f.s.old, [true, false]);
        assert!(!f.good(0) && f.good(1) && !f.all_good());
        f.outdate(Mirror::Secondary);
        assert_eq!(f.s.old, [true, true]);
        // a turn that was made but never measured is still logged
        f.fine_tune();
        f.turned = Some((f.ask.take().unwrap(), Some(r.v)));
        f.skip(true);
        assert!(f.s.log.len() == 1 && f.s.log[0].after.is_none());
    }

    #[test]
    fn a_star_test_can_be_fine_tuned() {
        let mut log = Vec::new();
        let r = super::selftest(11, 0.0, false, true, true, &mut |s| log.push(s));
        assert!(r.is_ok(), "{r:?}\n{}", log.join("\n"));
    }
}
