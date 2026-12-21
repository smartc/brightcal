//! Frame sources and the capture thread.

use crate::sim::Simulator;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A captured frame. `data` is RGB (3 channels) or gray (1 channel), 8-bit.
#[derive(Clone)]
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub channels: usize,
    pub data: Vec<u8>,
    pub seq: u64,
}

#[derive(Clone, Debug)]
pub struct ControlSpec {
    pub key: String,
    pub label: String,
    pub min: f64,
    pub max: f64,
    pub value: f64,
    pub auto_capable: bool,
    pub auto: bool,
    pub log_scale: bool,
    pub decimals: usize,
    pub choices: Option<Vec<String>>,
}

impl ControlSpec {
    pub fn new(key: &str, label: &str, min: f64, max: f64, value: f64) -> Self {
        ControlSpec {
            key: key.into(),
            label: label.into(),
            min,
            max,
            value,
            auto_capable: false,
            auto: false,
            log_scale: false,
            decimals: 0,
            choices: None,
        }
    }
}

pub trait Source: Send {
    fn name(&self) -> String;
    fn controls(&self) -> Vec<ControlSpec>;
    fn set_control(&mut self, key: &str, value: f64, auto: bool) -> Result<(), String>;
    /// Blocking read. Ok(None) = no frame this time (timeout).
    fn read(&mut self) -> Result<Option<Frame>, String>;
    /// Current values of controls that are in auto mode.
    fn poll_auto(&mut self) -> Vec<(String, f64)> {
        Vec::new()
    }
    /// How long without a frame before the stream counts as stalled.
    fn stall_timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
    /// Try to restart a stalled stream. Level 1 = gentle, higher = harder.
    fn recover(&mut self, _level: u32) -> Result<(), String> {
        Ok(())
    }
    /// Sensor geometry, if the backend knows it.
    fn sensor(&self) -> Option<crate::camera::SensorInfo> {
        None
    }
}

// ---------------------------------------------------------------------------
// Still image file (re-analyse a saved snapshot)
// ---------------------------------------------------------------------------
pub struct ImageSource {
    name: String,
    frame: Frame,
}

impl ImageSource {
    pub fn open(path: &std::path::Path) -> Result<ImageSource, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut dec = png::Decoder::new(std::io::BufReader::new(file));
        dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = dec.read_info().map_err(|e| e.to_string())?;
        let mut buf = vec![0; reader.output_buffer_size().ok_or("image too large")?];
        let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
        buf.truncate(info.buffer_size());
        let (w, h) = (info.width as usize, info.height as usize);
        let (channels, data) = match info.color_type {
            png::ColorType::Grayscale => (1, buf),
            png::ColorType::GrayscaleAlpha => (1, buf.chunks_exact(2).map(|p| p[0]).collect()),
            png::ColorType::Rgb => (3, buf),
            png::ColorType::Rgba => (3, buf.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect()),
            other => return Err(format!("unsupported PNG colour type {other:?}")),
        };
        Ok(ImageSource {
            name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            frame: Frame { w, h, channels, data, seq: 0 },
        })
    }
}

impl Source for ImageSource {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn controls(&self) -> Vec<ControlSpec> {
        Vec::new()
    }
    fn set_control(&mut self, _: &str, _: f64, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn read(&mut self) -> Result<Option<Frame>, String> {
        std::thread::sleep(Duration::from_millis(100));
        self.frame.seq += 1;
        Ok(Some(self.frame.clone()))
    }
}

// ---------------------------------------------------------------------------
// Capture thread
// ---------------------------------------------------------------------------
enum Cmd {
    Set(String, f64, bool),
    Stop,
}

pub struct Capture {
    pub name: String,
    pub sensor: Option<crate::camera::SensorInfo>,
    latest: Arc<Mutex<Option<Frame>>>,
    specs: Arc<Mutex<Vec<ControlSpec>>>,
    error: Arc<Mutex<Option<String>>>,
    fps: Arc<Mutex<f32>>,
    tx: Sender<Cmd>,
    handle: Option<JoinHandle<()>>,
}

impl Capture {
    pub fn start(mut source: Box<dyn Source>, ctx: egui::Context) -> Capture {
        let name = source.name();
        let sensor = source.sensor();
        let latest = Arc::new(Mutex::new(None));
        let specs = Arc::new(Mutex::new(source.controls()));
        let error = Arc::new(Mutex::new(None));
        let fps = Arc::new(Mutex::new(0.0f32));
        let (tx, rx): (Sender<Cmd>, Receiver<Cmd>) = channel();
        let (l2, s2, e2, f2) = (latest.clone(), specs.clone(), error.clone(), fps.clone());
        let handle = std::thread::Builder::new()
            .name("capture".into())
            .spawn(move || {
                let mut last_poll = Instant::now();
                let mut last_frame = Instant::now();
                let mut last_ok = Instant::now();
                let mut level = 0u32;
                let mut timeouts = 0u64;
                let mut frames = 0u64;
                let mut fps_ema = 0.0f32;
                crate::log::log(&format!("capture started: {}", source.name()));
                loop {
                    loop {
                        match rx.try_recv() {
                            Ok(Cmd::Set(k, v, a)) => {
                                crate::log::log(&format!("set {k} = {v} auto={a}"));
                                if let Err(e) = source.set_control(&k, v, a) {
                                    crate::log::log(&format!("set {k} failed: {e}"));
                                    *e2.lock().unwrap() = Some(e);
                                }
                                // a new exposure needs time before the next frame can arrive
                                last_ok = Instant::now();
                                *s2.lock().unwrap() = source.controls();
                            }
                            Ok(Cmd::Stop) | Err(TryRecvError::Disconnected) => {
                                crate::log::log(&format!("capture stopped after {frames} frames"));
                                return;
                            }
                            Err(TryRecvError::Empty) => break,
                        }
                    }
                    match source.read() {
                        Ok(Some(f)) => {
                            frames += 1;
                            if frames == 1 || level > 0 {
                                crate::log::log(&format!("frame {} ({}x{}) after {timeouts} timeouts", frames, f.w, f.h));
                            }
                            level = 0;
                            last_ok = Instant::now();
                            let now = Instant::now();
                            let dt = now.duration_since(last_frame).as_secs_f32().max(1e-4);
                            last_frame = now;
                            fps_ema = if fps_ema == 0.0 { 1.0 / dt } else { fps_ema * 0.9 + 0.1 / dt };
                            *f2.lock().unwrap() = fps_ema;
                            *l2.lock().unwrap() = Some(f);
                            ctx.request_repaint();
                        }
                        Ok(None) => {
                            timeouts += 1;
                        }
                        Err(e) => {
                            crate::log::log(&format!("read error: {e}"));
                            *e2.lock().unwrap() = Some(e);
                            std::thread::sleep(Duration::from_millis(200));
                        }
                    }
                    // watchdog: restart a stalled stream
                    let limit = source.stall_timeout();
                    if last_ok.elapsed() > limit {
                        level = (level + 1).min(3);
                        crate::log::log(&format!(
                            "no frame for {:.1}s (limit {:.1}s, {timeouts} timeouts) -> recover level {level}",
                            last_ok.elapsed().as_secs_f32(),
                            limit.as_secs_f32()
                        ));
                        let msg = match source.recover(level) {
                            Ok(()) => format!("No frames for {:.0}s, restarted the camera stream (attempt {level})", limit.as_secs_f32()),
                            Err(e) => {
                                crate::log::log(&format!("recover failed: {e}"));
                                format!("Camera stalled and restart failed: {e}")
                            }
                        };
                        *e2.lock().unwrap() = Some(msg);
                        last_ok = Instant::now();
                    }
                    if last_poll.elapsed() > Duration::from_millis(500) {
                        last_poll = Instant::now();
                        let vals = source.poll_auto();
                        if !vals.is_empty() {
                            let mut sp = s2.lock().unwrap();
                            for (k, v) in vals {
                                if let Some(s) = sp.iter_mut().find(|s| s.key == k) {
                                    s.value = v;
                                }
                            }
                        }
                    }
                }
            })
            .expect("spawn capture thread");
        Capture { name, sensor, latest, specs, error, fps, tx, handle: Some(handle) }
    }

    pub fn take_frame(&self) -> Option<Frame> {
        self.latest.lock().unwrap().take()
    }
    pub fn specs(&self) -> Vec<ControlSpec> {
        self.specs.lock().unwrap().clone()
    }
    pub fn set(&self, key: &str, value: f64, auto: bool) {
        if let Some(s) = self.specs.lock().unwrap().iter_mut().find(|s| s.key == key) {
            s.value = value;
            s.auto = auto;
        }
        let _ = self.tx.send(Cmd::Set(key.into(), value, auto));
    }
    pub fn take_error(&self) -> Option<String> {
        self.error.lock().unwrap().take()
    }
    pub fn fps(&self) -> f32 {
        *self.fps.lock().unwrap()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Stop);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

pub fn simulator() -> Box<dyn Source> {
    Box::new(Simulator::new())
}
