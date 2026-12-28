//! Star test: the screens. The live view on the left, one card on the right
//! with one main button, like the bench collimation. What to do next comes
//! from `star_flow`, the pictures and numbers from `star_engine`.

use crate::guided as g;
use crate::host::{self, HOST};
use crate::layouts::{self, DiagramStyle, Layout, Mirror};
use crate::report::{Img, Page, StarReport};
use crate::rig::{Kind, MountState, State, SIM};
use crate::settings::Settings;
use crate::star::{self, mag};
use crate::star_engine::{Choice, Engine, Job, Learned, Picture, RING_OK};
use crate::star_flow::{self as flow, FineEnd, Flow, Session, Stage, Step};
use crate::star_sim::{Shared, World};
use crate::theme;
use crate::widgets::{bullseye_in, instruction, lead, more};
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, RichText, Stroke};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The built-in simulator, named so it can't be taken for ASCOM's own ones.
pub const SIM_NAME: &str = "BrightCAL simulator";

const EDGE: Color32 = Color32::from_rgb(0xf5, 0xcf, 0x3c);
const SHADOW: Color32 = Color32::from_rgb(0x2f, 0xd3, 0xee);
const ARROW: Color32 = Color32::from_rgb(0xff, 0x9f, 0x43);

/// What the window should do after drawing.
pub enum Out {
    Stay,
    Leave,
    Report(Vec<Page>, Vec<Img>),
}

pub struct StarUi {
    engine: Option<Engine>,
    flow: Flow,
    world: Shared,
    drivers: Vec<(Kind, Vec<(String, String)>)>,
    pick: usize,
    filter: Option<usize>,
    filter_set: bool,
    nudge: f64,
    tex: Vec<egui::TextureHandle>,
    shown_seq: u64,
    picture: Option<Picture>,
    pictures: [Option<Img>; 4],
    locks_loose: bool,
    advanced: bool,
    /// Focuser position typed in.
    goto: String,
    /// Asking whether anything is left to do before leaving.
    leaving: bool,
    /// A report of the results on screen was made.
    reported: bool,
    msg: Option<String>,
    /// Good news to show, such as where a report went.
    pub notice: Option<String>,
    /// Inside NINA: use the simulator instead of NINA's equipment.
    practise: bool,
    last_save: Instant,
    /// Screenshot runs press the main button by themselves.
    auto: Option<Instant>,
    pub hold: bool,
    entered: Option<String>,
    pub entered_at: Instant,
}

impl StarUi {
    pub fn new(s: &Settings, stamp: fn() -> String) -> StarUi {
        let old = Session::load().unwrap_or_default();
        // keep what was learned, start the test itself afresh
        let ses = Session { knobs: old.knobs, maps_for: old.maps_for, learned: old.learned, learn_dirs: old.learn_dirs, focuser: old.focuser, camera: old.camera, started: stamp(), ..Default::default() };
        let auto = std::env::var("BRIGHTCAL_STAR_AUTO").is_ok();
        let seed = std::env::var("BRIGHTCAL_SIM_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or_else(|| if auto { 11 } else { clock() });
        let mut ui = StarUi {
            engine: None,
            flow: Flow::new(if auto { Session::default() } else { ses }, layout_of(s), stamp),
            world: Arc::new(Mutex::new(World::new(seed))),
            drivers: Vec::new(),
            pick: 0,
            filter: None,
            filter_set: false,
            nudge: 180.0,
            tex: Vec::new(),
            shown_seq: 0,
            picture: None,
            pictures: Default::default(),
            locks_loose: false,
            advanced: std::env::var("BRIGHTCAL_STAR_ADVANCED").is_ok(),
            goto: String::new(),
            leaving: false,
            reported: false,
            msg: None,
            notice: None,
            practise: false,
            last_save: Instant::now(),
            auto: auto.then(Instant::now),
            hold: false,
            entered: None,
            entered_at: Instant::now(),
        };
        if let Some(a) = std::env::var("BRIGHTCAL_SIM_AIR").ok().and_then(|v| v.parse().ok()) {
            ui.world.lock().unwrap().air = a;
        }
        if host::active() {
            // the simulated telescope can also stand behind NINA's devices
            ui.world = host::world();
        } else {
            ui.refresh();
        }
        ui
    }

    fn refresh(&mut self) {
        self.drivers = Kind::ALL.iter().map(|k| (*k, crate::ascom::drivers_of(k.ascom()).unwrap_or_default())).collect();
    }

    /// Name of what is on screen, for screenshot runs.
    pub fn label(&self) -> String {
        let st = format!("Star{:?}{}", self.flow.s.step, if self.leaving { "Leaving" } else if self.flow.fine().is_some() { "Fine" } else if self.flow.no_look { "Skipped" } else if self.flow.backing.is_some() { "Room" } else if self.flow.look_only { "Look" } else { "" });
        if self.flow.ask.is_some() && self.flow.warn.is_none() && self.flow.mirror().is_some_and(|m| self.flow.had_tight(m)) {
            return format!("{st}Tight");
        }
        match (&self.flow.ask, self.flow.busy(), self.flow.passed()) {
            (Some(_), ..) => format!("{st}Turn"),
            (_, true, _) => format!("{st}Busy"),
            (_, _, true) => format!("{st}Good"),
            _ => st,
        }
    }

    fn sim(&self, s: &Settings) -> bool {
        if host::active() {
            return self.flow.s.camera == SIM_NAME;
        }
        s.star_devices.get(Kind::Camera.ascom()).map(|d| d.0 == SIM).unwrap_or(false)
    }

    fn choices(&self, s: &Settings) -> Vec<Choice> {
        if host::active() {
            return Kind::ALL
                .iter()
                .filter_map(|k| if self.practise { Some((*k, SIM.into(), SIM_NAME.into())) } else { host::name_of(*k).ok().map(|n| (*k, HOST.into(), n)) })
                .collect();
        }
        Kind::ALL
            .iter()
            .filter_map(|k| s.star_devices.get(k.ascom()).map(|(id, n)| (*k, id.clone(), n.clone())))
            .filter(|c| !c.1.is_empty())
            .collect()
    }

    fn connect(&mut self, s: &Settings, ctx: &egui::Context) {
        self.engine = None;
        let c2 = ctx.clone();
        let choices = self.choices(s);
        let pick = |k: Kind| choices.iter().find(|c| c.0 == k);
        // what the simulator taught is no use on a real telescope, and the
        // other way round
        let camera = pick(Kind::Camera).map(|d| if d.1 == SIM { SIM_NAME.to_string() } else { d.2.clone() }).unwrap_or_default();
        let old = std::mem::replace(&mut self.flow.s.camera, camera);
        if !old.is_empty() && (old == SIM_NAME) != (self.flow.s.camera == SIM_NAME) {
            let x = Session::default();
            (self.flow.s.knobs, self.flow.s.maps_for, self.flow.s.learned, self.flow.s.learn_dirs) = (x.knobs, x.maps_for, x.learned, x.learn_dirs);
        }
        // focus belongs to one focuser
        let id = pick(Kind::Focuser).map(|d| if d.1 == HOST { format!("{HOST}: {}", d.2) } else { d.1.clone() }).unwrap_or_default();
        if id != self.flow.s.focuser {
            self.flow.s.focuser = id;
            self.flow.s.learned.best_focus = None;
        }
        let learned: Learned = self.flow.s.learned;
        let e = Engine::start(&choices, learned, s.guided_scope.focal_mm, self.world.clone(), self.auto.is_none() || host::active(), move || c2.request_repaint());
        self.engine = Some(e);
        self.filter_set = false;
        self.msg = None;
    }

    fn mount(&self) -> Option<MountState> {
        match self.engine.as_ref()?.state(Kind::Mount)? {
            State::Mount(m) => Some(m),
            _ => None,
        }
    }
    fn angle(&self) -> Option<f64> {
        match self.engine.as_ref()?.state(Kind::Rotator)? {
            State::Rotator { angle, .. } => Some(angle),
            _ => None,
        }
    }
    fn has(&self, k: Kind) -> bool {
        self.engine.as_ref().and_then(|e| e.state(k)).is_some()
    }

    /// The main button of a step (pressed by itself in screenshot runs).
    fn go(&mut self, ui: &mut egui::Ui, text: &str) -> bool {
        let hit = theme::primary(ui, text);
        self.auto_press() || hit
    }
    /// Test hook: a screenshot run presses this button instead of the main one.
    fn hook(&self, name: &str) -> bool {
        self.auto.is_some() && !self.hold && self.entered_at.elapsed() > Duration::from_millis(600) && std::env::var("BRIGHTCAL_STAR_PRESS").is_ok_and(|v| v.split(',').any(|x| x == name))
    }
    /// Is it time for a screenshot run to press the button of this step?
    fn auto_press(&mut self) -> bool {
        if let Some(t) = self.auto {
            let skips = self.flow.s.step == Step::Check && !self.flow.no_look && std::env::var("BRIGHTCAL_STAR_SKIP").is_ok();
            if !self.hold && !skips && t.elapsed() > Duration::from_millis(1200) && self.entered_at.elapsed() > Duration::from_millis(600) {
                self.auto = Some(Instant::now());
                return true;
            }
        }
        false
    }

    /// What is still open: the report, and the focuser away from focus.
    fn left_over(&self) -> (bool, bool) {
        let results = self.flow.s.centre.is_some() || self.flow.s.corners.is_some();
        let defocused = self.engine.as_ref().is_some_and(|e| match (e.state(Kind::Focuser), e.learned.lock().unwrap().best_focus) {
            (Some(State::Focuser { pos, .. }), Some(f)) => (pos as f32 - f.pos).abs() > 20.0,
            _ => false,
        });
        (results && !self.reported, defocused)
    }
    /// The person wants to leave: at once if nothing is left to do.
    pub fn ask_leave(&mut self) -> bool {
        self.leaving = self.left_over() != (false, false);
        !self.leaving
    }
    fn leave(&mut self, ui: &mut egui::Ui, s: &Settings) -> Out {
        instruction(ui, "Before you go");
        ui.add_space(4.0);
        if self.working(ui) {
            return Out::Stay;
        }
        if let Some(t) = self.flow.hand_error.clone() {
            theme::note(ui, theme::warn(), t);
        }
        let (report, defocused) = self.left_over();
        let mut out = Out::Stay;
        if report {
            lead(ui, "There is no report of these results yet. They can't be opened again later.");
            ui.add_space(6.0);
            if theme::primary(ui, "Create report") {
                out = self.report(s);
            }
            ui.add_space(8.0);
        }
        if defocused {
            lead(ui, "The focuser is still away from focus.");
            ui.add_space(6.0);
            let t = "Go back to focus";
            if if report { theme::secondary(ui, t) } else { theme::primary(ui, t) } {
                self.flow.by_hand(self.engine.as_mut().unwrap(), Job::Focus);
            }
            ui.add_space(8.0);
        }
        if report || defocused {
            if theme::secondary(ui, "Leave as it is") {
                return Out::Leave;
            }
        } else {
            lead(ui, "All done.");
            ui.add_space(6.0);
            if theme::primary(ui, "Leave the star test") {
                return Out::Leave;
            }
        }
        ui.add_space(6.0);
        if theme::link(ui, "Stay here") {
            self.leaving = false;
        }
        out
    }

    // ------------------------------------------------------------------
    pub fn show(&mut self, ui: &mut egui::Ui, s: &mut Settings, bar: impl FnOnce(&mut egui::Ui, &mut Settings, &mut bool, usize, &str)) -> Out {
        let ctx = ui.ctx().clone();
        if let Some(e) = &mut self.engine {
            self.flow.tick(e);
        }
        ctx.request_repaint_after(Duration::from_millis(if self.auto.is_some() { 50 } else { 250 }));
        let lb = self.label();
        if self.entered.as_ref() != Some(&lb) {
            self.entered = Some(lb);
            self.entered_at = Instant::now();
        }
        self.take_picture(&ctx);
        self.keep_pictures();
        if self.flow.dirty && self.last_save.elapsed() > Duration::from_secs(1) && self.auto.is_none() {
            self.flow.dirty = false;
            self.last_save = Instant::now();
            self.flow.s.updated = (self.flow.stamp)();
            if let Err(e) = self.flow.s.save() {
                self.msg = Some(format!("Could not save the session: {e}"));
            }
        }

        let mut adv = self.advanced;
        let top = egui::Frame::new().fill(theme::bg()).inner_margin(egui::Margin::symmetric(16, 10));
        let step = self.flow.s.step;
        egui::Panel::top("s_top").frame(top).show(ui, |ui| bar(ui, s, &mut adv, step.number(), step.title()));
        self.advanced = adv;
        if self.advanced {
            let f = egui::Frame::new().fill(theme::card()).inner_margin(egui::Margin::same(14));
            egui::Panel::left("s_adv").frame(f).resizable(true).default_size(320.0).show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.advanced_ui(ui));
            });
        }
        let mut out = Out::Stay;
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let full = ui.available_rect_before_wrap();
            let card_w = 440.0f32.min(full.width() * 0.5);
            let split = full.max.x - card_w;
            let left = Rect::from_min_max(full.min, pos2(split, full.max.y));
            let card = Rect::from_min_max(pos2(split, full.min.y), full.max);
            ui.painter().rect_filled(card, 0.0, theme::card());
            let inner = card.shrink2(vec2(22.0, 18.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                ui.set_clip_rect(card);
                egui::ScrollArea::vertical().id_salt("s_card").show(ui, |ui| {
                    ui.set_width(inner.width() - 8.0);
                    ui.set_max_width(inner.width() - 8.0);
                    out = self.card(ui, s);
                });
            });
            ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
                ui.set_clip_rect(left);
                self.view(ui, left);
            });
        });
        out
    }

    // ------------------------------------------------------------------
    // the picture
    // ------------------------------------------------------------------
    fn take_picture(&mut self, ctx: &egui::Context) {
        let Some(e) = &self.engine else {
            self.picture = None;
            return;
        };
        // the corner stars stay up while a turn is asked for
        let hold = self.flow.s.step == Step::Corners && !self.flow.busy() && self.flow.now.is_some() && matches!(self.picture, Some(Picture::Mosaic(_)));
        let p = {
            let s = e.shown.lock().unwrap();
            if hold && matches!(s.picture, Some((_, Picture::View { .. }))) {
                return;
            }
            match &s.picture {
                Some((n, p)) if *n != self.shown_seq => {
                    self.shown_seq = *n;
                    p.clone()
                }
                _ => return,
            }
        };
        let imgs: Vec<egui::ColorImage> = match &p {
            Picture::View { w, h, rgb, .. } => vec![egui::ColorImage::from_rgb([*w, *h], rgb)],
            Picture::Mosaic(t) => t.iter().map(|t| egui::ColorImage::from_rgb([t.w, t.h], &t.rgb)).collect(),
        };
        self.tex.truncate(imgs.len());
        for (i, im) in imgs.into_iter().enumerate() {
            match self.tex.get_mut(i) {
                Some(t) => t.set(im, egui::TextureOptions::LINEAR),
                None => self.tex.push(ctx.load_texture(format!("star{i}"), im, egui::TextureOptions::LINEAR)),
            }
        }
        self.picture = Some(p);
    }

    /// Keep before and after pictures for the report.
    fn keep_pictures(&mut self) {
        if self.flow.busy() {
            return;
        }
        let slot = match (&self.picture, self.flow.s.step) {
            (Some(Picture::View { star: Some(_), .. }), Step::Centre | Step::Learn) if self.pictures[0].is_none() && self.flow.s.start_centre.is_some() => 0,
            (Some(Picture::View { star: Some(d), .. }), Step::Check) if self.flow.s.centre.is_some() && d.r > 20.0 => 1,
            (Some(Picture::Mosaic(_)), Step::Corners) if self.flow.s.start_corners.is_some() => {
                if self.pictures[2].is_none() {
                    self.pictures[2] = self.picture.as_ref().and_then(to_img);
                }
                3
            }
            _ => return,
        };
        if slot != 1 || self.pictures[1].is_none() || self.shown_seq % 8 == 0 {
            self.pictures[slot] = self.picture.as_ref().and_then(to_img);
        }
    }

    fn view(&mut self, ui: &mut egui::Ui, area: Rect) {
        let p = ui.painter_at(area);
        p.rect_filled(area, 0.0, theme::stage(self.picture.is_none()));
        let strip_h = 46.0;
        let view = Rect::from_min_max(area.min + vec2(0.0, 52.0), area.max - vec2(0.0, strip_h + 8.0));
        let font = FontId::proportional(14.0);
        match &self.picture {
            None => {
                let t = match &self.engine {
                    None => "The star appears here once the camera is connected.",
                    Some(_) => "Waiting for the first picture…",
                };
                p.text(view.center(), Align2::CENTER_CENTER, t, FontId::proportional(16.0), theme::muted());
            }
            Some(Picture::View { w, h, star, .. }) if !self.tex.is_empty() => {
                let k = (view.width() / *w as f32).min(view.height() / *h as f32);
                let r = Rect::from_center_size(view.center(), vec2(*w as f32 * k, *h as f32 * k));
                p.image(self.tex[0].id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), theme::image_tint());
                if let Some(d) = star.filter(|d| d.r > 6.0) {
                    let c = r.min + vec2((d.x + 0.5) * k, (d.y + 0.5) * k);
                    let hc = r.min + vec2((d.hx + 0.5) * k, (d.hy + 0.5) * k);
                    let (edge, sh, ar) = if theme::red() { (theme::text(), theme::accent(), theme::highlight()) } else { (EDGE, SHADOW, ARROW) };
                    // the outlines as fitted, not idealised circles
                    let line = |c: egui::Pos2, f: &dyn Fn(f32) -> f32| -> Vec<egui::Pos2> {
                        (0..90).map(|i| i as f32 / 90.0 * std::f32::consts::TAU).map(|t| c + vec2(t.cos(), t.sin()) * f(t) * k).collect()
                    };
                    p.add(egui::Shape::closed_line(line(c, &|t| d.edge(t)), Stroke::new(2.0, edge)));
                    p.add(egui::Shape::closed_line(line(hc, &|t| d.hole_edge(t)), Stroke::new(2.0, sh)));
                    p.circle_filled(c, 3.0, edge);
                    p.circle_filled(hc, 3.0, sh);
                    // where the shadow would have to go, five times enlarged
                    let v = c - hc;
                    if v.length() > 1.5 {
                        p.arrow(hc, v.normalized() * (v.length() * 5.0).min(d.r * k * 0.9), Stroke::new(2.5, ar));
                    }
                    let y = r.min.y.max(view.min.y) + 8.0;
                    p.text(pos2(view.min.x + 14.0, y), Align2::LEFT_TOP, "star edge", font.clone(), edge);
                    p.text(pos2(view.min.x + 14.0, y + 18.0), Align2::LEFT_TOP, "mirror's shadow", font.clone(), sh);
                }
                self.inset(&p, view);
            }
            Some(Picture::Mosaic(t)) if self.tex.len() == t.len() && t.len() == 9 => {
                let (tw, th) = (t[0].w as f32, t[0].h as f32);
                let k = ((view.width() - 40.0) / (3.0 * tw)).min((view.height() - 30.0) / (3.0 * th));
                let size = vec2(tw * k, th * k);
                let o = view.center() - vec2(size.x * 1.5 + 6.0, size.y * 1.5 + 6.0);
                for (i, tile) in t.iter().enumerate() {
                    let r = Rect::from_min_size(o + vec2((i % 3) as f32 * (size.x + 6.0), (i / 3) as f32 * (size.y + 6.0)), size);
                    p.image(self.tex[i].id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), theme::image_tint());
                    let (txt, col) = match tile.stretch {
                        Some(v) => (format!("stretch {v:.0} %"), theme::on_stage(theme::text())),
                        None => ("no star here".to_string(), theme::on_stage(theme::muted())),
                    };
                    p.text(r.left_bottom() + vec2(8.0, -6.0), Align2::LEFT_BOTTOM, txt, font.clone(), col);
                }
            }
            _ => {}
        }
        // the banner: what is going on
        let doing = self.engine.as_ref().map(|e| e.shown.lock().unwrap().doing.clone()).unwrap_or_default();
        let text = if !doing.is_empty() {
            format!("{doing}…")
        } else if let Some(a) = &self.flow.ask {
            g::turn_short(&a.label, a.turns)
        } else {
            String::new()
        };
        if !text.is_empty() {
            let g1 = p.layout_no_wrap(text, FontId::proportional(17.0), theme::text());
            let r = Rect::from_center_size(pos2(area.center().x, area.min.y + 28.0), g1.size() + vec2(32.0, 14.0));
            p.rect_filled(r, theme::round(18), theme::raised());
            p.galley(r.min + vec2(16.0, 7.0), g1, theme::text());
        }
        self.strip(&p, Rect::from_min_max(pos2(area.min.x, area.max.y - strip_h), area.max));
    }

    /// Whole frame, with where the star is.
    fn inset(&self, p: &egui::Painter, view: Rect) {
        let Some(e) = &self.engine else { return };
        let s = e.shown.lock().unwrap();
        let (Some(at), Some(Ok(cam))) = (s.place, &s.cam) else { return };
        let w = 132.0;
        let h = w * cam.h as f32 / cam.w.max(1) as f32;
        let r = Rect::from_min_size(view.max - vec2(w + 14.0, h + 10.0), vec2(w, h));
        let line = theme::on_stage(theme::muted());
        p.rect_filled(r, theme::round(4), if theme::hosted() { theme::stage(false) } else { theme::bg().gamma_multiply(0.85) });
        p.rect_stroke(r, theme::round(4), Stroke::new(1.0, line), egui::StrokeKind::Inside);
        let m = line.gamma_multiply(0.5);
        p.line_segment([r.center() - vec2(6.0, 0.0), r.center() + vec2(6.0, 0.0)], Stroke::new(1.0, m));
        p.line_segment([r.center() - vec2(0.0, 6.0), r.center() + vec2(0.0, 6.0)], Stroke::new(1.0, m));
        p.circle_filled(r.min + vec2(at.0 * w, at.1 * h), 4.0, if theme::red() { theme::text() } else { EDGE });
        p.text(r.left_top() - vec2(0.0, 4.0), Align2::LEFT_BOTTOM, "star in the whole frame", FontId::proportional(12.0), line);
    }

    fn strip(&self, p: &egui::Painter, r: Rect) {
        p.rect_filled(r, 0.0, theme::bg());
        let Some(e) = &self.engine else { return };
        let mut items: Vec<(&str, String)> = Vec::new();
        if let Some(State::Focuser { pos, max, .. }) = e.state(Kind::Focuser) {
            items.push(("Focuser", format!("{pos} of {max}")));
        }
        if let Some(State::FilterWheel { names, pos }) = e.state(Kind::FilterWheel) {
            items.push(("Filter", pos.and_then(|i| names.get(i).cloned()).unwrap_or_else(|| "turning".into())));
        }
        if let Some(a) = self.angle() {
            items.push(("Rotator", format!("{a:.1}°")));
        }
        if let Some(m) = self.mount() {
            items.push(("Mount", if m.parked { "parked" } else if m.slewing { "moving" } else if m.tracking { "tracking" } else { "not tracking" }.into()));
        }
        let s = e.shown.lock().unwrap();
        if s.exposure > 0.0 {
            items.push(("Exposure", format!("{:.1} s", s.exposure)));
        }
        if let Some(v) = s.live_r {
            items.push(("Star", format!("{:.0} px wide", 2.0 * v)));
        }
        let mut x = r.min.x + 16.0;
        for (k, v) in items {
            let a = p.text(pos2(x, r.center().y - 8.0), Align2::LEFT_CENTER, k, FontId::proportional(12.0), theme::muted());
            let b = p.text(pos2(x, r.center().y + 9.0), Align2::LEFT_CENTER, v, FontId::proportional(14.0), theme::text());
            x = a.max.x.max(b.max.x) + 24.0;
        }
    }

    // ------------------------------------------------------------------
    // the card
    // ------------------------------------------------------------------
    fn card(&mut self, ui: &mut egui::Ui, s: &mut Settings) -> Out {
        let step = self.flow.s.step;
        ui.label(RichText::new(format!("Step {} of {}", step.number(), Step::ALL.len())).size(13.5).color(theme::muted()));
        ui.label(RichText::new(step.title()).size(26.0).strong());
        ui.add_space(4.0);
        if let Some(m) = self.msg.clone() {
            theme::note(ui, theme::warn(), m);
        }
        if let Some(m) = self.notice.clone() {
            theme::note(ui, theme::good(), m);
            if theme::link(ui, "OK") {
                self.notice = None;
            }
        }
        if step != Step::Check {
            self.reported = false;
        }
        if self.leaving {
            return self.leave(ui, s);
        }
        let mut out = Out::Stay;
        match step {
            Step::Equipment => out = self.equipment(ui, s),
            Step::Find => self.find(ui, s),
            Step::Learn => self.learn(ui, s),
            Step::Centre => self.adjust(ui, s),
            Step::Lock => self.lock(ui),
            Step::Corners => self.adjust(ui, s),
            Step::Check => out = self.check(ui, s),
        }
        // leaving a step early still leads to the report
        let open = match step {
            Step::Learn => true,
            // after a mere measurement there is a button to go on
            Step::Centre | Step::Corners => (self.flow.ask.is_some() || !self.flow.passed()) && !(self.flow.look_only && self.flow.now.is_some()) && self.flow.backing.is_none(),
            Step::Check => self.flow.now.is_none() && !self.flow.no_look,
            _ => false,
        };
        if open && step == self.flow.s.step && !self.flow.busy() {
            ui.add_space(4.0);
            // test hook: the autopilot skips what it can
            let press = self.auto.is_some() && !self.hold && self.entered_at.elapsed() > Duration::from_millis(600) && (step == Step::Check || self.flow.ask.is_some()) && step != Step::Learn && std::env::var("BRIGHTCAL_STAR_SKIP").is_ok();
            if theme::secondary(ui, "Skip this step") || press {
                let m = self.flow.recipe.centre;
                let touched = self.locks_loose || self.flow.s.log.iter().any(|t| t.mirror == m);
                self.flow.skip(touched);
            }
        }
        if step != Step::Equipment {
            self.exposure_row(ui, s);
            if self.has(Kind::Focuser) && !self.advanced {
                ui.add_space(6.0);
                if theme::link(ui, "Focuser: position, focus, go to…") {
                    self.advanced = true;
                }
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if theme::link(ui, "Back") {
                    if let Some(e) = &self.engine {
                        self.flow.stop(e);
                    }
                    let i = step.number() - 1;
                    self.locks_loose = false;
                    self.flow.goto(Step::ALL[i - 1], None);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::link(ui, "Leave the star test") && self.ask_leave() {
                        out = Out::Leave;
                    }
                });
            });
        }
        out
    }

    /// Exposure: the app's choice or the person's.
    fn exposure_row(&mut self, ui: &mut egui::Ui, s: &mut Settings) {
        let Some(e) = &self.engine else { return };
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.spacing_mut().button_padding.x = 5.0;
            ui.label(RichText::new("Exposure ").color(theme::muted()));
            for (t, v) in [("Auto", 0.0), ("0.2", 0.2), ("0.5", 0.5), ("1 s", 1.0), ("2 s", 2.0), ("4 s", 4.0), ("8 s", 8.0), ("15 s", 15.0)] {
                ui.selectable_value(&mut s.star_exposure, v, RichText::new(t).size(14.0));
            }
        });
        *e.exposure.lock().unwrap() = (s.star_exposure > 0.0).then_some(s.star_exposure);
        let (clipped, n, gain, gain_error) = {
            let x = e.shown.lock().unwrap();
            let gain = x.cam.as_ref().and_then(|c| c.as_ref().ok()).and_then(|c| c.gain);
            (x.clipped, x.averaged, gain, x.gain_error.clone())
        };
        // also while a job runs: the engine takes it with the next frame
        if let Some((lo, hi, now)) = gain {
            let id = ui.scope_id().with("star_gain");
            let mut wish = e.gain.lock().unwrap();
            let mut g: i32 = ui.data(|d| d.get_temp(id)).or(*wish).unwrap_or(now);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Gain ").color(theme::muted()));
                let r = ui.add(egui::Slider::new(&mut g, lo..=hi).logarithmic(lo > 0 && hi / lo >= 20));
                if r.dragged() {
                    ui.data_mut(|d| d.insert_temp(id, g));
                } else {
                    ui.data_mut(|d| d.remove::<i32>(id));
                    if (r.drag_stopped() || r.changed()) && g != now {
                        *wish = Some(g);
                    }
                }
            });
        }
        if let Some(t) = gain_error {
            theme::note(ui, theme::warn(), format!("The camera did not take the gain: {t}"));
        }
        if clipped {
            theme::note(ui, theme::warn(), "The star is overexposed. Go shorter, or lower the gain. Both work at any time, from the next frame on.");
        } else if n > 1 && matches!(self.picture, Some(Picture::View { .. })) {
            ui.label(RichText::new(format!("The picture is an average of the last {n} frames. Longer exposures smooth out unsteady air.")).size(13.0).color(theme::muted()));
        }
    }

    /// A failed job: what went wrong and a way on.
    fn trouble(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(t) = self.flow.error.clone() else { return false };
        if t == crate::rig::STOPPED {
            theme::note(ui, theme::warn(), "Stopped.");
        } else {
            theme::note(ui, theme::bad(), t);
        }
        ui.add_space(6.0);
        true
    }

    /// While something runs: a Stop button. True if busy.
    fn working(&mut self, ui: &mut egui::Ui) -> bool {
        if !self.flow.busy() {
            return false;
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spinner();
            let t = self.engine.as_ref().map(|e| e.shown.lock().unwrap().doing.clone()).unwrap_or_default();
            ui.label(RichText::new(if t.is_empty() { "Working…".into() } else { format!("{t}…") }).size(16.0));
        });
        ui.add_space(8.0);
        if theme::secondary(ui, "Stop") {
            if let Some(e) = &self.engine {
                self.flow.stop(e);
            }
        }
        true
    }

    fn equipment(&mut self, ui: &mut egui::Ui, s: &mut Settings) -> Out {
        let hosted = host::active();
        lead(ui, if hosted { "BrightCAL uses the equipment that is connected in NINA. Only the camera is a must; with a focuser and a mount it does the defocusing and keeps the star in the middle." } else { "Your imaging setup, through its ASCOM drivers. Only the camera is a must; with a focuser and a mount the app does the defocusing and keeps the star in the middle." });
        ui.add_space(8.0);
        let on = self.engine.is_some();
        if hosted {
            self.host_rows(ui, s, on);
        }
        // fixed once: a row that is a little too wide must not widen the next
        let row_w = ui.available_width();
        for (k, list) in self.drivers.clone() {
            let key = k.ascom().to_string();
            let (mut id, mut name) = s.star_devices.get(&key).cloned().unwrap_or_default();
            let old = id.clone();
            ui.horizontal(|ui| {
                tag(ui, 88.0, RichText::new(k.label()).size(15.0));
                ui.add_enabled_ui(!on, |ui| {
                    let shown = if id.is_empty() { "None" } else if id == SIM { SIM_NAME } else { name.as_str() }.to_string();
                    // a box of its own, so a long name is cut short instead of pushing Setup out
                    let cw = row_w - 96.0 - 84.0;
                    ui.allocate_ui_with_layout(vec2(cw, 32.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.set_max_width(cw);
                        egui::ComboBox::from_id_salt(("star_dev", key.as_str())).width(cw).height(460.0).selected_text(shown).truncate().show_ui(ui, |ui| {
                            ui.selectable_value(&mut id, String::new(), "None");
                            ui.separator();
                            ui.label(RichText::new("ASCOM drivers on this PC").size(12.5).color(theme::muted()));
                            if list.is_empty() {
                                ui.label(RichText::new("none installed").color(theme::muted()));
                            }
                            for (p, n) in &list {
                                if ui.selectable_value(&mut id, p.clone(), n).clicked() {
                                    name = n.clone();
                                }
                            }
                            ui.separator();
                            ui.label(RichText::new("Built into BrightCAL").size(12.5).color(theme::muted()));
                            if ui.selectable_value(&mut id, SIM.to_string(), SIM_NAME).clicked() {
                                name = SIM_NAME.into();
                            }
                        });
                    });
                    if !id.is_empty() && id != SIM && ui.button("Setup").on_hover_text("The driver's own settings").clicked() {
                        if let Err(e) = crate::ascom::setup_dialog(&id) {
                            self.msg = Some(e);
                        }
                    }
                });
            });
            if id != old {
                s.star_devices.insert(key, (id.clone(), if id.is_empty() { String::new() } else { name }));
            }
            if let (Some(e), false) = (&self.engine, id.is_empty()) {
                let (t, c) = device_line(e, k);
                ui.horizontal(|ui| {
                    ui.add_space(96.0);
                    ui.label(RichText::new(t).size(13.5).color(c));
                });
            }
            ui.add_space(4.0);
        }
        let real: Vec<bool> = Kind::ALL.iter().filter_map(|k| s.star_devices.get(k.ascom())).filter(|d| !d.0.is_empty()).map(|d| d.0 == SIM).collect();
        let mixed = !hosted && real.contains(&true) && real.contains(&false);
        if mixed {
            theme::note(ui, theme::warn(), "The BrightCAL simulator can't be mixed with ASCOM drivers. Choose it for every device, or for none.");
        }
        ui.add_space(8.0);
        let has_cam = if hosted { host::name_of(Kind::Camera).is_ok() } else { s.star_devices.get(Kind::Camera.ascom()).map(|d| !d.0.is_empty()).unwrap_or(false) };
        if !on {
            if !has_cam && (hosted || self.auto.is_none()) {
                ui.label(RichText::new(if hosted { "Connect the camera in NINA to go on." } else { "Choose your camera to go on." }).color(theme::muted()));
            } else if !mixed {
                if self.auto.is_some() && !hosted {
                    simulate(s);
                }
                if self.go(ui, if hosted { "Use this equipment" } else { "Connect" }) {
                    self.practise = false;
                    self.connect(s, ui.ctx());
                }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if theme::link(ui, "Practise with BrightCAL's simulator") {
                    if hosted {
                        self.practise = true;
                    } else {
                        simulate(s);
                    }
                    self.connect(s, ui.ctx());
                }
                if !hosted && theme::link(ui, "Refresh the lists") {
                    self.refresh();
                }
            });
            more(ui, "Before you start", if hosted { "Stop guiding, loops and sequences: an off-axis guider can't see a star out of focus, and the camera can only do one thing at a time. While the star test runs, NINA can't use the camera for anything else. Start with the star sharp or already defocused to a ring, with the telescope cooled to the outside temperature." } else { "Connect the same devices in your imaging program first if you like, but most camera drivers only allow one program at a time: disconnect the camera there. Stop autoguiding: an off-axis guider can't see a star out of focus. Start with the star sharp or already defocused to a ring, with the telescope cooled to the outside temperature." });
            ui.add_space(12.0);
            if !hosted && theme::link(ui, "Back to the start") {
                return Out::Leave;
            }
        } else {
            let cam = self.engine.as_ref().and_then(|e| e.shown.lock().unwrap().cam.clone());
            let all_in = self.engine.as_ref().map(|e| e.devices.iter().all(|d| d.1.status().is_some())).unwrap_or(false);
            if matches!(&cam, Some(Ok(c)) if c.eight_bit()) {
                theme::note(ui, theme::warn(), if hosted { "The camera seems to be in 8-bit mode. Faint corner stars are hard to measure that way. If its settings in NINA offer a higher bit depth, use that. You can also go on as it is." } else { "The camera seems to be in 8-bit mode. Faint corner stars are hard to measure that way. Disconnect below, press Setup next to the camera, choose the highest bit depth there, and connect again. You can also go on as it is." });
                ui.add_space(8.0);
            }
            if matches!(cam, Some(Ok(_))) && all_in {
                self.sort_filter(s);
                if self.go(ui, "Next: find a star") {
                    self.flow.goto(Step::Find, None);
                }
            } else if cam.is_none() || !all_in {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Connecting…");
                });
            }
            ui.add_space(6.0);
            if theme::link(ui, if hosted { "Stop using this equipment" } else { "Disconnect" }) {
                self.engine = None;
                self.picture = None;
            }
        }
        Out::Stay
    }

    /// Inside NINA: what is connected there, and the telescope's screws.
    fn host_rows(&mut self, ui: &mut egui::Ui, s: &mut Settings, on: bool) {
        for k in Kind::ALL {
            let (t, c) = match &self.engine {
                Some(e) if k == Kind::Camera || e.device(k).is_some() => device_line(e, k),
                Some(_) => ("not used".into(), theme::muted()),
                None => match host::name_of(k) {
                    Ok(n) => (n, theme::text()),
                    Err(e) => (e, theme::muted()),
                },
            };
            ui.horizontal(|ui| {
                tag(ui, 96.0, RichText::new(k.label()).size(15.0));
                ui.add(egui::Label::new(RichText::new(t).color(c)).wrap());
            });
        }
        let (all, _) = layouts::all();
        if all.len() > 1 {
            ui.horizontal(|ui| {
                tag(ui, 96.0, RichText::new("Telescope").size(15.0));
                ui.add_enabled_ui(!on, |ui| {
                    let mut id = self.flow.layout.id.clone();
                    let w = ui.available_width() - 8.0;
                    egui::ComboBox::from_id_salt("host_layout").width(w).selected_text(self.flow.layout.name.clone()).truncate().show_ui(ui, |ui| {
                        for l in &all {
                            ui.selectable_value(&mut id, l.id.clone(), &l.name);
                        }
                    });
                    if id != self.flow.layout.id {
                        s.guided_layout = id;
                        self.flow.layout = layout_of(s);
                    }
                });
            });
        }
    }

    #[allow(dead_code)] // for the NINA plugin
    /// Is the equipment in use, so that nothing else should touch it?
    pub fn in_use(&self) -> bool {
        self.engine.is_some() && !self.practise
    }

    /// Preselect the filter: the one used last, else red.
    fn sort_filter(&mut self, s: &Settings) {
        if self.filter_set {
            return;
        }
        if let Some(State::FilterWheel { names, .. }) = self.engine.as_ref().and_then(|e| e.state(Kind::FilterWheel)) {
            self.filter = names.iter().position(|n| *n == s.star_filter && !n.is_empty()).or_else(|| star::red_filter(&names));
            self.filter_set = true;
        }
    }

    fn find(&mut self, ui: &mut egui::Ui, s: &mut Settings) {
        self.locks_loose = false;
        lead(ui, "A bright star in the middle of the picture, defocused until it is a ring about 100 px wide. If it is a ring already, it is used as it is.");
        ui.add_space(8.0);
        if self.working(ui) {
            return;
        }
        let failed = self.trouble(ui);
        if self.flow.stage != Stage::Star {
            return self.ring(ui, failed);
        }
        // the filter
        if let Some(State::FilterWheel { names, .. }) = self.engine.as_ref().and_then(|e| e.state(Kind::FilterWheel)) {
            self.sort_filter(s);
            ui.horizontal(|ui| {
                tag(ui, 60.0, RichText::new("Filter").size(15.0));
                let cur = self.filter.and_then(|i| names.get(i).cloned()).unwrap_or_else(|| "Leave as it is".into());
                egui::ComboBox::from_id_salt("star_filter").width(200.0).selected_text(cur).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.filter, None, "Leave as it is");
                    for (i, n) in names.iter().enumerate() {
                        if ui.selectable_value(&mut self.filter, Some(i), n).clicked() {
                            s.star_filter = n.clone();
                        }
                    }
                });
            });
            ui.label(RichText::new("Red shimmers least. The app keeps this filter for the whole test.").size(13.5).color(theme::muted()));
            self.flow.s.filter = self.filter.and_then(|i| names.get(i).cloned()).unwrap_or_default();
            ui.add_space(8.0);
        }
        // the star
        let mount = self.mount();
        let mut picked = None;
        match &mount {
            Some(m) if m.parked => theme::note(ui, theme::warn(), if host::active() { "The mount is parked. Unpark it in NINA, and it can be used here." } else { "The mount is parked. Unpark it in its own program, and it can be used here." }),
            Some(m) if m.can_slew => {
                let list = star::candidates(m.sidereal, m.lat);
                if !list.is_empty() {
                    self.pick = self.pick.min(list.len() - 1);
                    ui.horizontal(|ui| {
                        tag(ui, 60.0, RichText::new("Star").size(15.0));
                        let l = |x: &(&str, f64, f64, f32, f64)| format!("{}, {:.0}° high", x.0, x.4);
                        egui::ComboBox::from_id_salt("star_pick").width(200.0).selected_text(l(&list[self.pick])).show_ui(ui, |ui| {
                            for (i, x) in list.iter().enumerate().take(14) {
                                ui.selectable_value(&mut self.pick, i, l(x));
                            }
                        });
                    });
                    picked = Some(list[self.pick]);
                    ui.label(RichText::new("High stars are steadiest. Those first in the list also have good stars around them for the corners.").size(13.5).color(theme::muted()));
                    ui.add_space(8.0);
                }
            }
            _ => theme::note(ui, theme::accent(), "No mount to steer: point the telescope at a bright star, high up, and keep it tracking."),
        }
        let Some(e) = &mut self.engine else { return };
        let mut jobs = flow::prepare_jobs(e, self.filter);
        if let Some(p) = picked {
            let label = format!("Go to {} and centre it", p.0);
            if self.go(ui, &label) {
                self.flow.s.star = p.0.into();
                jobs.insert(0, Job::GoTo { ra: p.1, dec: p.2 });
                if self.sim(s) {
                    // the simulated sky is built around whichever star is picked
                    let mut w = self.world.lock().unwrap();
                    w.target = (p.1, p.2);
                }
                self.flow.find_star(self.engine.as_mut().unwrap(), &jobs);
                return;
            }
            ui.add_space(4.0);
        }
        let label = "Use the star in the picture";
        let hit = if picked.is_some() { theme::secondary(ui, label) } else { self.go(ui, label) };
        if hit {
            self.flow.find_star(self.engine.as_mut().unwrap(), &jobs);
            return;
        }
        if mount.map(|m| m.can_slew && !m.parked).unwrap_or(false) {
            self.arrows(ui);
        }
    }

    /// The star is centred: go on with it as it is, or defocus it first.
    fn ring(&mut self, ui: &mut egui::Ui, failed: bool) {
        let focuser = self.has(Kind::Focuser);
        let live_r = self.engine.as_ref().and_then(|e| e.shown.lock().unwrap().live_r).unwrap_or(0.0);
        let (lo, hi) = (2.0 * RING_OK.start(), 2.0 * RING_OK.end());
        match self.flow.stage {
            Stage::NoRing(r) => {
                match r {
                    Some(r) => theme::note(ui, theme::warn(), format!("The ring is {:.0} px wide. It should be between {lo:.0} and {hi:.0} px.", 2.0 * r)),
                    None => theme::note(ui, theme::warn(), "No ring found: the star looks sharp, or too faint."),
                }
                ui.add_space(8.0);
                instruction(ui, "Defocus the star");
                if focuser {
                    lead(ui, "Let BrightCAL move the focuser, or do it yourself and check again.");
                    ui.add_space(8.0);
                    if self.go(ui, "Let BrightCAL defocus it") {
                        self.flow.defocus(self.engine.as_mut().unwrap());
                        return;
                    }
                } else {
                    lead(ui, "Move the focuser until the star is a ring about 100 px wide, then check again.");
                }
                ui.add_space(6.0);
                ui.label(RichText::new(format!("Star now: about {:.0} px wide", 2.0 * live_r)).size(15.0));
                if focuser {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("By hand, steps:").color(theme::muted()));
                        for n in [-500, -100, 100, 500] {
                            if ui.button(format!("{n:+}")).clicked() {
                                self.flow.by_hand(self.engine.as_mut().unwrap(), Job::Step(n));
                            }
                        }
                    });
                    if let Some(t) = self.flow.hand_error.clone() {
                        theme::note(ui, theme::warn(), t);
                    }
                }
                if theme::secondary(ui, "I defocused it, check again") {
                    self.flow.check_ring(self.engine.as_mut().unwrap());
                    return;
                }
            }
            _ => {
                if !failed {
                    theme::note(ui, theme::good(), "The star is found and being followed.");
                    ui.add_space(8.0);
                }
                instruction(ui, "Ready to go on to defocusing?");
                lead(ui, "The app first checks whether the star is a ring already. If it is, the focuser stays where it is. If not, you choose who defocuses it.");
                ui.add_space(8.0);
                if self.go(ui, "Go on: check for a ring") {
                    self.flow.check_ring(self.engine.as_mut().unwrap());
                    return;
                }
            }
        }
        ui.add_space(6.0);
        if theme::link(ui, "Choose another star") {
            self.flow.goto(Step::Find, None);
        }
    }

    /// Small mount moves, for when the star isn't in the frame.
    fn arrows(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Star not in view?").color(theme::muted()));
            for (t, e, n) in [("N", 0.0, 1.0), ("S", 0.0, -1.0), ("E", 1.0, 0.0), ("W", -1.0, 0.0)] {
                if ui.button(RichText::new(t).strong()).clicked() {
                    let k = self.nudge;
                    self.flow.run(self.engine.as_mut().unwrap(), &[Job::Nudge(e * k, n * k)]);
                }
            }
            for (t, v) in [("1'", 60.0), ("3'", 180.0), ("10'", 600.0)] {
                ui.selectable_value(&mut self.nudge, v, t);
            }
        });
    }

    fn diagram(&self, ui: &mut egui::Ui, m: Mirror, st: DiagramStyle) {
        let w = ui.available_width().clamp(160.0, 280.0);
        ui.vertical_centered(|ui| layouts::draw(ui, m, self.flow.layout.mirror(m), &st, w));
    }

    fn learn(&mut self, ui: &mut egui::Ui, s: &mut Settings) {
        let m = self.flow.recipe.centre;
        if self.flow.ready {
            return self.adjust(ui, s);
        }
        if let Some(r) = self.flow.ring {
            theme::note(ui, theme::good(), format!("Ring found, {:.0} px wide. The app keeps it at this size.", 2.0 * r));
            ui.add_space(8.0);
        }
        let locks = self.flow.layout.mirror(m).screws.iter().any(|x| x.lock);
        if locks && !self.locks_loose {
            instruction(ui, "Loosen all the small lock screws on the primary");
            lead(ui, "Just enough that the large screws turn freely. They stay loose until the centre star is done.");
            self.diagram(ui, m, DiagramStyle { all_locks: true, turn_dir: -1.0, ..Default::default() });
            if self.go(ui, "Done, all loose") {
                self.locks_loose = true;
            }
            self.only_measure(ui, "Only measure first, locks stay tight");
            self.secondary_first(ui);
            return;
        }
        let angle = self.angle();
        if self.flow.knows(m, angle) {
            instruction(ui, "Your screws are known from last time");
            lead(ui, "The camera is at the same angle, so what each screw does still holds. Each turn is checked anyway.");
            ui.add_space(8.0);
            self.sides(ui, s);
            if self.go(ui, "Use what was learned") {
                self.take_sides(s);
                self.flow.s.step = Step::Centre;
                self.flow.begin(self.engine.as_mut().unwrap());
            }
            if theme::secondary(ui, "Learn them again") {
                self.take_sides(s);
                self.flow.relearn(self.engine.as_mut().unwrap(), m, angle);
            }
            self.only_measure(ui, "Only measure, no turns");
            return;
        }
        instruction(ui, "Find out what each screw does");
        lead(ui, "You turn A, B and C once each, 1/16 turn, and it sees which way the shadow goes. No need to turn them back: next time they are turned the other way.");
        ui.add_space(8.0);
        self.sides(ui, s);
        if self.go(ui, "Start") {
            self.take_sides(s);
            self.flow.relearn(self.engine.as_mut().unwrap(), m, angle);
            return;
        }
        self.only_measure(ui, "Only measure, no turns");
        self.secondary_first(ui);
    }

    /// See how it stands before deciding on any turns.
    fn only_measure(&mut self, ui: &mut egui::Ui, text: &str) {
        if self.flow.s.step != Step::Learn && self.flow.s.step != Step::Corners {
            return;
        }
        if theme::secondary(ui, text) || self.hook("measure") {
            self.flow.measure_only(self.engine.as_mut().unwrap());
        }
    }

    /// Loosening all screws of a mirror to gain room for a tight one.
    fn back_out(&mut self, ui: &mut egui::Ui, m: Mirror, done: u32) {
        let screws = self.flow.layout.mirror(m).screws.len();
        instruction(ui, "Loosen ALL the large screws by 1/8 turn");
        ui.label(RichText::new(g::viewpoint(m)).size(15.0).color(theme::highlight()));
        lead(ui, "Counter-clockwise, one after the other, the same amount each. That gives every screw more room and keeps the mirror's aim about as it is. Stop if a screw comes loose.");
        self.diagram(ui, m, DiagramStyle::default());
        if done > 0 {
            theme::note(ui, theme::good(), format!("More room so far: {} turn on each screw.", g::fraction(done as f32 * flow::ROOM_TURN)));
            ui.add_space(6.0);
        }
        let sim = self.flow.s.camera == SIM_NAME;
        let more = done < flow::ROOM_MAX;
        let label = if sim { "Loosen them for me (simulator)" } else if done == 0 { "Done, all by 1/8" } else { "Done, all by another 1/8" };
        let hit = more && if done == 0 { theme::primary(ui, label) } else { theme::secondary(ui, label) };
        if hit {
            if sim {
                for i in 0..screws {
                    self.world.lock().unwrap().turn(m, i, screws, -flow::ROOM_TURN);
                }
            }
            self.flow.backed_out();
            return;
        }
        if done == 0 {
            if theme::link(ui, "Cancel") {
                self.flow.backing = None;
            }
            return;
        }
        if self.has(Kind::Focuser) {
            lead(ui, "The mirror has moved along the tube, so focus is somewhere else now.");
            ui.add_space(4.0);
            if theme::primary(ui, "Enough room: find focus again and go on") {
                self.flow.back_out_done(self.engine.as_mut().unwrap(), true);
            } else if theme::link(ui, "Go on with the old focus position") {
                self.flow.back_out_done(self.engine.as_mut().unwrap(), false);
            }
        } else if theme::primary(ui, "Enough room: go on") {
            self.flow.back_out_done(self.engine.as_mut().unwrap(), false);
        }
    }

    /// One side of focus or both: only a question if there is a focuser.
    fn sides(&mut self, ui: &mut egui::Ui, s: &mut Settings) {
        if !self.has(Kind::Focuser) {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Measure on").size(15.0));
            ui.selectable_value(&mut s.star_both_sides, false, RichText::new("One side of focus").size(15.0));
            ui.selectable_value(&mut s.star_both_sides, true, RichText::new("Both sides").size(15.0));
        });
        let t = if s.star_both_sides {
            "Once now and once at the end, the app moves the focuser through focus to the same size of ring on the far side, and back. That tells the telescope's own shadow offset from the mirrors' aim. It needs as much travel on the far side as on this one."
        } else {
            "The usual way: the star stays on the side of focus it is on now. The focuser only moves to keep the ring's size and for the corner stars."
        };
        ui.label(RichText::new(t).size(13.5).color(theme::muted()));
        ui.add_space(8.0);
    }
    fn take_sides(&mut self, s: &Settings) {
        if self.has(Kind::Focuser) {
            self.flow.choose_sides(s.star_both_sides);
        }
    }

    /// The usual order is the primary first. When the secondary is far out,
    /// the corners can be done before it.
    fn secondary_first(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        if theme::link(ui, "Secondary far out? Do the corner stars first") {
            self.flow.goto(Step::Corners, None);
        }
    }

    /// Learning and adjusting: one turn at a time.
    fn adjust(&mut self, ui: &mut egui::Ui, s: &mut Settings) {
        let Some(m) = self.flow.mirror() else { return };
        let corners = m == self.flow.recipe.corners;
        let angle = self.angle();
        if !self.flow.ready {
            if !corners {
                // came back here without a map
                return self.flow.goto(Step::Learn, None);
            }
            instruction(ui, "Now the secondary, for the corners");
            lead(ui, "The app compares stars all over the frame. Stars stretched more on one side than the other mean the secondary needs a small turn.");
            ui.add_space(6.0);
            self.diagram(ui, m, DiagramStyle::default());
            if self.flow.layout.mirror(m).centre_bolt {
                theme::note(ui, theme::warn(), "Never touch the bolt in the centre. Only the screws around it.");
                ui.add_space(6.0);
            }
            if self.flow.knows(m, angle) {
                if self.go(ui, "Measure the corners") {
                    self.flow.begin(self.engine.as_mut().unwrap());
                }
                self.only_measure(ui, "Only measure, no turns");
                if theme::link(ui, "Learn these screws again") {
                    self.flow.relearn(self.engine.as_mut().unwrap(), m, angle);
                }
            } else {
                if self.go(ui, "Start") {
                    self.flow.relearn(self.engine.as_mut().unwrap(), m, angle);
                }
                self.only_measure(ui, "Only measure, no turns");
            }
            return;
        }
        let tol = self.flow.tol(m);
        let label = if corners { "corners uneven by" } else { "shadow off centre" };
        let now = self.flow.now.filter(|n| n.0 == m).map(|n| n.1);
        // learning: which screw
        if let Some((i, n)) = self.flow.learning() {
            ui.label(RichText::new(format!("Learning screw {} of {n}", i.min(n))).color(theme::muted()));
        } else {
            bullseye_in(ui, now.map(|r| r.v), tol, label, "%");
            if let Some(r) = now {
                ui.label(RichText::new(format!("give or take {:.1} %", r.err.max(0.1))).size(13.0).color(theme::muted()));
            }
        }
        if let (Some(t), false) = (self.flow.stretched(), corners) {
            theme::note(ui, theme::warn(), t);
            ui.add_space(4.0);
        }
        if let Some(w) = self.flow.warn.clone() {
            theme::note(ui, theme::warn(), w);
            ui.add_space(4.0);
        }
        if self.working(ui) {
            return;
        }
        if self.trouble(ui) {
            if self.flow.can_retry() && theme::primary(ui, "Try again") {
                self.flow.retry(self.engine.as_mut().unwrap());
                return;
            }
            if self.flow.can_skip() && theme::secondary(ui, "Go on with this side of focus only") {
                self.flow.skip_other();
                return;
            }
            if !self.flow.can_retry() && theme::primary(ui, "Go on") {
                self.flow.error = None;
            }
            if self.has(Kind::Mount) {
                self.arrows(ui);
            }
            return;
        }
        if let Some(n) = self.flow.backing {
            return self.back_out(ui, m, n);
        }
        if let Some(a) = self.flow.ask.clone() {
            instruction(ui, g::turn_short(&a.label, a.turns));
            ui.label(RichText::new(g::viewpoint(m)).size(15.0).color(theme::highlight()));
            self.diagram(ui, m, DiagramStyle { highlight: Some(a.screw), turn_dir: a.turns.signum(), ..Default::default() });
            if let (Some(x), Some(r)) = (a.expected, now) {
                let to = mag((r.v.0 + x.0, r.v.1 + x.1));
                ui.label(RichText::new(format!("Should bring it from {:.1} % to about {to:.1} %.", mag(r.v))).color(theme::muted()));
            }
            let fine = self.flow.fine().is_some();
            if fine {
                ui.label(RichText::new(format!("Fine-tuning: aiming for {:.0} %. The limit is still {tol:.0} %.", self.flow.goal(m))).color(theme::muted()));
            }
            let sim = self.sim(s);
            let hit = self.go(ui, if sim { "Turn it for me (simulator)" } else { "Done, I turned it" });
            if !sim {
                let t = if self.has(Kind::Mount) { "The star will jump. The app brings it back to the middle, then measures." } else { "Bring the star back to the middle, then press the button." };
                ui.label(RichText::new(t).size(13.5).color(theme::muted()));
            }
            if hit {
                if sim {
                    self.world.lock().unwrap().turn(m, a.screw, self.flow.layout.mirror(m).screws.len(), a.turns);
                }
                self.flow.confirm(self.engine.as_mut().unwrap());
                return;
            }
            if fine && theme::secondary(ui, "Stop fine-tuning") {
                self.flow.stop_fine();
                return;
            }
            if theme::secondary(ui, &format!("{} is too tight to turn", a.label)) || (!self.flow.had_tight(m) && self.hook("tight")) {
                self.flow.too_tight();
                return;
            }
            ui.label(RichText::new("Don't force it. Put it back where it was if you moved it, and the app finds another way.").size(13.5).color(theme::muted()));
            self.more_room(ui, m);
            return;
        }
        if now.is_none() {
            if self.go(ui, "Measure") {
                self.flow.again(self.engine.as_mut().unwrap());
            }
            return;
        }
        if self.flow.unsure() {
            theme::note(ui, theme::warn(), "The readings scatter too much to say which screw to turn, so the app is not guessing. Try a longer exposure, or wait for calmer air.");
            ui.add_space(8.0);
            if self.go(ui, "Measure again") {
                self.flow.again(self.engine.as_mut().unwrap());
            }
            return;
        }
        if self.flow.passed() {
            theme::note(ui, theme::good(), if corners { "The corners match." } else { "The shadow is centred." });
        } else {
            theme::note(ui, theme::warn(), "Not inside the target yet.");
        }
        let known = self.flow.knows(self.flow.recipe.centre, angle);
        if self.flow.look_only {
            ui.add_space(8.0);
            let on = if !corners && self.flow.s.corners.is_none() && !self.flow.s.skipped[1] {
                (Step::Corners, "Next: corner stars")
            } else if !corners || self.flow.s.centre.is_some() || self.flow.s.skipped[0] {
                (Step::Check, "Next: final check")
            } else {
                (Step::Learn, "Next: the primary and the centre star")
            };
            let adjust = if corners { "Adjust the secondary" } else { "Adjust the primary" };
            let good = self.flow.passed();
            let first = self.go(ui, if good { on.1 } else { adjust });
            let second = theme::secondary(ui, if good { adjust } else { on.1 });
            if (first && good) || (second && !good) {
                self.flow.goto(on.0, None);
            } else if first || second {
                self.locks_loose = false;
                self.flow.adjust_now(self.engine.as_mut().unwrap(), angle);
            } else if theme::link(ui, "Measure again") {
                self.flow.again(self.engine.as_mut().unwrap());
            }
            return;
        }
        let fine = self.flow.fine();
        if let Some(Some(end)) = fine {
            ui.label(RichText::new(match end {
                FineEnd::Goal => "Fine-tuned as far as is worth it.",
                FineEnd::Noise => "What is left is too small to tell from the scatter of the readings. Fine-tuning stops here.",
                FineEnd::Stuck => "The last turns gained nothing, so fine-tuning stops here.",
            }).color(theme::muted()));
        }
        ui.add_space(8.0);
        let next = if !corners {
            (Step::Lock, "Next: lock the primary")
        } else if self.flow.s.skipped[0] || known {
            (Step::Check, "Next: final check")
        } else {
            (Step::Learn, "Next: the primary and the centre star")
        };
        if self.go(ui, next.1) {
            self.flow.goto(next.0, None);
            return;
        }
        let more = self.flow.passed() && self.flow.knows(m, angle) && now.is_some_and(|r| mag(r.v) > self.flow.goal(m)) && fine != Some(Some(FineEnd::Noise));
        if more {
            // test hook: the autopilot fine-tunes too
            let press = !corners && fine.is_none() && self.auto.is_some() && !self.hold && std::env::var("BRIGHTCAL_STAR_FINE").is_ok();
            if theme::secondary(ui, "Fine-tune") || press {
                self.flow.fine_tune();
            }
            let t = if corners {
                "Optional: small turns to get the corners closer still. They move the centre star a little."
            } else if self.flow.s.one_side {
                "Optional: small turns to get closer still. Best after the corners are done. With one side of focus, the last percent or so may be the telescope's own offset, not the mirror's aim."
            } else {
                "Optional: small turns to get closer still. Best after the corners are done, because they move this star a little."
            };
            ui.label(RichText::new(t).size(13.5).color(theme::muted()));
        }
        if !self.flow.passed() {
            self.more_room(ui, m);
        }
        ui.horizontal(|ui| {
            if theme::link(ui, "Measure again") {
                self.flow.again(self.engine.as_mut().unwrap());
            }
            if theme::link(ui, "Learn the screws again") {
                self.flow.relearn(self.engine.as_mut().unwrap(), m, angle);
            }
        });
    }

    /// Once a screw was too tight: offer to loosen them all.
    fn more_room(&mut self, ui: &mut egui::Ui, m: Mirror) {
        if !self.flow.had_tight(m) {
            return;
        }
        if self.flow.can_back_out(m) {
            if theme::link(ui, "Give all the screws more room…") || self.hook("room") {
                self.flow.backing = Some(0);
            }
        } else {
            ui.label(RichText::new("Don't loosen all of this mirror's screws at once: the bolt in the centre holds the mirror against them.").size(13.5).color(theme::warn()));
        }
    }

    fn lock(&mut self, ui: &mut egui::Ui) {
        let m = self.flow.recipe.centre;
        if self.working(ui) {
            return;
        }
        if self.trouble(ui) {
            if self.flow.can_retry() && theme::primary(ui, "Try again") {
                self.flow.retry(self.engine.as_mut().unwrap());
            }
            if theme::secondary(ui, "Go on without measuring") {
                self.flow.outdate(m);
                self.flow.goto(Step::Corners, None);
            }
            return;
        }
        let tol = self.flow.tol(m);
        match self.flow.now {
            None => {
                let locks = self.flow.layout.mirror(m).screws.iter().any(|x| x.lock);
                instruction(ui, if locks { "Tighten all the lock screws" } else { "Check the primary's screws are snug" });
                lead(ui, "A little on each in turn, round and round, until all are snug. Then the app checks that nothing moved.");
                self.diagram(ui, m, DiagramStyle { all_locks: locks, turn_dir: 1.0, ..Default::default() });
                if self.go(ui, "Done, all snug") {
                    self.flow.again(self.engine.as_mut().unwrap());
                }
            }
            Some((_, r)) => {
                bullseye_in(ui, Some(r.v), tol, "shadow off centre", "%");
                let ok = mag(r.v) <= tol;
                if ok {
                    theme::note(ui, theme::good(), "Locked, and still centred.");
                } else if self.flow.s.skipped[0] {
                    theme::note(ui, theme::warn(), "Locked. The shadow is outside the target, as the centre star was skipped.");
                } else {
                    theme::note(ui, theme::warn(), "Tightening the locks moved the mirror. Loosen them, adjust again, and tighten more evenly.");
                }
                ui.add_space(8.0);
                if ok || self.flow.s.skipped[0] {
                    if self.go(ui, "Next: corner stars") {
                        self.flow.goto(Step::Corners, None);
                    }
                } else {
                    if theme::primary(ui, "The locks are loose, adjust again") {
                        self.back_to_centre();
                    }
                    if theme::secondary(ui, "Go on anyway") {
                        self.flow.goto(Step::Corners, None);
                    }
                }
                if theme::secondary(ui, "Skip the corners, go to the final check") {
                    if self.flow.s.corners.is_none() {
                        self.flow.s.skipped[1] = true;
                    }
                    // nothing was turned since this reading, so it stands
                    let now = self.flow.now;
                    self.flow.goto(Step::Check, None);
                    self.flow.now = now;
                }
            }
        }
    }

    /// Work on the centre star again, learning its screws first if need be.
    fn back_to_centre(&mut self) {
        if self.flow.knows(self.flow.recipe.centre, self.angle()) {
            self.flow.goto(Step::Centre, self.engine.as_mut());
        } else {
            self.locks_loose = true;
            self.flow.goto(Step::Learn, None);
        }
    }

    fn check(&mut self, ui: &mut egui::Ui, s: &Settings) -> Out {
        if self.working(ui) {
            return Out::Stay;
        }
        if self.trouble(ui) && self.flow.can_retry() && theme::secondary(ui, "Try again") {
            self.flow.retry(self.engine.as_mut().unwrap());
            return Out::Stay;
        }
        if self.flow.can_skip() && theme::secondary(ui, "Go on with this side of focus only") {
            self.flow.skip_other();
        }
        if self.flow.now.is_none() && !self.flow.no_look {
            lead(ui, "The secondary's turns change the centre star a little, so look at it once more.");
            ui.add_space(8.0);
            if self.go(ui, "Measure the centre star") {
                self.flow.check_centre(self.engine.as_mut().unwrap());
            }
            return Out::Stay;
        }
        for (i, (what, v, tol)) in self.flow.results().into_iter().enumerate() {
            let old = self.flow.s.old[i];
            ui.horizontal(|ui| {
                tag(ui, 130.0, RichText::new(what).size(17.0));
                match v {
                    Some(v) => {
                        let ok = v <= tol;
                        ui.label(RichText::new(format!("{v:.1} %")).size(20.0).strong());
                        ui.label(RichText::new(format!("limit {tol:.0} %")).color(theme::muted()));
                        if old {
                            theme::pill(ui, theme::warn(), "OUTDATED");
                        } else {
                            theme::pill(ui, if ok { theme::good() } else { theme::bad() }, if ok { "PASS" } else { "FAIL" });
                        }
                    }
                    None => {
                        ui.label(RichText::new(if self.flow.s.skipped[i] { "skipped" } else { "not measured" }).color(theme::muted()));
                    }
                }
            });
        }
        ui.label(RichText::new("The limits are working values and may change as more telescopes are measured.").size(13.0).color(theme::muted()));
        if self.flow.s.one_side {
            ui.add_space(6.0);
            theme::note(ui, theme::accent(), "Only one side of focus was measured, so a small offset of the telescope's own may still be in the centre reading.");
        }
        if let Some(v) = self.flow.s.other_side {
            ui.add_space(6.0);
            let ok = mag(v) <= 1.5 * flow::CENTRE_TOL;
            theme::note(
                ui,
                if ok { theme::good() } else { theme::warn() },
                format!("Other side of focus: {:.1} %. {}", mag(v), if ok { "Both sides agree." } else { "The two sides differ. Go back to the centre star once more, or wait for steadier air." }),
            );
        }
        ui.add_space(10.0);
        let (centre_ok, corners_ok) = (self.flow.good(0), self.flow.good(1));
        let mut out = Out::Stay;
        if theme::primary(ui, "Done") || self.hook("done") {
            return if self.ask_leave() { Out::Leave } else { Out::Stay };
        }
        // a screenshot run goes on with the test instead
        let auto = self.auto_press();
        // whoever skipped something wants the report, not another round
        let skipped = self.flow.no_look || self.flow.s.skipped.contains(&true);
        let mut offered = false;
        if skipped {
            offered = true;
            if theme::secondary(ui, "Create report") || auto {
                out = self.report(s);
            }
        } else if !centre_ok {
            ui.label(RichText::new("Loosen the three locks first, then:").color(theme::muted()));
            if theme::secondary(ui, "Back to the centre star") || auto {
                self.back_to_centre();
                return Out::Stay;
            }
        } else if !corners_ok && self.flow.s.corners.is_some() {
            if theme::secondary(ui, "Back to the corner stars") || auto {
                self.flow.goto(Step::Corners, None);
                return Out::Stay;
            }
        } else if self.has(Kind::Focuser) && self.flow.s.other_side.is_none() && !self.flow.s.one_side {
            if theme::secondary(ui, "Check the other side of focus") || auto {
                self.flow.check_other_side(self.engine.as_mut().unwrap());
                return Out::Stay;
            }
        } else {
            offered = true;
            if theme::secondary(ui, "Create report") || auto {
                out = self.report(s);
            }
        }
        if !offered && theme::secondary(ui, "Create report") {
            out = self.report(s);
        }
        if skipped && !centre_ok && theme::secondary(ui, "Back to the centre star") {
            self.back_to_centre();
            return Out::Stay;
        }
        if skipped && !corners_ok && theme::secondary(ui, "Back to the corner stars") {
            self.flow.goto(Step::Corners, None);
            return Out::Stay;
        }
        ui.add_space(4.0);
        if self.has(Kind::Focuser) && theme::secondary(ui, "Go back to focus") {
            self.flow.by_hand(self.engine.as_mut().unwrap(), Job::Focus);
        }
        if let Some(t) = self.flow.hand_error.clone() {
            theme::note(ui, theme::warn(), t);
        }
        if theme::secondary(ui, "Measure again") {
            self.reported = false;
            self.flow.check_centre(self.engine.as_mut().unwrap());
        }
        out
    }

    fn report(&mut self, s: &Settings) -> Out {
        self.reported = true;
        let f = &self.flow.s;
        let t = (self.flow.stamp)();
        let start = [f.start_centre.map(mag), f.start_corners.map(mag)];
        let d = StarReport {
            when: format!("{}-{}-{} {}:{} UTC", &t[0..4], &t[4..6], &t[6..8], &t[9..11], &t[11..13]),
            scope: s.guided_scope,
            layout: self.flow.layout.name.clone(),
            camera: f.camera.clone(),
            star: f.star.clone(),
            filter: f.filter.clone(),
            rows: self.flow.results().into_iter().zip(start).map(|((n, v, t), st)| (n.to_string(), st, v, t)).collect(),
            own: f.own.map(mag),
            other_side: f.other_side.map(mag),
            one_side: f.one_side,
            corner_stars: f.corner_stars,
            old: f.old,
            skipped: f.skipped,
            log: f.log.clone(),
            passes: f.passes.clone(),
            pictures: self.pictures.clone(),
        };
        let (p, i) = crate::report::star_layout(&d);
        Out::Report(p, i)
    }

    // ------------------------------------------------------------------
    fn advanced_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Advanced").size(20.0).strong());
        ui.add_space(6.0);
        let busy = self.flow.busy();
        let Some(e) = &mut self.engine else {
            ui.label(RichText::new("Connect the equipment first.").color(theme::muted()));
            return;
        };
        let mut live = e.live.load(Ordering::Relaxed);
        if ui.checkbox(&mut live, "Live picture").changed() {
            e.live.store(live, Ordering::Relaxed);
        }
        let (cam, one) = {
            let s = e.shown.lock().unwrap();
            (s.cam.clone(), s.live)
        };
        if let Some(Ok(c)) = cam {
            ui.label(RichText::new(format!("{}  {} × {}", c.name, c.w, c.h)).small().color(theme::muted()));
        }
        if let Some(v) = one {
            ui.label(RichText::new(format!("this frame: {:+.1}, {:+.1} %", v.0, v.1)).small());
        }
        if let Some(v) = self.flow.s.own {
            ui.label(RichText::new(format!("own offset taken out: {:.1} %", mag(v))).small()).on_hover_text("The part of the shadow's offset that flips from one side of focus to the other. It is not the mirrors' aim.");
        }
        if let Some(State::Focuser { pos, max, .. }) = e.state(Kind::Focuser) {
            ui.separator();
            focuser_panel(ui, &mut self.flow, e, &mut self.goto, pos, max, busy);
        }
        ui.separator();
        ui.label(format!("Turn log ({})", self.flow.s.log.len()));
        if let Some(t) = self.flow.s.log.iter().rev().find(|t| t.turns != 0.0).cloned() {
            ui.label(RichText::new(format!("To undo the last turn: {}", t.undo_hint())).small());
            let ok = !busy && self.flow.learning().is_none() && matches!(self.flow.s.step, Step::Centre | Step::Corners);
            if ui.add_enabled(ok, egui::Button::new("I undid it").small()).clicked() {
                let sim = self.flow.s.camera == SIM_NAME;
                if sim {
                    let l = self.flow.layout.mirror(t.mirror);
                    if let Some(i) = l.screws.iter().position(|x| x.label == t.screw) {
                        self.world.lock().unwrap().turn(t.mirror, i, l.screws.len(), -t.turns);
                    }
                }
                self.flow.undo_last(e);
            }
        }
        egui::Grid::new("star_log").striped(true).num_columns(2).show(ui, |ui| {
            for t in self.flow.s.log.iter().rev() {
                ui.label(RichText::new(t.describe()).small());
                let v = match (t.before, t.after) {
                    (Some(b), Some(a)) => format!("{:.1} to {:.1} %", mag(b), mag(a)),
                    _ => t.purpose.clone(),
                };
                ui.label(RichText::new(v).small().weak());
                ui.end_row();
            }
        });
    }
}

/// Everything about the focuser in one place: where it is, where focus is,
/// and ways to go there.
fn focuser_panel(ui: &mut egui::Ui, flow: &mut Flow, e: &mut Engine, typed: &mut String, pos: i32, max: i32, busy: bool) {
    let focus = e.learned.lock().unwrap().best_focus;
    ui.label(RichText::new("Focuser").size(16.0).strong());
    ui.horizontal(|ui| {
        ui.label(RichText::new(pos.to_string()).size(22.0).strong());
        ui.label(RichText::new(format!("of {max}")).size(15.0).color(theme::muted()));
    });
    // the bar: all of the travel, the position and focus
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().min(420.0), 40.0), egui::Sense::hover());
    let p = ui.painter();
    let bar = Rect::from_min_size(r.min + vec2(0.0, 18.0), vec2(r.width(), 10.0));
    let x = |v: f32| bar.min.x + bar.width() * (v / max.max(1) as f32).clamp(0.0, 1.0);
    p.rect_filled(bar, theme::round(5), theme::raised());
    p.rect_filled(Rect::from_min_max(bar.min, pos2(x(pos as f32), bar.max.y)), theme::round(5), theme::accent());
    p.line_segment([pos2(x(pos as f32), bar.min.y - 3.0), pos2(x(pos as f32), bar.max.y + 3.0)], Stroke::new(3.0, theme::text()));
    if let Some(f) = focus {
        let c = theme::highlight();
        let at = pos2(x(f.pos), bar.min.y - 2.0);
        p.add(egui::Shape::convex_polygon(vec![at, at + vec2(-5.0, -8.0), at + vec2(5.0, -8.0)], c, Stroke::NONE));
        p.line_segment([at, pos2(at.x, bar.max.y)], Stroke::new(2.0, c));
        let (dx, al) = if at.x > r.center().x { (-9.0, Align2::RIGHT_CENTER) } else { (9.0, Align2::LEFT_CENTER) };
        p.text(at + vec2(dx, -7.0), al, "focus", FontId::proportional(12.0), c);
    }
    match focus {
        Some(f) => {
            let d = pos as f32 - f.pos;
            ui.label(format!("Focus: {:.0}, {}", f.pos, if f.by_hand { "set by you" } else { "measured" }));
            ui.label(RichText::new(format!("The focuser is {:.0} steps {} focus.", d.abs(), if d < 0.0 { "below" } else { "above" })).small().color(theme::muted()));
        }
        None => {
            ui.label("Focus: not known yet");
            ui.label(RichText::new("Type the position where stars are sharp and press Set as focus. Otherwise the app measures it once, when it needs it.").small().color(theme::muted()));
        }
    }
    ui.add_space(4.0);
    ui.label("Position:");
    let want = typed.trim().parse::<i32>().ok().filter(|v| (0..=max).contains(v));
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(typed).desired_width(62.0).hint_text("0"));
        if ui.add_enabled(!busy && want.is_some(), egui::Button::new("Go to")).clicked() {
            flow.by_hand(e, Job::MoveTo(want.unwrap()));
        }
        if ui.add_enabled(!busy && want.is_some(), egui::Button::new("Set as focus")).clicked() {
            flow.set_focus(e, want.map(|v| v as f32));
        }
    });
    if want.is_none() && !typed.trim().is_empty() {
        ui.label(RichText::new(format!("A whole number from 0 to {max}, please.")).small().color(theme::warn()));
    }
    ui.add_enabled_ui(!busy, |ui| {
        ui.horizontal_wrapped(|ui| {
            for n in [-500, -100, -20, 20, 100, 500] {
                if ui.small_button(format!("{n:+}")).clicked() {
                    flow.by_hand(e, Job::Step(n));
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(focus.is_some(), egui::Button::new("Go to focus")).clicked() {
                flow.by_hand(e, Job::Focus);
            }
            if ui.button("Use current position as focus").on_hover_text("The star is sharp now: take this position as focus.").clicked() {
                flow.set_focus(e, Some(pos as f32));
            }
            if ui.button("Measure focus").on_hover_text("Works on a defocused star: a few moves towards focus and back.").clicked() {
                flow.by_hand(e, Job::LearnFocus);
            }
            if focus.is_some() && ui.button("Forget").clicked() {
                flow.set_focus(e, None);
            }
        });
    });
    if busy {
        ui.label(RichText::new("Press Stop on the right to move the focuser yourself.").small().color(theme::muted()));
    }
    if let Some(t) = flow.hand_error.clone() {
        theme::note(ui, theme::warn(), t);
    }
}

/// A row's name, in a column of its own.
fn tag(ui: &mut egui::Ui, w: f32, t: RichText) {
    ui.allocate_ui_with_layout(vec2(w, 26.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(w);
        ui.label(t);
    });
}

fn layout_of(s: &Settings) -> Layout {
    let (all, _) = layouts::all();
    let id = if s.guided_layout.is_empty() { layouts::DEFAULT_LAYOUT } else { &s.guided_layout };
    all.iter().find(|l| l.id == id).cloned().unwrap_or_else(|| layouts::builtin().remove(0))
}

fn simulate(s: &mut Settings) {
    for k in Kind::ALL {
        s.star_devices.insert(k.ascom().into(), (SIM.into(), SIM_NAME.into()));
    }
}

fn clock() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(1)
}

fn device_line(e: &Engine, k: Kind) -> (String, Color32) {
    if k == Kind::Camera {
        return match &e.shown.lock().unwrap().cam {
            None => ("connecting…".into(), theme::muted()),
            Some(Ok(c)) => (format!("{} × {} px, {:.2} µm{}", c.w, c.h, c.px_um, if c.color { ", colour" } else { "" }) + if c.eight_bit() { ", 8-bit" } else { "" }, if c.eight_bit() { theme::warn() } else { theme::good() }),
            Some(Err(x)) => (x.clone(), theme::bad()),
        };
    }
    match e.device(k).and_then(|d| d.status()) {
        None => ("connecting…".into(), theme::muted()),
        Some(Err(x)) => (x, theme::bad()),
        Some(Ok(State::Focuser { pos, max, .. })) => (format!("at {pos} of {max}"), theme::good()),
        Some(Ok(State::FilterWheel { names, .. })) => (names.join(", "), theme::good()),
        Some(Ok(State::Rotator { angle, .. })) => (format!("at {angle:.1}°, held still during the test"), theme::good()),
        Some(Ok(State::Mount(m))) => {
            if m.parked {
                ("parked".into(), theme::warn())
            } else if !m.can_slew {
                ("connected, but can't be steered from here".into(), theme::warn())
            } else if m.tracking {
                ("tracking".into(), theme::good())
            } else {
                ("not tracking yet".into(), theme::warn())
            }
        }
    }
}

fn to_img(p: &Picture) -> Option<Img> {
    match p {
        Picture::View { w, h, rgb, star } => {
            let im = Img { w: *w, h: *h, rgb: rgb.clone() };
            let d = star.as_ref()?;
            Some(im.crop_scale(d.x, d.y, d.r * 1.8, 700))
        }
        Picture::Mosaic(t) if t.len() == 9 => {
            let (tw, th) = (t[0].w, t[0].h);
            let gap = 4;
            let (w, h) = (3 * tw + 2 * gap, 3 * th + 2 * gap);
            let mut rgb = vec![70u8; w * h * 3];
            for (i, t) in t.iter().enumerate() {
                let (ox, oy) = ((i % 3) * (tw + gap), (i / 3) * (th + gap));
                for y in 0..t.h.min(th) {
                    let n = t.w.min(tw) * 3;
                    let d = ((oy + y) * w + ox) * 3;
                    rgb[d..d + n].copy_from_slice(&t.rgb[y * t.w * 3..y * t.w * 3 + n]);
                }
            }
            Some(Img { w, h, rgb })
        }
        _ => None,
    }
}

/// The top bar's left part: logo, progress and step. `right` adds buttons.
pub fn bar(ui: &mut egui::Ui, number: usize, title: &str, right: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        crate::logo::wordmark(ui, 24.0);
        ui.add_space(18.0);
        let n = Step::ALL.len();
        let seg = 40.0f32.min((ui.available_width() - 480.0) / n as f32).max(14.0);
        let (r, _) = ui.allocate_exact_size(vec2(seg * n as f32, 22.0), egui::Sense::hover());
        for i in 0..n {
            let (h, col) = match (i + 1).cmp(&number) {
                std::cmp::Ordering::Less => (5.0, theme::accent().gamma_multiply(0.7)),
                std::cmp::Ordering::Equal => (8.0, theme::accent()),
                std::cmp::Ordering::Greater => (5.0, theme::raised()),
            };
            let c = pos2(r.left() + (i as f32 + 0.5) * seg, r.center().y);
            ui.painter().rect_filled(Rect::from_center_size(c, vec2(seg - 5.0, h)), theme::round(3), col);
        }
        ui.add_space(10.0);
        ui.label(RichText::new(format!("Star test: {title}")).color(theme::muted()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
}

/// The Advanced switch.
pub fn advanced(ui: &mut egui::Ui, on: &mut bool) {
    if ui.selectable_label(*on, RichText::new("Advanced").size(14.5)).clicked() {
        *on = !*on;
    }
}
