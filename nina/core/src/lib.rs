//! BrightCAL's star test for NINA. These are the app's own files, not copies:
//! the plugin only supplies the equipment (`host.rs`) and a place to draw.
//!
//! All `bc_` functions for one screen must be called from one thread, and not
//! from NINA's own screen thread: leaving a step may wait for the camera.
#![allow(dead_code, unused_imports)]

macro_rules! app {
    ($($m:ident $f:literal),* $(,)?) => { $(#[path = $f] pub mod $m;)* };
}
app! {
    ascom "../../../src/ascom.rs",
    camera "../../../src/camera.rs",
    detect "../../../src/detect.rs",
    guided "../../../src/guided.rs",
    host "../../../src/host.rs",
    imgproc "../../../src/imgproc.rs",
    layouts "../../../src/layouts.rs",
    log "../../../src/log.rs",
    logo "../../../src/logo.rs",
    overlay "../../../src/overlay.rs",
    raster "../../../src/raster.rs",
    report "../../../src/report.rs",
    rig "../../../src/rig.rs",
    settings "../../../src/settings.rs",
    sim "../../../src/sim.rs",
    sim_real "../../../src/sim_real.rs",
    source "../../../src/source.rs",
    star "../../../src/star.rs",
    star_engine "../../../src/star_engine.rs",
    star_flow "../../../src/star_flow.rs",
    star_sim "../../../src/star_sim.rs",
    star_ui "../../../src/star_ui.rs",
    theme "../../../src/theme.rs",
    widgets "../../../src/widgets.rs",
}
mod paint;
pub mod simulated;

use egui::{pos2, vec2, Color32, Event, Key, Modifiers, PointerButton};
use settings::Settings;
use star_ui::{Out, StarUi};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};
use widgets::Preview;

pub struct Screen {
    ctx: egui::Context,
    paint: paint::Painter,
    star: StarUi,
    s: Settings,
    saved: Settings,
    save_at: Instant,
    /// The current colours are in use.
    themed: bool,
    preview: Option<Preview>,
    events: Vec<Event>,
    mods: Modifiers,
    focused: bool,
    start: Instant,
    copied: String,
    /// Points per pixel used for the last picture: the mouse comes in pixels.
    ppp: f32,
    /// Runs without a person: nothing of theirs is overwritten.
    auto: bool,
    label: String,
}

/// Focal length as set in NINA (mm).
fn open(focal: f64) -> Screen {
    log::init_as("BrightCAL-NINA.log");
    let mut s = Settings::load();
    if focal > 50.0 {
        s.guided_scope.focal_mm = focal as f32;
    }
    let ctx = egui::Context::default();
    // NINA's own typeface; BrightCAL's stays as the fallback
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    if let Ok(b) = std::fs::read(std::path::Path::new(&dir).join("Fonts\\segoeui.ttf")) {
        let mut f = egui::FontDefinitions::default();
        f.font_data.insert("segoe".into(), std::sync::Arc::new(egui::FontData::from_owned(b)));
        f.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "segoe".into());
        ctx.set_fonts(f);
    }
    Screen {
        ctx,
        paint: Default::default(),
        star: StarUi::new(&s, log::timestamp),
        saved: s.clone(),
        s,
        save_at: Instant::now(),
        themed: false,
        preview: None,
        events: Vec::new(),
        mods: Modifiers::default(),
        focused: false,
        start: Instant::now(),
        copied: String::new(),
        ppp: 1.0,
        auto: std::env::var("BRIGHTCAL_STAR_AUTO").is_ok(),
        label: String::new(),
    }
}

impl Screen {
    /// Draw. Returns how long nothing needs to happen, and the mouse pointer.
    fn draw(&mut self, w: usize, h: usize, dpi: f32) -> (Duration, i32) {
        // the screens want about 900 points: in a narrow panel all gets smaller
        self.ppp = dpi * (w as f32 / dpi / 900.0).clamp(0.65, 1.0);
        let screen = egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(w as f32, h as f32) / self.ppp);
        let mut input = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(self.start.elapsed().as_secs_f64()),
            events: std::mem::take(&mut self.events),
            focused: self.focused,
            ..Default::default()
        };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(self.ppp);
        if !self.themed {
            theme::apply(&self.ctx);
            self.themed = true;
        }
        let ctx = self.ctx.clone();
        let o = ctx.run_ui(input, |ui| self.ui(ui));
        self.paint.textures(&o.textures_delta);
        let shapes = ctx.tessellate(o.shapes, o.pixels_per_point);
        self.paint.paint(w, h, o.pixels_per_point, theme::bg(), &shapes);
        self.paint.forget(&o.textures_delta);
        for c in o.platform_output.commands {
            if let egui::OutputCommand::CopyText(t) = c {
                self.copied = t;
            }
        }
        self.keep_settings();
        let wait = o.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay).unwrap_or(Duration::from_millis(250));
        let cur = match o.platform_output.cursor_icon {
            egui::CursorIcon::PointingHand => 1,
            egui::CursorIcon::Text => 2,
            egui::CursorIcon::ResizeHorizontal | egui::CursorIcon::ResizeEast | egui::CursorIcon::ResizeWest => 3,
            _ => 0,
        };
        (wait, cur)
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // for runs without a person: leave each screen up long enough to be seen
        self.star.hold = self.preview.is_some() || self.star.entered_at.elapsed() < Duration::from_millis(1500);
        self.report(&ctx);
        let out = self.star.show(ui, &mut self.s, |ui, _, adv, number, title| star_ui::bar(ui, number, title, |ui| star_ui::advanced(ui, adv)));
        match out {
            Out::Stay => {}
            Out::Leave => self.star = StarUi::new(&self.s, log::timestamp),
            Out::Report(p, i) => self.preview = Some(Preview::new(&ctx, p, &i, &format!("BrightCAL_star_test_{}.pdf", log::timestamp()))),
        }
        self.label = self.star.label();
    }

    fn report(&mut self, ctx: &egui::Context) {
        let Some(pv) = &self.preview else { return };
        let (mut save, close) = pv.window(ctx);
        let auto = std::env::var("BRIGHTCAL_REPORT_OUT").ok().filter(|_| self.auto);
        save |= auto.is_some() && pv.opened.elapsed() > Duration::from_secs(3);
        if save {
            let p = auto.map(Into::into).unwrap_or_else(|| {
                let d = dirs::document_dir().unwrap_or_else(|| ".".into()).join("BrightCAL");
                let _ = std::fs::create_dir_all(&d);
                d.join(&pv.name)
            });
            self.star.notice = Some(match std::fs::write(&p, &pv.pdf) {
                Ok(()) => format!("Report saved: {}", p.display()),
                Err(e) => format!("Could not save the report: {e}"),
            });
        }
        if save || close {
            self.preview = None;
        }
    }

    /// The app has the same settings file: write back only what is set here.
    fn keep_settings(&mut self) {
        if self.save_at.elapsed() < Duration::from_secs(1) || self.auto {
            return;
        }
        self.save_at = Instant::now();
        let key = |s: &Settings| (s.guided_layout.clone(), s.star_filter.clone(), s.star_both_sides, s.star_exposure.to_bits());
        if key(&self.s) == key(&self.saved) {
            return;
        }
        let mut f = Settings::load();
        f.guided_layout = self.s.guided_layout.clone();
        f.star_filter = self.s.star_filter.clone();
        f.star_both_sides = self.s.star_both_sides;
        f.star_exposure = self.s.star_exposure;
        if let Err(e) = f.save() {
            log::log(&format!("settings not saved: {e}"));
        }
        self.saved = self.s.clone();
    }

    fn event(&mut self, kind: i32, a: f32, b: f32, c: i32, text: &str) {
        let at = pos2(a / self.ppp, b / self.ppp);
        match kind {
            0 => self.events.push(Event::PointerMoved(at)),
            1 | 2 => {
                let button = if c == 1 { PointerButton::Secondary } else { PointerButton::Primary };
                self.events.push(Event::PointerMoved(at));
                self.events.push(Event::PointerButton { pos: at, button, pressed: kind == 1, modifiers: self.mods });
            }
            3 => self.events.push(Event::PointerGone),
            4 => self.events.push(Event::MouseWheel { unit: egui::MouseWheelUnit::Point, source: egui::MouseWheelSource::Wheel, delta: vec2(0.0, b), phase: egui::TouchPhase::Move, modifiers: self.mods }),
            5 => {
                let t: String = text.chars().filter(|c| !c.is_control()).collect();
                if !t.is_empty() {
                    self.events.push(Event::Text(t));
                }
            }
            6 | 7 => {
                if let Some(key) = Key::from_name(text) {
                    self.events.push(Event::Key { key, physical_key: None, pressed: kind == 6, repeat: false, modifiers: self.mods });
                }
            }
            8 => {
                self.focused = c != 0;
                self.events.push(Event::WindowFocused(c != 0));
            }
            9 => {
                let ctrl = c & 1 != 0;
                self.mods = Modifiers { ctrl, shift: c & 2 != 0, alt: c & 4 != 0, mac_cmd: false, command: ctrl };
                self.events.push(Event::ModifiersChanged(self.mods));
            }
            10 => self.events.push(Event::Paste(text.into())),
            11 => self.events.push(Event::Copy),
            _ => {}
        }
    }
}

/// A finished picture. The pixels stay valid until the next call.
#[repr(C)]
pub struct Frame {
    /// Blue, green, red, unused; no gaps between rows.
    pub px: *const u8,
    pub w: u32,
    pub h: u32,
    /// Draw again after this long, or at once when something is pressed.
    pub wait_ms: u32,
    /// 0 arrow, 1 hand, 2 text, 3 left-right.
    pub pointer: i32,
    /// NINA's equipment is in use.
    pub busy: i32,
}

unsafe fn text<'a>(p: *const u8, n: usize) -> std::borrow::Cow<'a, str> {
    if p.is_null() {
        "".into()
    } else {
        String::from_utf8_lossy(std::slice::from_raw_parts(p, n))
    }
}

/// Start. `t` is NINA's equipment. Null if it failed.
///
/// # Safety
/// The functions in `t` stay valid until the program ends.
#[no_mangle]
pub unsafe extern "C" fn bc_open(t: *const host::Table, focal_mm: f64) -> *mut Screen {
    if t.is_null() {
        return std::ptr::null_mut();
    }
    host::set(Some(*t));
    catch_unwind(|| Box::into_raw(Box::new(open(focal_mm)))).unwrap_or(std::ptr::null_mut())
}

/// Stop everything that runs and let go of the equipment.
///
/// # Safety
/// `s` comes from `bc_open` and is not used again.
#[no_mangle]
pub unsafe extern "C" fn bc_close(s: *mut Screen) {
    if !s.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| drop(Box::from_raw(s))));
    }
}

/// Mouse and keyboard, see `Screen::event`.
///
/// # Safety
/// `s` is valid, `p` holds `n` bytes of UTF-8 or is null.
#[no_mangle]
pub unsafe extern "C" fn bc_event(s: *mut Screen, kind: i32, a: f32, b: f32, c: i32, p: *const u8, n: usize) {
    if let Some(s) = s.as_mut() {
        let t = text(p, n);
        let _ = catch_unwind(AssertUnwindSafe(|| s.event(kind, a, b, c, &t)));
    }
}

/// NINA's colours, each 0xRRGGBB: background, text, button, its text, selected,
/// border. Call it again when they change.
///
/// # Safety
/// `s` is valid and `c` points to six numbers.
#[no_mangle]
pub unsafe extern "C" fn bc_theme(s: *mut Screen, c: *const u32) {
    if let Some(s) = s.as_mut() {
        let k = |i: usize| {
            let v = *c.add(i);
            Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
        };
        theme::set_host(Some(theme::Palette { bg: k(0), text: k(1), button: k(2), button_text: k(3), selected: k(4), border: k(5) }));
        s.themed = false;
    }
}

/// Draw the screen, `w` x `h` pixels. Returns 1, or 0 if it failed.
///
/// # Safety
/// `s` and `out` are valid.
#[no_mangle]
pub unsafe extern "C" fn bc_draw(s: *mut Screen, w: u32, h: u32, dpi: f32, out: *mut Frame) -> i32 {
    let (Some(s), Some(out)) = (s.as_mut(), out.as_mut()) else { return 0 };
    if !(16..=16384).contains(&w) || !(16..=16384).contains(&h) || !(0.5..=8.0).contains(&dpi) {
        return 0;
    }
    match catch_unwind(AssertUnwindSafe(|| s.draw(w as usize, h as usize, dpi))) {
        Ok((wait, pointer)) => {
            *out = Frame { px: s.paint.px.as_ptr() as *const u8, w, h, wait_ms: wait.as_millis().min(1000) as u32, pointer, busy: s.star.in_use() as i32 };
            1
        }
        Err(_) => 0,
    }
}

/// Text: 0 = copied by the person since last asked, 1 = the name of the
/// screen that is up. Returns its length; nothing is written if it won't fit.
///
/// # Safety
/// `s` is valid, `buf` holds `cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn bc_text(s: *mut Screen, what: i32, buf: *mut u8, cap: usize) -> usize {
    let Some(s) = s.as_mut() else { return 0 };
    let t = if what == 0 { std::mem::take(&mut s.copied) } else { s.label.clone() };
    if t.len() <= cap && !buf.is_null() {
        std::ptr::copy_nonoverlapping(t.as_ptr(), buf, t.len());
    }
    t.len()
}
