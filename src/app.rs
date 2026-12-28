//! The main window.

use crate::camera::{self, BackendKind, CameraInfo};
use crate::detect::{self, Circle, DetectResult, DetectWorker, Job};
use crate::imgproc::{ProcSettings, Processed, Processor};
use crate::overlay::{self, ImagePen, OverlaySettings, OverlayState, RefMode, ScreenPen};
use crate::raster::RgbImage;
use crate::settings::{write_png, Settings};
use crate::source::{self, Capture, ControlSpec, ImageSource};
use crate::twopos;
use egui::{Color32, PointerButton, Pos2, Rect, RichText, Sense, Vec2};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

#[path = "guided_ui.rs"]
pub(crate) mod guided_ui;

#[derive(Clone, PartialEq)]
pub(crate) enum SourceChoice {
    Camera(CameraInfo),
    Image(PathBuf),
}

impl SourceChoice {
    fn label(&self) -> String {
        match self {
            SourceChoice::Camera(c) => c.label(),
            SourceChoice::Image(p) => format!("Image: {}", p.file_name().unwrap_or_default().to_string_lossy()),
        }
    }
    fn simulator() -> SourceChoice {
        SourceChoice::Camera(CameraInfo { backend: BackendKind::Simulator, index: 0, name: "Simulator".into(), id: String::new() })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Pan,
    SetCenter,
    DrawCircle,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Slot {
    A,
    B,
}

/// Two-position axis calibration state.
pub(crate) struct Calib {
    a: Option<Vec<twopos::Feature>>,
    b: Option<Vec<twopos::Feature>>,
    collecting: Option<(Slot, Vec<Vec<Circle>>)>,
    solution: Option<twopos::Solution>,
}

const CALIB_SAMPLES: usize = 12;

struct Tracked {
    c: Circle,
    miss: u32,
}

/// How many detections the automatic zoom follows after a camera (or its
/// picture size) changes: the first few may not have the outer ring yet.
const AUTO_ZOOM: u8 = 8;

struct View {
    zoom: f32,
    center: (f32, f32),
    fit: bool,
    /// Size of the image area on screen (for zoom-to-scope).
    size: Vec2,
    /// Detections left in which the view still zooms to the scope by itself.
    auto_left: u8,
}

/// What Guided Mode is showing.
#[derive(Clone, Copy, PartialEq)]
enum Home {
    /// The start screen: which kind of collimation?
    Start,
    Bench,
    Star,
}

pub struct App {
    home: Home,
    star: Option<crate::star_ui::StarUi>,
    s: Settings,
    saved_json: String,
    last_save: Instant,
    choice: SourceChoice,
    cams: Vec<CameraInfo>,
    cam_status: Vec<String>,
    sdk_status: String,
    capture: Option<Capture>,
    connected_name: String,
    proc: Processor,
    last: Option<Processed>,
    tex: Option<egui::TextureHandle>,
    frozen: bool,
    detector: DetectWorker,
    tracked: Vec<Tracked>,
    spot: Option<Tracked>,
    det_ms: f32,
    view: View,
    tool: Tool,
    drag_start: Option<(f32, f32)>,
    draft: Option<Circle>,
    snap_user: bool,
    calib: Calib,
    msg: Option<(String, Instant)>,
    cursor: Option<(f32, f32)>,
    fullscreen: bool,
    /// `--shot <file>`: save a screenshot of the window after a few seconds and quit.
    shot: Option<(PathBuf, Instant, bool)>,
    /// Earliest time the scope auto-exposure may adjust again.
    ae_next: Instant,
    /// A new detection result arrived this frame (for Guided Mode).
    det_new: bool,
    guided: guided_ui::GuidedUi,
    advanced_open: bool,
    /// Night mode the theme was last built for.
    theme_night: Option<bool>,
    /// Steps already captured by BRIGHTCAL_SHOT_STEPS.
    shots_done: Vec<String>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext) -> Self {
        let s = Settings::load();
        let guided = guided_ui::GuidedUi::new(&s);
        let saved_json = serde_json::to_string(&s).unwrap_or_default();
        let mut app = App {
            home: Home::Start,
            star: None,
            s,
            saved_json,
            last_save: Instant::now(),
            choice: SourceChoice::simulator(),
            cams: Vec::new(),
            cam_status: Vec::new(),
            sdk_status: String::new(),
            capture: None,
            connected_name: String::new(),
            proc: Processor::default(),
            last: None,
            tex: None,
            frozen: false,
            detector: DetectWorker::new(cc.egui_ctx.clone()),
            tracked: Vec::new(),
            spot: None,
            det_ms: 0.0,
            view: View { zoom: 1.0, center: (0.0, 0.0), fit: true, size: Vec2::new(1000.0, 800.0), auto_left: AUTO_ZOOM },
            ae_next: Instant::now(),
            tool: Tool::Pan,
            drag_start: None,
            draft: None,
            snap_user: true,
            calib: Calib { a: None, b: None, collecting: None, solution: None },
            msg: None,
            cursor: None,
            fullscreen: false,
            shot: None,
            det_new: false,
            guided,
            advanced_open: false,
            theme_night: None,
            shots_done: Vec::new(),
        };
        app.refresh_cameras();
        // The last camera used, else the
        // simulator so there is something to see.
        if let Some(c) = camera::preferred(&app.cams, &app.s.last_source) {
            app.choice = SourceChoice::Camera(c);
        }
        let args: Vec<String> = std::env::args().collect();
        if let Some(i) = args.iter().position(|a| a == "--shot") {
            if let Some(p) = args.get(i + 1) {
                app.shot = Some((PathBuf::from(p), Instant::now(), false));
                if !args.iter().any(|a| a == "--camera") {
                    app.choice = SourceChoice::simulator();
                }
                // BRIGHTCAL_GUIDED_STEP=Layout: screenshot a guided step
                if let Ok(st) = std::env::var("BRIGHTCAL_GUIDED_STEP") {
                    if let Ok(step) = serde_json::from_str(&format!("\"{st}\"")) {
                        app.s.manual_mode = false;
                        app.guided.session.step = step;
                    }
                }
            }
        }
        // screenshot runs go straight to what they picture
        if app.shot.is_some() && std::env::var("BRIGHTCAL_SHOW_START").is_err() {
            app.home = Home::Bench;
        }
        if app.shot.is_some() && (std::env::var("BRIGHTCAL_STAR_AUTO").is_ok() || std::env::var("BRIGHTCAL_SHOW_STAR").is_ok()) {
            app.open_star();
        } else {
            app.connect(&cc.egui_ctx);
        }
        // BRIGHTCAL_PREVIEW_GUIDE=docs/guide: show the guide's pages in the preview
        if let Ok(dir) = std::env::var("BRIGHTCAL_PREVIEW_GUIDE") {
            let dir = std::path::PathBuf::from(dir);
            if let Ok(md) = std::fs::read_to_string(dir.join("GUIDE.md")) {
                let (rc, newt) = crate::guide::views();
                let (pages, images) = crate::guide::guide_pages(&md, &dir, &[("view_rc_labelled.svg", &rc), ("view_newtonian_labelled.svg", &newt)]);
                app.open_pages(&cc.egui_ctx, pages, images, "BrightCAL-Guide.pdf");
            }
        }
        app
    }

    fn note(&mut self, m: impl Into<String>) {
        self.msg = Some((m.into(), Instant::now()));
    }

    fn refresh_cameras(&mut self) {
        let (cams, status) = camera::list_all();
        self.cams = cams;
        self.cam_status = status;
        self.sdk_status = String::new();
    }

    fn connect(&mut self, ctx: &egui::Context) {
        self.capture = None;
        let src: Result<Box<dyn source::Source>, String> = match &self.choice {
            SourceChoice::Camera(c) => camera::open(c),
            SourceChoice::Image(p) => ImageSource::open(p).map(|s| Box::new(s) as Box<dyn source::Source>),
        };
        match src {
            Ok(src) => {
                let name = src.name();
                let cap = Capture::start(src, ctx.clone());
                if let Some(saved) = self.s.camera_controls.get(&name) {
                    let specs = cap.specs();
                    for (k, (v, a)) in saved {
                        if let Some(sp) = specs.iter().find(|s| &s.key == k) {
                            cap.set(k, v.clamp(sp.min, sp.max), *a && sp.auto_capable);
                        }
                    }
                }
                self.connected_name = name.clone();
                if let SourceChoice::Camera(_) = self.choice {
                    self.s.last_source = name.clone();
                }
                self.capture = Some(cap);
                self.proc.reset_stack();
                self.tracked.clear();
                self.spot = None;
                self.view.fit = true;
                self.view.auto_left = AUTO_ZOOM;
                self.ae_next = Instant::now() + Duration::from_millis(500);
                if self.s.scope_ae {
                    self.disable_camera_ae();
                }
                self.note(format!("Connected: {name}"));
            }
            Err(e) => {
                crate::log::log(&format!("connect failed: {e}"));
                self.note(format!("Connect failed: {e}"))
            }
        }
    }

    fn disconnect(&mut self) {
        crate::log::log("disconnect (user)");
        self.capture = None;
        self.note("Disconnected");
    }

    fn center(&self) -> (f32, f32) {
        if let Some(c) = self.s.overlay.center {
            return (c[0], c[1]);
        }
        match &self.last {
            Some(p) => (p.w as f32 / 2.0, p.h as f32 / 2.0),
            None => (640.0, 480.0),
        }
    }

    fn set_center(&mut self, x: f32, y: f32) {
        self.s.overlay.center = Some([x, y]);
    }

    fn detected(&self) -> Vec<Circle> {
        self.tracked.iter().map(|t| t.c).collect()
    }

    // ---------------------------------------------------------------------
    // frame pipeline
    // ---------------------------------------------------------------------
    fn pump(&mut self, ctx: &egui::Context) {
        let frame = self.capture.as_ref().and_then(|c| c.take_frame());
        if let Some(c) = &self.capture {
            if let Some(e) = c.take_error() {
                self.note(e);
            }
        }
        if let (Some(f), false) = (frame, self.frozen) {
            let p = self.proc.process(&f, &self.s.proc);
            // another picture size (plain/realistic simulator, binning): the old
            // rings and zoom don't apply
            if self.last.as_ref().map(|l| (l.w, l.h) != (p.w, p.h)).unwrap_or(false) {
                self.tracked.clear();
                self.spot = None;
                self.view.fit = true;
                self.view.auto_left = AUTO_ZOOM;
                self.guided.ring_votes_reset();
            }
            let img = egui::ColorImage::from_rgb([p.w, p.h], &p.rgb);
            match &mut self.tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.tex = Some(ctx.load_texture("frame", img, egui::TextureOptions::LINEAR)),
            }
            if self.s.detect.enabled && !self.detector.busy() {
                let st = OverlayState {
                    w: p.w,
                    h: p.h,
                    center: self.center(),
                    detected: &self.detected(),
                    spot: None,
                    user: &[],
                    draft: None,
                    marks: &[],
                };
                let spot_center = overlay::reference_point(&self.s.overlay, &st);
                self.detector.submit(Job {
                    gray: p.gray.clone(),
                    w: p.w,
                    h: p.h,
                    settings: if self.s.manual_mode {
                        self.s.detect.clone()
                    } else {
                        crate::guided::guided_detect(&self.s.detect, self.guided.session.axis.is_some(), self.guided.session.scope.rc())
                    },
                    spot_center,
                });
            }
            self.last = Some(p);
            if self.s.scope_ae {
                self.scope_auto_exposure();
            }
        }
        if let Some(r) = self.detector.take() {
            self.merge_detection(r);
            self.det_new = true;
            if self.view.auto_left > 0 && !self.tracked.is_empty() {
                self.view.auto_left -= 1;
                self.zoom_to_scope();
            }
        }
        if !self.s.detect.enabled {
            self.tracked.clear();
            self.spot = None;
        }
    }

    fn merge_detection(&mut self, r: DetectResult) {
        self.det_ms = r.ms;
        let a = 1.0 - self.s.detect.smoothing.clamp(0.0, 0.95);
        let blend = |o: &Circle, n: &Circle| Circle {
            x: o.x + (n.x - o.x) * a,
            y: o.y + (n.y - o.y) * a,
            r: o.r + (n.r - o.r) * a,
            coverage: n.coverage,
            rms: n.rms,
        };
        let matches = |o: &Circle, n: &Circle| {
            (o.r - n.r).abs() < 0.06 * o.r + 2.0 && ((o.x - n.x).powi(2) + (o.y - n.y).powi(2)).sqrt() < 0.1 * o.r + 3.0
        };
        let mut next: Vec<Tracked> = Vec::new();
        let mut used = vec![false; self.tracked.len()];
        for n in &r.circles {
            let m = self.tracked.iter().enumerate().find(|(i, t)| !used[*i] && matches(&t.c, n));
            match m {
                Some((i, t)) => {
                    used[i] = true;
                    next.push(Tracked { c: blend(&t.c, n), miss: 0 });
                }
                None => next.push(Tracked { c: *n, miss: 0 }),
            }
        }
        for (i, t) in self.tracked.iter().enumerate() {
            if !used[i] && t.miss < 4 {
                next.push(Tracked { c: t.c, miss: t.miss + 1 });
            }
        }
        next.sort_by(|a, b| b.c.r.partial_cmp(&a.c.r).unwrap());
        self.tracked = next;
        self.spot = match (r.spot, self.spot.take()) {
            (Some(n), Some(o)) if matches(&o.c, &n) => Some(Tracked { c: blend(&o.c, &n), miss: 0 }),
            (Some(n), _) => Some(Tracked { c: n, miss: 0 }),
            (None, Some(o)) if o.miss < 4 => Some(Tracked { c: o.c, miss: o.miss + 1 }),
            _ => None,
        };
        // calibration sampling
        if let Some((slot, samples)) = &mut self.calib.collecting {
            let mut all = r.circles.clone();
            if let Some(sp) = r.spot {
                all.push(sp);
            }
            samples.push(all);
            if samples.len() >= CALIB_SAMPLES {
                let feats = twopos::average(samples);
                let slot = *slot;
                crate::log::log(&format!("two-position: recorded {} ({} rings)", if slot == Slot::A { "A" } else { "B" }, feats.len()));
                match slot {
                    Slot::A => self.calib.a = Some(feats),
                    Slot::B => self.calib.b = Some(feats),
                }
                self.calib.collecting = None;
                self.calib.solution = match (&self.calib.a, &self.calib.b) {
                    (Some(a), Some(b)) => twopos::solve(a, b),
                    _ => None,
                };
                if let Some(s) = &self.calib.solution {
                    crate::log::log(&format!(
                        "two-position: axis ({:.1}, {:.1}) angle {:.1} deg rms {:.2}",
                        s.axis.0, s.axis.1, s.angle_deg, s.rms
                    ));
                }
            }
        }
    }

    /// Zoom the view so the largest detected circle fills it.
    fn zoom_to_scope(&mut self) {
        let Some(c) = self.tracked.first().map(|t| t.c) else {
            self.note("Nothing detected to zoom to");
            return;
        };
        self.view.fit = false;
        // Fill the view with the scope, with a little room around it.
        let span = zoom_span(c.r);
        self.view.zoom = (self.view.size.x.min(self.view.size.y) / span).clamp(0.1, 40.0);
        self.view.center = (c.x, c.y);
    }

    fn disable_camera_ae(&self) {
        if let Some(cap) = &self.capture {
            if let Some(sp) = cap.specs().into_iter().find(|s| s.key == "exposure" && s.auto) {
                cap.set("exposure", sp.value, false);
            }
        }
    }

    /// Software auto-exposure that meters only the scope (largest detected
    /// circle) instead of the whole, mostly black, frame. Drives the
    /// brightest part of the view (99.5th percentile) toward the target.
    fn scope_auto_exposure(&mut self) {
        if Instant::now() < self.ae_next {
            return;
        }
        let (Some(cap), Some(p)) = (&self.capture, &self.last) else { return };
        let Some(sp) = cap.specs().into_iter().find(|s| s.key == "exposure") else { return };
        if sp.auto {
            return;
        }
        let (cx, cy, r) = match self.tracked.first() {
            Some(t) => (t.c.x, t.c.y, t.c.r * 1.1),
            None => (p.w as f32 / 2.0, p.h as f32 / 2.0, (p.w.max(p.h)) as f32),
        };
        let mut hist = [0u32; 256];
        let mut n = 0u32;
        let (x0, x1) = ((cx - r).max(0.0) as usize, ((cx + r) as usize).min(p.w));
        let (y0, y1) = ((cy - r).max(0.0) as usize, ((cy + r) as usize).min(p.h));
        let r2 = r * r;
        for y in y0..y1 {
            for x in x0..x1 {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                if dx * dx + dy * dy <= r2 {
                    hist[p.gray[y * p.w + x] as usize] += 1;
                    n += 1;
                }
            }
        }
        if n < 50 {
            return;
        }
        let want = (n as f32 * self.s.scope_ae_pct.clamp(50.0, 99.9) / 100.0) as u32;
        let mut acc = 0;
        let mut p995 = 255.0f32;
        for (i, c) in hist.iter().enumerate() {
            acc += c;
            if acc >= want {
                p995 = i as f32;
                break;
            }
        }
        let target = self.s.scope_ae_target.clamp(60.0, 250.0);
        let ratio = if p995 >= 254.0 { 0.5 } else { (target / p995.max(2.0)).clamp(0.25, 4.0) };
        let exp = sp.value;
        if (ratio - 1.0).abs() < 0.08 {
            self.ae_next = Instant::now() + Duration::from_millis(300);
            return;
        }
        let max_ms = (self.s.scope_ae_max_ms as f64).clamp(sp.min, sp.max);
        let new = (exp * (ratio as f64).powf(0.8)).clamp(sp.min, max_ms);
        let new = (new * 1000.0).round() / 1000.0;
        if (new - exp).abs() > 1e-6 {
            cap.set("exposure", new, false);
        }
        // wait for a frame taken at the new exposure before adjusting again
        self.ae_next = Instant::now() + Duration::from_secs_f64((new.max(exp) * 2.0 + 250.0) / 1000.0);
    }

    // ---------------------------------------------------------------------
    // snapshot
    // ---------------------------------------------------------------------
    fn snapshot(&mut self) {
        let Some(p) = &self.last else {
            self.note("No image to save");
            return;
        };
        let mut rgb = p.rgb.clone();
        let detected = self.detected();
        let marks = self.marks();
        let st = OverlayState {
            w: p.w,
            h: p.h,
            center: self.center(),
            detected: &detected,
            spot: self.spot.as_ref().map(|t| t.c),
            user: &self.s.user_circles,
            draft: None,
            marks: &marks,
        };
        let scale = (p.h as f32 / 720.0).max(1.0);
        {
            let mut pen = ImagePen { img: RgbImage { w: p.w, h: p.h, px: &mut rgb }, scale };
            overlay::draw(&mut pen, &self.s.overlay, &st);
        }
        let dir = self.s.snapshot_dir();
        let stamp = timestamp();
        let a = dir.join(format!("brightcal_{stamp}.png"));
        let b = dir.join(format!("brightcal_{stamp}_raw.png"));
        let r = write_png(&a, p.w, p.h, &rgb).and_then(|_| write_png(&b, p.w, p.h, &p.raw_rgb));
        match r {
            Ok(()) => self.note(format!("Saved {}", a.display())),
            Err(e) => self.note(format!("Save failed: {e}")),
        }
    }

    fn marks(&self) -> Vec<(f32, f32, &'static str)> {
        let mut m = Vec::new();
        if let Some(s) = &self.calib.solution {
            m.push((s.axis.0, s.axis.1, "axis"));
        }
        m
    }

    fn flip_coords(&mut self, horizontal: bool) {
        let Some(p) = &self.last else { return };
        let (w, h) = (p.w as f32, p.h as f32);
        let f = |x: f32, y: f32| if horizontal { (w - x, y) } else { (x, h - y) };
        if let Some(c) = self.s.overlay.center {
            let (x, y) = f(c[0], c[1]);
            self.s.overlay.center = Some([x, y]);
        }
        for c in &mut self.s.user_circles {
            let (x, y) = f(c.x, c.y);
            c.x = x;
            c.y = y;
        }
        // recorded positions no longer match the flipped image
        self.calib = Calib { a: None, b: None, collecting: None, solution: None };
        self.tracked.clear();
        self.spot = None;
        self.proc.reset_stack();
    }

    // ---------------------------------------------------------------------
    // panels
    // ---------------------------------------------------------------------
    fn source_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut choices: Vec<SourceChoice> = self.cams.iter().cloned().map(SourceChoice::Camera).collect();
        if let SourceChoice::Image(_) = &self.choice {
            choices.push(self.choice.clone());
        }
        egui::ComboBox::from_id_salt("source")
            .width(300.0)
            .selected_text(self.choice.label())
            .show_ui(ui, |ui| {
                for c in choices {
                    let l = c.label();
                    ui.selectable_value(&mut self.choice, c, l);
                }
            });
        ui.horizontal(|ui| {
            if self.capture.is_some() {
                if ui.button("Disconnect").clicked() {
                    self.disconnect();
                }
                if ui.button("Reconnect").clicked() {
                    self.connect(&ctx);
                }
            } else if ui.button("Connect").clicked() {
                self.connect(&ctx);
            }
            if ui.button("Rescan").on_hover_text("Look for cameras again (ASCOM and USB)").clicked() {
                self.refresh_cameras();
            }
            if ui.button("Open image…").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("PNG image", &["png"]).pick_file() {
                    self.choice = SourceChoice::Image(p);
                    self.connect(&ctx);
                }
            }
        });
        for st in &self.cam_status {
            ui.label(RichText::new(st).small().weak());
        }
        if !self.sdk_status.is_empty() {
            ui.label(RichText::new(&self.sdk_status).small().weak());
        }
        if let Some(sn) = self.capture.as_ref().and_then(|c| c.sensor) {
            ui.label(
                RichText::new(format!(
                    "Sensor {}×{}{}",
                    sn.width,
                    sn.height,
                    sn.pixel_um.map(|p| format!(", {p:.2} µm pixels")).unwrap_or_default()
                ))
                .small()
                .weak(),
            );
        }
        self.ascom_buttons(ui);
        if !self.cams.iter().any(|c| c.backend != BackendKind::Simulator) {
            ui.label(RichText::new("No camera found. Plug it in and press Rescan.").small());
        }
    }

    /// ASCOM Chooser and the selected driver's own setup dialog.
    fn ascom_buttons(&mut self, ui: &mut egui::Ui) {
        #[cfg(windows)]
        {
            let ctx = ui.ctx().clone();
            let has_ascom = self.cams.iter().any(|c| c.backend == BackendKind::Ascom);
            ui.horizontal(|ui| {
                if ui.button("ASCOM Chooser…").on_hover_text("Pick a camera with the ASCOM Chooser").clicked() {
                    let cur = match &self.choice {
                        SourceChoice::Camera(c) if c.backend == BackendKind::Ascom => c.id.clone(),
                        _ => String::new(),
                    };
                    match crate::ascom::choose(&cur) {
                        Ok(Some(progid)) => {
                            self.refresh_cameras();
                            if let Some(c) = self.cams.iter().find(|c| c.id == progid).cloned() {
                                self.choice = SourceChoice::Camera(c);
                                self.connect(&ctx);
                            }
                        }
                        Ok(None) => {}
                        Err(e) => self.note(e),
                    }
                }
                if let SourceChoice::Camera(c) = &self.choice {
                    if c.backend == BackendKind::Ascom && ui.button("Driver setup…").on_hover_text("The camera driver's own settings").clicked() {
                        let id = c.id.clone();
                        // the driver must not be in use while its setup dialog is open
                        self.capture = None;
                        if let Err(e) = crate::ascom::setup_dialog(&id) {
                            self.note(e);
                        }
                        self.connect(&ctx);
                    }
                }
            });
            if !has_ascom {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Astronomy cameras (ZWO, QHY, Player One, ToupTek...) need the ASCOM Platform and the maker's ASCOM driver:").small());
                    if ui.link(RichText::new("ascom-standards.org").small()).clicked() {
                        crate::help::open_url(crate::ascom::ASCOM_URL);
                    }
                });
            }
        }
    }

    fn camera_panel(&mut self, ui: &mut egui::Ui) {
        let Some(cap) = &self.capture else {
            ui.label("Not connected.");
            return;
        };
        let specs = cap.specs();
        if specs.is_empty() {
            ui.label("No controls for this source.");
        }
        let mut turn_off_cam_ae = false;
        if specs.iter().any(|s| s.key == "exposure") {
            ui.horizontal(|ui| {
                if ui
                    .checkbox(&mut self.s.scope_ae, "Scope auto-exposure")
                    .on_hover_text("Sets exposure from the brightest part of the scope view only, ignoring the black surround")
                    .changed()
                    && self.s.scope_ae
                {
                    turn_off_cam_ae = true;
                }
            });
            if self.s.scope_ae {
                ui.add(egui::Slider::new(&mut self.s.scope_ae_target, 60.0..=250.0).text("AE target level"));
                ui.add(egui::Slider::new(&mut self.s.scope_ae_pct, 50.0..=99.9).text("Meter percentile"))
                    .on_hover_text("99.5 keeps the brightest reflections from clipping. Lower it (e.g. 80-90) to expose for faint outer rings and let the bright centre clip.");
                ui.add(egui::Slider::new(&mut self.s.scope_ae_max_ms, 10.0..=5000.0).logarithmic(true).text("AE max exposure ms"));
            }
        }
        if turn_off_cam_ae {
            self.disable_camera_ae();
        }
        let Some(cap) = &self.capture else { return };
        let mut changes: Vec<(String, f64, bool)> = Vec::new();
        for sp in &specs {
            if let Some((k, v, a)) = control_widget(ui, sp) {
                changes.push((k, v, a));
            }
        }
        for (k, v, a) in changes {
            if k == "exposure" {
                // a manual or camera-auto exposure choice overrides scope AE
                self.s.scope_ae = false;
            }
            if std::env::var("BRIGHTCAL_DEBUG").is_ok() {
                eprintln!("control change: {k} = {v} auto={a}");
            }
            cap.set(&k, v, a);
            self.s
                .camera_controls
                .entry(self.connected_name.clone())
                .or_default()
                .insert(k, (v, a));
        }
    }

    fn image_panel(&mut self, ui: &mut egui::Ui) {
        let p = &mut self.s.proc;
        let before = p.clone();
        ui.horizontal(|ui| {
            ui.checkbox(&mut p.flip_h, "Flip H");
            ui.checkbox(&mut p.flip_v, "Flip V");
            ui.checkbox(&mut p.hot_pixels, "Remove hot pixels");
        });
        ui.add(egui::Slider::new(&mut p.undistort_k1, -0.6..=0.6).text("Lens distortion k1"))
            .on_hover_text("Corrects barrel distortion of a short (e.g. 2.5 mm) lens. Negative removes barrel distortion.");
        ui.add(egui::Slider::new(&mut p.stack, 1..=32).text("Average frames"))
            .on_hover_text("Running average to beat sensor noise at high gain");
        ui.horizontal(|ui| {
            ui.checkbox(&mut p.grayscale, "Mono");
            ui.checkbox(&mut p.auto_stretch, "Auto stretch");
            ui.checkbox(&mut p.log_display, "Log display");
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut p.invert, "Invert");
            ui.checkbox(&mut p.false_color, "False colour");
        });
        ui.add(egui::Slider::new(&mut p.brightness, -0.5..=0.5).text("Brightness"));
        ui.add(egui::Slider::new(&mut p.contrast, 0.2..=4.0).logarithmic(true).text("Contrast"));
        ui.add(egui::Slider::new(&mut p.gamma, 0.2..=4.0).logarithmic(true).text("Gamma"));
        if ui.button("Reset image settings").clicked() {
            *p = ProcSettings { flip_h: p.flip_h, flip_v: p.flip_v, ..Default::default() };
        }
        let after = p.clone();
        if before.flip_h != after.flip_h {
            self.flip_coords(true);
        }
        if before.flip_v != after.flip_v {
            self.flip_coords(false);
        }
        if before.undistort_k1 != after.undistort_k1 || before.stack != after.stack {
            self.proc.reset_stack();
        }
    }

    fn overlay_panel(&mut self, ui: &mut egui::Ui) {
        let (cx, cy) = self.center();
        let o = &mut self.s.overlay;
        ui.label(RichText::new("Crosshair").strong());
        ui.horizontal(|ui| {
            ui.checkbox(&mut o.crosshair, "Show");
            ui.color_edit_button_srgba_unmultiplied(&mut o.crosshair_color);
            ui.checkbox(&mut o.center_dot, "Centre dot");
        });
        ui.add(egui::Slider::new(&mut o.crosshair_angle, -90.0..=90.0).text("Angle °"))
            .on_hover_text("Rotate to line up with the spider vanes");
        ui.add(egui::Slider::new(&mut o.crosshair_gap, 0.0..=200.0).text("Centre gap px"));
        ui.add(egui::Slider::new(&mut o.crosshair_width, 0.5..=5.0).text("Line width"));
        ui.separator();
        ui.label(RichText::new("Concentric circles").strong());
        ui.horizontal(|ui| {
            ui.checkbox(&mut o.circles, "Show");
            ui.color_edit_button_srgba_unmultiplied(&mut o.circle_color);
        });
        ui.checkbox(&mut o.circles_fit, "Fit to largest detected circle")
            .on_hover_text("Space the circles evenly out to the scope's outer edge");
        ui.add(egui::Slider::new(&mut o.circle_count, 1..=20).text("Count"));
        ui.add_enabled_ui(!o.circles_fit, |ui| {
            ui.add(egui::Slider::new(&mut o.circle_first_pct, 0.5..=60.0).text("First radius %"));
            ui.add(egui::Slider::new(&mut o.circle_step_pct, 0.5..=30.0).text("Spacing %"));
        });
        ui.add(egui::Slider::new(&mut o.circle_width, 0.5..=5.0).text("Line width"));
        ui.separator();
        ui.label(RichText::new("Overlay centre").strong());
        let (mut x, mut y) = (cx, cy);
        ui.horizontal(|ui| {
            let rx = ui.add(egui::DragValue::new(&mut x).speed(0.1).prefix("x ").max_decimals(1));
            let ry = ui.add(egui::DragValue::new(&mut y).speed(0.1).prefix("y ").max_decimals(1));
            if rx.changed() || ry.changed() {
                o.center = Some([x, y]);
            }
            if ui.button("Reset").on_hover_text("Back to the sensor centre").clicked() {
                o.center = None;
            }
        });
        ui.horizontal(|ui| {
            ui.label("Nudge:");
            let step = if ui.input(|i| i.modifiers.shift) { 10.0 } else { 0.5 };
            let mut d = (0.0, 0.0);
            if ui.small_button("Left").clicked() {
                d.0 = -step;
            }
            if ui.small_button("Right").clicked() {
                d.0 = step;
            }
            if ui.small_button("Up").clicked() {
                d.1 = -step;
            }
            if ui.small_button("Down").clicked() {
                d.1 = step;
            }
            if d != (0.0, 0.0) {
                o.center = Some([x + d.0, y + d.1]);
            }
        });
        ui.label(RichText::new("Arrow keys nudge 0.5 px (Shift: 10 px). Set-centre tool: click the image.").small().weak());
    }

    fn detection_panel(&mut self, ui: &mut egui::Ui) {
        let d = &mut self.s.detect;
        let o = &mut self.s.overlay;
        ui.checkbox(&mut d.enabled, "Auto-detect circles");
        ui.add(egui::Slider::new(&mut d.sensitivity, 0.0..=1.0).text("Sensitivity"));
        ui.add(egui::Slider::new(&mut d.min_r_pct, 1.0..=40.0).text("Min radius %"));
        ui.add(egui::Slider::new(&mut d.max_r_pct, 5.0..=80.0).text("Max radius %"));
        if d.min_r_pct > d.max_r_pct - 1.0 {
            d.min_r_pct = d.max_r_pct - 1.0;
        }
        ui.add(egui::Slider::new(&mut d.max_circles, 1..=10).text("Max circles"));
        ui.add(egui::Slider::new(&mut d.max_offset_pct, 0.0..=100.0).text("Max offset from centre %"))
            .on_hover_text("Ignore circles whose centre is far from the overlay centre (relative to their size). Rejects junk fitted to threads or glare. 0 = off.");
        ui.add(egui::Slider::new(&mut d.smoothing, 0.0..=0.95).text("Smoothing"));
        ui.horizontal(|ui| {
            ui.checkbox(&mut o.show_detected, "Show");
            ui.color_edit_button_srgba_unmultiplied(&mut o.detected_color);
            ui.checkbox(&mut o.show_labels, "Numbers");
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut o.show_vectors, "Error arrows");
            ui.color_edit_button_srgba_unmultiplied(&mut o.vector_color);
        });
        ui.add(egui::Slider::new(&mut o.vector_gain, 1.0..=50.0).logarithmic(true).text("Arrow magnification"));
        ui.separator();
        ui.horizontal(|ui| {
            ui.checkbox(&mut d.spot_enabled, "Find centre spot");
            ui.checkbox(&mut o.show_spot, "Show");
            ui.color_edit_button_srgba_unmultiplied(&mut o.spot_color);
        });
        ui.add(egui::Slider::new(&mut d.spot_search_pct, 2.0..=40.0).text("Search radius %"));
        ui.add(egui::Slider::new(&mut d.spot_max_r_pct, 0.5..=8.0).text("Spot max radius %"));
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Measure from:");
            ui.selectable_value(&mut o.reference, RefMode::OverlayCenter, "Overlay centre");
            ui.selectable_value(&mut o.reference, RefMode::LargestCircle, "Largest circle");
            ui.selectable_value(&mut o.reference, RefMode::FixedRing, "Fixed ring");
        });
        if o.reference == RefMode::FixedRing {
            let rings: Vec<f32> = self.tracked.iter().map(|t| t.c.r).collect();
            let found = overlay::find_ring(&self.tracked.iter().map(|t| t.c).collect::<Vec<_>>(), o.ref_radius);
            ui.horizontal(|ui| {
                ui.label("Ring:");
                egui::ComboBox::from_id_salt("ref_ring")
                    .selected_text(if o.ref_radius > 0.0 { format!("r ≈ {:.0}", o.ref_radius) } else { "choose…".into() })
                    .show_ui(ui, |ui| {
                        for r in &rings {
                            ui.selectable_value(&mut o.ref_radius, (*r * 10.0).round() / 10.0, format!("r = {r:.1}"));
                        }
                    });
                if o.ref_radius > 0.0 && found.is_none() {
                    ui.label(RichText::new("not detected now").color(Color32::from_rgb(240, 190, 40)));
                }
            });
            ui.label(
                RichText::new("Pick a ring fixed to the tube (drawtube rim or secondary outline). Offsets are then measured from its centre in the current frame, which cancels camera wobble.")
                    .small()
                    .weak(),
            );
        }
        ui.add(egui::Slider::new(&mut o.tolerance_px, 0.2..=20.0).logarithmic(true).text("Tolerance px"));
    }

    fn results_panel(&mut self, ui: &mut egui::Ui) {
        let detected = self.detected();
        let st = OverlayState {
            w: self.last.as_ref().map(|p| p.w).unwrap_or(1),
            h: self.last.as_ref().map(|p| p.h).unwrap_or(1),
            center: self.center(),
            detected: &detected,
            spot: None,
            user: &[],
            draft: None,
            marks: &[],
        };
        let (rx, ry) = overlay::reference_point(&self.s.overlay, &st);
        let tol = self.s.overlay.tolerance_px;
        let mut rows: Vec<(String, Circle)> =
            detected.iter().enumerate().map(|(i, c)| (format!("{}", i + 1), *c)).collect();
        if let Some(s) = &self.spot {
            rows.push(("spot".into(), s.c));
        }
        for (i, c) in self.s.user_circles.iter().enumerate() {
            rows.push((format!("U{}", i + 1), *c));
        }
        if rows.is_empty() {
            ui.label("No circles yet. Enable auto-detect or draw circles with the circle tool.");
            return;
        }
        egui::Grid::new("results").striped(true).num_columns(6).show(ui, |ui| {
            for h in ["#", "radius", "dx", "dy", "offset", "% of r"] {
                ui.label(RichText::new(h).strong());
            }
            ui.end_row();
            for (name, c) in rows {
                let (dx, dy) = (c.x - rx, c.y - ry);
                let d = (dx * dx + dy * dy).sqrt();
                let col = if d <= tol {
                    Color32::from_rgb(80, 220, 100)
                } else if d <= tol * 3.0 {
                    Color32::from_rgb(240, 190, 40)
                } else {
                    Color32::from_rgb(255, 90, 80)
                };
                ui.label(name);
                ui.label(format!("{:.1}", c.r));
                ui.label(format!("{:+.1}", dx));
                ui.label(format!("{:+.1}", dy));
                ui.label(RichText::new(format!("{:.1}", d)).color(col).strong());
                ui.label(format!("{:.1}%", 100.0 * d / c.r.max(1.0)));
                ui.end_row();
            }
        });
        ui.label(
            RichText::new(format!(
                "Offsets are in pixels from the {} ({:.1}, {:.1}). dx > 0 = right, dy > 0 = down.",
                match self.s.overlay.reference {
                    RefMode::OverlayCenter => "overlay centre".to_string(),
                    RefMode::LargestCircle => "largest circle centre".to_string(),
                    RefMode::FixedRing => format!("centre of the r ≈ {:.0} ring", self.s.overlay.ref_radius),
                },
                rx,
                ry
            ))
            .small()
            .weak(),
        );
    }

    fn calibration_panel(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Two-position axis").strong());
        ui.label(
            RichText::new(
                "Record A, rotate the WHOLE camera assembly about half a turn in the focuser \
                 (not the camera inside its holder), record B. The app finds the focuser axis \
                 from how the image rotated. Collimation is then each ring's distance from the \
                 axis in a single frame; averaging A and B tells you nothing about the mirrors.",
            )
            .small(),
        );
        for (slot, text) in [(Slot::A, "Record A"), (Slot::B, "Rotate in focuser, record B")] {
            ui.horizontal(|ui| {
                let busy = matches!(self.calib.collecting, Some((s, _)) if s == slot);
                if ui.add_enabled(!busy && self.capture.is_some(), egui::Button::new(text)).clicked() {
                    self.s.detect.enabled = true;
                    self.calib.collecting = Some((slot, Vec::new()));
                }
                let rec = if slot == Slot::A { &self.calib.a } else { &self.calib.b };
                let status = match (&self.calib.collecting, rec) {
                    (Some((s, v)), _) if *s == slot => format!("measuring {}/{}", v.len(), CALIB_SAMPLES),
                    (_, Some(f)) => format!("{} rings", f.len()),
                    _ => "not recorded".into(),
                };
                ui.label(status);
            });
        }
        if let Some(sol) = self.calib.solution.clone() {
            let ang_ok = (sol.angle_deg - 180.0).abs() <= 20.0;
            let rms_ok = sol.rms <= 1.5;
            let good = |ok: bool| if ok { Color32::from_rgb(80, 220, 100) } else { Color32::from_rgb(255, 150, 60) };
            ui.label(format!("Axis: ({:.1}, {:.1})", sol.axis.0, sol.axis.1));
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("rotation {:.0}°", sol.angle_deg)).color(good(ang_ok)));
                ui.label(RichText::new(format!("fit error {:.1} px", sol.rms)).color(good(rms_ok)));
            });
            if !ang_ok {
                ui.label(RichText::new("Rotation was far from a half turn; the axis is less certain.").small());
            }
            egui::Grid::new("twopos").striped(true).num_columns(5).show(ui, |ui| {
                for h in ["ring r", "off axis A", "off axis B", "fit", ""] {
                    ui.label(RichText::new(h).strong());
                }
                ui.end_row();
                for r in &sol.rings {
                    ui.label(format!("{:.0}", r.r));
                    ui.label(format!("{:.1}", r.dist_a));
                    ui.label(format!("{:.1}", r.dist_b));
                    ui.label(format!("{:.1}", r.residual));
                    ui.label(if r.used {
                        RichText::new("rotates").color(Color32::from_rgb(80, 220, 100))
                    } else {
                        RichText::new("parallax?").color(Color32::from_rgb(240, 190, 40))
                    });
                    ui.end_row();
                }
            });
            ui.label(
                RichText::new(
                    "\"off axis\" is the ring's distance from the axis in each position; the two should \
                     agree. Rings marked parallax? did not follow the rotation (usually near rings, \
                     when the lens sits off the focuser axis) and were left out of the fit.",
                )
                .small()
                .weak(),
            );
            ui.horizontal(|ui| {
                if ui.button("Use axis as overlay centre").clicked() {
                    self.set_center(sol.axis.0, sol.axis.1);
                    self.s.overlay.reference = RefMode::OverlayCenter;
                    self.note(format!("Overlay centre set to the axis ({:.1}, {:.1})", sol.axis.0, sol.axis.1));
                }
                if ui.button("Clear").clicked() {
                    self.calib = Calib { a: None, b: None, collecting: None, solution: None };
                }
            });
            ui.label(
                RichText::new("With the axis as overlay centre, the Results table shows each ring's live offset from the focuser axis.")
                    .small()
                    .weak(),
            );
        } else if self.calib.a.is_some() && self.calib.b.is_some() {
            ui.label(RichText::new("Could not match rings between A and B, or the camera was not rotated.").color(Color32::from_rgb(255, 150, 60)));
        }
        ui.separator();
        if ui
            .button("Centre on largest detected circle")
            .on_hover_text("Quick method: use the largest ring (usually the drawtube) as the axis")
            .clicked()
        {
            if let Some(c) = self.detected().first() {
                self.set_center(c.x, c.y);
                self.note(format!("Overlay centre set to ({:.1}, {:.1})", c.x, c.y));
            } else {
                self.note("No circle detected");
            }
        }
    }

    fn user_circles_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.snap_user, "Snap to edge");
            ui.color_edit_button_srgba_unmultiplied(&mut self.s.overlay.user_color);
            if ui.button("Clear all").clicked() {
                self.s.user_circles.clear();
            }
        });
        ui.label(RichText::new("Circle tool: drag from a feature's centre to its edge.").small().weak());
        let mut remove = None;
        let mut resnap = None;
        for (i, c) in self.s.user_circles.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("U{}: ({:.1}, {:.1}) r {:.1}", i + 1, c.x, c.y, c.r));
                if ui.small_button("snap").clicked() {
                    resnap = Some(i);
                }
                if ui.small_button("delete").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = resnap {
            let c = self.s.user_circles[i];
            if let Some(n) = self.snap(c) {
                self.s.user_circles[i] = n;
            } else {
                self.note("No clear edge near that circle");
            }
        }
        if let Some(i) = remove {
            self.s.user_circles.remove(i);
        }
    }

    fn snap(&self, c: Circle) -> Option<Circle> {
        let p = self.last.as_ref()?;
        detect::refine(&detect::log_image(&p.gray), p.w, p.h, c, (0.08 * c.r).max(6.0))
    }

    // ---------------------------------------------------------------------
    // image view
    // ---------------------------------------------------------------------
    fn image_view(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_gray(12));
        let Some(p) = &self.last else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                if self.capture.is_some() { "Waiting for frames…" } else { "Not connected — choose a source and press Connect" },
                egui::FontId::proportional(18.0),
                Color32::GRAY,
            );
            return;
        };
        self.view.size = rect.size();
        let (w, h) = (p.w as f32, p.h as f32);
        let fit_zoom = (rect.width() / w).min(rect.height() / h);
        if self.view.fit {
            self.view.zoom = fit_zoom;
            self.view.center = (w / 2.0, h / 2.0);
        }
        let to_img = |v: &View, s: Pos2| {
            (v.center.0 + (s.x - rect.center().x) / v.zoom, v.center.1 + (s.y - rect.center().y) / v.zoom)
        };
        // zoom with the wheel around the cursor
        if let Some(hp) = resp.hover_pos() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                let before = to_img(&self.view, hp);
                let nz = (self.view.zoom * (scroll * 0.0025).exp()).clamp(fit_zoom * 0.5, 40.0);
                self.view.zoom = nz;
                self.view.center = (before.0 - (hp.x - rect.center().x) / nz, before.1 - (hp.y - rect.center().y) / nz);
                self.view.fit = false;
            }
        }
        // panning: right/middle drag always, left drag with the pan tool
        let pan = resp.dragged_by(PointerButton::Secondary)
            || resp.dragged_by(PointerButton::Middle)
            || (self.tool == Tool::Pan && resp.dragged_by(PointerButton::Primary));
        if pan {
            let d = resp.drag_delta();
            self.view.center.0 -= d.x / self.view.zoom;
            self.view.center.1 -= d.y / self.view.zoom;
            self.view.fit = false;
        }
        if resp.double_clicked() {
            self.view.fit = true;
        }
        if pan || resp.double_clicked() || resp.hover_pos().is_some() && ui.input(|i| i.smooth_scroll_delta.y != 0.0) {
            // the view is the user's now
            self.view.auto_left = 0;
        }
        // tools
        let ptr = resp.interact_pointer_pos().map(|s| to_img(&self.view, s));
        if !self.s.manual_mode && self.guided.pick_role.is_some() && resp.clicked_by(PointerButton::Primary) {
            if let Some((x, y)) = ptr {
                let k = 1.0 / self.view.zoom;
                self.guided_pick(x, y, k);
            }
        }
        match self.tool {
            Tool::SetCenter => {
                if resp.clicked_by(PointerButton::Primary) {
                    if let Some((x, y)) = ptr {
                        self.set_center(x, y);
                        self.note(format!("Overlay centre set to ({x:.1}, {y:.1})"));
                    }
                }
            }
            Tool::DrawCircle => {
                if resp.drag_started_by(PointerButton::Primary) {
                    self.drag_start = ptr;
                }
                if resp.dragged_by(PointerButton::Primary) {
                    if let (Some(s), Some(c)) = (self.drag_start, ptr) {
                        let r = ((c.0 - s.0).powi(2) + (c.1 - s.1).powi(2)).sqrt();
                        self.draft = Some(Circle::new(s.0, s.1, r));
                    }
                }
                if resp.drag_stopped_by(PointerButton::Primary) {
                    if let Some(c) = self.draft.take() {
                        if c.r > 3.0 {
                            let c = if self.snap_user { self.snap(c).unwrap_or(c) } else { c };
                            self.s.user_circles.push(c);
                        }
                    }
                    self.drag_start = None;
                }
            }
            Tool::Pan => {}
        }
        let p = self.last.as_ref().unwrap();
        let tl = (self.view.center.0 - rect.width() / 2.0 / self.view.zoom, self.view.center.1 - rect.height() / 2.0 / self.view.zoom);
        let img_rect = Rect::from_min_size(
            Pos2::new(rect.min.x - tl.0 * self.view.zoom, rect.min.y - tl.1 * self.view.zoom),
            Vec2::new(w * self.view.zoom, h * self.view.zoom),
        );
        if let Some(t) = &self.tex {
            painter.image(t.id(), img_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), crate::theme::image_tint());
        }
        let detected = self.detected();
        let marks = self.marks();
        let st = OverlayState {
            w: p.w,
            h: p.h,
            center: self.center(),
            detected: &detected,
            spot: self.spot.as_ref().map(|t| t.c),
            user: &self.s.user_circles,
            draft: self.draft,
            marks: &marks,
        };
        let mut pen = ScreenPen { painter: &painter, origin: rect.min, view: tl, zoom: self.view.zoom };
        let guided = !self.s.manual_mode;
        if !guided || self.s.guided_full_overlay {
            overlay::draw(&mut pen, &self.s.overlay, &st);
        }
        if guided {
            self.guided_overlay(&mut pen);
            let pill = |text: &str, y: f32, size: f32| {
                let galley = painter.layout_no_wrap(text.to_string(), egui::FontId::proportional(size), crate::theme::text());
                let pos = Pos2::new(rect.center().x - galley.size().x / 2.0, y);
                painter.rect_filled(
                    Rect::from_min_size(pos - Vec2::new(18.0, 9.0), galley.size() + Vec2::new(36.0, 18.0)),
                    egui::CornerRadius::same(22),
                    Color32::from_black_alpha(170),
                );
                painter.galley(pos, galley, crate::theme::text());
            };
            if let Some(b) = &self.guided.banner {
                pill(b, rect.top() + 18.0, 21.0);
            }
            if let Some((m, t)) = &self.msg {
                if t.elapsed() < Duration::from_secs(6) {
                    pill(m, rect.bottom() - 46.0, 15.0);
                }
            }
        }

        self.cursor = resp.hover_pos().map(|s| to_img(&self.view, s));
        if self.frozen {
            painter.text(
                rect.left_top() + Vec2::new(10.0, 10.0),
                egui::Align2::LEFT_TOP,
                "FROZEN (Space)",
                egui::FontId::proportional(16.0),
                Color32::YELLOW,
            );
        }
        let cursor_icon = match self.tool {
            Tool::Pan => egui::CursorIcon::Grab,
            _ => egui::CursorIcon::Crosshair,
        };
        if resp.hovered() {
            ui.ctx().set_cursor_icon(cursor_icon);
        }
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        let (mut dx, mut dy) = (0.0, 0.0);
        let mut snap = false;
        let mut freeze = false;
        let mut full = false;
        let mut fit = false;
        let mut one = false;
        let mut zoom_scope = false;
        ctx.input(|i| {
            let step = if i.modifiers.shift { 10.0 } else { 0.5 };
            if i.key_pressed(egui::Key::ArrowLeft) {
                dx -= step;
            }
            if i.key_pressed(egui::Key::ArrowRight) {
                dx += step;
            }
            if i.key_pressed(egui::Key::ArrowUp) {
                dy -= step;
            }
            if i.key_pressed(egui::Key::ArrowDown) {
                dy += step;
            }
            snap = i.key_pressed(egui::Key::S) && i.modifiers.command;
            freeze = i.key_pressed(egui::Key::Space);
            full = i.key_pressed(egui::Key::F11);
            fit = i.key_pressed(egui::Key::F) && !i.modifiers.command;
            one = i.key_pressed(egui::Key::Num1);
            zoom_scope = i.key_pressed(egui::Key::Z);
        });
        if zoom_scope {
            self.zoom_to_scope();
        }
        if dx != 0.0 || dy != 0.0 {
            let (x, y) = self.center();
            self.set_center(x + dx, y + dy);
        }
        if snap {
            self.snapshot();
        }
        if freeze {
            self.frozen = !self.frozen;
        }
        if full {
            self.fullscreen = !self.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
        }
        if fit {
            self.view.fit = true;
        }
        if one {
            self.view.fit = false;
            self.view.zoom = 1.0;
        }
    }

    fn handle_shot(&mut self, ctx: &egui::Context) {
        let Some((path, t0, requested)) = self.shot.clone() else { return };
        ctx.request_repaint();
        // BRIGHTCAL_SHOT_STEPS=Welcome,Camera,...: with the autopilot, save one
        // screenshot per listed step (<path stem>_<Step>.png), then quit.
        if let Ok(list) = std::env::var("BRIGHTCAL_SHOT_STEPS") {
            let want: Vec<String> = list.split(',').map(|s| s.trim().to_string()).collect();
            let (step, since) = match &self.star {
                Some(st) if self.guided.preview.is_none() => (st.label(), st.entered_at),
                _ => (self.guided.shot_label(), self.guided.entered_at),
            };
            let dwell = std::env::var("BRIGHTCAL_SHOT_DWELL").ok().and_then(|v| v.parse().ok()).unwrap_or(4.0f32);
            // the final check needs a few seconds of steady readings first
            let dwell = if step == "Verify" { dwell.max(12.0) } else { dwell };
            let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
            let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
            let target = dir.join(format!("{stem}_{step}.png"));
            let pending = want.contains(&step) && !self.shots_done.contains(&step);
            self.guided.hold = pending;
            if let Some(st) = &mut self.star {
                st.hold = pending;
            }
            if pending && since.elapsed().as_secs_f32() > dwell {
                self.shots_done.push(step);
                ctx.request_screenshot(move |img| {
                    let [w, h] = img.resolution();
                    let rgb: Vec<u8> = img.pixels().iter().flat_map(|c| [c.r(), c.g(), c.b()]).collect();
                    let _ = write_png(&target, w, h, &rgb);
                });
            }
            if self.shots_done.len() >= want.len() && !requested {
                self.shot = Some((path, Instant::now(), true));
            }
            if requested && t0.elapsed() > Duration::from_secs(2) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        }
        let delay = std::env::var("BRIGHTCAL_SHOT_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(4u64);
        if !requested && t0.elapsed() > Duration::from_secs(delay) {
            // also keep the unannotated frame for offline analysis
            if let Some(p) = &self.last {
                let raw = path.with_file_name(format!(
                    "{}_raw.png",
                    path.file_stem().unwrap_or_default().to_string_lossy()
                ));
                let _ = write_png(&raw, p.w, p.h, &p.raw_rgb);
            }
            let c2 = ctx.clone();
            ctx.request_screenshot(move |img| {
                let [w, h] = img.resolution();
                let rgb: Vec<u8> = img.pixels().iter().flat_map(|c| [c.r(), c.g(), c.b()]).collect();
                let _ = write_png(&path, w, h, &rgb);
                c2.send_viewport_cmd(egui::ViewportCommand::Close);
                c2.request_repaint();
            });
            self.shot = Some((PathBuf::new(), t0, true));
        }
    }

    fn autosave(&mut self) {
        if self.last_save.elapsed() < Duration::from_secs(3) {
            return;
        }
        self.last_save = Instant::now();
        let j = serde_json::to_string(&self.s).unwrap_or_default();
        if j != self.saved_json {
            if self.s.save().is_ok() {
                self.saved_json = j;
            }
        }
    }
}

/// Generic widget for a camera control. Returns Some(change) when edited.
fn control_widget(ui: &mut egui::Ui, sp: &ControlSpec) -> Option<(String, f64, bool)> {
    let mut v = sp.value;
    let mut auto = sp.auto;
    let mut changed = false;
    if let Some(choices) = &sp.choices {
        let mut idx = (v.round() as usize).min(choices.len().saturating_sub(1));
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt(&sp.key)
                .selected_text(choices.get(idx).cloned().unwrap_or_default())
                .show_ui(ui, |ui| {
                    for (i, c) in choices.iter().enumerate() {
                        if ui.selectable_value(&mut idx, i, c).changed() {
                            changed = true;
                        }
                    }
                });
            ui.label(&sp.label);
        });
        v = idx as f64;
    } else {
        ui.horizontal(|ui| {
            let slider = egui::Slider::new(&mut v, sp.min..=sp.max)
                .logarithmic(sp.log_scale)
                .max_decimals(sp.decimals)
                .text(&sp.label);
            let r = ui.add_enabled(!auto, slider);
            // Apply when the drag ends (or immediately for clicks/typing), so we
            // don't flood a slow camera with control changes.
            if r.drag_stopped() || (r.changed() && !r.dragged()) {
                changed = true;
            }
            if sp.auto_capable && ui.checkbox(&mut auto, "auto").changed() {
                changed = true;
            }
        });
    }
    if changed {
        if sp.decimals == 0 && sp.choices.is_none() {
            v = v.round();
        }
        Some((sp.key.clone(), v, auto))
    } else {
        None
    }
}

fn timestamp() -> String {
    let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    // civil-from-days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}{m:02}{d:02}_{:02}{:02}{:02}Z", tod / 3600, tod / 60 % 60, tod % 60)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.theme_night != Some(self.s.night_mode) {
            crate::theme::apply(&ctx, self.s.night_mode);
            self.theme_night = Some(self.s.night_mode);
        }
        self.pump(&ctx);
        self.guided_tick();
        self.keyboard(&ctx);
        if !self.s.manual_mode {
            match self.home {
                Home::Start => self.start_screen(ui),
                Home::Bench => self.guided_home(ui),
                Home::Star => self.star_home(ui),
            }
        } else {
            self.manual_layout(ui);
        }
        if self.shot.is_none() {
            self.autosave();
        }
        self.handle_shot(&ctx);
    }
}

impl App {
    /// The classic window: toolbar, all panels on the left, status bar.
    fn manual_layout(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("menu").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("Save snapshot (Ctrl+S)").clicked() {
                        self.snapshot();
                        ui.close();
                    }
                    if ui.button("Choose snapshot folder…").clicked() {
                        if let Some(d) = rfd::FileDialog::new().set_directory(self.s.snapshot_dir()).pick_folder() {
                            self.s.snapshot_dir = d.display().to_string();
                        }
                        ui.close();
                    }
                    if ui.button("Open snapshot folder").clicked() {
                        let d = self.s.snapshot_dir();
                        let _ = std::fs::create_dir_all(&d);
                        let _ = open_folder(&d);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Reset all settings").clicked() {
                        let keep = (self.s.sdk_path.clone(), self.s.camera_controls.clone());
                        self.s = Settings::fresh();
                        self.s.sdk_path = keep.0;
                        self.s.camera_controls = keep.1;
                        ui.close();
                    }
                    if ui.button("Quit").clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                ui.menu_button("View", |ui| {
                    if ui.button("Fit (F / double-click)").clicked() {
                        self.view.fit = true;
                        ui.close();
                    }
                    if ui.button("1:1 (1)").clicked() {
                        self.view.fit = false;
                        self.view.zoom = 1.0;
                        ui.close();
                    }
                    if ui.button("Full screen (F11)").clicked() {
                        self.fullscreen = !self.fullscreen;
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
                        ui.close();
                    }
                });
                ui.separator();
                if ui
                    .button(RichText::new("Guided mode").strong().color(crate::theme::accent()))
                    .on_hover_text("Step-by-step calibration and collimation")
                    .clicked()
                {
                    self.s.manual_mode = false;
                }
                ui.separator();
                ui.label("Tool:");
                ui.selectable_value(&mut self.tool, Tool::Pan, "Pan").on_hover_text("Left-drag pans (right-drag pans in any tool)");
                ui.selectable_value(&mut self.tool, Tool::SetCenter, "Set centre").on_hover_text("Click to place the overlay centre");
                ui.selectable_value(&mut self.tool, Tool::DrawCircle, "Circle").on_hover_text("Drag from centre to edge to add a reference circle");
                ui.separator();
                if ui.selectable_label(self.frozen, "Freeze").on_hover_text("Space").clicked() {
                    self.frozen = !self.frozen;
                }
                if ui.button("Snapshot").clicked() {
                    self.snapshot();
                }
                ui.separator();
                if ui.button("Zoom to scope").on_hover_text("Z").clicked() {
                    self.zoom_to_scope();
                }
                if ui.button("Fit").on_hover_text("F").clicked() {
                    self.view.fit = true;
                }
            });
        });

        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                match &self.capture {
                    Some(c) => ui.label(format!("{} · {:.1} fps", c.name, c.fps())),
                    None => ui.label("Not connected"),
                };
                if let Some(p) = &self.last {
                    ui.separator();
                    ui.label(format!("{}×{}", p.w, p.h));
                    if let Some((x, y)) = self.cursor {
                        if x >= 0.0 && y >= 0.0 && (x as usize) < p.w && (y as usize) < p.h {
                            let v = p.gray[y as usize * p.w + x as usize];
                            ui.separator();
                            ui.label(format!("x {x:.1}  y {y:.1}  value {v}"));
                        }
                    }
                }
                ui.separator();
                ui.label(format!("zoom {:.0}%", self.view.zoom * 100.0));
                if self.s.detect.enabled {
                    ui.separator();
                    ui.label(format!("detect {:.0} ms", self.det_ms));
                }
                if let Some((m, t)) = &self.msg {
                    if t.elapsed() < Duration::from_secs(8) {
                        ui.separator();
                        ui.label(RichText::new(m).color(Color32::LIGHT_BLUE));
                    }
                }
            });
        });

        egui::Panel::left("controls").resizable(true).default_size(360.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.manual_panels(ui, true));
        });

        egui::CentralPanel::no_frame().show(ui, |ui| self.image_view(ui));
    }

    fn manual_panels(&mut self, ui: &mut egui::Ui, open: bool) {
        ui.push_id(if open { "manual" } else { "advanced" }, |ui| {
            egui::CollapsingHeader::new("Source").default_open(open).show(ui, |ui| self.source_panel(ui));
            egui::CollapsingHeader::new("Camera").default_open(open).show(ui, |ui| self.camera_panel(ui));
            egui::CollapsingHeader::new("Results").default_open(open).show(ui, |ui| self.results_panel(ui));
            egui::CollapsingHeader::new("Calibration").default_open(false).show(ui, |ui| self.calibration_panel(ui));
            egui::CollapsingHeader::new("Overlay").default_open(false).show(ui, |ui| self.overlay_panel(ui));
            egui::CollapsingHeader::new("Detection").default_open(false).show(ui, |ui| self.detection_panel(ui));
            egui::CollapsingHeader::new("Image").default_open(false).show(ui, |ui| self.image_panel(ui));
            egui::CollapsingHeader::new("User circles").default_open(false).show(ui, |ui| self.user_circles_panel(ui));
        });
    }

    /// Guided Mode home: slim top bar, big live view, one step card.
    /// Switch to the star test. It uses the camera itself, so the bench
    /// view lets go of it.
    fn open_star(&mut self) {
        self.capture = None;
        self.star = Some(crate::star_ui::StarUi::new(&self.s, timestamp));
        self.home = Home::Star;
    }

    /// The first screen: bench collimation or star test.
    fn start_screen(&mut self, ui: &mut egui::Ui) {
        use crate::theme;
        let mut go = None;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::bg())).show(ui, |ui| {
            let full = ui.available_rect_before_wrap();
            let w = 1100.0f32.min(full.width() - 40.0);
            let h = 500.0f32.min(full.height() - 20.0);
            let area = Rect::from_center_size(full.center(), Vec2::new(w, h));
            ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                ui.horizontal(|ui| {
                    crate::logo::wordmark(ui, 48.0, theme::night());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let night = self.s.night_mode;
                        if ui.selectable_label(night, RichText::new("Night").size(14.5)).clicked() {
                            self.s.night_mode = !night;
                        }
                    });
                });
                ui.add_space(18.0);
                ui.label(RichText::new("What are you doing today?").size(24.0).strong());
                ui.add_space(12.0);
                let cw = (w - 40.0) / 3.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 20.0;
                    for (i, (title, text, button)) in [
                        ("Bench collimation", "Indoors, by day. A small camera in the focuser looks at the mirrors, and the app guides you screw by screw.", "Start on the bench"),
                        ("Star test", "Outside, on a clear night, with your imaging camera. The app defocuses a star and guides the last fine turns: the centre first, then the corners.", "Start the star test"),
                        ("Manual mode", "No steps, no guide. One window with every tool: camera, overlay, circles and measurements. Its toolbar has a button back to here.", "Open manual mode"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        egui::Frame::new().fill(theme::card()).corner_radius(egui::CornerRadius::same(14)).inner_margin(egui::Margin::same(22)).show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(cw - 44.0);
                                ui.set_height(230.0);
                                ui.label(RichText::new(title).size(22.0).strong());
                                ui.add_space(6.0);
                                ui.label(RichText::new(text).size(15.5).color(theme::muted()));
                                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                                    if theme::primary(ui, button) {
                                        go = Some(i);
                                    }
                                    if i == 1 && !self.s.guided_scope.rc() {
                                        ui.label(RichText::new("Made for Ritchey-Chretien telescopes so far.").color(theme::warn()));
                                    }
                                });
                            });
                        });
                    }
                });
                ui.add_space(12.0);
                ui.label(RichText::new("New telescope, or the mirrors were out? Do the bench first, then finish on a star.").color(theme::muted()));
            });
        });
        match go {
            Some(0) => self.home = Home::Bench,
            Some(1) => self.open_star(),
            Some(_) => self.s.manual_mode = true,
            None => {}
        }
    }

    fn star_home(&mut self, ui: &mut egui::Ui) {
        use crate::star_flow::Step;
        use crate::theme;
        let Some(mut star) = self.star.take() else {
            self.home = Home::Start;
            return;
        };
        let ctx = ui.ctx().clone();
        self.report_window(&ctx);
        crate::help::window(&ctx, &mut self.guided.show_help);
        let help = &mut self.guided.show_help;
        let mut start = false;
        let mut out = star.show(ui, &mut self.s, |ui, s, adv, number, title| {
            ui.horizontal(|ui| {
                crate::logo::wordmark(ui, 24.0, theme::night());
                ui.add_space(18.0);
                let seg = 40.0;
                let n = Step::ALL.len();
                let (r, _) = ui.allocate_exact_size(Vec2::new(seg * n as f32, 22.0), egui::Sense::hover());
                for i in 0..n {
                    let (h, col) = match (i + 1).cmp(&number) {
                        std::cmp::Ordering::Less => (5.0, theme::accent().gamma_multiply(0.7)),
                        std::cmp::Ordering::Equal => (8.0, theme::accent()),
                        std::cmp::Ordering::Greater => (5.0, theme::raised()),
                    };
                    let c = Pos2::new(r.left() + (i as f32 + 0.5) * seg, r.center().y);
                    ui.painter().rect_filled(Rect::from_center_size(c, Vec2::new(seg - 5.0, h)), egui::CornerRadius::same(3), col);
                }
                ui.add_space(10.0);
                ui.label(RichText::new(format!("Star test: {title}")).color(theme::muted()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.selectable_label(false, RichText::new("Start").size(14.5)).on_hover_text("Leave the star test: back to the first screen, for the bench or manual mode").clicked() {
                        start = true;
                    }
                    if ui.selectable_label(*help, RichText::new("Help").size(14.5)).clicked() {
                        *help = !*help;
                    }
                    if ui.selectable_label(*adv, RichText::new("Advanced").size(14.5)).clicked() {
                        *adv = !*adv;
                    }
                    if ui.selectable_label(s.night_mode, RichText::new("Night").size(14.5)).on_hover_text("Red display that keeps your night vision").clicked() {
                        s.night_mode = !s.night_mode;
                    }
                });
            });
        });
        if start && star.ask_leave() {
            out = crate::star_ui::Out::Leave;
        }
        match out {
            crate::star_ui::Out::Stay => self.star = Some(star),
            crate::star_ui::Out::Leave => {
                drop(star); // lets go of the camera and the devices
                self.home = Home::Start;
                self.connect(&ctx);
            }
            crate::star_ui::Out::Report(p, i) => {
                self.star = Some(star);
                self.open_pages(&ctx, p, i, &format!("BrightCAL_star_test_{}.pdf", timestamp()));
            }
        }
    }

    fn guided_home(&mut self, ui: &mut egui::Ui) {
        use crate::theme;
        let top = egui::Frame::new().fill(theme::bg()).inner_margin(egui::Margin::symmetric(16, 10));
        egui::Panel::top("g_top").frame(top).show(ui, |ui| {
            ui.horizontal(|ui| {
                crate::logo::wordmark(ui, 24.0, theme::night());
                ui.add_space(18.0);
                // step progress: one segment per step, a gap between calibration and collimation
                let steps = crate::guided::Step::ALL;
                let cur = self.guided.session.step.number() - 1;
                let seg = 26.0;
                let (r, _) = ui.allocate_exact_size(Vec2::new(seg * steps.len() as f32 + 12.0, 22.0), egui::Sense::hover());
                let p = ui.painter_at(r);
                let mut x = r.left();
                for (i, s) in steps.iter().enumerate() {
                    if *s == crate::guided::Step::SecTilt {
                        x += 12.0;
                    }
                    let h = if i == cur { 8.0 } else { 5.0 };
                    let col = if i < cur {
                        theme::accent().gamma_multiply(0.7)
                    } else if i == cur {
                        theme::accent()
                    } else {
                        theme::raised()
                    };
                    p.rect_filled(
                        Rect::from_center_size(Pos2::new(x + seg / 2.0, r.center().y), Vec2::new(seg - 5.0, h)),
                        egui::CornerRadius::same(3),
                        col,
                    );
                    x += seg;
                }
                ui.add_space(10.0);
                ui.label(RichText::new(self.guided.session.step.title()).color(theme::muted()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let adv = self.advanced_open;
                    if ui.selectable_label(false, RichText::new("Start").size(14.5)).on_hover_text("Choose bench collimation or star test").clicked() {
                        self.home = Home::Start;
                    }
                    if ui.selectable_label(self.guided.show_help, RichText::new("Help").size(14.5)).on_hover_text("Articles and manuals on collimation and drivers").clicked() {
                        self.guided.show_help = !self.guided.show_help;
                    }
                    if ui.selectable_label(adv, RichText::new("Advanced").size(14.5)).clicked() {
                        self.advanced_open = !adv;
                    }
                    let night = self.s.night_mode;
                    if ui.selectable_label(night, RichText::new("Night").size(14.5)).on_hover_text("Red display that keeps your night vision").clicked() {
                        self.s.night_mode = !night;
                    }
                    ui.add_space(8.0);
                    let (txt, col) = match &self.capture {
                        Some(c) => (format!("{}  {:.0} fps", c.name, c.fps()), theme::good()),
                        None => ("No camera".to_string(), theme::warn()),
                    };
                    ui.label(RichText::new(txt).size(13.5).color(theme::muted()));
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.5, col);
                });
            });
        });

        if self.advanced_open {
            let f = egui::Frame::new().fill(theme::card()).inner_margin(egui::Margin::same(14));
            egui::Panel::left("g_adv").frame(f).resizable(true).default_size(340.0).show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.label(RichText::new("Advanced").size(20.0).strong());
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Snapshot").clicked() {
                            self.snapshot();
                        }
                        if ui.selectable_label(self.frozen, "Freeze").clicked() {
                            self.frozen = !self.frozen;
                        }
                        if ui.button("Zoom to scope").clicked() {
                            self.zoom_to_scope();
                        }
                        if ui.button("Fit").clicked() {
                            self.view.fit = true;
                        }
                        if ui.button("Snapshot folder").clicked() {
                            let d = self.s.snapshot_dir();
                            let _ = std::fs::create_dir_all(&d);
                            let _ = open_folder(&d);
                        }
                    });
                    ui.checkbox(&mut self.s.guided_full_overlay, "Show the full measuring overlay");
                    self.sim_options_ui(ui);
                    if ui.button("Switch to manual mode").on_hover_text("The classic window with every tool").clicked() {
                        self.s.manual_mode = true;
                    }
                    ui.separator();
                    egui::CollapsingHeader::new("Steps").default_open(true).show(ui, |ui| self.guided_steps_ui(ui));
                    self.turn_log_ui(ui);
                    ui.separator();
                    self.manual_panels(ui, false);
                });
            });
        }

        // Split the rest by hand: live view on the left, a fixed-width step
        // card on the right that can never be covered or pushed wider.
        let ctx = ui.ctx().clone();
        self.report_window(&ctx);
        self.sec_info_window(&ctx);
        crate::help::window(&ctx, &mut self.guided.show_help);
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let full = ui.available_rect_before_wrap();
            let card_w = 440.0f32.min(full.width() * 0.5);
            let split = full.max.x - card_w;
            let img_r = Rect::from_min_max(full.min, Pos2::new(split, full.max.y));
            let card_r = Rect::from_min_max(Pos2::new(split, full.min.y), full.max);
            ui.painter().rect_filled(card_r, 0.0, theme::card());
            // the card first, so the live view shows this frame's instruction
            let inner = card_r.shrink2(Vec2::new(22.0, 18.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                ui.set_clip_rect(card_r);
                egui::ScrollArea::vertical().id_salt("g_card").show(ui, |ui| {
                    ui.set_width(inner.width() - 8.0);
                    ui.set_max_width(inner.width() - 8.0);
                    self.guided_panel(ui);
                });
            });
            ui.scope_builder(egui::UiBuilder::new().max_rect(img_r), |ui| {
                ui.set_clip_rect(img_r);
                self.image_view(ui);
            });
        });
    }
}

/// Image px across the view so a scope of radius `r` fills it.
fn zoom_span(r: f32) -> f32 {
    (2.25 * r).max(160.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scope_fills_the_view_in_every_simulator() {
        // the outer ring takes most of the view, whatever its size in the frame:
        // plain (442 px of 960) and realistic (135-170 px of 1096)
        for r in [442.0f32, 170.0, 150.0, 135.0] {
            let share = 2.0 * r / zoom_span(r);
            assert!((0.85..0.95).contains(&share), "r {r}: {share}");
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.capture = None;
        if self.shot.is_none() {
            let _ = self.s.save();
        }
    }
}

fn open_folder(p: &std::path::Path) -> std::io::Result<()> {
    #[cfg(windows)]
    let cmd = "explorer";
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let cmd = "xdg-open";
    std::process::Command::new(cmd).arg(p).spawn().map(|_| ())
}

#[allow(dead_code)]
fn _unused(_: OverlaySettings) {}
