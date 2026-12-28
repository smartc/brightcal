//! ASCOM cameras (Windows). Any camera with an ASCOM driver works: ZWO, QHY,
//! Player One, ToupTek, Altair, the ASCOM simulators... The driver is
//! reached through COM late binding (IDispatch), so BrightCAL links no
//! vendor code: users install the ASCOM Platform and their camera maker's
//! ASCOM driver.
//!
//! All COM objects live on one worker thread per camera (STA, as ASCOM
//! drivers expect); `AscomSource` talks to it over channels, like the UVC
//! backend.

use crate::camera::SensorInfo;
use crate::source::{ControlSpec, Frame, Source};
use std::sync::mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::time::{Duration, Instant};

pub const ASCOM_URL: &str = "https://ascom-standards.org/";

// ---------------------------------------------------------------------------
// Pixel conversion (pure, tested)
// ---------------------------------------------------------------------------
/// How the sensor's pixels are arranged (ASCOM SensorType + Bayer offset).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sensor {
    Mono,
    /// Full colour image array (3 planes).
    Color,
    /// RGGB Bayer mosaic shifted by (offset x, offset y).
    Rggb(u32, u32),
}

impl Sensor {
    /// From ASCOM SensorType (0 mono, 1 colour, 2 RGGB, ...) and BayerOffsetX/Y.
    pub fn from_ascom(sensor_type: i32, ox: i32, oy: i32) -> Sensor {
        match sensor_type {
            1 => Sensor::Color,
            2 => Sensor::Rggb(ox.max(0) as u32 & 1, oy.max(0) as u32 & 1),
            _ => Sensor::Mono,
        }
    }
}

/// Convert an ASCOM ImageArray to an 8-bit frame. `data` is laid out with x
/// varying fastest (ImageArray(x, y[, plane])), values 0..=max_adu. Bayer
/// images are debayered by 2x2 super-pixels (half size: fast and plenty for
/// collimation).
pub fn convert(data: &[i32], nx: usize, ny: usize, planes: usize, max_adu: i32, sensor: Sensor, seq: u64) -> Frame {
    let k = 255.0 / max_adu.max(1) as f32;
    let px = |v: i32| ((v as f32) * k).clamp(0.0, 255.0) as u8;
    match sensor {
        Sensor::Color if planes >= 3 => {
            let mut out = vec![0u8; nx * ny * 3];
            for y in 0..ny {
                for x in 0..nx {
                    for c in 0..3 {
                        out[(y * nx + x) * 3 + c] = px(data[x + y * nx + c * nx * ny]);
                    }
                }
            }
            Frame { w: nx, h: ny, channels: 3, data: out, seq }
        }
        Sensor::Rggb(ox, oy) if nx >= 2 && ny >= 2 => {
            let (w, h) = (nx / 2, ny / 2);
            let mut out = vec![0u8; w * h * 3];
            let at = |x: usize, y: usize| data[x + y * nx] as f32;
            for by in 0..h {
                for bx in 0..w {
                    let (x0, y0) = (bx * 2, by * 2);
                    // colour of a pixel in the RGGB pattern, after the offset
                    let mut rgb = [0f32; 3];
                    let mut n = [0f32; 3];
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let (px_, py_) = ((x0 + dx) as u32 + ox, (y0 + dy) as u32 + oy);
                            let c = match (px_ & 1, py_ & 1) {
                                (0, 0) => 0,
                                (1, 1) => 2,
                                _ => 1,
                            };
                            rgb[c] += at(x0 + dx, y0 + dy);
                            n[c] += 1.0;
                        }
                    }
                    for c in 0..3 {
                        out[(by * w + bx) * 3 + c] = ((rgb[c] / n[c].max(1.0)) * k).clamp(0.0, 255.0) as u8;
                    }
                }
            }
            Frame { w, h, channels: 3, data: out, seq }
        }
        _ => {
            let mut out = vec![0u8; nx * ny];
            for y in 0..ny {
                for x in 0..nx {
                    out[y * nx + x] = px(data[x + y * nx]);
                }
            }
            Frame { w: nx, h: ny, channels: 1, data: out, seq }
        }
    }
}

// ---------------------------------------------------------------------------
// Windows: registry, COM, worker
// ---------------------------------------------------------------------------
#[cfg(windows)]
pub(crate) mod win {
    use super::*;
    use windows::core::{BSTR, GUID, HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Com::{
        CLSIDFromProgID, CoCreateInstance, CoInitializeEx, IDispatch, CLSCTX_ALL, COINIT_APARTMENTTHREADED, DISPATCH_FLAGS,
        DISPATCH_METHOD, DISPATCH_PROPERTYGET, DISPATCH_PROPERTYPUT, DISPPARAMS, EXCEPINFO,
    };
    use windows::Win32::System::Ole::{
        SafeArrayAccessData, SafeArrayGetDim, SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayGetVartype, SafeArrayUnaccessData,
        DISPID_PROPERTYPUT,
    };
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, RRF_RT_REG_SZ,
    };
    use windows::Win32::System::Variant::{VARENUM, VARIANT, VT_ARRAY, VT_BOOL, VT_BSTR, VT_DISPATCH, VT_I2, VT_I4, VT_R8, VT_UI2, VT_VARIANT};

    /// Installed ASCOM camera drivers: (ProgID, friendly name).
    pub fn drivers() -> Result<Vec<(String, String)>, String> {
        drivers_of("Camera")
    }

    /// Installed ASCOM drivers of one device type ("Camera", "Focuser",
    /// "FilterWheel", "Rotator", "Telescope").
    pub fn drivers_of(kind: &str) -> Result<Vec<(String, String)>, String> {
        unsafe {
            let mut key = HKEY::default();
            // the ASCOM Profile lives in the 32-bit registry view
            let r = RegOpenKeyExW(HKEY_LOCAL_MACHINE, &HSTRING::from(format!(r"SOFTWARE\ASCOM\{kind} Drivers")), None, KEY_READ | KEY_WOW64_32KEY, &mut key);
            if r != ERROR_SUCCESS && kind != "Camera" {
                return Ok(Vec::new()); // no driver of this type was ever installed
            }
            if r != ERROR_SUCCESS {
                return Err(format!("ASCOM Platform not found (install it from {ASCOM_URL}, then your camera maker's ASCOM driver)"));
            }
            let mut out = Vec::new();
            for i in 0..1000u32 {
                let mut buf = [0u16; 256];
                let mut n = buf.len() as u32;
                if RegEnumKeyExW(key, i, Some(PWSTR(buf.as_mut_ptr())), &mut n, None, None, None, None) != ERROR_SUCCESS {
                    break;
                }
                let progid = String::from_utf16_lossy(&buf[..n as usize]);
                let mut name = [0u16; 256];
                let mut bytes = (name.len() * 2) as u32;
                let r = RegGetValueW(key, &HSTRING::from(progid.as_str()), PCWSTR::null(), RRF_RT_REG_SZ, None, Some(name.as_mut_ptr() as *mut _), Some(&mut bytes));
                let friendly = if r == ERROR_SUCCESS {
                    let len = (bytes as usize / 2).saturating_sub(1);
                    String::from_utf16_lossy(&name[..len])
                } else {
                    progid.clone()
                };
                out.push((progid, friendly));
            }
            let _ = RegCloseKey(key);
            Ok(out)
        }
    }

    fn var<F: FnOnce(&mut windows::Win32::System::Variant::VARIANT_0_0)>(f: F) -> VARIANT {
        let mut v = VARIANT::default();
        unsafe {
            f(&mut v.Anonymous.Anonymous);
        }
        v
    }
    pub fn v_bool(b: bool) -> VARIANT {
        var(|x| {
            x.vt = VT_BOOL;
            x.Anonymous.boolVal = windows::Win32::Foundation::VARIANT_BOOL(if b { -1 } else { 0 });
        })
    }
    pub fn v_i32(i: i32) -> VARIANT {
        var(|x| {
            x.vt = VT_I4;
            x.Anonymous.lVal = i;
        })
    }
    pub fn v_i16(i: i16) -> VARIANT {
        var(|x| {
            x.vt = VT_I2;
            x.Anonymous.iVal = i;
        })
    }
    pub fn v_f64(f: f64) -> VARIANT {
        var(|x| {
            x.vt = VT_R8;
            x.Anonymous.dblVal = f;
        })
    }
    pub fn v_str(s: &str) -> VARIANT {
        var(|x| {
            x.vt = VT_BSTR;
            x.Anonymous.bstrVal = std::mem::ManuallyDrop::new(BSTR::from(s));
        })
    }

    /// The text in a VT_BSTR variant.
    pub fn v_string(v: &VARIANT) -> Option<String> {
        unsafe {
            let inner = &v.Anonymous.Anonymous;
            if inner.vt == VT_BSTR {
                Some((*inner.Anonymous.bstrVal).to_string())
            } else {
                None
            }
        }
    }

    /// A late-bound COM object.
    pub struct Disp(pub IDispatch);

    impl Disp {
        pub fn create(progid: &str) -> Result<Disp, String> {
            unsafe {
                let clsid = CLSIDFromProgID(&HSTRING::from(progid)).map_err(|e| format!("{progid} is not registered: {e}"))?;
                let d: IDispatch = CoCreateInstance(&clsid, None, CLSCTX_ALL).map_err(|e| format!("could not start {progid}: {e}"))?;
                Ok(Disp(d))
            }
        }
        fn id(&self, name: &str) -> Result<i32, String> {
            let w = HSTRING::from(name);
            let p = PCWSTR(w.as_ptr());
            let mut id = 0i32;
            unsafe { self.0.GetIDsOfNames(&GUID::zeroed(), &p, 1, 0x0400, &mut id) }.map_err(|e| format!("{name}: {e}"))?;
            Ok(id)
        }
        fn invoke(&self, name: &str, flags: DISPATCH_FLAGS, args: &mut [VARIANT], put: bool) -> Result<VARIANT, String> {
            let id = self.id(name)?;
            // DISPPARAMS takes the arguments in reverse order
            args.reverse();
            let mut named = DISPID_PROPERTYPUT;
            let params = DISPPARAMS {
                rgvarg: if args.is_empty() { std::ptr::null_mut() } else { args.as_mut_ptr() },
                rgdispidNamedArgs: if put { &mut named } else { std::ptr::null_mut() },
                cArgs: args.len() as u32,
                cNamedArgs: if put { 1 } else { 0 },
            };
            let mut result = VARIANT::default();
            let mut ex = EXCEPINFO::default();
            let r = unsafe { self.0.Invoke(id, &GUID::zeroed(), 0x0400, flags, &params, Some(&mut result), Some(&mut ex), None) };
            match r {
                Ok(()) => Ok(result),
                Err(e) => {
                    let desc = ex.bstrDescription.to_string();
                    Err(if desc.is_empty() { format!("{name}: {e}") } else { format!("{name}: {desc}") })
                }
            }
        }
        pub fn get(&self, name: &str) -> Result<VARIANT, String> {
            self.invoke(name, DISPATCH_PROPERTYGET, &mut [], false)
        }
        pub fn put(&self, name: &str, v: VARIANT) -> Result<(), String> {
            self.invoke(name, DISPATCH_PROPERTYPUT, &mut [v], true).map(|_| ())
        }
        pub fn call(&self, name: &str, mut args: Vec<VARIANT>) -> Result<VARIANT, String> {
            self.invoke(name, DISPATCH_METHOD, &mut args, false)
        }
        pub fn get_i32(&self, name: &str) -> Result<i32, String> {
            let v = self.get(name)?;
            i32::try_from(&v).map_err(|e| format!("{name}: {e}"))
        }
        pub fn get_f64(&self, name: &str) -> Result<f64, String> {
            let v = self.get(name)?;
            f64::try_from(&v).map_err(|e| format!("{name}: {e}"))
        }
        pub fn get_bool(&self, name: &str) -> Result<bool, String> {
            let v = self.get(name)?;
            bool::try_from(&v).map_err(|e| format!("{name}: {e}"))
        }
        /// A property that is a list of texts (FilterWheel.Names).
        pub fn get_strings(&self, name: &str) -> Result<Vec<String>, String> {
            let v = self.get(name)?;
            unsafe {
                let inner = &v.Anonymous.Anonymous;
                if inner.vt.0 & VT_ARRAY.0 == 0 {
                    return Err(format!("{name}: not a list"));
                }
                let sa = inner.Anonymous.parray;
                if sa.is_null() || SafeArrayGetDim(sa) != 1 {
                    return Err(format!("{name}: not a simple list"));
                }
                let n = (SafeArrayGetUBound(sa, 1).unwrap_or(-1) - SafeArrayGetLBound(sa, 1).unwrap_or(0) + 1).max(0) as usize;
                let et = SafeArrayGetVartype(sa).map_err(|e| e.to_string())?;
                let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
                SafeArrayAccessData(sa, &mut p).map_err(|e| e.to_string())?;
                let out = match et {
                    x if x == VT_BSTR => Ok(std::slice::from_raw_parts(p as *const BSTR, n).iter().map(|b| b.to_string()).collect()),
                    x if x == VT_VARIANT => Ok(std::slice::from_raw_parts(p as *const VARIANT, n).iter().map(|v| v_string(v).unwrap_or_default()).collect()),
                    other => Err(format!("{name}: unsupported list type {}", other.0)),
                };
                let _ = SafeArrayUnaccessData(sa);
                out
            }
        }
        /// A list of texts, as an array or as a .NET list (ReadoutModes).
        pub fn get_list(&self, name: &str) -> Result<Vec<String>, String> {
            let v = self.get(name)?;
            let list = unsafe {
                let inner = &v.Anonymous.Anonymous;
                if inner.vt != VT_DISPATCH {
                    return self.get_strings(name);
                }
                Disp((*inner.Anonymous.pdispVal).clone().ok_or_else(|| format!("{name}: empty"))?)
            };
            let n = list.get_i32("Count")?.clamp(0, 100);
            (0..n)
                .map(|i| {
                    let v = list.invoke("Item", DISPATCH_PROPERTYGET | DISPATCH_METHOD, &mut [v_i32(i)], false)?;
                    Ok(v_string(&v).unwrap_or_default())
                })
                .collect()
        }
        pub fn get_str(&self, name: &str) -> Result<String, String> {
            let v = self.get(name)?;
            v_string(&v).ok_or_else(|| format!("{name}: not text"))
        }
    }

    /// Read ImageArray: (values with x fastest, nx, ny, planes).
    pub fn image_array(cam: &Disp) -> Result<(Vec<i32>, usize, usize, usize), String> {
        let v = cam.get("ImageArray")?;
        unsafe {
            let inner = &v.Anonymous.Anonymous;
            let vt = inner.vt;
            if vt.0 & VT_ARRAY.0 == 0 {
                return Err(format!("ImageArray is not an array (type {})", vt.0));
            }
            let sa = inner.Anonymous.parray;
            if sa.is_null() {
                return Err("ImageArray is empty".into());
            }
            let dims = SafeArrayGetDim(sa);
            let len = |d: u32| -> usize { (SafeArrayGetUBound(sa, d).unwrap_or(-1) - SafeArrayGetLBound(sa, d).unwrap_or(0) + 1).max(0) as usize };
            let (nx, ny, planes) = (len(1), len(2), if dims >= 3 { len(3) } else { 1 });
            let n = nx * ny * planes;
            let et: VARENUM = SafeArrayGetVartype(sa).map_err(|e| e.to_string())?;
            let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
            SafeArrayAccessData(sa, &mut p).map_err(|e| e.to_string())?;
            let out: Vec<i32> = match et {
                x if x == VT_I4 => std::slice::from_raw_parts(p as *const i32, n).to_vec(),
                x if x == VT_I2 => std::slice::from_raw_parts(p as *const i16, n).iter().map(|&v| v as u16 as i32).collect(),
                x if x == VT_UI2 => std::slice::from_raw_parts(p as *const u16, n).iter().map(|&v| v as i32).collect(),
                x if x == VT_VARIANT => std::slice::from_raw_parts(p as *const VARIANT, n).iter().map(|v| i32::try_from(v).unwrap_or(0)).collect(),
                other => {
                    let _ = SafeArrayUnaccessData(sa);
                    return Err(format!("unsupported ImageArray element type {}", other.0));
                }
            };
            let _ = SafeArrayUnaccessData(sa);
            Ok((out, nx, ny, planes))
        }
    }

    pub fn com_init() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
    }

    /// Show the ASCOM Chooser for cameras; returns the chosen ProgID.
    pub fn choose(current: &str) -> Result<Option<String>, String> {
        choose_of("Camera", current)
    }

    /// The ASCOM Chooser for any device type.
    pub fn choose_of(kind: &str, current: &str) -> Result<Option<String>, String> {
        std::thread::spawn({
            let (kind, current) = (kind.to_string(), current.to_string());
            move || -> Result<Option<String>, String> {
                com_init();
                let ch = Disp::create("ASCOM.Utilities.Chooser")?;
                ch.put("DeviceType", v_str(&kind))?;
                let r = ch.call("Choose", vec![v_str(&current)])?;
                let s = v_string(&r).unwrap_or_default();
                Ok(if s.is_empty() { None } else { Some(s) })
            }
        })
        .join()
        .map_err(|_| "ASCOM Chooser crashed".to_string())?
    }

    /// Open the driver's own setup dialog (camera must not be in use).
    pub fn setup_dialog(progid: &str) -> Result<(), String> {
        let progid = progid.to_string();
        std::thread::spawn(move || -> Result<(), String> {
            com_init();
            Disp::create(&progid)?.call("SetupDialog", vec![]).map(|_| ())
        })
        .join()
        .map_err(|_| "setup dialog crashed".to_string())?
    }
}

#[cfg(windows)]
pub use win::{choose, choose_of, drivers, drivers_of, setup_dialog};

#[cfg(not(windows))]
pub fn drivers() -> Result<Vec<(String, String)>, String> {
    Err("ASCOM cameras are Windows only".into())
}

#[cfg(not(windows))]
pub fn drivers_of(_: &str) -> Result<Vec<(String, String)>, String> {
    Ok(Vec::new())
}

#[cfg(not(windows))]
pub fn choose_of(_: &str, _: &str) -> Result<Option<String>, String> {
    Err("ASCOM is Windows only".into())
}

#[cfg(not(windows))]
pub fn setup_dialog(_: &str) -> Result<(), String> {
    Err("ASCOM is Windows only".into())
}

// ---------------------------------------------------------------------------
// Source
// ---------------------------------------------------------------------------
enum Req {
    Set(String, f64, bool, Sender<Result<f64, String>>),
    Stop,
}

struct Opened {
    name: String,
    specs: Vec<ControlSpec>,
    sensor: SensorInfo,
}

pub struct AscomSource {
    name: String,
    specs: Vec<ControlSpec>,
    sensor: SensorInfo,
    req: Sender<Req>,
    frames: Receiver<Result<Frame, String>>,
    done: Receiver<()>,
}

#[cfg(windows)]
fn worker(progid: String, req: Receiver<Req>, frames: SyncSender<Result<Frame, String>>, ready: Sender<Result<Opened, String>>, done: Sender<()>) {
    use win::*;
    com_init();
    let setup = || -> Result<(Disp, Opened, i32, i32, Sensor, i32), String> {
        let cam = Disp::create(&progid)?;
        cam.put("Connected", v_bool(true)).map_err(|e| format!("could not connect (is the camera plugged in?): {e}"))?;
        let w = cam.get_i32("CameraXSize")?;
        let h = cam.get_i32("CameraYSize")?;
        let max_adu = cam.get_i32("MaxADU").unwrap_or(65535).max(1);
        let st = cam.get_i32("SensorType").unwrap_or(0);
        let (ox, oy) = (cam.get_i32("BayerOffsetX").unwrap_or(0), cam.get_i32("BayerOffsetY").unwrap_or(0));
        let sensor = Sensor::from_ascom(st, ox, oy);
        let name = cam.get_str("Name").unwrap_or_else(|_| progid.clone());
        let mut specs = Vec::new();
        let (emin, emax) = (cam.get_f64("ExposureMin").unwrap_or(0.0001), cam.get_f64("ExposureMax").unwrap_or(60.0));
        let mut e = ControlSpec::new("exposure", "Exposure (ms)", (emin * 1000.0).max(0.032), (emax * 1000.0).min(10_000.0), 20.0);
        e.log_scale = true;
        e.decimals = 3;
        specs.push(e);
        if let (Ok(gmin), Ok(gmax)) = (cam.get_i32("GainMin"), cam.get_i32("GainMax")) {
            let g = cam.get_i32("Gain").unwrap_or(gmin);
            if gmax > gmin {
                specs.push(ControlSpec::new("gain", "Gain", gmin as f64, gmax as f64, g as f64));
            }
        }
        let maxbin = cam.get_i32("MaxBinX").unwrap_or(1).clamp(1, 4);
        if maxbin > 1 {
            let mut b = ControlSpec::new("bin", "Binning", 0.0, (maxbin - 1) as f64, 0.0);
            b.choices = Some((1..=maxbin).map(|k| format!("{k}x{k}")).collect());
            specs.push(b);
        }
        let px = cam.get_f64("PixelSizeX").ok().map(|p| p as f32).filter(|p| *p > 0.0);
        let sensor_info = SensorInfo { width: w as usize, height: h as usize, pixel_um: px, color: sensor != Sensor::Mono };
        Ok((cam, Opened { name, specs, sensor: sensor_info }, w, h, sensor, max_adu))
    };
    let (cam, opened, w, h, sensor, max_adu) = match setup() {
        Ok(x) => x,
        Err(e) => {
            let _ = ready.send(Err(e));
            let _ = done.send(());
            return;
        }
    };
    let mut exp_ms = opened.specs.iter().find(|s| s.key == "exposure").map(|s| s.value).unwrap_or(20.0);
    let _ = ready.send(Ok(opened));
    let apply_bin = |b: i32| -> Result<(), String> {
        let b = b.max(1);
        cam.put("BinX", v_i32(b))?;
        let _ = cam.put("BinY", v_i32(b));
        cam.put("StartX", v_i32(0))?;
        cam.put("StartY", v_i32(0))?;
        cam.put("NumX", v_i32(w / b))?;
        cam.put("NumY", v_i32(h / b))?;
        Ok(())
    };
    let _ = apply_bin(1);
    let mut seq = 0u64;
    'outer: loop {
        // commands between frames
        loop {
            match req.try_recv() {
                Ok(Req::Set(k, v, _auto, reply)) => {
                    let r = match k.as_str() {
                        "exposure" => {
                            exp_ms = v;
                            Ok(v)
                        }
                        "gain" => cam.put("Gain", v_i32(v.round() as i32)).map(|_| v.round()),
                        "bin" => apply_bin(v.round() as i32 + 1).map(|_| v.round()),
                        _ => Ok(v),
                    };
                    let _ = reply.send(r);
                }
                Ok(Req::Stop) | Err(std::sync::mpsc::TryRecvError::Disconnected) => break 'outer,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
            }
        }
        let shot = || -> Result<Frame, String> {
            cam.call("StartExposure", vec![v_f64(exp_ms / 1000.0), v_bool(true)])?;
            let t0 = Instant::now();
            let limit = Duration::from_millis((exp_ms * 2.0) as u64 + 15_000);
            loop {
                if cam.get_bool("ImageReady")? {
                    break;
                }
                if t0.elapsed() > limit {
                    let _ = cam.call("AbortExposure", vec![]);
                    return Err("the camera did not deliver an image in time".into());
                }
                std::thread::sleep(Duration::from_millis(if exp_ms > 50.0 { 5 } else { 1 }));
            }
            let (data, nx, ny, planes) = image_array(&cam)?;
            if std::env::var("BRIGHTCAL_DEBUG").is_ok() {
                let (mn, mx) = data.iter().fold((i32::MAX, i32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
                eprintln!("ascom: {nx}x{ny}x{planes} raw min {mn} max {mx} maxadu {max_adu} sensor {sensor:?}");
            }
            Ok(convert(&data, nx, ny, planes, max_adu, sensor, 0))
        };
        let msg = match shot() {
            Ok(mut f) => {
                seq += 1;
                f.seq = seq;
                Ok(f)
            }
            Err(e) => {
                std::thread::sleep(Duration::from_millis(300));
                Err(e)
            }
        };
        if let Err(TrySendError::Disconnected(_)) = frames.try_send(msg) {
            break;
        }
    }
    let _ = cam.put("Connected", v_bool(false));
    drop(cam);
    let _ = done.send(());
}

impl AscomSource {
    #[cfg(windows)]
    pub fn open(progid: &str, friendly: &str) -> Result<AscomSource, String> {
        let (req_tx, req_rx) = channel();
        let (fr_tx, fr_rx) = sync_channel(1);
        let (ready_tx, ready_rx) = channel();
        let (done_tx, done_rx) = channel();
        let p = progid.to_string();
        std::thread::Builder::new()
            .name("ascom".into())
            .spawn(move || worker(p, req_rx, fr_tx, ready_tx, done_tx))
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(Duration::from_secs(30)) {
            Ok(Ok(o)) => {
                crate::log::log(&format!("ascom: opened {progid} ({}) {}x{}", o.name, o.sensor.width, o.sensor.height));
                // named as in the camera list, so saved settings find it again
                let _ = &o.name;
                Ok(AscomSource { name: friendly.to_string(), specs: o.specs, sensor: o.sensor, req: req_tx, frames: fr_rx, done: done_rx })
            }
            Ok(Err(e)) => Err(e),
            Err(_) => Err("the ASCOM driver did not answer within 30 s".into()),
        }
    }

    fn exposure_ms(&self) -> f64 {
        self.specs.iter().find(|s| s.key == "exposure").map(|s| s.value).unwrap_or(100.0)
    }
}

impl Source for AscomSource {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn controls(&self) -> Vec<ControlSpec> {
        self.specs.clone()
    }
    fn set_control(&mut self, key: &str, value: f64, auto: bool) -> Result<(), String> {
        let (tx, rx) = channel();
        self.req.send(Req::Set(key.into(), value, auto, tx)).map_err(|_| "camera thread ended")?;
        let wait = Duration::from_millis((self.exposure_ms() * 2.0 + 20_000.0) as u64);
        let actual = rx.recv_timeout(wait).map_err(|_| "camera did not answer".to_string())??;
        if let Some(s) = self.specs.iter_mut().find(|s| s.key == key) {
            s.value = actual;
        }
        Ok(())
    }
    fn read(&mut self) -> Result<Option<Frame>, String> {
        match self.frames.recv_timeout(Duration::from_millis(1000)) {
            Ok(r) => r.map(Some),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err("camera thread ended".into()),
        }
    }
    fn stall_timeout(&self) -> Duration {
        Duration::from_millis((self.exposure_ms() * 3.0 + 20_000.0) as u64)
    }
    fn sensor(&self) -> Option<SensorInfo> {
        Some(self.sensor)
    }
}

impl Drop for AscomSource {
    fn drop(&mut self) {
        let _ = self.req.send(Req::Stop);
        let _ = self.done.recv_timeout(Duration::from_secs(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_layout_is_x_fastest() {
        // 3 x 2 image, values 0..6 with x fastest, 12-bit
        let data: Vec<i32> = vec![0, 4095, 0, 4095, 0, 4095];
        let f = convert(&data, 3, 2, 1, 4095, Sensor::Mono, 7);
        assert_eq!((f.w, f.h, f.channels, f.seq), (3, 2, 1, 7));
        assert_eq!(f.data, vec![0, 255, 0, 255, 0, 255]);
    }

    #[test]
    fn rggb_superpixels() {
        // one 2x2 RGGB cell: R=100, G=200,200, B=50 at 8-bit scale (max 255)
        let data = vec![100, 200, 200, 50];
        let f = convert(&data, 2, 2, 1, 255, Sensor::Rggb(0, 0), 0);
        assert_eq!((f.w, f.h, f.channels), (1, 1, 3));
        assert_eq!(f.data, vec![100, 200, 50]);
        // a Bayer offset of (1, 0) makes it GRBG
        let f = convert(&data, 2, 2, 1, 255, Sensor::Rggb(1, 0), 0);
        assert_eq!(f.data, vec![200, 75, 200]);
        assert_eq!(Sensor::from_ascom(2, 1, 0), Sensor::Rggb(1, 0));
        assert_eq!(Sensor::from_ascom(0, 0, 0), Sensor::Mono);
    }

    #[test]
    fn colour_planes() {
        // 1 x 1 pixel, 3 planes
        let f = convert(&[65535, 0, 32767], 1, 1, 3, 65535, Sensor::Color, 0);
        assert_eq!(f.data, vec![255, 0, 127]);
    }
}
