//! Equipment that another program supplies: NINA, when BrightCAL runs inside
//! it as a plugin. The program hands over three functions; everything else
//! (engine, steps, screens) is the same as with ASCOM drivers.

use crate::rig::{self, offset, CamInfo, Cmd, Driver, Kind, MountState, Roi, StarCam, State, STOPPED};
use crate::star::Raw;
use crate::star_sim::{Shared, World};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

/// The id of a device that the host supplies.
pub const HOST: &str = "nina";

/// Takes UTF-8 text from the host.
pub type TextSink = unsafe extern "C" fn(*mut c_void, *const u8, usize);
/// Takes a picture from the host: pixels, width, height, highest value.
pub type PixelSink = unsafe extern "C" fn(*mut c_void, *const u16, u32, u32, u32);

/// What the host can do. All of these return 1 if it worked; if not, the text
/// says why. They are called from BrightCAL's own threads, never the screen's.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Table {
    /// kind, 16 numbers (see `state_of` and `HostCam::read`), text: name, then more lines
    pub state: unsafe extern "C" fn(i32, *mut f64, TextSink, *mut c_void) -> i32,
    /// kind, command, two numbers. Starts a move and returns at once.
    pub run: unsafe extern "C" fn(i32, i32, f64, f64, TextSink, *mut c_void) -> i32,
    /// x, y, width, height (0 = everything), exposure, gain (-1 = as set in the host), cancel
    #[allow(clippy::type_complexity)]
    pub shoot: unsafe extern "C" fn(i32, i32, i32, i32, f64, i32, *const u8, PixelSink, TextSink, *mut c_void) -> i32,
}

static TABLE: Mutex<Option<Table>> = Mutex::new(None);

#[allow(dead_code)] // only the plugin does this
/// Give (or take away) the host's functions.
pub fn set(t: Option<Table>) {
    *TABLE.lock().unwrap_or_else(|e| e.into_inner()) = t;
}
fn table() -> Result<Table, String> {
    TABLE.lock().unwrap_or_else(|e| e.into_inner()).ok_or_else(|| "NINA is not there any more.".into())
}
/// Does BrightCAL run inside another program?
pub fn active() -> bool {
    table().is_ok()
}

/// The simulated telescope. The plugin can also offer it to NINA as a set of
/// devices, so that everything goes the long way round, through NINA.
pub fn world() -> Shared {
    static W: OnceLock<Shared> = OnceLock::new();
    W.get_or_init(|| {
        let var = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<f64>().ok());
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(1);
        let mut w = World::new(var("BRIGHTCAL_SIM_SEED").map(|v| v as u64).unwrap_or(seed));
        w.air = var("BRIGHTCAL_SIM_AIR").unwrap_or(0.0) as f32;
        Arc::new(Mutex::new(w))
    })
    .clone()
}

fn number(k: Kind) -> i32 {
    match k {
        Kind::Camera => 0,
        Kind::Focuser => 1,
        Kind::FilterWheel => 2,
        Kind::Rotator => 3,
        Kind::Mount => 4,
    }
}

#[derive(Default)]
struct Got {
    text: Vec<u8>,
    data: Vec<u16>,
    w: usize,
    h: usize,
    max: u32,
}
impl Got {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.text).into_owned()
    }
    fn at(&mut self) -> *mut c_void {
        self as *mut Got as *mut c_void
    }
}
unsafe extern "C" fn take_text(g: *mut c_void, p: *const u8, n: usize) {
    if !g.is_null() && !p.is_null() {
        (*(g as *mut Got)).text = std::slice::from_raw_parts(p, n).to_vec();
    }
}
unsafe extern "C" fn take_pixels(g: *mut c_void, p: *const u16, w: u32, h: u32, max: u32) {
    if !g.is_null() && !p.is_null() {
        let g = &mut *(g as *mut Got);
        (g.w, g.h, g.max) = (w as usize, h as usize, max);
        g.data = std::slice::from_raw_parts(p, g.w * g.h).to_vec();
    }
}

fn read(k: Kind) -> Result<([f64; 16], Vec<String>), String> {
    let t = table()?;
    let (mut n, mut g) = ([0.0; 16], Got::default());
    let ok = unsafe { (t.state)(number(k), n.as_mut_ptr(), take_text, g.at()) } == 1;
    if !ok {
        return Err(g.text());
    }
    Ok((n, g.text().lines().map(str::to_string).collect()))
}

/// The host's name for its device, if it is connected and free; else why not.
pub fn name_of(k: Kind) -> Result<String, String> {
    read(k).map(|(_, t)| t.into_iter().next().unwrap_or_default())
}

pub struct HostDev(pub Kind);

impl HostDev {
    fn send(&self, cmd: i32, a: f64, b: f64) -> Result<(), String> {
        let t = table()?;
        let mut g = Got::default();
        if unsafe { (t.run)(number(self.0), cmd, a, b, take_text, g.at()) } == 1 {
            Ok(())
        } else {
            Err(g.text())
        }
    }
}

fn state_of(k: Kind, n: &[f64; 16], text: Vec<String>) -> State {
    match k {
        Kind::Focuser => State::Focuser { pos: n[0] as i32, max: n[1] as i32, moving: n[2] != 0.0, step_um: (n[3].is_finite() && n[3] > 0.0).then_some(n[3]) },
        Kind::FilterWheel => State::FilterWheel { names: text.into_iter().skip(1).collect(), pos: (n[0] >= 0.0).then_some(n[0] as usize) },
        Kind::Rotator => State::Rotator { angle: n[0], moving: n[1] != 0.0 },
        _ => State::Mount(MountState {
            ra: n[0],
            dec: n[1],
            slewing: n[2] != 0.0,
            tracking: n[3] != 0.0,
            parked: n[4] != 0.0,
            can_slew: n[5] != 0.0,
            sidereal: n[6],
            lat: n[7],
            of_date: n[8] != 0.0,
        }),
    }
}

impl Driver for HostDev {
    fn poll(&mut self) -> Result<State, String> {
        read(self.0).map(|(n, t)| state_of(self.0, &n, t))
    }
    fn run(&mut self, c: &Cmd) -> Result<(), String> {
        match (self.0, c) {
            (Kind::Focuser, Cmd::Move(p)) => self.send(1, *p as f64, 0.0),
            (Kind::FilterWheel, Cmd::Filter(i)) => self.send(2, *i as f64, 0.0),
            (Kind::Mount, Cmd::Slew(ra, dec)) => self.send(3, *ra, *dec),
            // the host refuses this one if it would flip the mount
            (Kind::Mount, Cmd::Offset(e, n)) => match self.poll()? {
                State::Mount(m) => {
                    let (ra, dec) = offset(m.ra, m.dec, *e, *n);
                    self.send(4, ra, dec)
                }
                _ => Err("The mount is not answering.".into()),
            },
            (Kind::Mount, Cmd::Track) => self.send(5, 0.0, 0.0),
            (_, Cmd::Stop) => self.send(0, 0.0, 0.0),
            _ => Err("not something this device can do".into()),
        }
    }
}

pub struct HostCam {
    info: CamInfo,
    gain: i32,
    /// The pictures showed that the host's bit depth is wrong.
    max_wrong: bool,
    /// The camera delivers the part asked for (found out by trying).
    crop_ok: bool,
}

impl HostCam {
    pub fn open() -> Result<HostCam, String> {
        let (n, t) = read(Kind::Camera)?;
        if n[0] < 64.0 || n[1] < 64.0 {
            return Err("NINA does not know the size of the camera's pictures. Reconnect the camera there.".into());
        }
        let info = CamInfo {
            name: t.into_iter().next().unwrap_or_default(),
            w: n[0] as usize,
            h: n[1] as usize,
            px_um: if n[2].is_finite() { n[2] } else { 0.0 },
            exp_min: if n[3] > 0.0 { n[3] } else { 0.001 },
            exp_max: if n[4] > 1.0 { n[4] } else { 60.0 },
            gain: (n[6] > n[5]).then_some((n[5] as i32, n[6] as i32, n[7] as i32)),
            color: n[8] != 0.0,
            max_adu: ((1u32 << n[9].clamp(8.0, 16.0) as u32) - 1) as u16,
        };
        crate::log::log(&format!("star camera from the host: {info:?}, crops {}", n[10] != 0.0));
        Ok(HostCam { info, gain: -1, max_wrong: false, crop_ok: n[10] != 0.0 })
    }

    /// One picture, never binned by the camera: drivers differ in whether
    /// binning adds up or averages, and in what crops then mean.
    fn expose(&mut self, r: Option<Roi>, exp_s: f64, cancel: &AtomicBool) -> Result<Raw, String> {
        let t = table()?;
        let mut g = Got::default();
        let (x, y, w, h) = r.unwrap_or((0, 0, 0, 0));
        let t0 = Instant::now();
        // an AtomicBool is one byte, 0 or 1, and outlives this call
        let ok = unsafe { (t.shoot)(x as i32, y as i32, w as i32, h as i32, exp_s, self.gain, cancel.as_ptr() as *const u8, take_pixels, take_text, g.at()) } == 1;
        if cancel.load(Ordering::Relaxed) {
            return Err(STOPPED.into());
        }
        if !ok {
            return Err(g.text());
        }
        let bits = g.max.clamp(255, 65535) as u16;
        if !self.max_wrong && bits != self.info.max_adu {
            self.info.max_adu = bits;
        }
        if let Some(m) = rig::better_max(&g.data, 1, self.info.max_adu, self.max_wrong) {
            crate::log::log(&format!("star camera: highest value {} given, but the picture says {m}", self.info.max_adu));
            self.info.max_adu = m;
            self.max_wrong = true;
        }
        let (fw, fh) = (self.info.w, self.info.h);
        let (x0, y0) = match r {
            Some(r) if (g.w, g.h) == (r.2, r.3) => (r.0, r.1),
            None => (0, 0),
            // everything came although a part was asked for
            Some(_) if g.w + 64 > fw && g.h + 64 > fh => (0, 0),
            Some(r) => return Err(format!("The camera delivered {} x {} px instead of {} x {}.", g.w, g.h, r.2, r.3)),
        };
        Ok(Raw { w: g.w, h: g.h, x0, y0, full_w: fw, full_h: fh, bin: 1, max: self.info.max_adu, data: g.data, t0 })
    }
}

/// Average `b` x `b` pixels into one.
fn binned(r: &Raw, b: usize) -> Raw {
    if b < 2 {
        return Raw { data: r.data.clone(), ..*r };
    }
    let (w, h) = (r.w / b, r.h / b);
    let mut data = Vec::with_capacity(w * h);
    let n = (b * b) as u32;
    for y in 0..h {
        let rows: Vec<&[u16]> = (0..b).map(|j| &r.data[(y * b + j) * r.w..][..w * b]).collect();
        for x in 0..w {
            let s: u32 = rows.iter().map(|q| q[x * b..(x + 1) * b].iter().map(|&v| v as u32).sum::<u32>()).sum();
            data.push((s / n) as u16);
        }
    }
    Raw { w, h, x0: r.x0 / b, y0: r.y0 / b, full_w: r.full_w / b, full_h: r.full_h / b, bin: r.bin * b, data, ..*r }
}

impl StarCam for HostCam {
    fn info(&self) -> CamInfo {
        self.info.clone()
    }
    fn set_gain(&mut self, g: i32) -> Result<(), String> {
        self.gain = g;
        if let Some(x) = &mut self.info.gain {
            x.2 = g;
        }
        Ok(())
    }
    fn shoot(&mut self, roi: Option<Roi>, bin: usize, exp_s: f64, cancel: &AtomicBool) -> Result<Raw, String> {
        let exp_s = exp_s.clamp(self.info.exp_min, self.info.exp_max);
        let part = roi.filter(|_| self.crop_ok);
        let r = match self.expose(part, exp_s, cancel) {
            Err(e) if e != STOPPED && part.is_some() => {
                crate::log::log(&format!("star camera: crop {part:?} failed ({e}); trying the whole frame"));
                let r = self.expose(None, exp_s, cancel)?;
                self.crop_ok = false;
                r
            }
            r => r?,
        };
        let r = match roi {
            Some(q) if (r.w, r.h) != (q.2, q.3) => rig::crop(&r, q),
            _ => r,
        };
        // one-shot colour: each 2x2 cell becomes one grey pixel
        let b = if self.info.color { bin.max(2) } else { bin.max(1) };
        Ok(if b > 1 { binned(&r, b) } else { r })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binning_averages_and_keeps_the_place() {
        let r = Raw { w: 5, h: 4, x0: 32, y0: 16, full_w: 100, full_h: 60, bin: 1, max: 65535, data: (0..20).map(|v| v * 3000).collect(), t0: Instant::now() };
        let b = binned(&r, 2);
        assert_eq!((b.w, b.h, b.x0, b.y0, b.full_w, b.full_h, b.bin), (2, 2, 16, 8, 50, 30, 2));
        assert_eq!(b.data[0] as u32, (3000 + 5 * 3000 + 6 * 3000) / 4);
    }
}
