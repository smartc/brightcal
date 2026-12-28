//! Star test, the doing part: one background thread that owns the camera and
//! steers the focuser, filter wheel and mount. The wizard asks for one job at
//! a time (find the star, defocus, measure...) and gets one answer. Between
//! jobs the thread keeps a live picture going.

use crate::guided::V2;
use crate::rig::{self, CamInfo, Cmd, Device, Kind, Roi, StarCam, State, STOPPED};
use crate::star::{self, Donut, Field, Raw, SkyMap, Stack};
use crate::star_sim::Shared;
use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Star radius (px on the sensor) aimed for at the centre and for the corners.
pub const CENTRE_R: f32 = 50.0;
pub const CORNER_R: f32 = 32.0;
/// A star that is already a ring of about this size (radius, px) is used as
/// it is: readings are put on one scale, so the exact size doesn't matter.
pub const RING_OK: std::ops::RangeInclusive<f32> = 30.0..=140.0;
/// How far (share of the frame's height) the star may sit from the middle.
const CENTRED: f32 = 0.05;

/// Frames averaged in the live picture.
const LIVE_FRAMES: u32 = 8;
const NO_RING: &str = "The star could not be read as a clean ring here. Overexposed or too faint, or clouds? Check the exposure and gain, then try again.";
const NOT_FOLLOWING: &str = "The star's size did not follow the focuser. Is it the right focuser, and does the drawtube move?";

/// The devices as chosen: (kind, id, name).
pub type Choice = (Kind, String, String);

#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    /// Look at the whole frame for the brightest star.
    Find,
    /// Point the mount at J2000 coordinates, then find the star.
    GoTo { ra: f64, dec: f64 },
    /// Learn how the mount moves the picture, then centre the star.
    Centre,
    /// Move the mount by hand-control steps (arcsec).
    Nudge(f64, f64),
    /// Is the star a ring already? The focuser is not touched.
    Look,
    /// Make the star a ring of about this radius (px).
    Defocus(f32),
    /// Go to the focus position.
    Focus,
    /// Work out where focus is, now (the star must be a ring).
    LearnFocus,
    /// Move the focuser by some steps.
    Step(i32),
    /// Move the focuser to a position.
    MoveTo(i32),
    Filter(usize),
    /// Re-centre the star and read the shadow offset.
    Measure,
    /// Same, on the other side of focus, then come back.
    OtherSide,
    /// Read the stretch of stars all over the frame.
    Corners,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Done,
    Reading(Reading),
    Corners(Field),
    /// Radius (px) of the ring the star makes, if it is one.
    Ring(Option<f32>),
    /// The other side of focus is out of the focuser's reach: the position
    /// needed, and the end of travel (from 0).
    NoRoom { need: i32, max: i32 },
}

/// A settled reading of the centre star.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Reading {
    /// Shadow offset, percent of a star `CENTRE_R` px in radius.
    pub v: V2,
    /// How sure it is (percent).
    pub err: f32,
    /// Stretch of the averaged star (percent of a standard star).
    #[serde(default)]
    pub stretch: V2,
}

#[derive(Clone)]
pub struct Tile {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
    /// Stretch of this star in percent, if one was found in this part.
    pub stretch: Option<f32>,
}

/// The picture on screen.
#[derive(Clone)]
pub enum Picture {
    /// Part (or all) of the frame. Star positions are in picture pixels.
    View { w: usize, h: usize, rgb: Vec<u8>, star: Option<Donut> },
    /// The best star in each ninth of the frame, row by row.
    Mosaic(Vec<Tile>),
}

/// What the wizard can see of the engine.
#[derive(Default)]
pub struct Shown {
    pub cam: Option<Result<CamInfo, String>>,
    pub picture: Option<(u64, Picture)>,
    /// The star's place in the whole frame, 0..1.
    pub place: Option<V2>,
    /// Shadow offset in the latest single frame (normalised percent).
    pub live: Option<V2>,
    pub live_r: Option<f32>,
    pub exposure: f64,
    /// What the running job is doing right now.
    pub doing: String,
    pub answers: VecDeque<(u64, Result<Answer, String>)>,
    /// Why the gain could not be changed.
    pub gain_error: Option<String>,
    /// The star is too bright for this exposure and gain.
    pub clipped: bool,
    /// Frames in the averaged picture.
    pub averaged: u32,
}

/// Where the star is sharp. Focus does not wander during a star test, so this
/// is found (or set by the person) once and then only used.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Focus {
    /// Focuser position.
    pub pos: f32,
    /// Growth of the star's radius per focuser step, on either side (px).
    pub px: Option<f32>,
    /// Set by the person. The app never changes it.
    pub by_hand: bool,
}

/// Remembered between sessions, as long as nothing was turned.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Learned {
    pub sky: Option<SkyMap>,
    /// Camera angle the map belongs to.
    pub angle: Option<f64>,
    /// (Earlier builds saved a `focus` that could not be trusted.)
    pub best_focus: Option<Focus>,
}

pub struct Engine {
    pub shown: Arc<Mutex<Shown>>,
    pub devices: Vec<(Kind, Arc<Device>)>,
    pub learned: Arc<Mutex<Learned>>,
    cancel: Arc<AtomicBool>,
    /// Live picture on or off.
    pub live: Arc<AtomicBool>,
    /// Exposure chosen by hand (s); None = the app decides.
    pub exposure: Arc<Mutex<Option<f64>>>,
    /// Gain asked for by hand. Taken with the next frame, also during a job.
    pub gain: Arc<Mutex<Option<i32>>>,
    tx: Option<Sender<(u64, Job)>>,
    next: u64,
    done: Mutex<Receiver<()>>,
}

impl Engine {
    pub fn start(choices: &[Choice], learned: Learned, focal_mm: f32, world: Shared, real_time: bool, wake: impl Fn() + Send + 'static) -> Engine {
        let shown = Arc::new(Mutex::new(Shown::default()));
        let learned = Arc::new(Mutex::new(learned));
        let cancel = Arc::new(AtomicBool::new(false));
        let live = Arc::new(AtomicBool::new(true));
        let exposure = Arc::new(Mutex::new(None));
        let by_hand = exposure.clone();
        let gain = Arc::new(Mutex::new(None));
        let gain_wish = gain.clone();
        let devices: Vec<(Kind, Arc<Device>)> = choices
            .iter()
            .filter(|c| c.0 != Kind::Camera && !c.1.is_empty())
            .map(|(k, id, name)| (*k, Arc::new(rig::open(*k, id, name, &world))))
            .collect();
        let cam = choices.iter().find(|c| c.0 == Kind::Camera && !c.1.is_empty()).cloned();
        let (tx, rx) = channel();
        let (dtx, done) = channel();
        let (devs, shown2, learned2, cancel2) = (devices.clone(), shown.clone(), learned.clone(), cancel.clone());
        let lv = live.clone();
        std::thread::Builder::new()
            .name("star".into())
            .spawn(move || {
        let mut w = Worker {
            cam: None,
            info: CamInfo::default(),
            devices: devs,
            shown: shown2,
            learned: learned2,
            cancel: cancel2,
            star: None,
            light: None,
            size: CENTRE_R,
            exp: 1.0,
            by_hand,
            gain_wish,
            hand: None,
            changes: 0,
            side: 1.0,
            own_exposure: false,
            stack: Stack::default(),
            fresh: Cell::new(true),
            seated: Cell::new(false),
            seq: 0,
            focal_mm,
            settle: if real_time { 1.0 } else { 0.0 },
            wake: Box::new(wake),
        };
                #[cfg(windows)]
                crate::ascom::win::com_init();
                let r = match &cam {
                    Some((_, id, name)) => rig::open_camera(id, name, &world, real_time),
                    None => Err("Choose a camera.".into()),
                };
                match r {
                    Ok(c) => {
                        w.info = c.info();
                        w.shown.lock().unwrap().cam = Some(Ok(c.info()));
                        w.cam = Some(c);
                    }
                    Err(e) => {
                        crate::log::log(&format!("star camera: {e}"));
                        w.shown.lock().unwrap().cam = Some(Err(e));
                    }
                }
                (w.wake)();
                w.run(rx, &lv);
                drop(w);
                let _ = dtx.send(());
            })
            .expect("spawn star engine");
        Engine { shown, devices, learned, cancel, live, exposure, gain, tx: Some(tx), next: 0, done: Mutex::new(done) }
    }

    pub fn device(&self, k: Kind) -> Option<&Arc<Device>> {
        self.devices.iter().find(|d| d.0 == k).map(|d| &d.1)
    }
    pub fn state(&self, k: Kind) -> Option<State> {
        self.device(k)?.state()
    }

    /// Queue a job; its answer carries the returned number.
    pub fn ask(&mut self, j: Job) -> u64 {
        self.cancel.store(false, Ordering::Relaxed);
        self.next += 1;
        crate::log::log(&format!("star: job {} {j:?}", self.next));
        if let Some(tx) = &self.tx {
            let _ = tx.send((self.next, j));
        }
        self.next
    }

    /// Stop whatever is moving or exposing.
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn answer(&self, id: u64) -> Option<Result<Answer, String>> {
        let mut s = self.shown.lock().unwrap();
        let i = s.answers.iter().position(|a| a.0 == id)?;
        s.answers.remove(i).map(|a| a.1)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
        self.tx = None;
        let _ = self.done.lock().unwrap().recv_timeout(Duration::from_secs(8));
    }
}

/// A star followed on the sensor (unbinned pixels).
#[derive(Clone, Copy, Debug)]
struct Star {
    x: f32,
    y: f32,
    r: f32,
}

struct Worker {
    cam: Option<Box<dyn StarCam>>,
    info: CamInfo,
    devices: Vec<(Kind, Arc<Device>)>,
    shown: Arc<Mutex<Shown>>,
    learned: Arc<Mutex<Learned>>,
    cancel: Arc<AtomicBool>,
    star: Option<Star>,
    /// Light of the star followed, per second of exposure.
    light: Option<f32>,
    /// Star radius (px) kept for the centre star.
    size: f32,
    exp: f64,
    by_hand: Arc<Mutex<Option<f64>>>,
    gain_wish: Arc<Mutex<Option<i32>>>,
    /// The exposure by hand as last seen, and how often it or the gain changed.
    hand: Option<f64>,
    changes: u32,
    /// Side of focus the star was last kept on (+1 = higher positions).
    side: f32,
    /// Defocusing: the star's brightness changes, so the app sets the exposure
    /// (unless the person changes it meanwhile).
    own_exposure: bool,
    /// Running average for the live picture.
    stack: Stack,
    /// Something moved: start the average again.
    fresh: Cell<bool>,
    /// The focuser's last move was upwards, so its slack is taken up.
    seated: Cell<bool>,
    seq: u64,
    focal_mm: f32,
    /// Seconds to let things settle after a move.
    settle: f64,
    wake: Box<dyn Fn() + Send>,
}

type Res<T> = Result<T, String>;

impl Worker {
    fn run(&mut self, rx: Receiver<(u64, Job)>, live: &AtomicBool) {
        let mut errors = 0;
        loop {
            self.apply_settings();
            let can_live = self.cam.is_some() && live.load(Ordering::Relaxed) && errors < 5;
            let next = if can_live {
                match rx.try_recv() {
                    Ok(j) => Some(j),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => return,
                }
            } else {
                match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(j) => Some(j),
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            };
            match next {
                Some((id, job)) => {
                    errors = 0;
                    let r = if self.cam.is_none() { Err("The camera is not connected.".into()) } else { self.job(&job) };
                    crate::log::log(&format!("star: job {id} -> {r:?}"));
                    let mut s = self.shown.lock().unwrap();
                    s.doing.clear();
                    s.answers.push_back((id, r));
                    while s.answers.len() > 20 {
                        s.answers.pop_front();
                    }
                    drop(s);
                    (self.wake)();
                }
                None => {
                    // The live picture. An error here is not news: the next
                    // job reports it properly.
                    let r = match self.star {
                        Some(_) => self.crop_frame().map(|_| ()),
                        None => self.whole(self.exp.min(2.0), 2).map(|raw| self.show_whole(&raw)),
                    };
                    match r {
                        Ok(()) => errors = 0,
                        Err(e) => {
                            errors += 1;
                            if e != STOPPED {
                                crate::log::log(&format!("star: live picture: {e}"));
                            }
                            std::thread::sleep(Duration::from_millis(150));
                        }
                    }
                }
            }
        }
    }

    fn doing(&self, t: impl Into<String>) {
        let t = t.into();
        self.shown.lock().unwrap().doing = t;
        (self.wake)();
    }

    fn job(&mut self, j: &Job) -> Res<Answer> {
        self.fresh.set(true);
        self.own_exposure = matches!(j, Job::Defocus(_));
        let r = self.do_job(j);
        self.own_exposure = false;
        r
    }

    fn do_job(&mut self, j: &Job) -> Res<Answer> {
        match j {
            Job::Find => {
                self.doing("Looking for the star");
                self.find()?;
            }
            Job::GoTo { ra, dec } => {
                self.doing("Moving the mount to the star");
                let m = self.mount()?;
                let Some(State::Mount(s)) = m.state() else { return Err("The mount is not answering.".into()) };
                let (r, d) = if s.of_date { star::precess(*ra, *dec, years_since_2000()) } else { (*ra, *dec) };
                m.go(Cmd::Slew(r, d), Duration::from_secs(240), &self.cancel)?;
                self.rest(3.0)?;
                self.star = None;
                self.doing("Looking for the star");
                self.find()?;
            }
            Job::Nudge(e, n) => {
                self.doing("Moving the mount");
                self.mount()?.go(Cmd::Offset(*e, *n), Duration::from_secs(60), &self.cancel)?;
                self.rest(1.0)?;
                let had = self.star.take();
                if self.find().is_err() {
                    self.star = None;
                } else if let (Some(h), Some(s)) = (had, &mut self.star) {
                    s.r = s.r.max(h.r * 0.5);
                }
            }
            Job::Centre => {
                self.need_star()?;
                self.centre()?;
            }
            Job::Defocus(r) => {
                self.need_star()?;
                self.size = *r;
                if self.focus().is_some() {
                    self.defocus_from_known(*r)?;
                } else {
                    let k = self.defocus(*r)?;
                    // On the way here sizes may have been alike, or on two
                    // sides of focus: work the focus position out properly.
                    if let Err(e) = self.learn_focus(k) {
                        self.cancel_check()?;
                        crate::log::log(&format!("star: focus position left open: {e}"));
                    }
                }
            }
            Job::LearnFocus => {
                self.need_star()?;
                self.learn_focus(None)?;
            }
            Job::Look => return self.look().map(Answer::Ring),
            Job::Focus => {
                let Some(f) = self.focus() else { return Err("The focus position is not known yet.".into()) };
                self.doing("Going to focus");
                self.go_by_hand(f.pos.round() as i32)?;
            }
            Job::Step(n) => {
                self.doing("Moving the focuser");
                let p = self.focuser_pos()?.0 + n;
                self.in_travel(p)?;
                self.go_by_hand(p)?;
            }
            Job::MoveTo(p) => {
                self.doing(format!("Moving the focuser to {p}"));
                self.go_by_hand(*p)?;
            }
            Job::Filter(i) => {
                self.doing("Changing the filter");
                let d = self.dev(Kind::FilterWheel).ok_or("No filter wheel is connected.")?;
                d.go(Cmd::Filter(*i), Duration::from_secs(60), &self.cancel)?;
            }
            Job::Measure => return self.measure().map(Answer::Reading),
            Job::OtherSide => {
                let (p0, k) = self.known_focus()?;
                let (here, max, _) = self.focuser_pos()?;
                let there = (2.0 * p0 - here as f32).round() as i32;
                // a little spare: the star's size is trimmed over there
                let spare = ((there - here).abs() as f32 * 0.03) as i32;
                if there - spare < 0 || there + spare > max {
                    crate::log::log(&format!("star: focus {p0:.0}, now at {here}: no room for {there} (0 to {max})"));
                    return Ok(Answer::NoRoom { need: there, max });
                }
                self.doing("Going to the other side of focus");
                self.focus_to(there)?;
                let r = self.measure();
                // always come back, also when the reading failed
                self.doing("Coming back");
                self.cancel_check()?;
                self.focus_to(here)?;
                self.side = (here as f32 - p0).signum();
                if let Some(s) = &mut self.star {
                    s.r = (here as f32 - p0).abs() * k;
                }
                return r.map(Answer::Reading);
            }
            Job::Corners => return self.corners().map(Answer::Corners),
        }
        Ok(Answer::Done)
    }

    // -- devices ----------------------------------------------------------
    fn dev(&self, k: Kind) -> Option<Arc<Device>> {
        self.devices.iter().find(|d| d.0 == k).map(|d| d.1.clone())
    }
    fn mount(&self) -> Res<Arc<Device>> {
        self.dev(Kind::Mount).ok_or_else(|| "No mount is connected.".into())
    }
    fn has_mount(&self) -> bool {
        matches!(self.dev(Kind::Mount).and_then(|d| d.state()), Some(State::Mount(m)) if m.can_slew && !m.parked)
    }
    fn angle(&self) -> Option<f64> {
        match self.dev(Kind::Rotator)?.state() {
            Some(State::Rotator { angle, .. }) => Some(angle),
            _ => None,
        }
    }
    fn focuser_pos(&self) -> Res<(i32, i32, Option<f64>)> {
        match self.dev(Kind::Focuser).and_then(|d| d.state()) {
            Some(State::Focuser { pos, max, step_um, .. }) => Ok((pos, max, step_um)),
            _ => Err("The focuser is not connected.".into()),
        }
    }
    /// Go to a position and always arrive moving up. Gears have some play: a
    /// position reached from the other direction is another place.
    fn focus_to(&self, p: i32) -> Res<()> {
        self.in_travel(p)?;
        let (pos, _, step_um) = self.focuser_pos()?;
        let run_up = step_um.map(|u| 600.0 / u).unwrap_or(200.0).clamp(20.0, 2000.0) as i32;
        if p < pos || (!self.seated.get() && p - pos < run_up) {
            self.seated.set(false);
            self.move_to((p - run_up).max(0))?;
        }
        self.move_to(p)?;
        self.seated.set(true);
        Ok(())
    }
    fn in_travel(&self, p: i32) -> Res<()> {
        let (_, max, _) = self.focuser_pos()?;
        if p < 0 || p > max {
            return Err(format!("The focuser has run out of travel: it would have to go to {p}, but it can only go from 0 to {max}."));
        }
        Ok(())
    }
    fn move_to(&self, p: i32) -> Res<()> {
        self.in_travel(p)?;
        self.fresh.set(true);
        self.dev(Kind::Focuser).unwrap().go(Cmd::Move(p), Duration::from_secs(180), &self.cancel)?;
        self.rest(0.5)
    }
    fn focus(&self) -> Option<Focus> {
        self.learned.lock().unwrap().best_focus
    }
    fn set_focus(&self, f: Option<Focus>) {
        self.learned.lock().unwrap().best_focus = f;
    }
    /// A move the person asked for. The next picture shows what it did.
    fn go_by_hand(&mut self, p: i32) -> Res<()> {
        self.focus_to(p)?;
        let r = self.focus().and_then(|f| Some((p as f32 - f.pos).abs() * f.px?));
        if let (Some(s), Some(r)) = (&mut self.star, r) {
            s.r = r.max(4.0);
        }
        if self.star.is_some() {
            // a sharp star is far brighter than a ring
            let _ = self.expose();
            self.cancel_check()?;
        }
        Ok(())
    }
    fn cancel_check(&self) -> Res<()> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(STOPPED.into());
        }
        Ok(())
    }
    fn rest(&self, s: f64) -> Res<()> {
        let end = std::time::Instant::now() + Duration::from_secs_f64(s * self.settle);
        while std::time::Instant::now() < end {
            self.cancel_check()?;
            std::thread::sleep(Duration::from_millis(40));
        }
        self.cancel_check()
    }

    // -- pictures ---------------------------------------------------------
    fn whole(&mut self, exp: f64, bin: usize) -> Res<Raw> {
        self.shoot(None, bin, exp)
    }
    /// Take over an exposure or gain the person has just chosen. Called before
    /// every frame, so that it also works in the middle of a job.
    fn apply_settings(&mut self) {
        let hand = *self.by_hand.lock().unwrap();
        if hand != self.hand {
            self.hand = hand;
            self.changes += 1;
            self.own_exposure = false;
            self.fresh.set(true);
        }
        let Some(g) = self.gain_wish.lock().unwrap().take() else { return };
        let Some(c) = self.cam.as_mut() else { return };
        let r = c.set_gain(g);
        self.info = c.info();
        // the same star now looks brighter or fainter
        self.light = None;
        self.changes += 1;
        self.fresh.set(true);
        crate::log::log(&format!("star: gain {g}: {r:?}"));
        let mut s = self.shown.lock().unwrap();
        s.cam = Some(Ok(self.info.clone()));
        s.gain_error = r.err();
    }

    fn shoot(&mut self, roi: Option<Roi>, bin: usize, exp: f64) -> Res<Raw> {
        let c = self.cam.as_mut().ok_or("The camera is not connected.")?;
        let r = c.shoot(roi, bin, exp, &self.cancel);
        // the first pictures may have corrected what the driver said
        let info = c.info();
        if info != self.info {
            self.info = info.clone();
            self.shown.lock().unwrap().cam = Some(Ok(info));
        }
        r
    }

    fn publish(&mut self, p: Picture) {
        self.seq += 1;
        let place = self.star.map(|s| (s.x / self.info.w.max(1) as f32, s.y / self.info.h.max(1) as f32));
        let mut s = self.shown.lock().unwrap();
        s.picture = Some((self.seq, p));
        s.place = place;
        s.exposure = self.exp;
        drop(s);
        (self.wake)();
    }

    fn show_whole(&mut self, raw: &Raw) {
        let k = raw.w.div_ceil(1600).max(1);
        let (w, h, rgb) = star::stretch(raw, 0, 0, raw.w, raw.h, k);
        self.shown.lock().unwrap().live = None;
        self.publish(Picture::View { w, h, rgb, star: None });
    }

    /// Frame pixel to sensor pixel.
    fn to_sensor(raw: &Raw, x: f32, y: f32) -> V2 {
        let b = raw.bin as f32;
        ((raw.x0 as f32 + x + 0.5) * b - 0.5, (raw.y0 as f32 + y + 0.5) * b - 0.5)
    }

    fn need_star(&mut self) -> Res<()> {
        if self.star.is_none() {
            self.doing("Looking for the star");
            self.find()?;
        }
        Ok(())
    }

    /// The brightest star in the whole frame.
    fn find(&mut self) -> Res<()> {
        let guess = self.star.map(|s| s.r).unwrap_or(5.0);
        let mut exp = 1.0;
        for _ in 0..3 {
            let raw = self.whole(exp, 2)?;
            self.show_whole(&raw);
            let b = raw.bin as f32;
            let mut best: Option<star::Blob> = None;
            // unknown defocus: look for small, medium and big stars
            for r in [guess, 5.0, 25.0, 60.0, 120.0] {
                for c in star::find_stars(&raw, r / b, 3) {
                    let c = star::tighten(&raw, c);
                    if best.map(|o| c.flux > 1.15 * o.flux).unwrap_or(true) && c.r * b < 0.25 * self.info.h as f32 {
                        best = Some(c);
                    }
                }
            }
            if let Some(c) = best {
                let (x, y) = Self::to_sensor(&raw, c.x, c.y);
                self.star = Some(Star { x, y, r: c.r * b });
                return Ok(());
            }
            exp *= 3.0;
        }
        self.star = None;
        Err("No star found in the picture. Point the mount at a bright star, or use the arrows to look around.".into())
    }

    fn roi(&self, s: Star) -> Roi {
        let half = (s.r * 4.5).clamp(160.0, 640.0);
        let lim = |c: f32, max: usize| {
            let size = ((2.0 * half) as usize / 16 * 16).min(max / 16 * 16);
            let start = (c - half).clamp(0.0, (max - size) as f32) as usize / 16 * 16;
            (start, size)
        };
        let ((x, w), (y, h)) = (lim(s.x, self.info.w), lim(s.y, self.info.h));
        (x, y, w, h)
    }

    /// One frame cropped around the star, following it. Shows the picture.
    fn crop_frame(&mut self) -> Res<(Raw, Option<Donut>)> {
        let mut looked = false;
        let mut recut = 0;
        loop {
            let s = self.star.ok_or("No star is selected.")?;
            let roi = self.roi(s);
            self.apply_settings();
            if let (Some(e), false) = (self.hand, self.own_exposure) {
                self.exp = e.clamp(self.info.exp_min, self.info.exp_max);
            }
            let exp = self.exp;
            let raw = self.shoot(Some(roi), 1, exp)?;
            let b = raw.bin as f32;
            let found = star::find_stars(&raw, (s.r / b).max(2.0), 4).into_iter().next().map(|f| star::tighten(&raw, f));
            // A much fainter star is another one: the right one has left this
            // part of the frame. After a look at the whole frame the
            // brightest counts, whatever clouds have done to it.
            let light = |f: &star::Blob| f.flux / exp.max(1e-3) as f32;
            let found = found.filter(|f| looked || self.light.map(|l| light(f) > 0.4 * l).unwrap_or(true));
            let Some(f) = found else {
                if looked {
                    return Err("The star was lost. A cloud, or it left the frame?".into());
                }
                looked = true;
                self.find()?;
                continue;
            };
            self.light = Some(light(&f));
            let d = star::measure(&raw, f.x, f.y, f.r);
            let (x, y, r) = d.map(|d| (d.x, d.y, d.r)).unwrap_or((f.x, f.y, f.r));
            let (sx, sy) = Self::to_sensor(&raw, x, y);
            // Cut off by the edge of this part of the frame (not of the
            // sensor): its place is not right yet, so look again around it.
            let m = 1.15 * r;
            let cut = (x < m && raw.x0 > 0) || (y < m && raw.y0 > 0) || (x + m > raw.w as f32 && raw.x0 + raw.w + 16 < raw.full_w) || (y + m > raw.h as f32 && raw.y0 + raw.h + 16 < raw.full_h);
            if cut && recut < 3 {
                recut += 1;
                self.star = Some(Star { x: sx, y: sy, r: s.r });
                continue;
            }
            if self.fresh.replace(false) {
                self.stack = Stack::default();
            }
            // while focus is being changed every frame stands alone
            let keep = if self.own_exposure { 1 } else { LIVE_FRAMES };
            self.stack.add(&raw, x, y, r, keep);
            let mean = self.stack.measure(&raw, r);
            self.star = Some(Star { x: sx, y: sy, r: mean.or(d).map(|d| d.r).unwrap_or(r) * b });
            self.show_star(&raw, &self.stack.clone(), mean, r);
            return Ok((raw, d));
        }
    }

    /// Put an averaged star on screen, with what was fitted to it.
    fn show_star(&mut self, raw: &Raw, stack: &Stack, d: Option<Donut>, r: f32) {
        let b = raw.bin as f32;
        let pic = stack.picture(raw);
        let k = pic.w.div_ceil(1300).max(1);
        let (w, h, rgb) = star::stretch(&pic, 0, 0, pic.w, pic.h, k);
        {
            let mut s = self.shown.lock().unwrap();
            s.live = d.map(|d| norm(&d, b));
            s.live_r = Some(d.map(|d| d.r).unwrap_or(r) * b);
            s.clipped = d.map(|d| d.clipped).unwrap_or(false);
            s.averaged = stack.frames.min(LIVE_FRAMES);
        }
        let kf = k as f32;
        let on = d.map(|d| Donut { x: d.x / kf, y: d.y / kf, r: d.r / kf, hx: d.hx / kf, hy: d.hy / kf, hr: d.hr / kf, ..d });
        self.publish(Picture::View { w, h, rgb, star: on });
    }

    /// Set the exposure from the star's own brightness.
    fn expose(&mut self) -> Res<(Raw, Option<Donut>)> {
        for i in 0..6 {
            let (raw, d) = self.crop_frame()?;
            if self.hand.is_some() && !self.own_exposure {
                return Ok((raw, d));
            }
            let (bg, _) = star::background(&raw.data);
            let (peak, clipped) = match &d {
                Some(d) => (d.peak, d.clipped),
                None => {
                    let top = raw.data.iter().copied().max().unwrap_or(0);
                    (top as f32, top as f32 >= raw.max as f32 * 0.97)
                }
            };
            let next = star::next_exposure(self.exp, peak, bg, raw.max as f32, clipped, 0.2_f64.max(self.info.exp_min), 4.0_f64.min(self.info.exp_max));
            if (next - self.exp).abs() < 1e-6 || i == 5 {
                return Ok((raw, d));
            }
            self.exp = next;
        }
        unreachable!()
    }

    // -- mount ------------------------------------------------------------
    fn off_centre(&self) -> V2 {
        let s = self.star.map(|s| (s.x, s.y)).unwrap_or((0.0, 0.0));
        (self.info.w as f32 / 2.0 - s.0, self.info.h as f32 / 2.0 - s.1)
    }

    fn sky(&mut self) -> Res<SkyMap> {
        let now = self.angle();
        {
            let l = self.learned.lock().unwrap();
            let same = match (l.angle, now) {
                (Some(a), Some(b)) => ((a - b + 540.0).rem_euclid(360.0) - 180.0).abs() < 1.0,
                (None, None) => true,
                _ => false,
            };
            if let (Some(m), true) = (l.sky, same) {
                return Ok(m);
            }
        }
        self.doing("Learning how the mount moves the picture");
        let scale = if self.info.px_um > 0.0 && self.focal_mm > 50.0 { 206.265 * self.info.px_um / self.focal_mm as f64 } else { 0.6 };
        // about a twelfth of the frame: easy to see, never out of it
        let step = (scale * self.info.h as f64 / 12.0).clamp(20.0, 900.0);
        // move towards the middle first if the star is near an edge
        let m = self.mount()?;
        let go = |w: &mut Self, e: f64, n: f64| -> Res<V2> {
            m.go(Cmd::Offset(e, n), Duration::from_secs(60), &w.cancel)?;
            w.rest(1.5)?;
            // the move is bigger than the part of the frame being watched
            w.find()?;
            w.crop_frame()?;
            let s = w.star.unwrap();
            Ok((s.x, s.y))
        };
        // the first move takes up any slack in the gears
        let p0 = go(self, step * 0.25, step * 0.25)?;
        let p1 = go(self, step, 0.0)?;
        let p2 = go(self, 0.0, step)?;
        let map = SkyMap::learn((p1.0 - p0.0, p1.1 - p0.1), step as f32, (p2.0 - p1.0, p2.1 - p1.1), step as f32)?;
        crate::log::log(&format!("star: sky map {map:?}, {:.3} arcsec/px", 1.0 / star::mag(map.north)));
        let mut l = self.learned.lock().unwrap();
        l.sky = Some(map);
        l.angle = now;
        Ok(map)
    }

    fn centre(&mut self) -> Res<()> {
        let tol = CENTRED * self.info.h as f32;
        let mut relearned = false;
        for _ in 0..7 {
            let d = self.off_centre();
            if star::mag(d) <= tol {
                return Ok(());
            }
            let map = self.sky()?;
            self.doing("Centring the star");
            let d = self.off_centre();
            if star::mag(d) <= tol {
                return Ok(());
            }
            let (e, n) = map.move_for(d);
            if star::mag((e, n)) > 5400.0 {
                return Err("The star is too far away to centre automatically.".into());
            }
            self.mount()?.go(Cmd::Offset(e as f64, n as f64), Duration::from_secs(60), &self.cancel)?;
            self.rest(1.5)?;
            let before = star::mag(d);
            if let Some(s) = &mut self.star {
                (s.x, s.y) = (s.x + d.0, s.y + d.1);
            }
            self.crop_frame()?;
            if star::mag(self.off_centre()) > 0.9 * before {
                // going the wrong way: the camera was turned since
                if relearned {
                    return Err("The mount's moves don't bring the star to the middle. Centre it by hand.".into());
                }
                relearned = true;
                self.learned.lock().unwrap().sky = None;
            }
        }
        Err("The star would not stay in the middle. Is the mount tracking?".into())
    }

    // -- focus ------------------------------------------------------------
    /// Focus is known: go straight to where the star has the right size.
    fn defocus_from_known(&mut self, target: f32) -> Res<()> {
        self.doing("Defocusing the star");
        let f = self.focus().ok_or("The focus position is not known yet.")?;
        let (_, max, step_um) = self.focuser_pos()?;
        let side = self.side_of(f);
        let at = |d: f32, side: f32| (f.pos + side * d).round() as i32;
        let fits = |d: f32, side: f32| (0..=max).contains(&at(d, side));
        let px = match f.px {
            Some(k) => k,
            None => {
                // How fast does the star grow? One ring at a known distance
                // from focus says it.
                let mut d = step_um.map(|u| 400.0 / u as f32).unwrap_or(120.0).clamp(20.0, 1500.0);
                let far = step_um.map(|u| 12_000.0 / u as f32).unwrap_or(4000.0);
                loop {
                    let side = if fits(d, side) { side } else { -side };
                    if d > far || !fits(d, side) {
                        return Err(NOT_FOLLOWING.into());
                    }
                    self.focus_to(at(d, side))?;
                    let (raw, ring) = self.expose()?;
                    if let Some(r) = ring.map(|x| x.r * raw.bin as f32).filter(|r| *r > 15.0) {
                        break r / d;
                    }
                    d *= 1.6;
                }
            }
        };
        let mut k = px;
        for _ in 0..2 {
            let d = target / k;
            let side = if fits(d, side) { side } else { -side };
            self.focus_to(at(d, side)).map_err(|e| format!("{e} That is where the star would be big enough, with focus at {:.0}.", f.pos))?;
            self.side = side;
            if let Some(s) = &mut self.star {
                s.r = target;
            }
            let r = self.ring_size(3)?.ok_or(NO_RING)?;
            if !(0.4..=2.5).contains(&(r / target)) {
                return Err(self.focus_is_wrong(f));
            }
            // the same distance, a slightly different size: only the growth
            // per step is corrected, never the focus position
            k = r / d;
            self.set_focus(Some(Focus { px: Some(k), ..f }));
            if (r - target).abs() < 0.12 * target {
                break;
            }
        }
        Ok(())
    }

    /// Which side of focus the star is on. Too close to tell: as before.
    fn side_of(&self, f: Focus) -> f32 {
        let d = self.focuser_pos().map(|p| p.0 as f32 - f.pos).unwrap_or(0.0);
        let clear = match f.px {
            Some(k) => d.abs() * k > 8.0,
            None => d != 0.0,
        };
        if clear { d.signum() } else { self.side }
    }

    /// The star did not do what the focus position says. A measured position
    /// is dropped, one set by the person is left for them to correct.
    fn focus_is_wrong(&self, f: Focus) -> String {
        crate::log::log(&format!("star: the star does not fit {f:?}"));
        if f.by_hand {
            return format!("The star's size does not fit the focus position you set ({:.0}). Check it under Advanced, Focuser.", f.pos);
        }
        self.set_focus(None);
        format!("The star's size did not fit the focus position measured earlier ({:.0}), so it was dropped. Try again to measure it afresh, or set it yourself under Advanced, Focuser.", f.pos)
    }

    /// Focus position and px per step. Measured only if nobody knows it yet.
    fn known_focus(&mut self) -> Res<(f32, f32)> {
        let Some(f) = self.focus() else { return self.learn_focus(None) };
        if let Some(k) = f.px {
            return Ok((f.pos, k));
        }
        // the ring here gives the rest, without any move
        let d = (self.focuser_pos()?.0 as f32 - f.pos).abs();
        let r = self.ring_size(5)?.ok_or(NO_RING)?;
        let k = r / d;
        if d < 5.0 || r < 12.0 {
            return Err(self.focus_is_wrong(f));
        }
        self.set_focus(Some(Focus { px: Some(k), ..f }));
        Ok((f.pos, k))
    }

    /// Focus is not known: step outwards until the star is a ring of about
    /// this size. Returns px per step (+ = grows upwards) if it became clear.
    fn defocus(&mut self, target: f32) -> Res<Option<f32>> {
        self.doing("Defocusing the star");
        let (start, max, step_um) = self.focuser_pos()?;
        // never wander off further than about 12 mm
        let reach = step_um.map(|u| (12_000.0 / u) as i32).unwrap_or(4000).clamp(500, max.max(500));
        let mut dir = 1;
        // steps for a first look: about 0.4 mm
        let mut hop = step_um.map(|u| 400.0 / u).unwrap_or(120.0).clamp(20.0, 1500.0);
        let mut last: Option<(f32, f32)> = None;
        let mut found: Option<(f32, f32)> = None;
        let mut r_start = None;
        let mut too_big = 0;
        self.focus_to(start)?;
        for _ in 0..22 {
            let (pos, ..) = self.focuser_pos()?;
            let (_, d) = self.expose()?;
            let r = d.map(|d| d.r).filter(|r| *r > 9.0);
            let mut next = None;
            if r.is_none() {
                // perhaps through focus: the next size is on the other side
                last = None;
            }
            if let Some(r) = r {
                if (r - target).abs() < 0.08 * target {
                    return Ok(found.map(|f| f.1));
                }
                let r0 = *r_start.get_or_insert(r);
                // one jump may overshoot, the next must bring it back
                let big = r > 2.0 * target && r > 1.5 * r0;
                too_big = if big { too_big + 1 } else { 0 };
                if too_big > 1 {
                    self.focus_to(start)?;
                    return Err("The star grew far too big, so the focuser went back to where it started. Set the focus position under Advanced, Focuser, and try again.".into());
                }
                if let Some((lp, lr)) = last {
                    // too much alike says nothing: wait for a clear change
                    let clear = (r - lr).abs() > 0.15 * r.max(lr);
                    if let Some((p0, k)) = star::focus_from(lp, lr, pos as f32, r).filter(|_| clear) {
                        found = Some((p0, k));
                        last = Some((pos as f32, r));
                        next = Some((p0 + target / k) as i32);
                    }
                } else {
                    last = Some((pos as f32, r));
                }
            }
            let to = match next {
                Some(n) if (n - pos).abs() > 1 => n,
                Some(_) => return Ok(found.map(|f| f.1)),
                None => {
                    hop *= if r.is_some() { 1.0 } else { 1.5 };
                    pos + dir * hop as i32
                }
            };
            if to < 0 || to > max || (to - start).abs() > reach {
                if dir == 1 && found.is_none() {
                    // no room outwards: try the other way
                    dir = -1;
                    last = None;
                    hop = 120.0_f32.min(max as f32 / 20.0).max(20.0) as f64;
                    self.focus_to(start)?;
                    continue;
                }
                return Err("The focuser ran out of room before the star was big enough. Start closer to focus, or move it by hand.".into());
            }
            if let (Some(s), Some((p0, k))) = (&mut self.star, found) {
                s.r = ((to as f32 - p0) * k).abs().max(3.0);
            }
            self.focus_to(to)?;
        }
        Err(NOT_FOLLOWING.into())
    }

    /// Is the star a ring already? If so its size is kept from now on.
    fn look(&mut self) -> Res<Option<f32>> {
        self.need_star()?;
        self.doing("Checking whether the star is a ring");
        self.expose()?;
        let mut rs: Vec<f32> = Vec::new();
        for _ in 0..5 {
            let (raw, d) = self.crop_frame()?;
            if let Some(d) = d.filter(|d| d.coverage > 0.7 && d.snr > 4.0) {
                rs.push(d.r * raw.bin as f32);
            }
        }
        if rs.len() < 3 {
            crate::log::log(&format!("star: no ring: {} of 5 frames at {:.2} s, about {:.0} px", rs.len(), self.exp, self.star.map(|s| s.r).unwrap_or(0.0)));
            return Ok(None);
        }
        rs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let r = rs[rs.len() / 2];
        if RING_OK.contains(&r) {
            self.size = r;
            if let (Some(f), Ok((pos, ..))) = (self.focus(), self.focuser_pos()) {
                let d = pos as f32 - f.pos;
                if d.abs() * f.px.unwrap_or(1.0) > 8.0 {
                    self.side = d.signum();
                }
                if f.by_hand {
                    // the person's position stands; this ring gives the growth
                    let px = (d.abs() > 5.0).then(|| r / d.abs());
                    self.set_focus(Some(Focus { px, ..f }));
                } else if !(0.6..=1.6).contains(&(d.abs() * f.px.unwrap_or(0.0) / r)) {
                    // Turned screws change a ring a little. This much means
                    // the position is from another setup.
                    crate::log::log(&format!("star: a ring of {r:.0} px at {pos} does not fit {f:?}: dropped"));
                    self.set_focus(None);
                }
            }
        }
        Ok(Some(r))
    }

    /// Radius of the star's ring here, from a few frames. Only from frames
    /// where a ring was really measured: a guess must never move the focuser.
    fn ring_size(&mut self, frames: usize) -> Res<Option<f32>> {
        self.expose()?;
        let mut rs = Vec::new();
        for _ in 0..frames {
            let (raw, d) = self.crop_frame()?;
            if let Some(d) = d.filter(|d| d.coverage > 0.7 && d.snr > 4.0 && !d.clipped) {
                rs.push(d.r * raw.bin as f32);
            }
        }
        let n = rs.len();
        if 2 * n <= frames {
            crate::log::log(&format!("star: no clean ring: {n} of {frames} frames at {:.2} s", self.exp));
            return Ok(None);
        }
        rs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        Ok(Some(rs[n / 2]))
    }

    /// Work out where focus is from a ring, with moves towards focus, and come
    /// back. Two clearly different sizes on the same side of focus are
    /// compared, both reached from the same direction. `guess`: px per step,
    /// if roughly known.
    fn learn_focus(&mut self, guess: Option<f32>) -> Res<(f32, f32)> {
        self.doing("Finding out where focus is (small focuser moves)");
        let (here, ..) = self.focuser_pos()?;
        let r = self.compare_sizes(here, guess);
        // come back, also when it did not work out
        self.cancel_check()?;
        self.focus_to(here)?;
        let ((p0, k), r0) = r?;
        let (_, max, _) = self.focuser_pos()?;
        // no focuser is that coarse: such a slope is a misread star
        if k.abs() > 1.5 {
            return Err(NO_RING.into());
        }
        if !(0.0..=max as f32).contains(&p0) {
            return Err(format!("Focus came out at {p0:.0}, outside the focuser's travel (0 to {max}), so the measurement was thrown away. Set the focus position yourself under Advanced, Focuser."));
        }
        if let Some(s) = &mut self.star {
            s.r = r0;
        }
        self.crop_frame()?;
        crate::log::log(&format!("star: focus near {p0:.0}, {k:.4} px per step"));
        self.side = (here as f32 - p0).signum();
        self.set_focus(Some(Focus { pos: p0, px: Some(k.abs()), by_hand: false }));
        Ok((p0, k.abs()))
    }

    fn compare_sizes(&mut self, here: i32, guess: Option<f32>) -> Res<((f32, f32), f32)> {
        let (_, max, step_um) = self.focuser_pos()?;
        // take up the slack, so that this size belongs to this position
        self.focus_to(here)?;
        let r0 = self.ring_size(5)?.ok_or(NO_RING)?;
        let mut k = guess;
        for _ in 0..3 {
            let slope = match k {
                Some(k) => k,
                None => {
                    // Which way, and how fast? Start small: a size change
                    // this small can't have gone through focus.
                    let mut hop = step_um.map(|u| 200.0 / u).unwrap_or(20.0).clamp(5.0, 1500.0) as i32;
                    let mut found = None;
                    // about 3 mm at most: a star that does not change by then
                    // is not following this focuser
                    let far = step_um.map(|u| 3000.0 / u).unwrap_or(3000.0) as i32;
                    while hop <= far {
                        let to = if here + hop <= max { here + hop } else { here - hop };
                        if to < 0 {
                            break;
                        }
                        self.focus_to(to)?;
                        let r = self.ring_size(5)?.ok_or(NO_RING)?;
                        if (r - r0).abs() >= 0.15 * r0 {
                            found = Some((r - r0) / (to - here) as f32);
                            break;
                        }
                        hop *= 2;
                    }
                    found.ok_or(NOT_FOLLOWING)?
                }
            };
            // now a clear difference: about a third smaller
            let to = here - (0.35 * r0 / slope).round() as i32;
            k = None;
            if to < 0 || to > max {
                continue;
            }
            self.focus_to(to)?;
            if let Some(s) = &mut self.star {
                s.r = 0.65 * r0;
            }
            let Some(r) = self.ring_size(5)? else { continue };
            crate::log::log(&format!("star: {r0:.1} px at {here}, {r:.1} px at {to}"));
            if (0.4..=0.8).contains(&(r / r0)) {
                if let Some(f) = star::focus_from(to as f32, r, here as f32, r0) {
                    return Ok((f, r0));
                }
            }
        }
        Err("The star's size did not follow the focuser steadily. Is the star clear of clouds, and does the drawtube slip?".into())
    }

    /// Bring the star back to size after a screw or the corner step changed it.
    /// The focus position is only used here, never changed: correcting it from
    /// the ring's size once sent the focuser further and further away.
    fn hold_size(&mut self, target: f32) -> Res<()> {
        let off = |r: f32| (r - target).abs();
        if self.star.is_some_and(|s| off(s.r) < 0.15 * target) {
            return Ok(());
        }
        // one frame may be blurred: look properly before moving anything
        let ring = self.ring_size(3)?;
        if ring.is_some_and(|r| off(r) < 0.15 * target) {
            return Ok(());
        }
        let Some(mut r) = ring else {
            // Nothing to go by but the focuser. If it says the star has the
            // right size, moving it won't help; the reading will say so.
            let small = self.star.is_some_and(|s| s.r < 0.6 * *RING_OK.start());
            return match self.focus() {
                Some(f) => {
                    let d = (self.focuser_pos()?.0 as f32 - f.pos).abs();
                    match f.px {
                        Some(k) if off(d * k) < 0.5 * target => Ok(()),
                        _ => self.defocus_from_known(target),
                    }
                }
                None if small => self.defocus(target).map(|_| ()),
                None => Err(NO_RING.into()),
            };
        };
        let Some(f) = self.focus() else {
            self.known_focus()?;
            return self.hold_size(target);
        };
        if f.px.is_none() && r < 12.0 {
            return self.defocus_from_known(target);
        }
        let (p0, k) = self.known_focus()?;
        self.side = self.side_of(f);
        self.doing("Adjusting the star's size");
        // Turned screws shift the star's size a little. The focuser makes up
        // for that, but never leaves the neighbourhood of the right place.
        let usual = p0 + self.side * target / k;
        let room = 0.5 * target / k;
        for _ in 0..2 {
            let (from, max, _) = self.focuser_pos()?;
            let to = (from as f32 + self.side * (target - r) / k).clamp(usual - room, usual + room).round() as i32;
            if (to - from).abs() as f32 * k < 0.05 * target {
                break;
            }
            self.focus_to(to.clamp(0, max))?;
            if let Some(s) = &mut self.star {
                s.r = target;
            }
            let was = r;
            r = self.ring_size(3)?.ok_or(NO_RING)?;
            crate::log::log(&format!("star: {was:.0} px at {from}, {r:.0} px at {to} (wanted {target:.0}, focus {p0:.0})"));
            if off(r) > off(was) + 0.05 * target {
                // It went the wrong way. Undo that, and say so.
                self.focus_to(from)?;
                if let Some(s) = &mut self.star {
                    s.r = was;
                }
                return Err(self.focus_is_wrong(f));
            }
            if off(r) < 0.15 * target {
                break;
            }
        }
        Ok(())
    }

    // -- readings ---------------------------------------------------------
    fn measure(&mut self) -> Res<Reading> {
        self.doing("Letting it settle");
        self.rest(1.5)?;
        self.need_star()?;
        self.crop_frame()?;
        let has_focuser = self.focuser_pos().is_ok();
        if self.has_mount() {
            self.centre()?;
        }
        if has_focuser {
            self.hold_size(self.size)?;
        }
        self.expose()?;
        self.doing("Measuring");
        // Unsteady air bends every single frame. So frames are averaged in
        // groups, each group is measured, and the groups' scatter says how
        // far the answer can be trusted. Bad air gets more groups.
        let frames = |exp: f64| ((5.0 / exp.max(0.05)).ceil() as u32).clamp(2, 10);
        let mut per = frames(self.exp);
        let mut changes = self.changes;
        let mut dimmed = 0;
        self.fresh.set(true);
        let mut v: Vec<V2> = Vec::new();
        let mut st: Vec<V2> = Vec::new();
        let (mut bad, mut clipped) = (0, 0);
        'groups: loop {
            let mut group = Stack::default();
            let mut like = None;
            for i in 0..per {
                self.doing(format!("Averaging frames, group {} ({} of {per})", v.len() + 1, i + 1));
                let (raw, d) = self.crop_frame()?;
                if self.changes != changes {
                    // another exposure or gain: start this group again
                    self.expose()?;
                    changes = self.changes;
                    per = frames(self.exp);
                    (bad, clipped) = (0, 0);
                    continue 'groups;
                }
                let s = self.star.unwrap();
                let b = raw.bin as f32;
                let (x, y) = d.map(|d| (d.x, d.y)).unwrap_or(((s.x + 0.5) / b - 0.5 - raw.x0 as f32, (s.y + 0.5) / b - 0.5 - raw.y0 as f32));
                group.add(&raw, x, y, s.r / b, u32::MAX);
                like = Some(raw);
            }
            let r = self.star.unwrap().r;
            let like = like.unwrap();
            match group.measure(&like, r / like.bin as f32) {
                Some(d) if d.clipped => {
                    bad += 1;
                    clipped += 1;
                }
                Some(d) if d.snr > 4.0 => {
                    let k = d.r * like.bin as f32 / CENTRE_R;
                    v.push(self.norm_px(&d));
                    st.push((d.stretch.0 * k, d.stretch.1 * k));
                }
                _ => bad += 1,
            }
            if clipped > 0 && self.hand.is_none() && dimmed < 3 {
                // the app chose this exposure, so it is the app's to correct
                dimmed += 1;
                self.expose()?;
                per = frames(self.exp);
                (bad, clipped) = (0, 0);
                continue;
            }
            if clipped > 1 {
                return Err(format!("The star is overexposed at {:.1} s. Choose a shorter exposure, a lower gain or a fainter star.", self.exp));
            }
            if bad > 4 {
                return Err("The star is not a clean ring. Check for clouds, dew or wind, or try a longer exposure.".into());
            }
            if v.len() >= 4 {
                let (m, err) = star::average(&v).unwrap();
                if err < 0.7 || v.len() >= 10 {
                    let stretch = star::average(&st).unwrap().0;
                    crate::log::log(&format!("star: {} groups of {per} at {:.2} s: {m:?} +- {err:.2}, stretch {stretch:?}, each {v:?}", v.len(), self.exp));
                    return Ok(Reading { v: m, err, stretch });
                }
            }
        }
    }

    fn norm_px(&self, d: &Donut) -> V2 {
        norm(d, if self.info.color { 2.0 } else { 1.0 })
    }

    fn corners(&mut self) -> Res<Field> {
        self.need_star()?;
        if self.has_mount() {
            self.centre()?;
        }
        if self.focuser_pos().is_ok() {
            self.doing("Making the stars smaller for the corners");
            self.hold_size(CORNER_R)?;
        }
        let r = self.star.map(|s| s.r).unwrap_or(CORNER_R);
        if !(12.0..=90.0).contains(&r) {
            return Err("The stars are not the right size for this step. Defocus a little less or more.".into());
        }
        let side = self.focus().map(|f| self.side_of(f)).unwrap_or(1.0);
        let mut hand = self.hand;
        let mut exp = hand.unwrap_or(4.0).clamp(self.info.exp_min, self.info.exp_max);
        let mut tries = 0;
        let mut fields: Vec<Field> = Vec::new();
        while fields.len() < 3 {
            self.apply_settings();
            if self.hand != hand {
                hand = self.hand;
                exp = hand.unwrap_or(4.0).clamp(self.info.exp_min, self.info.exp_max);
            }
            self.doing(format!("Measuring the corner stars, picture {} of 3 ({exp:.0} s)", fields.len() + 1));
            let raw = self.whole(exp, 1)?;
            let b = raw.bin as f32;
            let mut found: Vec<(Donut, V2)> = Vec::new();
            for s in star::find_stars(&raw, r / b, 160) {
                if !(0.6..1.7).contains(&(s.r * b / r)) {
                    continue;
                }
                if let Some(d) = star::measure(&raw, s.x, s.y, s.r) {
                    if (0.75..1.33).contains(&(d.r * b / r)) && d.coverage > 0.7 && d.snr > 3.0 && !d.clipped && star::mag(d.stretch) < 80.0 {
                        found.push((d, star::field_pos(raw.x0 as f32 + d.x, raw.y0 as f32 + d.y, raw.full_w, raw.full_h)));
                    }
                }
            }
            self.publish(Picture::Mosaic(mosaic(&raw, &found, r / b)));
            // stretch in percent shrinks as the star grows: put it on one scale
            let k = r / CORNER_R;
            let pts: Vec<(V2, V2)> = found.iter().map(|(d, h)| (*h, (d.stretch.0 * k * side, d.stretch.1 * k * side))).collect();
            match star::fit_field(&pts) {
                Ok(f) => fields.push(f),
                Err(e) if exp < 0.9 * self.info.exp_max.min(20.0) => {
                    crate::log::log(&format!("star: corners at {exp} s: {e}"));
                    exp = (exp * 2.2).min(self.info.exp_max).min(20.0);
                    fields.clear();
                }
                Err(e) => {
                    tries += 1;
                    if tries > 2 {
                        return Err(e);
                    }
                }
            }
        }
        let t: Vec<V2> = fields.iter().map(|f| f.tilt).collect();
        let (tilt, err) = star::average(&t).unwrap();
        let mid = &fields[fields.len() / 2];
        Ok(Field { tilt, natural: mid.natural, stars: mid.stars, rms: err.min(99.0) })
    }
}

/// Shadow offset as a percentage of a star of the standard size, so that a
/// slightly bigger or smaller star reads the same.
fn norm(d: &Donut, bin: f32) -> V2 {
    let v = d.offset_pct();
    let k = d.r * bin / CENTRE_R;
    (v.0 * k, v.1 * k)
}

fn years_since_2000() -> f64 {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    s / 86400.0 / 365.25 - 30.0
}

/// The clearest star in each ninth of the frame, cut out at equal scale.
fn mosaic(raw: &Raw, found: &[(Donut, V2)], r: f32) -> Vec<Tile> {
    let half = (r * 1.9) as usize;
    let (tw, th) = (half * 2 * 4 / 3, half * 2);
    let mut out = Vec::new();
    for j in 0..3 {
        for i in 0..3 {
            let best = found
                .iter()
                .filter(|(d, _)| ((d.x * 3.0 / raw.w as f32) as usize).min(2) == i && ((d.y * 3.0 / raw.h as f32) as usize).min(2) == j)
                // outermost clear star in the corners, clearest elsewhere
                .max_by(|a, b| {
                    let s = |x: &(Donut, V2)| x.0.snr.min(25.0) * (0.3 + star::mag(x.1));
                    s(a).partial_cmp(&s(b)).unwrap()
                });
            let (cx, cy) = best.map(|(d, _)| (d.x, d.y)).unwrap_or(((i as f32 + 0.5) * raw.w as f32 / 3.0, (j as f32 + 0.5) * raw.h as f32 / 3.0));
            let x0 = (cx as usize).saturating_sub(tw / 2).min(raw.w.saturating_sub(tw));
            let y0 = (cy as usize).saturating_sub(th / 2).min(raw.h.saturating_sub(th));
            let piece = rig::crop(raw, (raw.x0 + x0, raw.y0 + y0, tw, th));
            let (w, h, rgb) = star::stretch(&piece, 0, 0, piece.w, piece.h, 1);
            out.push(Tile { w, h, rgb, stretch: best.map(|(d, _)| star::mag(d.stretch)) });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::star::mag;
    use crate::star_sim::World;

    pub fn all_sim() -> Vec<Choice> {
        Kind::ALL.iter().map(|k| (*k, rig::SIM.to_string(), "Simulator".to_string())).collect()
    }
    fn wait(e: &mut Engine, j: Job) -> Result<Answer, String> {
        let id = e.ask(j);
        let t = std::time::Instant::now();
        loop {
            if let Some(a) = e.answer(id) {
                return a;
            }
            assert!(t.elapsed().as_secs() < 90, "job took too long");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn from_a_star_somewhere_to_two_readings() {
        let world = Arc::new(Mutex::new(World::new(11)));
        let t = world.lock().unwrap().target;
        let mut e = Engine::start(&all_sim(), Learned::default(), 1624.0, world.clone(), false, || {});
        e.live.store(false, Ordering::Relaxed);
        while Kind::ALL.iter().skip(1).any(|k| e.state(*k).is_none()) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(wait(&mut e, Job::GoTo { ra: t.0, dec: t.1 }), Ok(Answer::Done));
        assert_eq!(wait(&mut e, Job::Centre), Ok(Answer::Done));
        assert_eq!(wait(&mut e, Job::Defocus(CENTRE_R)), Ok(Answer::Done));
        let r = e.shown.lock().unwrap().live_r.unwrap();
        assert!((r - CENTRE_R).abs() < 6.0, "radius {r}");
        let p0 = e.learned.lock().unwrap().best_focus.unwrap().pos;
        assert!((p0 - 12_350.0).abs() < 150.0, "focus {p0}");

        // the star jumps away when a screw is turned, and is brought back
        world.lock().unwrap().turn(crate::layouts::Mirror::Primary, 0, 3, 0.25);
        let Ok(Answer::Reading(a)) = wait(&mut e, Job::Measure) else { panic!() };
        let place = e.shown.lock().unwrap().place.unwrap();
        assert!((place.0 - 0.5).abs() < 0.06 && (place.1 - 0.5).abs() < 0.06, "{place:?}");
        assert!(star::mag(a.v) > 2.0 && a.err < 0.6, "{a:?}");

        // the other side of focus agrees: it is coma
        let Ok(Answer::Reading(b)) = wait(&mut e, Job::OtherSide) else { panic!() };
        assert!(star::mag((a.v.0 - b.v.0, a.v.1 - b.v.1)) < 0.4 * star::mag(a.v), "{a:?} {b:?}");

        let c = wait(&mut e, Job::Corners);
        let Ok(Answer::Corners(f)) = c else { panic!("{c:?}") };
        assert!(f.stars >= 6 && star::mag(f.tilt) > 3.0, "{f:?}");
        assert!(matches!(e.shown.lock().unwrap().picture, Some((_, Picture::Mosaic(ref t))) if t.len() == 9));

        assert_eq!(wait(&mut e, Job::Focus), Ok(Answer::Done));
        assert!((world.lock().unwrap().focuser - 12_350).abs() < 150);
    }

    /// Everything connected, on the star, focused `px` away from focus.
    fn on_star(seed: u64, px: f32) -> (Shared, Engine) {
        let world = Arc::new(Mutex::new(World::new(seed)));
        {
            let mut w = world.lock().unwrap();
            (w.ra, w.dec) = w.target;
            w.focuser = (w.best_focus + px / w.px_per_step) as i32;
        }
        let e = Engine::start(&all_sim(), Learned::default(), 1624.0, world.clone(), false, || {});
        e.live.store(false, Ordering::Relaxed);
        while Kind::ALL.iter().skip(1).any(|k| e.state(*k).is_none()) {
            std::thread::sleep(Duration::from_millis(5));
        }
        (world, e)
    }

    #[test]
    fn a_ring_is_used_as_it_is() {
        for px in [70.0, -70.0] {
            let (world, mut e) = on_star(11, px);
            let start = world.lock().unwrap().focuser;
            assert_eq!(wait(&mut e, Job::Centre), Ok(Answer::Done));
            let a = wait(&mut e, Job::Look);
            assert!(matches!(a, Ok(Answer::Ring(Some(r))) if (r - 70.0).abs() < 7.0), "{a:?}");
            assert!(matches!(wait(&mut e, Job::Measure), Ok(Answer::Reading(_))));
            // neither of them moved the focuser
            assert_eq!(world.lock().unwrap().focuser, start);
            // focus is found from the ring, on either side of it
            let b = wait(&mut e, Job::OtherSide);
            assert!(matches!(b, Ok(Answer::Reading(_))), "{b:?}");
            assert_eq!(world.lock().unwrap().focuser, start);
            let p0 = e.learned.lock().unwrap().best_focus.unwrap().pos;
            assert!((p0 - 12_350.0).abs() < 400.0, "focus {p0}");
        }
    }

    /// Error (star px) of the focus position found, with play in the gears.
    /// `start` is how far from focus the star is at first (px).
    fn focus_error(seed: u64, start: f32, px_per_step: f32, slack_px: f32, air: f32, job: Job) -> f32 {
        let (world, mut e) = on_star(seed, 0.0);
        {
            let mut w = world.lock().unwrap();
            w.px_per_step = px_per_step;
            w.backlash = (slack_px / px_per_step) as i32;
            w.air = air;
            w.focuser = (w.best_focus + start / px_per_step) as i32;
        }
        std::thread::sleep(Duration::from_millis(1200));
        let a = wait(&mut e, job.clone());
        assert!(a.is_ok(), "{job:?} from {start}: {a:?}");
        if job == Job::Look {
            let a = wait(&mut e, Job::OtherSide);
            assert!(matches!(a, Ok(Answer::Reading(_))), "from {start}: {a:?}");
        }
        let p0 = e.learned.lock().unwrap().best_focus.unwrap().pos;
        let w = world.lock().unwrap();
        // the play counts in full or not at all, depending on the approach
        let off = p0 - w.best_focus;
        off.abs().min((off - w.backlash as f32).abs()) * px_per_step
    }

    #[test]
    fn focus_is_found_well_in_spite_of_backlash() {
        let mut cases = Vec::new();
        for (step, slack) in [(0.021, 0.0), (0.021, 3.0), (0.2, 3.0)] {
            for start in [2.0, 12.0, -12.0, -25.0] {
                cases.push((start, step, slack, Job::Defocus(CENTRE_R)));
            }
            for start in [70.0, -70.0, 40.0] {
                cases.push((start, step, slack, Job::Look));
            }
        }
        let runs: Vec<_> = cases
            .into_iter()
            .enumerate()
            .map(|(i, (start, step, slack, job))| {
                let name = format!("{job:?} from {start} px, {step} px per step, play {slack} px");
                (name, std::thread::spawn(move || focus_error(11 + i as u64 % 3, start, step, slack, 0.5, job)))
            })
            .collect();
        let mut bad = 0;
        for (name, t) in runs {
            let err = t.join().unwrap_or(f32::INFINITY);
            println!("{name}: {err:.1} px off");
            bad += (err > 3.0) as i32;
        }
        assert_eq!(bad, 0, "focus positions too far off");
    }

    #[test]
    fn a_small_ring_is_not_lost_when_the_mount_moves() {
        // after the corner stars: small rings, unsteady air, and the star
        // pushed off centre by the secondary's screws
        let runs: Vec<_> = (1..=12u64)
            .map(|seed| {
                std::thread::spawn(move || {
                    let (world, mut e) = on_star(seed, CORNER_R);
                    world.lock().unwrap().air = 1.0;
                    assert!(matches!(wait(&mut e, Job::Look), Ok(Answer::Ring(Some(_)))));
                    let k = if seed % 2 == 0 { 1.0 } else { -1.6 };
                    world.lock().unwrap().sag = (130.0 * k, -150.0 * k);
                    let r = wait(&mut e, Job::Measure);
                    let place = e.shown.lock().unwrap().place;
                    println!("seed {seed}: {r:?}, star at {place:?}, map {:?}", e.learned.lock().unwrap().sky);
                    // is it really the bright star that is in the middle?
                    let mut w = world.lock().unwrap();
                    w.air = 0.0;
                    let raw = w.shoot(None, 2, 1.0);
                    let b = star::find_stars(&raw, CORNER_R / 2.0, 1)[0];
                    let off = (b.x / raw.w as f32 - 0.5).hypot(b.y / raw.h as f32 - 0.5);
                    let same = place.map(|p| (p.0 - b.x / raw.w as f32).hypot(p.1 - b.y / raw.h as f32) < 0.01).unwrap_or(false);
                    println!("seed {seed}: bright star {off:.3} from the middle, followed: {same}");
                    r.is_ok() && same && off < 0.08
                })
            })
            .collect();
        let bad = runs.into_iter().map(|t| t.join().unwrap_or(false)).filter(|ok| !ok).count();
        assert_eq!(bad, 0, "runs that lost the star");
    }

    #[test]
    fn a_sharp_star_is_not_a_ring() {
        let (world, mut e) = on_star(11, 2.0);
        let start = world.lock().unwrap().focuser;
        let a = wait(&mut e, Job::Look);
        assert!(matches!(a, Ok(Answer::Ring(r)) if r.map(|r| !RING_OK.contains(&r)).unwrap_or(true)), "{a:?}");
        assert_eq!(world.lock().unwrap().focuser, start);
    }

    #[test]
    fn no_room_on_the_other_side_is_not_an_error() {
        let (world, mut e) = on_star(11, 50.0);
        {
            // focus is close to the inner end of the focuser's travel
            let mut w = world.lock().unwrap();
            w.best_focus = 1_000.0;
            w.focuser = (1_000.0 + 50.0 / w.px_per_step) as i32;
        }
        std::thread::sleep(Duration::from_millis(1500));
        let start = world.lock().unwrap().focuser;
        assert!(matches!(wait(&mut e, Job::Look), Ok(Answer::Ring(Some(_)))));
        let a = wait(&mut e, Job::OtherSide);
        assert!(matches!(a, Ok(Answer::NoRoom { need, .. }) if need < 0), "{a:?}");
        assert_eq!(world.lock().unwrap().focuser, start);
    }

    #[test]
    fn a_wrong_idea_of_focus_never_runs_away() {
        // The night of 27 December 2026: the ring grew from 100 to 500 px and
        // focus was thought to be beyond 20,000. It was at 8,250.
        let (world, mut e) = on_star(11, 50.0);
        let (start, best) = { let w = world.lock().unwrap(); (w.focuser, w.best_focus) };
        // focus on the wrong side of the star, and a screw that shifts it a bit
        let wrong = Focus { pos: 2.0 * start as f32 - best, px: Some(0.021), by_hand: false };
        e.learned.lock().unwrap().best_focus = Some(wrong);
        world.lock().unwrap().best_focus -= 480.0;
        let mut errors = 0;
        for i in 0..5 {
            let r = wait(&mut e, Job::Measure);
            errors += r.is_err() as i32;
            let w = world.lock().unwrap();
            let px = (w.focuser as f32 - w.best_focus) * w.px_per_step;
            println!("reading {i}: ring {px:.0} px in radius at {}, focus taken as {:?}, {r:?}", w.focuser, e.learned.lock().unwrap().best_focus);
            assert!(px < 65.0, "the ring grew to {px:.0} px");
        }
        // said once, then measured afresh
        assert_eq!(errors, 1);
        let p0 = e.learned.lock().unwrap().best_focus.unwrap().pos;
        assert!((p0 - world.lock().unwrap().best_focus).abs() < 150.0, "focus {p0}");
        // a wrong position set by the person is not touched, and does no harm
        let wrong = Focus { by_hand: true, ..wrong };
        e.learned.lock().unwrap().best_focus = Some(wrong);
        world.lock().unwrap().best_focus -= 480.0;
        for _ in 0..3 {
            assert!(wait(&mut e, Job::Measure).unwrap_err().contains("you set"));
        }
        let w = world.lock().unwrap();
        assert!((w.focuser as f32 - w.best_focus) * w.px_per_step < 65.0);
        assert_eq!(e.learned.lock().unwrap().best_focus, Some(wrong));
    }

    #[test]
    fn a_bright_star_with_glow_is_measured_like_any_other() {
        let runs: Vec<_> = [(11, 50.0), (12, -50.0), (13, 70.0), (14, 3.0)].into_iter().map(|(seed, px)| std::thread::spawn(move || {
            let (world, mut e) = on_star(seed, px);
            world.lock().unwrap().glow = 0.2;
            world.lock().unwrap().air = 0.5;
            assert_eq!(wait(&mut e, Job::Find), Ok(Answer::Done));
            assert_eq!(wait(&mut e, Job::Centre), Ok(Answer::Done));
            if px < 30.0 {
                assert_eq!(wait(&mut e, Job::Defocus(CENTRE_R)), Ok(Answer::Done));
            }
            let a = wait(&mut e, Job::Look);
            let want = if px < 30.0 { CENTRE_R } else { px.abs() };
            assert!(matches!(a, Ok(Answer::Ring(Some(r))) if (r - want).abs() < 0.15 * want), "{seed}: {a:?}");
            for i in 0..3 {
                // a screw throws the star out of the part being watched
                world.lock().unwrap().sag = [(400.0, -300.0), (-250.0, 380.0), (0.0, 0.0)][i];
                let m = wait(&mut e, Job::Measure);
                assert!(matches!(m, Ok(Answer::Reading(_))), "{seed}: {m:?}");
                let w = world.lock().unwrap();
                let r = ((w.focuser as f32 - w.best_focus) * w.px_per_step).abs();
                assert!((r - want).abs() < 0.2 * want, "{seed}: ring now {r:.0} px, wanted {want:.0}");
            }
            let o = wait(&mut e, Job::OtherSide);
            assert!(matches!(o, Ok(Answer::Reading(_))), "{seed}: {o:?}");
            let p0 = e.learned.lock().unwrap().best_focus.unwrap().pos;
            assert!((p0 - 12_350.0).abs() < 200.0, "{seed}: focus {p0}");
        })).collect();
        for t in runs {
            t.join().unwrap();
        }
    }

    #[test]
    fn focus_set_by_hand_stays_and_is_used() {
        for px in [2.0, 50.0, -50.0] {
            let (world, mut e) = on_star(11, px);
            let set = Focus { pos: 12_350.0, px: None, by_hand: true };
            e.learned.lock().unwrap().best_focus = Some(set);
            let start = world.lock().unwrap().focuser;
            let a = wait(&mut e, Job::Look);
            if px == 2.0 {
                assert_eq!(wait(&mut e, Job::Defocus(CENTRE_R)), Ok(Answer::Done));
            } else {
                assert!(matches!(a, Ok(Answer::Ring(Some(_)))), "{a:?}");
                assert_eq!(world.lock().unwrap().focuser, start);
            }
            // screws shift the real focus a bit, again and again
            for i in 0..4 {
                world.lock().unwrap().best_focus += if i % 2 == 0 { 500.0 } else { -500.0 };
                let a = wait(&mut e, Job::Measure);
                assert!(matches!(a, Ok(Answer::Reading(_))), "from {px}: {a:?}");
                let c = wait(&mut e, Job::Corners);
                assert!(matches!(c, Ok(Answer::Corners(_))), "from {px}: {c:?}");
            }
            let o = wait(&mut e, Job::OtherSide);
            assert!(matches!(o, Ok(Answer::Reading(_))), "from {px}: {o:?}");
            let f = e.learned.lock().unwrap().best_focus.unwrap();
            assert!(f.pos == set.pos && f.by_hand && (f.px.unwrap() - 0.021).abs() < 0.004, "{f:?}");
            assert_eq!(wait(&mut e, Job::Focus), Ok(Answer::Done));
            assert_eq!(world.lock().unwrap().focuser, 12_350);
            assert_eq!(wait(&mut e, Job::MoveTo(9_000)), Ok(Answer::Done));
            assert_eq!(world.lock().unwrap().focuser, 9_000);
            assert!(wait(&mut e, Job::MoveTo(70_000)).unwrap_err().contains("60000"));
            assert_eq!(world.lock().unwrap().focuser, 9_000);
        }
    }

    #[test]
    fn exposure_and_gain_can_change_during_a_job() {
        let (world, mut e) = on_star(11, 50.0);
        assert!(matches!(wait(&mut e, Job::Look), Ok(Answer::Ring(Some(_)))));
        // far too bright, while a measurement is running
        *e.exposure.lock().unwrap() = Some(1.0);
        let id = e.ask(Job::Measure);
        while !e.shown.lock().unwrap().doing.starts_with("Averaging") {
            std::thread::sleep(Duration::from_millis(1));
        }
        *e.gain.lock().unwrap() = Some(60);
        *e.exposure.lock().unwrap() = Some(2.0);
        let t = std::time::Instant::now();
        let a = loop {
            if let Some(a) = e.answer(id) {
                break a;
            }
            assert!(t.elapsed().as_secs() < 60);
            std::thread::sleep(Duration::from_millis(2));
        };
        assert!(matches!(a, Ok(Answer::Reading(_))), "{a:?}");
        assert_eq!(world.lock().unwrap().gain, 60);
        let s = e.shown.lock().unwrap();
        assert_eq!(s.exposure, 2.0);
        assert!(matches!(&s.cam, Some(Ok(c)) if c.gain == Some((0, 300, 60))));
    }

    #[test]
    fn a_lost_star_is_said_plainly() {
        let world = Arc::new(Mutex::new(World::new(3)));
        world.lock().unwrap().stars.clear();
        let mut e = Engine::start(&all_sim(), Learned::default(), 1624.0, world, false, || {});
        assert!(wait(&mut e, Job::Find).unwrap_err().contains("No star found"));
    }

    #[test]
    fn a_camera_alone_can_measure() {
        let world = Arc::new(Mutex::new(World::new(4)));
        {
            let mut w = world.lock().unwrap();
            (w.ra, w.dec) = w.target;
            w.focuser = (w.best_focus + 46.0 / w.px_per_step) as i32;
        }
        let mut e = Engine::start(&all_sim()[..1], Learned::default(), 1624.0, world.clone(), false, || {});
        e.live.store(false, Ordering::Relaxed);
        let Ok(Answer::Reading(a)) = wait(&mut e, Job::Measure) else { panic!() };
        assert!((mag(a.v) - world.lock().unwrap().coma_pct()).abs() < 0.5 * mag(a.v) + 2.0, "{a:?}");
        assert!(wait(&mut e, Job::Defocus(40.0)).unwrap_err().contains("focuser"));
    }

    #[test]
    fn a_big_sensor_is_searched_quickly() {
        let mut w = World::new(8);
        (w.w, w.h) = (6224, 4168);
        (w.ra, w.dec) = w.target;
        w.focuser = (w.best_focus + 32.0 / w.px_per_step) as i32;
        let raw = w.shoot(None, 1, 4.0);
        let t = std::time::Instant::now();
        let n = star::find_stars(&raw, 32.0, 160).len();
        println!("{n} stars in {:.1} s", t.elapsed().as_secs_f32());
        assert!(n >= 5 && t.elapsed().as_secs() < 12);
    }
}
