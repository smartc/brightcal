//! Generic USB Video Class cameras (webcams, Arducam UVC boards) through
//! Windows Media Foundation. Nothing to install: Media Foundation ships with
//! Windows, and its own decoders handle MJPEG/YUY2/NV12.
//!
//! All Media Foundation objects live on one worker thread per camera (COM
//! objects are not `Send`); `UvcSource` talks to it over channels.
//!
//! Exposure on UVC cameras is set through DirectShow's `IAMCameraControl`, in
//! whole steps of log2(seconds): -5 = 1/32 s, -6 = 1/64 s and so on. The app
//! works in milliseconds, so values snap to the nearest power of two.

use crate::camera::SensorInfo;
use crate::source::{ControlSpec, Frame, Source};
use std::sync::mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::core::{Interface, PWSTR};
use windows::Win32::Media::DirectShow::{
    CameraControl_Exposure, CameraControl_Flags_Auto, CameraControl_Flags_Manual, IAMCameraControl, IAMVideoProcAmp,
    VideoProcAmp_Brightness, VideoProcAmp_Gain,
};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const MF_VERSION_ALL: u32 = 0x0002_0070;

fn e(what: &str, err: windows::core::Error) -> String {
    format!("{what}: {err}")
}

fn mf_init() -> Result<(), String> {
    unsafe {
        // S_FALSE (already initialised) is fine; a different apartment is too,
        // Media Foundation objects are free-threaded.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION_ALL, MFSTARTUP_NOSOCKET).map_err(|x| e("MFStartup", x))
    }
}

fn activates() -> Result<Vec<IMFActivate>, String> {
    unsafe {
        let mut attr: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attr, 1).map_err(|x| e("MFCreateAttributes", x))?;
        let attr = attr.ok_or("MFCreateAttributes returned nothing")?;
        attr.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)
            .map_err(|x| e("SetGUID", x))?;
        let mut arr: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut n = 0u32;
        MFEnumDeviceSources(&attr, &mut arr, &mut n).map_err(|x| e("MFEnumDeviceSources", x))?;
        let mut out = Vec::new();
        if !arr.is_null() {
            for i in 0..n as usize {
                // take ownership of each reference, then free the array itself
                if let Some(a) = std::ptr::read(arr.add(i)) {
                    out.push(a);
                }
            }
            CoTaskMemFree(Some(arr as *const _));
        }
        Ok(out)
    }
}

fn friendly_name(a: &IMFActivate) -> String {
    unsafe {
        let mut p = PWSTR::null();
        let mut len = 0u32;
        if a.GetAllocatedString(&MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, &mut p, &mut len).is_ok() && !p.is_null() {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        } else {
            "USB camera".into()
        }
    }
}

/// Names of the video capture devices Windows knows, in index order.
pub fn list() -> Result<Vec<String>, String> {
    // Own thread, so the caller's COM apartment doesn't matter.
    std::thread::spawn(|| -> Result<Vec<String>, String> {
        mf_init()?;
        Ok(activates()?.iter().map(friendly_name).collect())
    })
    .join()
    .map_err(|_| "UVC enumeration crashed".to_string())?
}

// ---------------------------------------------------------------------------
// worker thread
// ---------------------------------------------------------------------------
enum Req {
    /// key, value, auto, reply with the value actually applied
    Set(String, f64, bool, Sender<Result<f64, String>>),
    Stop,
}

struct Opened {
    specs: Vec<ControlSpec>,
    sensor: SensorInfo,
}

struct Dev {
    reader: IMFSourceReader,
    cam: Option<IAMCameraControl>,
    amp: Option<IAMVideoProcAmp>,
    w: usize,
    h: usize,
    /// Bytes per row; negative = bottom-up rows.
    stride: i32,
    exp_range: (i32, i32),
}

fn frame_size(mt: &IMFMediaType) -> Option<(usize, usize)> {
    let v = unsafe { mt.GetUINT64(&MF_MT_FRAME_SIZE) }.ok()?;
    Some(((v >> 32) as usize, (v & 0xFFFF_FFFF) as usize))
}

fn read_format(reader: &IMFSourceReader) -> Result<(usize, usize, i32), String> {
    unsafe {
        let cur = reader.GetCurrentMediaType(STREAM).map_err(|x| e("GetCurrentMediaType", x))?;
        let (w, h) = frame_size(&cur).ok_or("camera reported no frame size")?;
        // RGB32 is bottom-up unless the type says otherwise
        let stride = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(-(w as i32 * 4));
        Ok((w, h, stride))
    }
}

fn open_dev(index: u32) -> Result<(Dev, Opened), String> {
    mf_init()?;
    let act = activates()?.into_iter().nth(index as usize).ok_or("camera not found (unplugged?)")?;
    unsafe {
        let source: IMFMediaSource = act.ActivateObject().map_err(|x| e("open camera (in use by another program?)", x))?;
        let mut attr: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attr, 1).map_err(|x| e("MFCreateAttributes", x))?;
        let attr = attr.ok_or("MFCreateAttributes returned nothing")?;
        // let the reader decode MJPEG/YUV into RGB32 for us
        attr.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1).map_err(|x| e("SetUINT32", x))?;
        let reader = MFCreateSourceReaderFromMediaSource(&source, &attr).map_err(|x| e("MFCreateSourceReaderFromMediaSource", x))?;

        // Pick the native format with the most pixels that still runs at
        // 10 fps or more (a live view at 2 fps is no use for collimating),
        // then the highest frame rate.
        let mut best: Option<((bool, usize, u64), IMFMediaType)> = None;
        for i in 0..512u32 {
            let Ok(mt) = reader.GetNativeMediaType(STREAM, i) else { break };
            let Some((w, h)) = frame_size(&mt) else { continue };
            // frame rate in milli-fps
            let fr = mt.GetUINT64(&MF_MT_FRAME_RATE).map(|v| ((v >> 32) * 1000) / (v & 0xFFFF_FFFF).max(1)).unwrap_or(0);
            let key = (fr >= 10_000, w * h, fr);
            if best.as_ref().map(|(k, _)| key > *k).unwrap_or(true) {
                best = Some((key, mt));
            }
        }
        if let Some(((_, _, fr), mt)) = &best {
            crate::log::log(&format!("uvc: native format {:?} at {:.1} fps", frame_size(mt), *fr as f32 / 1000.0));
            if let Err(x) = reader.SetCurrentMediaType(STREAM, None, mt) {
                crate::log::log(&format!("uvc: native format not accepted: {x}"));
            }
        }
        let out = MFCreateMediaType().map_err(|x| e("MFCreateMediaType", x))?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(|x| e("SetGUID", x))?;
        out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).map_err(|x| e("SetGUID", x))?;
        reader.SetCurrentMediaType(STREAM, None, &out).map_err(|x| e("camera cannot deliver RGB frames", x))?;
        let (w, h, stride) = read_format(&reader)?;

        let cam: Option<IAMCameraControl> = source.cast().ok();
        let amp: Option<IAMVideoProcAmp> = source.cast().ok();
        let mut specs = Vec::new();
        let mut exp_range = (0, 0);
        if let Some(c) = &cam {
            let (mut mn, mut mx, mut st, mut df, mut caps) = (0i32, 0i32, 0i32, 0i32, 0i32);
            if c.GetRange(CameraControl_Exposure.0, &mut mn, &mut mx, &mut st, &mut df, &mut caps).is_ok() && mx > mn {
                let (mut v, mut fl) = (df, 0i32);
                let _ = c.Get(CameraControl_Exposure.0, &mut v, &mut fl);
                exp_range = (mn, mx);
                let mut s = ControlSpec::new("exposure", "Exposure (ms)", log2_to_ms(mn), log2_to_ms(mx), log2_to_ms(v));
                s.log_scale = true;
                s.decimals = 3;
                s.auto_capable = caps & CameraControl_Flags_Auto.0 != 0;
                s.auto = fl & CameraControl_Flags_Auto.0 != 0;
                specs.push(s);
            }
        }
        if let Some(a) = &amp {
            for (prop, key, label) in [(VideoProcAmp_Gain.0, "gain", "Gain"), (VideoProcAmp_Brightness.0, "uvc_brightness", "Brightness (camera)")] {
                let (mut mn, mut mx, mut st, mut df, mut caps) = (0i32, 0i32, 0i32, 0i32, 0i32);
                if a.GetRange(prop, &mut mn, &mut mx, &mut st, &mut df, &mut caps).is_ok() && mx > mn {
                    let (mut v, mut fl) = (df, 0i32);
                    let _ = a.Get(prop, &mut v, &mut fl);
                    let mut s = ControlSpec::new(key, label, mn as f64, mx as f64, v as f64);
                    s.auto_capable = caps & CameraControl_Flags_Auto.0 != 0;
                    s.auto = fl & CameraControl_Flags_Auto.0 != 0;
                    specs.push(s);
                }
            }
        }
        let sensor = SensorInfo { width: w, height: h, pixel_um: None, color: true };
        Ok((Dev { reader, cam, amp, w, h, stride, exp_range }, Opened { specs, sensor }))
    }
}

fn log2_to_ms(v: i32) -> f64 {
    1000.0 * 2f64.powi(v)
}

impl Dev {
    fn set(&self, key: &str, value: f64, auto: bool) -> Result<f64, String> {
        let flag = if auto { CameraControl_Flags_Auto.0 } else { CameraControl_Flags_Manual.0 };
        unsafe {
            match key {
                "exposure" => {
                    let c = self.cam.as_ref().ok_or("no exposure control")?;
                    let v = if auto {
                        let (mut v, mut fl) = (0i32, 0i32);
                        let _ = c.Get(CameraControl_Exposure.0, &mut v, &mut fl);
                        v
                    } else {
                        ((value.max(1e-6) / 1000.0).log2().round() as i32).clamp(self.exp_range.0, self.exp_range.1)
                    };
                    c.Set(CameraControl_Exposure.0, v, flag).map_err(|x| e("set exposure", x))?;
                    Ok(log2_to_ms(v))
                }
                "gain" | "uvc_brightness" => {
                    let a = self.amp.as_ref().ok_or("no such control")?;
                    let prop = if key == "gain" { VideoProcAmp_Gain.0 } else { VideoProcAmp_Brightness.0 };
                    let v = value.round() as i32;
                    a.Set(prop, v, flag).map_err(|x| e("set control", x))?;
                    Ok(v as f64)
                }
                _ => Ok(value),
            }
        }
    }

    /// Ok(None) = no sample this time.
    fn read(&mut self) -> Result<Option<Vec<u8>>, String> {
        unsafe {
            let mut flags = 0u32;
            let mut sample: Option<IMFSample> = None;
            self.reader
                .ReadSample(STREAM, 0, None, Some(&mut flags), None, Some(&mut sample))
                .map_err(|x| e("ReadSample", x))?;
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Err("camera stream error (unplugged?)".into());
            }
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                let (w, h, s) = read_format(&self.reader)?;
                (self.w, self.h, self.stride) = (w, h, s);
            }
            let Some(sample) = sample else { return Ok(None) };
            let buf = sample.ConvertToContiguousBuffer().map_err(|x| e("ConvertToContiguousBuffer", x))?;
            let (w, h) = (self.w, self.h);
            let mut rgb = vec![0u8; w * h * 3];
            let copy = |scan0: *const u8, pitch: isize, rgb: &mut [u8]| {
                for y in 0..h {
                    let row = std::slice::from_raw_parts(scan0.offset(y as isize * pitch), w * 4);
                    let out = &mut rgb[y * w * 3..(y + 1) * w * 3];
                    for (o, i) in out.chunks_exact_mut(3).zip(row.chunks_exact(4)) {
                        o[0] = i[2];
                        o[1] = i[1];
                        o[2] = i[0];
                    }
                }
            };
            if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
                let mut scan0: *mut u8 = std::ptr::null_mut();
                let mut pitch = 0i32;
                b2.Lock2D(&mut scan0, &mut pitch).map_err(|x| e("Lock2D", x))?;
                if !scan0.is_null() && pitch.unsigned_abs() as usize >= w * 4 {
                    copy(scan0, pitch as isize, &mut rgb);
                }
                let _ = b2.Unlock2D();
            } else {
                let mut p: *mut u8 = std::ptr::null_mut();
                let mut len = 0u32;
                buf.Lock(&mut p, None, Some(&mut len)).map_err(|x| e("Lock", x))?;
                let stride = self.stride.unsigned_abs() as usize;
                if !p.is_null() && len as usize >= stride * h && stride >= w * 4 {
                    if self.stride < 0 {
                        copy(p.add(stride * (h - 1)), -(stride as isize), &mut rgb);
                    } else {
                        copy(p, stride as isize, &mut rgb);
                    }
                }
                let _ = buf.Unlock();
            }
            Ok(Some(rgb))
        }
    }
}

fn worker(index: u32, req: Receiver<Req>, frames: SyncSender<Result<Frame, String>>, ready: Sender<Result<Opened, String>>, done: Sender<()>) {
    let mut dev = match open_dev(index) {
        Ok((d, o)) => {
            let _ = ready.send(Ok(o));
            d
        }
        Err(x) => {
            let _ = ready.send(Err(x));
            let _ = done.send(());
            return;
        }
    };
    let mut seq = 0u64;
    'outer: loop {
        loop {
            match req.try_recv() {
                Ok(Req::Set(k, v, a, reply)) => {
                    let _ = reply.send(dev.set(&k, v, a));
                }
                Ok(Req::Stop) | Err(std::sync::mpsc::TryRecvError::Disconnected) => break 'outer,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
            }
        }
        let msg = match dev.read() {
            Ok(Some(data)) => {
                seq += 1;
                Ok(Frame { w: dev.w, h: dev.h, channels: 3, data, seq })
            }
            Ok(None) => continue,
            Err(x) => {
                std::thread::sleep(Duration::from_millis(200));
                Err(x)
            }
        };
        // drop frames the app hasn't caught up with
        if let Err(TrySendError::Disconnected(_)) = frames.try_send(msg) {
            break;
        }
    }
    drop(dev);
    let _ = done.send(());
}

pub struct UvcSource {
    name: String,
    specs: Vec<ControlSpec>,
    sensor: SensorInfo,
    req: Sender<Req>,
    frames: Receiver<Result<Frame, String>>,
    done: Receiver<()>,
    _handle: Option<JoinHandle<()>>,
}

impl UvcSource {
    pub fn open(index: u32, name: &str) -> Result<UvcSource, String> {
        let (req_tx, req_rx) = channel();
        let (fr_tx, fr_rx) = sync_channel(1);
        let (ready_tx, ready_rx) = channel();
        let (done_tx, done_rx) = channel();
        let handle = std::thread::Builder::new()
            .name("uvc".into())
            .spawn(move || worker(index, req_rx, fr_tx, ready_tx, done_tx))
            .map_err(|x| x.to_string())?;
        match ready_rx.recv_timeout(Duration::from_secs(15)) {
            Ok(Ok(o)) => {
                crate::log::log(&format!("uvc: opened {name} {}x{}", o.sensor.width, o.sensor.height));
                Ok(UvcSource { name: name.into(), specs: o.specs, sensor: o.sensor, req: req_tx, frames: fr_rx, done: done_rx, _handle: Some(handle) })
            }
            Ok(Err(x)) => Err(x),
            Err(_) => Err("camera did not open within 15 s".into()),
        }
    }

    fn exposure_ms(&self) -> f64 {
        self.specs.iter().find(|s| s.key == "exposure").map(|s| if s.auto { 1000.0 } else { s.value }).unwrap_or(100.0)
    }
}

impl Source for UvcSource {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn controls(&self) -> Vec<ControlSpec> {
        self.specs.clone()
    }
    fn set_control(&mut self, key: &str, value: f64, auto: bool) -> Result<(), String> {
        let (tx, rx) = channel();
        self.req.send(Req::Set(key.into(), value, auto, tx)).map_err(|_| "camera thread ended")?;
        // the worker answers between frames
        let wait = Duration::from_millis((self.exposure_ms() * 2.0 + 3000.0) as u64);
        let actual = rx.recv_timeout(wait).map_err(|_| "camera did not answer".to_string())??;
        if let Some(s) = self.specs.iter_mut().find(|s| s.key == key) {
            s.value = actual;
            s.auto = auto;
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
        Duration::from_millis((self.exposure_ms() * 3.0 + 5000.0) as u64)
    }
    fn sensor(&self) -> Option<SensorInfo> {
        Some(self.sensor)
    }
}

impl Drop for UvcSource {
    fn drop(&mut self) {
        let _ = self.req.send(Req::Stop);
        // A wedged driver must not hang the app: wait a little, then detach.
        let _ = self.done.recv_timeout(Duration::from_secs(3));
    }
}
