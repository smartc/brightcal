//! The imaging equipment for the star test: camera, focuser, filter wheel,
//! rotator and mount, each through its ASCOM driver or simulated.
//!
//! Every device except the camera has its own thread that owns the driver
//! (COM objects stay on the thread that made them), polls its state and runs
//! commands. The camera is driven directly by the star engine's thread, one
//! exposure at a time.

use crate::star::Raw;
use crate::star_sim::Shared;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Camera,
    Focuser,
    FilterWheel,
    Rotator,
    Mount,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Camera, Kind::Mount, Kind::Focuser, Kind::FilterWheel, Kind::Rotator];
    /// ASCOM's name for the device type.
    pub fn ascom(self) -> &'static str {
        match self {
            Kind::Camera => "Camera",
            Kind::Focuser => "Focuser",
            Kind::FilterWheel => "FilterWheel",
            Kind::Rotator => "Rotator",
            Kind::Mount => "Telescope",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Kind::Camera => "Camera",
            Kind::Focuser => "Focuser",
            Kind::FilterWheel => "Filter wheel",
            Kind::Rotator => "Rotator",
            Kind::Mount => "Mount",
        }
    }
}

/// The id of a simulated device (ASCOM devices use their ProgID).
pub const SIM: &str = "simulator";

/// What is known about a device right now.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Focuser { pos: i32, max: i32, moving: bool, step_um: Option<f64> },
    FilterWheel { names: Vec<String>, pos: Option<usize> },
    Rotator { angle: f64, moving: bool },
    Mount(MountState),
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct MountState {
    pub ra: f64,
    pub dec: f64,
    pub slewing: bool,
    pub tracking: bool,
    pub parked: bool,
    pub can_slew: bool,
    pub sidereal: f64,
    pub lat: f64,
    /// Coordinates are for the current date rather than J2000.
    pub of_date: bool,
}

impl State {
    pub fn busy(&self) -> bool {
        match self {
            State::Focuser { moving, .. } | State::Rotator { moving, .. } => *moving,
            State::FilterWheel { pos, .. } => pos.is_none(),
            State::Mount(m) => m.slewing,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    /// Focuser: go to a position.
    Move(i32),
    Filter(usize),
    /// Mount: go to coordinates in the mount's own system.
    Slew(f64, f64),
    /// Mount: a small move, arcseconds east and north.
    Offset(f64, f64),
    Track,
    /// Stop moving, now.
    Stop,
}

pub trait Driver {
    fn poll(&mut self) -> Result<State, String>;
    fn run(&mut self, c: &Cmd) -> Result<(), String>;
}

type Reply = Sender<Result<State, String>>;

/// A connected (or connecting) device.
pub struct Device {
    pub name: String,
    state: Arc<Mutex<Option<Result<State, String>>>>,
    tx: Option<Sender<(Cmd, Reply)>>,
    done: Mutex<Receiver<()>>,
}

impl Device {
    fn start<F>(name: &str, make: F) -> Device
    where
        F: FnOnce() -> Result<Box<dyn Driver>, String> + Send + 'static,
    {
        let state = Arc::new(Mutex::new(None));
        let (tx, rx) = channel::<(Cmd, Reply)>();
        let (dtx, done) = channel();
        let st = state.clone();
        let label = name.to_string();
        std::thread::spawn(move || {
            #[cfg(windows)]
            crate::ascom::win::com_init();
            let mut drv = match make() {
                Ok(d) => d,
                Err(e) => {
                    crate::log::log(&format!("{label}: {e}"));
                    *st.lock().unwrap() = Some(Err(e));
                    let _ = dtx.send(());
                    return;
                }
            };
            crate::log::log(&format!("{label}: connected"));
            let mut fails = 0;
            loop {
                let s = drv.poll();
                let busy = s.as_ref().map(|s| s.busy()).unwrap_or(false);
                match s {
                    Ok(s) => {
                        fails = 0;
                        *st.lock().unwrap() = Some(Ok(s));
                    }
                    Err(e) => {
                        // one bad answer is not a lost device
                        fails += 1;
                        if fails == 4 {
                            crate::log::log(&format!("{label}: stopped answering: {e}"));
                            *st.lock().unwrap() = Some(Err(e));
                        }
                    }
                }
                match rx.recv_timeout(Duration::from_millis(if busy { 150 } else { 500 })) {
                    Ok((c, reply)) => {
                        crate::log::log(&format!("{label}: {c:?}"));
                        let r = drv.run(&c).and_then(|_| drv.poll());
                        match &r {
                            Ok(s) => *st.lock().unwrap() = Some(Ok(s.clone())),
                            Err(e) => crate::log::log(&format!("{label}: {c:?} failed: {e}")),
                        }
                        let _ = reply.send(r);
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            drop(drv);
            let _ = dtx.send(());
        });
        Device { name: name.into(), state, tx: Some(tx), done: Mutex::new(done) }
    }

    /// None while connecting.
    pub fn status(&self) -> Option<Result<State, String>> {
        self.state.lock().unwrap().clone()
    }
    pub fn state(&self) -> Option<State> {
        self.status().and_then(|r| r.ok())
    }

    pub fn send(&self, c: Cmd) -> Result<State, String> {
        let (tx, rx) = channel();
        self.tx.as_ref().ok_or("device closed")?.send((c, tx)).map_err(|_| format!("{} is not connected", self.name))?;
        rx.recv_timeout(Duration::from_secs(30)).map_err(|_| format!("{} did not answer", self.name))?
    }

    /// Run a command and wait until the device has finished moving. If
    /// `cancel` is raised the device is told to stop.
    pub fn go(&self, c: Cmd, limit: Duration, cancel: &AtomicBool) -> Result<State, String> {
        let mut s = self.send(c.clone())?;
        let t = Instant::now();
        let mut idle_since: Option<Instant> = None;
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = self.send(Cmd::Stop);
                return Err(STOPPED.into());
            }
            // some drivers take a moment to report that they are moving
            let there = match (&c, &s) {
                (Cmd::Move(p), State::Focuser { pos, .. }) => (pos - p).abs() <= 2,
                (Cmd::Filter(i), State::FilterWheel { pos, .. }) => *pos == Some(*i),
                _ => t.elapsed() > Duration::from_millis(700),
            };
            if s.busy() {
                idle_since = None;
            } else {
                let q = *idle_since.get_or_insert_with(Instant::now);
                if there && q.elapsed() >= Duration::from_millis(120) {
                    return Ok(s);
                }
                if q.elapsed() > Duration::from_secs(8) {
                    return Err(format!("{} stopped before it got there", self.name));
                }
            }
            if t.elapsed() > limit {
                let _ = self.send(Cmd::Stop);
                return Err(format!("{} took too long to move", self.name));
            }
            std::thread::sleep(Duration::from_millis(60));
            s = match self.status() {
                Some(Ok(s)) => s,
                Some(Err(e)) => return Err(e),
                None => return Err(format!("{} is not connected", self.name)),
            };
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.tx = None;
        let _ = self.done.lock().unwrap().recv_timeout(Duration::from_secs(3));
    }
}

pub const STOPPED: &str = "Stopped.";

/// Open a device by id.
pub fn open(kind: Kind, id: &str, name: &str, world: &Shared) -> Device {
    let w = world.clone();
    if id == SIM {
        return Device::start("Simulator", move || Ok(Box::new(SimDev { kind, w, target: None }) as Box<dyn Driver>));
    }
    if id == crate::host::HOST {
        return Device::start(name, move || Ok(Box::new(crate::host::HostDev(kind)) as Box<dyn Driver>));
    }
    let id = id.to_string();
    Device::start(name, move || ascom_driver(kind, &id))
}

// ---------------------------------------------------------------------------
// Simulated devices
// ---------------------------------------------------------------------------
struct SimDev {
    kind: Kind,
    w: Shared,
    target: Option<i32>,
}

impl Driver for SimDev {
    fn poll(&mut self) -> Result<State, String> {
        let mut w = self.w.lock().unwrap();
        Ok(match self.kind {
            Kind::Focuser => {
                if let Some(t) = self.target {
                    let d = (t - w.focuser).clamp(-900, 900);
                    w.move_focuser(d);
                    if w.focuser == t {
                        self.target = None;
                    }
                }
                State::Focuser { pos: w.focuser, max: 60_000, moving: self.target.is_some(), step_um: None }
            }
            Kind::FilterWheel => State::FilterWheel { names: ["L", "R", "G", "B", "Ha"].iter().map(|s| s.to_string()).collect(), pos: Some(w.filter) },
            Kind::Rotator => State::Rotator { angle: w.angle, moving: false },
            _ => State::Mount(MountState {
                ra: w.ra,
                dec: w.dec,
                tracking: w.tracking,
                can_slew: true,
                sidereal: 2.2,
                lat: 50.4,
                of_date: false,
                ..Default::default()
            }),
        })
    }
    fn run(&mut self, c: &Cmd) -> Result<(), String> {
        let mut w = self.w.lock().unwrap();
        match c {
            Cmd::Move(p) => self.target = Some(*p),
            Cmd::Filter(i) => w.filter = *i,
            Cmd::Slew(ra, dec) => (w.ra, w.dec) = (*ra, *dec + 40.0 / 3600.0),
            Cmd::Offset(e, n) => (w.ra, w.dec) = offset(w.ra, w.dec, *e, *n),
            Cmd::Track => w.tracking = true,
            Cmd::Stop => self.target = None,
        }
        Ok(())
    }
}

/// Coordinates `e` and `n` arcseconds away.
pub fn offset(ra: f64, dec: f64, e: f64, n: f64) -> (f64, f64) {
    let d = (dec + n / 3600.0).clamp(-89.9, 89.9);
    ((ra + e / 3600.0 / 15.0 / dec.to_radians().cos().max(0.01)).rem_euclid(24.0), d)
}

// ---------------------------------------------------------------------------
// ASCOM devices
// ---------------------------------------------------------------------------
#[cfg(not(windows))]
fn ascom_driver(_: Kind, _: &str) -> Result<Box<dyn Driver>, String> {
    Err("ASCOM is Windows only".into())
}

#[cfg(windows)]
use crate::ascom::win::{self, Disp};

#[cfg(windows)]
struct AscomDev {
    kind: Kind,
    d: Disp,
    max: i32,
    step_um: Option<f64>,
    names: Vec<String>,
    of_date: bool,
    lat: f64,
    can_async: bool,
    can_slew: bool,
}

#[cfg(windows)]
fn ascom_driver(kind: Kind, progid: &str) -> Result<Box<dyn Driver>, String> {
    let d = Disp::create(progid)?;
    d.put("Connected", win::v_bool(true)).map_err(|e| format!("could not connect (is it switched on, and closed in other software?): {e}"))?;
    let mut a = AscomDev { kind, d, max: 0, step_um: None, names: Vec::new(), of_date: false, lat: 0.0, can_async: false, can_slew: false };
    match kind {
        Kind::Focuser => {
            if !a.d.get_bool("Absolute").unwrap_or(true) {
                return Err("This focuser can't report its position, so the app can't use it.".into());
            }
            a.max = a.d.get_i32("MaxStep")?;
            a.step_um = a.d.get_f64("StepSize").ok().filter(|s| *s > 0.0);
            // a focuser that corrects itself for temperature would fight the test
            if a.d.get_bool("TempComp").unwrap_or(false) {
                let _ = a.d.put("TempComp", win::v_bool(false));
            }
        }
        Kind::FilterWheel => a.names = a.d.get_strings("Names")?,
        Kind::Mount => {
            a.can_async = a.d.get_bool("CanSlewAsync").unwrap_or(false);
            a.can_slew = a.can_async || a.d.get_bool("CanSlew").unwrap_or(false);
            // 2 = J2000; 1 (and "other") = the date's own coordinates
            a.of_date = a.d.get_i32("EquatorialSystem").unwrap_or(1) != 2;
            a.lat = a.d.get_f64("SiteLatitude").unwrap_or(0.0);
        }
        _ => {}
    }
    Ok(Box::new(a))
}

#[cfg(windows)]
impl AscomDev {
    fn slew(&self, ra: f64, dec: f64) -> Result<(), String> {
        if !self.can_slew {
            return Err("This mount can't be pointed by software.".into());
        }
        if self.d.get_bool("AtPark").unwrap_or(false) {
            return Err("The mount is parked. Unpark it in your mount software first.".into());
        }
        if !self.d.get_bool("Tracking").unwrap_or(true) {
            self.d.put("Tracking", win::v_bool(true))?;
        }
        let m = if self.can_async { "SlewToCoordinatesAsync" } else { "SlewToCoordinates" };
        self.d.call(m, vec![win::v_f64(ra), win::v_f64(dec)]).map(|_| ())
    }
}

#[cfg(windows)]
impl Driver for AscomDev {
    fn poll(&mut self) -> Result<State, String> {
        let d = &self.d;
        Ok(match self.kind {
            Kind::Focuser => State::Focuser { pos: d.get_i32("Position")?, max: self.max, moving: d.get_bool("IsMoving")?, step_um: self.step_um },
            Kind::FilterWheel => {
                let p = d.get_i32("Position")?;
                State::FilterWheel { names: self.names.clone(), pos: (p >= 0).then_some(p as usize) }
            }
            Kind::Rotator => State::Rotator { angle: d.get_f64("Position")?, moving: d.get_bool("IsMoving").unwrap_or(false) },
            _ => State::Mount(MountState {
                ra: d.get_f64("RightAscension")?,
                dec: d.get_f64("Declination")?,
                slewing: d.get_bool("Slewing").unwrap_or(false),
                tracking: d.get_bool("Tracking").unwrap_or(true),
                parked: d.get_bool("AtPark").unwrap_or(false),
                can_slew: self.can_slew,
                sidereal: d.get_f64("SiderealTime").unwrap_or(0.0),
                lat: self.lat,
                of_date: self.of_date,
            }),
        })
    }
    fn run(&mut self, c: &Cmd) -> Result<(), String> {
        match (self.kind, c) {
            (Kind::Focuser, Cmd::Move(p)) => self.d.call("Move", vec![win::v_i32((*p).clamp(0, self.max))]).map(|_| ()),
            (Kind::Focuser, Cmd::Stop) => self.d.call("Halt", vec![]).map(|_| ()),
            (Kind::FilterWheel, Cmd::Filter(i)) => self.d.put("Position", win::v_i16(*i as i16)),
            (Kind::Mount, Cmd::Slew(ra, dec)) => self.slew(*ra, *dec),
            (Kind::Mount, Cmd::Offset(e, n)) => {
                let (ra0, dec0) = (self.d.get_f64("RightAscension")?, self.d.get_f64("Declination")?);
                let (ra, dec) = offset(ra0, dec0, *e, *n);
                // a small correction must never turn into a meridian flip
                if let (Ok(now), Ok(then)) = (
                    self.d.get_i32("SideOfPier"),
                    self.d.call("DestinationSideOfPier", vec![win::v_f64(ra), win::v_f64(dec)]).and_then(|v| i32::try_from(&v).map_err(|e| e.to_string())),
                ) {
                    if now >= 0 && then >= 0 && now != then {
                        return Err("The star is at the meridian, and this move would flip the mount. Pick a star further east or west.".into());
                    }
                }
                self.slew(ra, dec)
            }
            (Kind::Mount, Cmd::Track) => self.d.put("Tracking", win::v_bool(true)),
            (Kind::Mount, Cmd::Stop) => self.d.call("AbortSlew", vec![]).map(|_| ()),
            (_, Cmd::Stop) => Ok(()),
            _ => Err("not something this device can do".into()),
        }
    }
}

#[cfg(windows)]
impl Drop for AscomDev {
    fn drop(&mut self) {
        let _ = self.d.put("Connected", win::v_bool(false));
    }
}

// ---------------------------------------------------------------------------
// Camera
// ---------------------------------------------------------------------------
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CamInfo {
    pub name: String,
    pub w: usize,
    pub h: usize,
    pub px_um: f64,
    pub exp_min: f64,
    pub exp_max: f64,
    /// Lowest, highest, current.
    pub gain: Option<(i32, i32, i32)>,
    pub color: bool,
    /// The brightest value a pixel can have.
    pub max_adu: u16,
}

impl CamInfo {
    pub fn eight_bit(&self) -> bool {
        (1..=255).contains(&self.max_adu)
    }
}

/// Some drivers give a wrong MaxADU. If a picture has brighter pixels than
/// `max` (the value in use), this is a better one. `wrong`: the driver's value
/// is already known to be wrong.
pub fn better_max<T: Copy + Into<i32>>(px: &[T], bin: usize, max: u16, wrong: bool) -> Option<u16> {
    let top = px.iter().map(|&v| v.into()).max().unwrap_or(0);
    // binning may add pixels up: that says nothing about a single one
    if !wrong && top <= max as i32 * (bin * bin) as i32 {
        return None;
    }
    // many pixels stuck at the top of a 10, 12 or 14-bit range: that is it
    let full = [1023, 4095, 16383].into_iter().find(|&l| l == top && px.iter().filter(|&&v| v.into() == l).count() >= 20);
    let new = match full {
        Some(l) if bin == 1 => l as u16,
        _ if top > max as i32 => 65535,
        _ => return None,
    };
    (new != max).then_some(new)
}

/// x, y, width, height on the unbinned sensor.
pub type Roi = (usize, usize, usize, usize);

pub trait StarCam {
    fn info(&self) -> CamInfo;
    fn shoot(&mut self, roi: Option<Roi>, bin: usize, exp_s: f64, cancel: &AtomicBool) -> Result<Raw, String>;
    fn set_gain(&mut self, _: i32) -> Result<(), String> {
        Ok(())
    }
}

pub struct SimCam(pub Shared, pub bool);

impl StarCam for SimCam {
    fn info(&self) -> CamInfo {
        let w = self.0.lock().unwrap();
        CamInfo { name: "Simulator".into(), w: w.w, h: w.h, px_um: 7.52, exp_min: 0.001, exp_max: 60.0, gain: Some((0, 300, w.gain)), color: false, max_adu: 65535 }
    }
    fn set_gain(&mut self, g: i32) -> Result<(), String> {
        self.0.lock().unwrap().gain = g.clamp(0, 300);
        Ok(())
    }
    fn shoot(&mut self, roi: Option<Roi>, bin: usize, exp_s: f64, cancel: &AtomicBool) -> Result<Raw, String> {
        if cancel.load(Ordering::Relaxed) {
            return Err(STOPPED.into());
        }
        if self.1 {
            // real time, but don't make people wait for a simulator
            std::thread::sleep(Duration::from_secs_f64((exp_s * 0.4).min(0.8)));
        }
        Ok(self.0.lock().unwrap().shoot(roi, bin, exp_s))
    }
}

/// Open a camera. Must be called on the thread that will use it.
pub fn open_camera(id: &str, name: &str, world: &Shared, real_time: bool) -> Result<Box<dyn StarCam>, String> {
    if id == SIM {
        return Ok(Box::new(SimCam(world.clone(), real_time)));
    }
    if id == crate::host::HOST {
        return Ok(Box::new(crate::host::HostCam::open()?));
    }
    ascom_camera(id, name)
}

#[cfg(not(windows))]
fn ascom_camera(_: &str, _: &str) -> Result<Box<dyn StarCam>, String> {
    Err("ASCOM is Windows only".into())
}

#[cfg(windows)]
fn ascom_camera(id: &str, name: &str) -> Result<Box<dyn StarCam>, String> {
    let d = Disp::create(id)?;
    d.put("Connected", win::v_bool(true)).map_err(|e| format!("could not connect (is it switched on, and closed in other software?): {e}"))?;
    let (w, h) = (d.get_i32("CameraXSize")? as usize, d.get_i32("CameraYSize")? as usize);
    let sensor = crate::ascom::Sensor::from_ascom(d.get_i32("SensorType").unwrap_or(0), 0, 0);
    let gain = match (d.get_i32("GainMin"), d.get_i32("GainMax"), d.get_i32("Gain")) {
        (Ok(a), Ok(b), Ok(g)) if b > a => Some((a, b, g)),
        _ => None,
    };
    let max_adu = d.get_i32("MaxADU").unwrap_or(65535).clamp(255, 65535) as u16;
    let info = CamInfo {
        name: name.into(),
        w,
        h,
        px_um: d.get_f64("PixelSizeX").unwrap_or(0.0),
        exp_min: d.get_f64("ExposureMin").unwrap_or(0.001),
        exp_max: d.get_f64("ExposureMax").unwrap_or(60.0),
        gain,
        color: sensor != crate::ascom::Sensor::Mono,
        max_adu,
    };
    let max_bin = d.get_i32("MaxBinX").unwrap_or(1).max(1) as usize;
    crate::log::log(&format!("star camera: {info:?} MaxADU {max_adu} MaxBin {max_bin}"));
    // some drivers offer the bit depth here
    match d.get_list("ReadoutModes") {
        Ok(m) => crate::log::log(&format!("star camera: readout modes {m:?}, now {:?}", d.get_i32("ReadoutMode"))),
        Err(e) => crate::log::log(&format!("star camera: no readout modes ({e})")),
    }
    Ok(Box::new(AscomCam { d, info, max_wrong: false, max_bin, crop_ok: true, bin_ok: true }))
}

#[cfg(windows)]
struct AscomCam {
    d: Disp,
    info: CamInfo,
    /// The pictures showed that the driver's MaxADU is wrong.
    max_wrong: bool,
    max_bin: usize,
    /// The driver accepts partial frames / binning (found out by trying).
    crop_ok: bool,
    bin_ok: bool,
}

#[cfg(windows)]
impl AscomCam {
    fn expose(&mut self, r: Roi, bin: usize, exp_s: f64, cancel: &AtomicBool) -> Result<Raw, String> {
        let d = &self.d;
        // BinX, BinY and Gain are 16-bit in ASCOM; some drivers insist on it
        let b = win::v_i16(bin as i16);
        let r1 = d.put("BinX", b);
        if bin > 1 {
            r1?;
        }
        let _ = d.put("BinY", win::v_i16(bin as i16));
        // shrink to nothing first, so no order of these is ever out of bounds
        d.put("StartX", win::v_i32(0))?;
        d.put("StartY", win::v_i32(0))?;
        d.put("NumX", win::v_i32((r.2 / bin) as i32))?;
        d.put("NumY", win::v_i32((r.3 / bin) as i32))?;
        d.put("StartX", win::v_i32((r.0 / bin) as i32))?;
        d.put("StartY", win::v_i32((r.1 / bin) as i32))?;
        let t0 = Instant::now();
        d.call("StartExposure", vec![win::v_f64(exp_s), win::v_bool(true)])?;
        let limit = Duration::from_secs_f64(exp_s * 1.5 + 45.0);
        while !d.get_bool("ImageReady")? {
            if cancel.load(Ordering::Relaxed) {
                let _ = d.call("AbortExposure", vec![]);
                return Err(STOPPED.into());
            }
            if t0.elapsed() > limit {
                let _ = d.call("AbortExposure", vec![]);
                return Err("The camera did not deliver a picture in time.".into());
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let (px, nx, ny, planes) = win::image_array(d)?;
        if let Some(m) = better_max(&px, bin, self.info.max_adu, self.max_wrong) {
            crate::log::log(&format!("star camera: the driver's highest value is {}, but the picture says {m}", self.info.max_adu));
            self.info.max_adu = m;
            self.max_wrong = true;
        }
        let (mut w, mut h, mut bin, mut data) = (nx, ny, bin, Vec::new());
        if planes >= 3 {
            let n = nx * ny;
            data = (0..n).map(|i| ((px[i] + px[i + n] + px[i + 2 * n]) / 3).clamp(0, 65535) as u16).collect();
        } else if self.info.color && bin == 1 {
            // one-shot colour: each 2x2 cell becomes one grey pixel
            (w, h, bin) = (nx / 2, ny / 2, 2);
            data.reserve(w * h);
            for y in 0..h {
                for x in 0..w {
                    let i = 2 * y * nx + 2 * x;
                    data.push(((px[i] + px[i + 1] + px[i + nx] + px[i + nx + 1]) / 4).clamp(0, 65535) as u16);
                }
            }
        } else {
            data = px.iter().map(|&v| v.clamp(0, 65535) as u16).collect();
        }
        let mut raw = Raw {
            w,
            h,
            x0: r.0 / bin,
            y0: r.1 / bin,
            full_w: self.info.w / bin,
            full_h: self.info.h / bin,
            bin,
            max: self.info.max_adu,
            data,
            t0,
        };
        // a driver may ignore the crop and send everything
        if (raw.w, raw.h) == (raw.full_w, raw.full_h) && r != (0, 0, self.info.w, self.info.h) {
            (raw.x0, raw.y0) = (0, 0);
            raw = crop(&raw, (r.0 / bin, r.1 / bin, r.2 / bin, r.3 / bin));
        }
        Ok(raw)
    }
}

#[cfg(windows)]
impl StarCam for AscomCam {
    fn info(&self) -> CamInfo {
        self.info.clone()
    }
    fn set_gain(&mut self, g: i32) -> Result<(), String> {
        self.d.put("Gain", win::v_i16(g.clamp(0, i16::MAX as i32) as i16))?;
        if let Some(x) = &mut self.info.gain {
            x.2 = g;
        }
        Ok(())
    }
    fn shoot(&mut self, roi: Option<Roi>, bin: usize, exp_s: f64, cancel: &AtomicBool) -> Result<Raw, String> {
        let all = (0, 0, self.info.w, self.info.h);
        let exp_s = exp_s.clamp(self.info.exp_min, self.info.exp_max);
        let bin = if self.bin_ok { bin.min(self.max_bin).max(1) } else { 1 };
        let want = roi.unwrap_or(all);
        let first = if self.crop_ok { want } else { all };
        let r = match self.expose(first, bin, exp_s, cancel) {
            Err(e) if e != STOPPED && (first != all || bin > 1) => {
                crate::log::log(&format!("star camera: crop {first:?} bin {bin} refused ({e}); using the whole frame"));
                let r = self.expose(all, 1, exp_s, cancel)?;
                self.crop_ok &= first == all;
                self.bin_ok &= bin == 1;
                r
            }
            r => r?,
        };
        // the driver would not crop: do it here
        Ok(if want != all && r.w * r.bin > want.2 + 2 * r.bin { crop(&r, (want.0 / r.bin, want.1 / r.bin, want.2 / r.bin, want.3 / r.bin)) } else { r })
    }
}

#[cfg(windows)]
impl Drop for AscomCam {
    fn drop(&mut self) {
        // leave the camera as other software expects to find it
        let _ = self.d.put("BinX", win::v_i16(1));
        let _ = self.d.put("BinY", win::v_i16(1));
        let _ = self.d.put("StartX", win::v_i32(0));
        let _ = self.d.put("StartY", win::v_i32(0));
        let _ = self.d.put("NumX", win::v_i32(self.info.w as i32));
        let _ = self.d.put("NumY", win::v_i32(self.info.h as i32));
        let _ = self.d.put("Connected", win::v_bool(false));
    }
}

/// Cut a piece out of a frame; `r` is in the frame's own (binned) sensor pixels.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn crop(raw: &Raw, r: Roi) -> Raw {
    let (x, y) = (r.0.saturating_sub(raw.x0).min(raw.w), r.1.saturating_sub(raw.y0).min(raw.h));
    let (w, h) = (r.2.min(raw.w - x), r.3.min(raw.h - y));
    let mut data = Vec::with_capacity(w * h);
    for j in y..y + h {
        data.extend_from_slice(&raw.data[j * raw.w + x..j * raw.w + x + w]);
    }
    Raw { w, h, x0: raw.x0 + x, y0: raw.y0 + y, data, ..*raw }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_highest_value_is_noticed() {
        // honest 8-bit and 16-bit cameras are left alone
        assert_eq!(better_max(&[3, 255, 255], 1, 255, false), None);
        assert_eq!(better_max(&[900, 40_000], 1, 65535, false), None);
        // 2x2 binning that adds up is no proof
        assert_eq!(better_max(&[900], 2, 255, false), None);
        // 16-bit pictures from a driver that says 255
        assert_eq!(better_max(&[30, 900], 1, 255, false), Some(65535));
        assert_eq!(better_max(&[1100], 2, 255, false), Some(65535));
        // a 12-bit camera shows its real top once something is overexposed
        assert_eq!(better_max(&[4095; 30], 1, 255, false), Some(4095));
        assert_eq!(better_max(&[4095; 30], 1, 65535, true), Some(4095));
        assert_eq!(better_max(&[4095; 30], 1, 4095, true), None);
        // but a brighter picture later overrules that
        assert_eq!(better_max(&[20_000], 1, 4095, true), Some(65535));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "needs an ASCOM camera driver: BRIGHTCAL_TEST_CAMERA=<id>"]
    fn readout_modes_can_be_read() {
        win::com_init();
        let d = Disp::create(&std::env::var("BRIGHTCAL_TEST_CAMERA").unwrap()).unwrap();
        let m = d.get_list("ReadoutModes");
        println!("{m:?}");
        assert!(!m.unwrap().is_empty());
    }
    use crate::star_sim::World;

    #[test]
    fn offsets_are_arcseconds_on_the_sky() {
        let (ra, dec) = offset(3.0, 60.0, 3600.0, 1800.0);
        // one degree east at declination 60 is two degrees of right ascension
        assert!(((ra - 3.0) * 15.0 - 2.0).abs() < 1e-6);
        assert!((dec - 60.5).abs() < 1e-9);
        assert!(offset(23.999, 0.0, 3600.0, 0.0).0 < 1.0, "wraps past 24 h");
    }

    #[test]
    fn crops_keep_their_place_on_the_sensor() {
        let raw = Raw { w: 4, h: 3, x0: 10, y0: 20, full_w: 100, full_h: 100, bin: 1, max: 100, data: (0..12).collect(), t0: Instant::now() };
        let c = crop(&raw, (11, 21, 2, 2));
        assert_eq!((c.w, c.h, c.x0, c.y0, c.data), (2, 2, 11, 21, vec![5, 6, 9, 10]));
    }

    #[test]
    fn devices_move_and_can_be_stopped() {
        let world = Arc::new(Mutex::new(World::new(1)));
        let f = open(Kind::Focuser, SIM, "", &world);
        let no = AtomicBool::new(false);
        let s = f.go(Cmd::Move(14_000), Duration::from_secs(20), &no).unwrap();
        assert!(matches!(s, State::Focuser { pos: 14_000, moving: false, .. }), "{s:?}");
        let r = f.go(Cmd::Move(40_000), Duration::from_secs(20), &AtomicBool::new(true));
        assert_eq!(r.unwrap_err(), STOPPED);
        assert!(world.lock().unwrap().focuser < 20_000);
    }
}
