//! Collimation report: one page layout (A4, millimetres) that is both
//! written to PDF and drawn in the in-app preview, so what you see is what
//! you save. The PDF writer is self-contained (standard Helvetica fonts,
//! Flate-compressed RGB images): nothing to install.

use crate::guided::{ScopeInfo, TurnEntry, V2};
use std::io::Write;

pub const PAGE_W: f32 = 210.0;
pub const PAGE_H: f32 = 297.0;
const MARGIN: f32 = 16.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Img {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}

impl Img {
    /// Crop to a square around (cx, cy) with half-size `half`, then shrink so
    /// the long side is at most `max` pixels.
    pub fn crop_scale(&self, cx: f32, cy: f32, half: f32, max: usize) -> Img {
        let x0 = (cx - half).max(0.0) as usize;
        let y0 = (cy - half).max(0.0) as usize;
        let x1 = ((cx + half) as usize).min(self.w).max(x0 + 1);
        let y1 = ((cy + half) as usize).min(self.h).max(y0 + 1);
        let (cw, ch) = (x1 - x0, y1 - y0);
        let k = (cw.max(ch) as f32 / max as f32).max(1.0);
        let (ow, oh) = (((cw as f32) / k).round().max(1.0) as usize, ((ch as f32) / k).round().max(1.0) as usize);
        let mut rgb = vec![0u8; ow * oh * 3];
        for y in 0..oh {
            for x in 0..ow {
                // box average over the source pixels this output pixel covers
                let (sx0, sy0) = (x0 + (x as f32 * k) as usize, y0 + (y as f32 * k) as usize);
                let (sx1, sy1) = ((x0 + ((x + 1) as f32 * k) as usize).min(x1).max(sx0 + 1), (y0 + ((y + 1) as f32 * k) as usize).min(y1).max(sy0 + 1));
                let mut acc = [0u32; 3];
                let mut n = 0u32;
                for yy in sy0..sy1 {
                    for xx in sx0..sx1 {
                        let i = (yy * self.w + xx) * 3;
                        for c in 0..3 {
                            acc[c] += self.rgb[i + c] as u32;
                        }
                        n += 1;
                    }
                }
                for c in 0..3 {
                    rgb[(y * ow + x) * 3 + c] = (acc[c] / n.max(1)) as u8;
                }
            }
        }
        Img { w: ow, h: oh, rgb }
    }
}

/// Everything the report shows.
#[derive(Clone, Debug, Default)]
pub struct ReportData {
    pub when: String,
    pub camera: String,
    pub scope: ScopeInfo,
    pub layout: String,
    /// Axis x, y, rotation (deg), fit error (px).
    pub axis: Option<(f32, f32, f32, f32)>,
    /// Secondary position, secondary tilt, primary tilt.
    pub start: [Option<V2>; 3],
    pub fin: [Option<V2>; 3],
    pub tol: [f32; 3],
    pub decentre_mm: f32,
    pub target_shadow: bool,
    pub log: Vec<TurnEntry>,
    /// Every adjustment pass, in order (going back to a mirror is a new one).
    pub passes: Vec<crate::guided::Pass>,
    pub before: Option<Img>,
    pub after: Option<Img>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// x, baseline y (mm from the top), size (pt), bold, colour, text
    Text { x: f32, y: f32, size: f32, bold: bool, rgb: [u8; 3], text: String },
    Line { a: (f32, f32), b: (f32, f32), w: f32, rgb: [u8; 3] },
    Rect { x: f32, y: f32, w: f32, h: f32, rgb: [u8; 3] },
    /// image index into the report's image list
    Image { x: f32, y: f32, w: f32, h: f32, idx: usize },
    Circle { cx: f32, cy: f32, r: f32, fill: Option<[u8; 3]>, stroke: Option<([u8; 3], f32)> },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub ops: Vec<Op>,
}

const INK: [u8; 3] = [30, 34, 40];
const MUTED: [u8; 3] = [110, 116, 126];
const ACCENT: [u8; 3] = [0x2f, 0x86, 0xe6];
const GOOD: [u8; 3] = [30, 150, 80];
const BAD: [u8; 3] = [200, 60, 50];
const RULE: [u8; 3] = [215, 220, 228];

fn mag(v: V2) -> f32 {
    (v.0 * v.0 + v.1 * v.1).sqrt()
}

/// Helvetica advance widths (1/1000 em) for ASCII 32..=126.
const HELV: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, // space../
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, // 0-9
    278, 278, 584, 584, 584, 556, 1015, // :..@
    667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, // A-Z
    278, 278, 278, 469, 556, 333, // [..`
    556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, // a-z
    334, 260, 334, 584, // {..~
];

/// Helvetica-Bold advance widths (1/1000 em) for ASCII 32..=126.
const HELV_BOLD: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, // space../
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, // 0-9
    333, 333, 584, 584, 584, 611, 975, // :..@
    722, 722, 722, 722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, // A-Z
    333, 278, 333, 584, 556, 333, // [..`
    556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556, 278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, // a-z
    389, 280, 389, 584, // {..~
];

fn widths(s: &str, size: f32, table: &[u16; 95]) -> f32 {
    s.chars().map(|c| if (' '..='~').contains(&c) { table[c as usize - 32] as f32 } else { 556.0 }).sum::<f32>() / 1000.0 * size * 0.3528
}

/// Helvetica (regular) text width in mm, from the font's own metrics.
pub fn text_w(s: &str, size: f32) -> f32 {
    widths(s, size, &HELV)
}

/// Helvetica-Bold text width in mm.
pub fn text_w_bold(s: &str, size: f32) -> f32 {
    widths(s, size, &HELV_BOLD)
}

struct Pen {
    pages: Vec<Page>,
    y: f32,
}

impl Pen {
    fn page(&mut self) -> &mut Page {
        self.pages.last_mut().unwrap()
    }
    fn text(&mut self, x: f32, y: f32, size: f32, bold: bool, rgb: [u8; 3], t: &str) {
        self.page().ops.push(Op::Text { x, y, size, bold, rgb, text: t.to_string() });
    }
    fn rule(&mut self, y: f32) {
        self.page().ops.push(Op::Line { a: (MARGIN, y), b: (PAGE_W - MARGIN, y), w: 0.3, rgb: RULE });
    }
    fn new_page(&mut self, title: &str) {
        self.pages.push(Page::default());
        self.y = MARGIN + 6.0;
        self.text(MARGIN, self.y, 9.0, true, MUTED, title);
        self.y += 6.0;
    }
    fn need(&mut self, h: f32, title: &str) {
        if self.y + h > PAGE_H - MARGIN {
            self.new_page(title);
        }
    }
    fn heading(&mut self, t: &str) {
        self.need(14.0, "BrightCAL collimation report (continued)");
        self.y += 7.0;
        self.text(MARGIN, self.y, 12.0, true, ACCENT, t);
        self.y += 2.5;
        self.rule(self.y);
        self.y += 5.0;
    }
    fn kv(&mut self, k: &str, v: &str) {
        self.need(6.0, "BrightCAL collimation report (continued)");
        self.text(MARGIN, self.y, 10.0, false, MUTED, k);
        self.text(MARGIN + 45.0, self.y, 10.0, false, INK, v);
        self.y += 5.5;
    }
}

/// Logo, wordmark ("CAL" in the accent colour) and date.
fn header(pen: &mut Pen, when: &str, what: &str) {
    pen.page().ops.extend(crate::logo::pdf_ops(MARGIN, MARGIN - 1.0, 19.0));
    pen.text(MARGIN + 24.0, MARGIN + 8.0, 20.0, true, INK, "Bright");
    pen.text(MARGIN + 24.0 + text_w_bold("Bright", 20.0), MARGIN + 8.0, 20.0, true, ACCENT, "CAL");
    pen.text(MARGIN + 24.0, MARGIN + 15.0, 11.0, false, MUTED, what);
    let w = text_w(when, 10.0);
    pen.text(PAGE_W - MARGIN - w, MARGIN + 8.0, 10.0, false, MUTED, when);
    pen.y = MARGIN + 24.0;
    pen.rule(pen.y);
}

fn turn_log(pen: &mut Pen, log: &[TurnEntry], passes: &[crate::guided::Pass], kind: crate::guided::ScopeKind, unit: &str) {
    pen.heading("Turn log");
    if log.is_empty() {
        pen.kv("", "No turns were logged.");
    } else {
        let c = [MARGIN, MARGIN + 10.0, MARGIN + 26.0, MARGIN + 46.0, MARGIN + 92.0, MARGIN + 128.0, MARGIN + 153.0];
        let head = |pen: &mut Pen| {
            for (i, h) in ["#", "Time", "Screw", "Turn", "Why", "Moved", "Expected"].iter().enumerate() {
                pen.text(c[i], pen.y, 8.5, true, MUTED, h);
            }
            pen.y += 5.0;
        };
        head(pen);
        let mut section = String::new();
        for (n, e) in log.iter().enumerate() {
            // a line above each group: the test turns, each pass, the locks
            let s = if e.pass > 0 && e.pass <= passes.len() {
                crate::guided::pass_title(kind, passes, log, e.pass)
            } else {
                match e.purpose.as_str() {
                    "collimation" => "Adjustments",
                    "snug lock" => "Lock up",
                    "learning" => "Learning the screws",
                    "undo" => "Undone",
                    "more room" => "All loosened for more room",
                    _ => "Learning the screws (test turns are undone)",
                }
                .to_string()
            };
            if s != section {
                if pen.y + 11.0 > PAGE_H - MARGIN {
                    pen.new_page("BrightCAL collimation report (continued)");
                    head(pen);
                }
                pen.y += 1.0;
                pen.text(MARGIN, pen.y, 8.5, true, ACCENT, &s);
                pen.y += 4.6;
                section = s;
            }
            if pen.y + 5.0 > PAGE_H - MARGIN {
                pen.new_page("BrightCAL collimation report (continued)");
                head(pen);
            }
            let time = e.when.get(9..13).map(|t| format!("{}:{}", &t[0..2], &t[2..4])).unwrap_or_default();
            let turn = if e.turns == 0.0 {
                "snugged".to_string()
            } else {
                format!("{} {}", crate::guided::fraction(e.turns), if e.turns > 0.0 { "cw" } else { "ccw" })
            };
            let moved = match (e.before, e.after) {
                (Some(b), Some(a)) => format!("{:.1} {unit}", mag((a.0 - b.0, a.1 - b.1))),
                _ => "-".into(),
            };
            let exp = e.expected.map(|x| format!("{x:.1} {unit}")).unwrap_or_else(|| "-".into());
            let screw = format!("{} {}", if e.mirror == crate::layouts::Mirror::Primary { "P" } else { "S" }, e.screw);
            for (i, t) in [format!("{}", n + 1), time, screw, turn, e.purpose.clone(), moved, exp].iter().enumerate() {
                pen.text(c[i], pen.y, 8.5, false, INK, t);
            }
            pen.y += 4.6;
        }
        pen.y += 2.0;
        pen.text(MARGIN, pen.y, 8.0, false, MUTED, "P = primary (clockwise seen from the back), S = secondary (clockwise seen from the front).");
    }
}

fn finish(pen: &mut Pen) {
    // page numbers
    let n = pen.pages.len();
    for (i, p) in pen.pages.iter_mut().enumerate() {
        let t = format!("Page {} of {}", i + 1, n);
        let w = text_w(&t, 8.0);
        p.ops.push(Op::Text { x: PAGE_W - MARGIN - w, y: PAGE_H - 8.0, size: 8.0, bold: false, rgb: MUTED, text: t });
    }
}

/// Lay the report out into pages. Images are referenced by index:
/// 0 = before, 1 = after (when present).
pub fn layout(d: &ReportData) -> (Vec<Page>, Vec<Img>) {
    let mut images = Vec::new();
    let mut pen = Pen { pages: vec![Page::default()], y: MARGIN };
    header(&mut pen, &d.when, "Collimation report");

    pen.heading("Telescope and camera");
    let f = d.scope.focal_ratio();
    let rc = d.scope.rc();
    pen.kv(
        "Telescope",
        &format!("{}, {:.0} mm aperture, {:.0} mm focal length, f/{:.1}", d.scope.kind.short(), d.scope.aperture_mm, d.scope.focal_mm, f),
    );
    if rc {
        pen.kv("Secondary mark", if d.scope.sec_mark { "yes" } else { "no (secondary centre from its edge)" });
    } else {
        pen.kv("Centre spot", if d.scope.centre_spot { "yes" } else { "no (primary centre from its reflected edge)" });
    }
    pen.kv("Mirror screws", &d.layout);
    pen.kv("Camera", if d.camera.is_empty() { "-" } else { &d.camera });
    match d.axis {
        Some((x, y, a, r)) => pen.kv("Focuser axis", &format!("({x:.1}, {y:.1}) px; holder turned {a:.0} deg, fit error {r:.2} px")),
        None => pen.kv("Focuser axis", "not measured"),
    }
    if rc {
        pen.kv("Limits", "provisional: secondary 2 %, primary aim 4 % of the secondary's radius");
    } else {
        pen.kv(
            "Primary limit",
            &format!(
                "{:.2} mm at the focus (about F^3/92); target is the {}",
                d.decentre_mm,
                if d.target_shadow { "secondary's shadow" } else { "camera's reflection" }
            ),
        );
    }

    pen.heading("Results");
    let cols = [MARGIN, MARGIN + 62.0, MARGIN + 92.0, MARGIN + 122.0, MARGIN + 150.0];
    for (i, h) in ["Reading", "Start", "Final", "Limit", "Result"].iter().enumerate() {
        pen.text(cols[i], pen.y, 9.0, true, MUTED, h);
    }
    pen.y += 6.0;
    let names = if rc {
        ["", "Secondary (faces the camera)", "Primary aim"]
    } else {
        ["Secondary centring (information)", "Secondary tilt", "Primary tilt"]
    };
    for i in if rc { 1..3 } else { 0..3 } {
        let fmt = |v: Option<V2>| v.map(|v| format!("{:.1} px", mag(v))).unwrap_or_else(|| "-".into());
        pen.text(cols[0], pen.y, 10.0, false, INK, names[i]);
        pen.text(cols[1], pen.y, 10.0, false, INK, &fmt(d.start[i]));
        pen.text(cols[2], pen.y, 10.0, true, INK, &fmt(d.fin[i]));
        pen.text(cols[3], pen.y, 10.0, false, MUTED, &format!("{:.1} px", d.tol[i]));
        let (txt, col) = match d.fin[i] {
            _ if i == 0 => ("INFO", MUTED),
            Some(v) if mag(v) <= d.tol[i] => ("PASS", GOOD),
            Some(_) => ("FAIL", BAD),
            None => ("not seen", BAD),
        };
        pen.text(cols[4], pen.y, 10.0, true, col, txt);
        pen.y += 6.0;
    }
    pen.text(
        MARGIN,
        pen.y + 1.0,
        8.0,
        false,
        MUTED,
        if rc {
            "Secondary: camera reflection from the secondary's centre (autocollimation). Primary: secondary's centre from the camera axis; finish on a star."
        } else {
            "Offsets are measured in single camera frames, from the focuser axis or, for the primary, from the primary's centre."
        },
    );
    pen.y += 4.0;

    // every pass, so going back to a mirror is plain to see on page 1
    if !d.passes.is_empty() {
        pen.heading("Adjustments, in order");
        let c = [MARGIN, MARGIN + 92.0, MARGIN + 122.0, MARGIN + 150.0];
        for (i, h) in ["Pass", "Start", "End", "Moves"].iter().enumerate() {
            pen.text(c[i], pen.y, 9.0, true, MUTED, h);
        }
        pen.y += 5.5;
        for (k, p) in d.passes.iter().enumerate() {
            pen.need(5.5, "BrightCAL collimation report (continued)");
            let moves = d.log.iter().filter(|e| e.pass == k + 1).count();
            let title = crate::guided::pass_title(d.scope.kind, &d.passes, &d.log, k + 1);
            let px = |v: V2| format!("{:.1} px", mag(v));
            let moves = if moves == 0 { "none needed".to_string() } else { moves.to_string() };
            for (i, t) in [format!("{}. {title}", k + 1), px(p.start), px(p.end), moves].iter().enumerate() {
                pen.text(c[i], pen.y, 9.5, false, INK, t);
            }
            pen.y += 5.0;
        }
        pen.y -= 1.0;
    }

    // before / after pictures side by side
    let pics: Vec<(&str, &Option<Img>)> = vec![("Before (start of collimation)", &d.before), ("After (final check)", &d.after)];
    if pics.iter().any(|(_, i)| i.is_some()) {
        pen.heading("Pictures");
        let box_w = (PAGE_W - 2.0 * MARGIN - 8.0) / 2.0;
        let box_h = pics.iter().filter_map(|(_, i)| i.as_ref()).map(|i| box_w * i.h as f32 / i.w as f32).fold(0.0f32, f32::max).min(110.0);
        pen.need(box_h + 12.0, "BrightCAL collimation report (continued)");
        let py = pen.y;
        for (k, (cap, img)) in pics.iter().enumerate() {
            let x = MARGIN + k as f32 * (box_w + 8.0);
            match img {
                Some(im) => {
                    let (mut w, mut h) = (box_w, box_w * im.h as f32 / im.w as f32);
                    if h > box_h {
                        w *= box_h / h;
                        h = box_h;
                    }
                    images.push(im.clone());
                    pen.page().ops.push(Op::Image { x: x + (box_w - w) / 2.0, y: py, w, h, idx: images.len() - 1 });
                }
                None => {
                    pen.page().ops.push(Op::Rect { x, y: py, w: box_w, h: box_h, rgb: [240, 242, 246] });
                    pen.text(x + 4.0, pen.y + box_h / 2.0, 9.0, false, MUTED, "not captured");
                }
            }
            pen.text(x, pen.y + box_h + 5.0, 9.0, false, MUTED, cap);
        }
        pen.y += box_h + 9.0;
    }

    turn_log(&mut pen, &d.log, &d.passes, d.scope.kind, "px");
    finish(&mut pen);
    (pen.pages, images)
}

/// The star test's report.
#[derive(Clone, Debug, Default)]
pub struct StarReport {
    pub when: String,
    pub scope: ScopeInfo,
    pub layout: String,
    pub camera: String,
    pub star: String,
    pub filter: String,
    /// What, start, final, limit (percent).
    pub rows: Vec<(String, Option<f32>, Option<f32>, f32)>,
    /// Shadow offset that is the telescope's own (percent).
    pub own: Option<f32>,
    /// Reading on the other side of focus (percent).
    pub other_side: Option<f32>,
    /// The other side of focus could not be looked at.
    pub one_side: bool,
    pub corner_stars: usize,
    /// Per row: a screw was turned after the reading; the step was skipped.
    pub old: [bool; 2],
    pub skipped: [bool; 2],
    pub log: Vec<TurnEntry>,
    pub passes: Vec<crate::guided::Pass>,
    /// Centre star before and after, corners before and after.
    pub pictures: [Option<Img>; 4],
}

pub fn star_layout(d: &StarReport) -> (Vec<Page>, Vec<Img>) {
    let mut images = Vec::new();
    let mut p = Pen { pages: vec![Page::default()], y: MARGIN };
    let pen = &mut p;
    header(pen, &d.when, "Star test report");
    pen.heading("Telescope and camera");
    pen.kv("Telescope", &format!("{}, {:.0} mm aperture, {:.0} mm focal length, f/{:.1}", d.scope.kind.short(), d.scope.aperture_mm, d.scope.focal_mm, d.scope.focal_ratio()));
    pen.kv("Mirror screws", &d.layout);
    pen.kv("Camera", if d.camera.is_empty() { "-" } else { &d.camera });
    pen.kv("Star, filter", &format!("{}, {}", if d.star.is_empty() { "-" } else { &d.star }, if d.filter.is_empty() { "no filter" } else { &d.filter }));
    pen.kv("Limits", "provisional working values, in percent of the defocused star's radius");

    pen.heading("Results");
    let cols = [MARGIN, MARGIN + 62.0, MARGIN + 92.0, MARGIN + 122.0, MARGIN + 150.0];
    for (i, h) in ["Reading", "Start", "Final", "Limit", "Result"].iter().enumerate() {
        pen.text(cols[i], pen.y, 9.0, true, MUTED, h);
    }
    pen.y += 6.0;
    for (i, (name, start, fin, tol)) in d.rows.iter().enumerate() {
        let f = |v: &Option<f32>| v.map(|v| format!("{v:.1} %")).unwrap_or_else(|| "-".into());
        pen.text(cols[0], pen.y, 10.0, false, INK, name);
        pen.text(cols[1], pen.y, 10.0, false, INK, &f(start));
        pen.text(cols[2], pen.y, 10.0, true, INK, &f(fin));
        pen.text(cols[3], pen.y, 10.0, false, MUTED, &format!("{tol:.1} %"));
        let (t, c) = match fin {
            Some(_) if d.old[i] => ("not re-measured", MUTED),
            Some(v) if v <= tol => ("PASS", GOOD),
            Some(_) => ("FAIL", BAD),
            None => ("not measured", MUTED),
        };
        pen.text(cols[4], pen.y, 10.0, true, c, t);
        pen.y += 6.0;
    }
    if (0..2).any(|i| d.old[i] && d.rows[i].2.is_some()) {
        pen.kv("Not re-measured", "a screw was turned or tightened after this reading, so it may no longer hold");
    }
    let left: Vec<&str> = (0..2).filter(|i| d.skipped[*i]).map(|i| d.rows[i].0.as_str()).collect();
    if !left.is_empty() {
        pen.kv("Skipped by choice", &left.join(", "));
    }
    if let Some(v) = d.other_side {
        pen.kv("Other side of focus", &format!("{v:.1} %"));
    }
    if d.one_side {
        pen.kv("One side of focus", "the other side was not measured, so the telescope's own offset may be in the readings");
    }
    if let Some(v) = d.own {
        pen.kv("Taken out", &format!("{v:.1} %: the shadow's own offset, which flips from one side of focus to the other"));
    }
    if d.corner_stars > 0 {
        pen.kv("Corner reading from", &format!("{} stars", d.corner_stars));
    }

    if d.pictures.iter().any(|i| i.is_some()) {
        pen.heading("Before and after");
        let (bw, bh) = (85.0, 64.0);
        for row in 0..2 {
            if d.pictures[row * 2].is_none() && d.pictures[row * 2 + 1].is_none() {
                continue;
            }
            pen.need(bh + 9.0, "BrightCAL star test report (continued)");
            for k in 0..2 {
                let x = MARGIN + k as f32 * (bw + 8.0);
                let y = pen.y;
                match &d.pictures[row * 2 + k] {
                    Some(im) => {
                        let s = (bw / im.w as f32).min(bh / im.h as f32);
                        let (w, h) = (im.w as f32 * s, im.h as f32 * s);
                        images.push(im.clone());
                        pen.page().ops.push(Op::Image { x: x + (bw - w) / 2.0, y: y + (bh - h) / 2.0, w, h, idx: images.len() - 1 });
                    }
                    None => {
                        pen.page().ops.push(Op::Rect { x, y, w: bw, h: bh, rgb: [240, 242, 246] });
                        pen.text(x + 4.0, y + bh / 2.0, 9.0, false, MUTED, "not captured");
                    }
                }
                let cap = ["Centre star, at the start", "Centre star, at the end", "Stars across the frame, at the start", "Stars across the frame, at the end"][row * 2 + k];
                pen.text(x, y + bh + 4.5, 9.0, false, MUTED, cap);
            }
            pen.y += bh + 10.0;
        }
    }
    turn_log(pen, &d.log, &d.passes, d.scope.kind, "%");
    finish(pen);
    (p.pages, images)
}

// ---------------------------------------------------------------------------
// PDF
// ---------------------------------------------------------------------------
/// PDF string bytes in WinAnsi encoding, escaped.
pub fn pdf_text(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for c in s.chars() {
        let b: u8 = match c {
            '(' | ')' | '\\' => {
                out.push(b'\\');
                c as u8
            }
            '—' => 0x97,
            '–' => 0x96,
            '‘' | '’' => b'\'',
            '“' | '”' => b'"',
            '•' => 0x95,
            '≈' => b'~',
            '…' => 0x85,
            c if (c as u32) < 0x80 => c as u8,
            c if (0xA0..=0xFF).contains(&(c as u32)) => c as u32 as u8,
            _ => b'?',
        };
        out.push(b);
    }
    out
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

const K: f32 = 72.0 / 25.4;

fn rgbf(c: [u8; 3]) -> String {
    format!("{:.3} {:.3} {:.3}", c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0)
}

fn content(page: &Page) -> Vec<u8> {
    let mut s: Vec<u8> = Vec::new();
    for op in &page.ops {
        match op {
            Op::Text { x, y, size, bold, rgb, text } => {
                write!(s, "BT /{} {} Tf {} rg {:.2} {:.2} Td (", if *bold { "F2" } else { "F1" }, size, rgbf(*rgb), x * K, (PAGE_H - y) * K).unwrap();
                s.extend(pdf_text(text));
                s.extend(b") Tj ET\n");
            }
            Op::Line { a, b, w, rgb } => {
                writeln!(s, "{:.2} w {} RG {:.2} {:.2} m {:.2} {:.2} l S", w * K, rgbf(*rgb), a.0 * K, (PAGE_H - a.1) * K, b.0 * K, (PAGE_H - b.1) * K).unwrap();
            }
            Op::Rect { x, y, w, h, rgb } => {
                writeln!(s, "{} rg {:.2} {:.2} {:.2} {:.2} re f", rgbf(*rgb), x * K, (PAGE_H - y - h) * K, w * K, h * K).unwrap();
            }
            Op::Image { x, y, w, h, idx } => {
                writeln!(s, "q {:.2} 0 0 {:.2} {:.2} {:.2} cm /Im{} Do Q", w * K, h * K, x * K, (PAGE_H - y - h) * K, idx).unwrap();
            }
            Op::Circle { cx, cy, r, fill, stroke } => {
                // four Bezier quarter arcs
                let (x, y, r) = (cx * K, (PAGE_H - cy) * K, r * K);
                let m = 0.5523 * r;
                let path = format!(
                    "{:.2} {:.2} m {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c h",
                    x + r, y,
                    x + r, y + m, x + m, y + r, x, y + r,
                    x - m, y + r, x - r, y + m, x - r, y,
                    x - r, y - m, x - m, y - r, x, y - r,
                    x + m, y - r, x + r, y - m, x + r, y
                );
                match (fill, stroke) {
                    (Some(f), Some((c, w))) => writeln!(s, "{} rg {} RG {:.2} w {path} B", rgbf(*f), rgbf(*c), w * K).unwrap(),
                    (Some(f), None) => writeln!(s, "{} rg {path} f", rgbf(*f)).unwrap(),
                    (None, Some((c, w))) => writeln!(s, "{} RG {:.2} w {path} S", rgbf(*c), w * K).unwrap(),
                    (None, None) => {}
                }
            }
        }
    }
    s
}

/// Write the pages and images as a PDF document.
pub fn to_pdf(pages: &[Page], images: &[Img], title: &str) -> Vec<u8> {
    let mut objs: Vec<Vec<u8>> = Vec::new(); // object n is objs[n-1]
    // 1 catalog, 2 pages, 3 F1, 4 F2, 5 info; images next; then page + content pairs
    let n_img = images.len();
    let first_page = 6 + n_img;
    let kids: Vec<String> = (0..pages.len()).map(|i| format!("{} 0 R", first_page + 2 * i)).collect();
    objs.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objs.push(format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), pages.len()).into_bytes());
    objs.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec());
    objs.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>".to_vec());
    let mut info = b"<< /Title (".to_vec();
    info.extend(pdf_text(title));
    info.extend(b") /Producer (BrightCAL) >>");
    objs.push(info);
    for im in images {
        let data = deflate(&im.rgb);
        let mut o = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
            im.w,
            im.h,
            data.len()
        )
        .into_bytes();
        o.extend(data);
        o.extend(b"\nendstream");
        objs.push(o);
    }
    let xobjs: String = (0..n_img).map(|i| format!("/Im{} {} 0 R ", i, 6 + i)).collect();
    for (i, p) in pages.iter().enumerate() {
        let cont = first_page + 2 * i + 1;
        objs.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.2} {:.2}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> /XObject << {}>> >> /Contents {} 0 R >>",
                PAGE_W * K,
                PAGE_H * K,
                xobjs,
                cont
            )
            .into_bytes(),
        );
        let data = deflate(&content(p));
        let mut o = format!("<< /Length {} /Filter /FlateDecode >>\nstream\n", data.len()).into_bytes();
        o.extend(data);
        o.extend(b"\nendstream");
        objs.push(o);
    }
    let mut out = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).into_bytes());
        out.extend(o);
        out.extend(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).into_bytes());
    for off in offsets {
        out.extend(format!("{off:010} 00000 n \n").into_bytes());
    }
    out.extend(format!("trailer\n<< /Size {} /Root 1 0 R /Info 5 0 R >>\nstartxref\n{}\n%%EOF\n", objs.len() + 1, xref).into_bytes());
    out
}

pub fn build_pdf(d: &ReportData) -> Vec<u8> {
    let (pages, images) = layout(d);
    to_pdf(&pages, &images, &format!("BrightCAL collimation report {}", d.when))
}

// ---------------------------------------------------------------------------
// preview
// ---------------------------------------------------------------------------
/// Draw one page into `rect` (aspect A4) with the given image textures.
pub fn paint_page(p: &egui::Painter, rect: egui::Rect, page: &Page, tex: &[egui::TextureHandle]) {
    use egui::{pos2, Color32, Rect, Stroke};
    let s = rect.width() / PAGE_W;
    let at = |x: f32, y: f32| pos2(rect.left() + x * s, rect.top() + y * s);
    let col = |c: [u8; 3]| Color32::from_rgb(c[0], c[1], c[2]);
    p.rect_filled(rect, 2.0, Color32::WHITE);
    for op in &page.ops {
        match op {
            Op::Text { x, y, size, bold, rgb, text } => {
                let px = size * 0.3528 * s;
                let font = egui::FontId::proportional(px);
                let pos = at(*x, *y);
                p.text(pos, egui::Align2::LEFT_BOTTOM, text, font.clone(), col(*rgb));
                if *bold {
                    p.text(pos + egui::vec2(0.35 * s * 0.3, 0.0), egui::Align2::LEFT_BOTTOM, text, font, col(*rgb));
                }
            }
            Op::Line { a, b, w, rgb } => {
                p.line_segment([at(a.0, a.1), at(b.0, b.1)], Stroke::new((w * s).max(0.5), col(*rgb)));
            }
            Op::Rect { x, y, w, h, rgb } => {
                p.rect_filled(Rect::from_min_size(at(*x, *y), egui::vec2(w * s, h * s)), 0.0, col(*rgb));
            }
            Op::Circle { cx, cy, r, fill, stroke } => {
                if let Some(f) = fill {
                    p.circle_filled(at(*cx, *cy), r * s, col(*f));
                }
                if let Some((c, w)) = stroke {
                    p.circle_stroke(at(*cx, *cy), r * s, Stroke::new((w * s).max(0.5), col(*c)));
                }
            }
            Op::Image { x, y, w, h, idx } => {
                if let Some(t) = tex.get(*idx) {
                    p.image(t.id(), Rect::from_min_size(at(*x, *y), egui::vec2(w * s, h * s)), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layouts::Mirror;

    #[test]
    fn a_star_report_is_honest_about_skipped_steps() {
        let mut d = StarReport {
            when: "2026-12-27 18:00 UTC".into(),
            scope: ScopeInfo::newtonian(1600.0, 203.0, true),
            layout: "3 + 3".into(),
            camera: "Simulator".into(),
            star: "Capella".into(),
            filter: "R".into(),
            rows: vec![("Centre star".into(), Some(9.0), Some(2.0), 3.0), ("Corners".into(), None, None, 5.0)],
            own: None,
            other_side: None,
            one_side: true,
            corner_stars: 0,
            old: [true, false],
            skipped: [false, true],
            log: Vec::new(),
            passes: Vec::new(),
            pictures: Default::default(),
        };
        let words = |d: &StarReport| -> Vec<String> { star_layout(d).0.iter().flat_map(|p| p.ops.iter()).filter_map(|o| if let Op::Text { text, .. } = o { Some(text.clone()) } else { None }).collect() };
        let w = words(&d);
        assert!(!w.contains(&"PASS".to_string()) && w.contains(&"not re-measured".to_string()));
        assert!(w.contains(&"not measured".to_string()) && w.contains(&"Skipped by choice".to_string()));
        (d.old, d.skipped) = ([false; 2], [false; 2]);
        let w = words(&d);
        assert!(w.contains(&"PASS".to_string()) && !w.contains(&"Skipped by choice".to_string()));
    }

    fn sample(n_log: usize) -> ReportData {
        let img = Img { w: 40, h: 30, rgb: (0..40 * 30 * 3).map(|i| (i % 251) as u8).collect() };
        ReportData {
            when: "2026-12-20 21:41 UTC".into(),
            camera: "Simulator".into(),
            scope: ScopeInfo::newtonian(1600.0, 203.0, true),
            layout: "3 + 3, primary with lock screws".into(),
            axis: Some((665.0, 462.0, 180.0, 0.01)),
            start: [Some((12.0, -5.0)), Some((-14.6, 12.1)), Some((20.0, 1.0))],
            fin: [Some((12.0, -5.0)), Some((0.4, 0.3)), Some((5.0, 9.0))],
            tol: [9.0, 4.8, 6.6],
            decentre_mm: 5.34,
            target_shadow: false,
            log: (0..n_log)
                .map(|i| TurnEntry {
                    when: "20261220_214112Z".into(),
                    mirror: if i % 2 == 0 { Mirror::Primary } else { Mirror::Secondary },
                    screw: "B".into(),
                    turns: if i % 3 == 0 { -0.125 } else { 0.0625 },
                    purpose: "collimation".into(),
                    before: Some((10.0, 0.0)),
                    after: Some((6.0, 3.0)),
                    expected: Some(4.8),
                    pass: 0,
                })
                .collect(),
            passes: Vec::new(),
            before: Some(img.clone()),
            after: Some(img),
        }
    }

    #[test]
    fn report_shows_every_pass() {
        use crate::guided::{begin_pass, ScopeInfo};
        let mut d = sample(0);
        d.scope = ScopeInfo::default();
        let entry = |m, screw: &str, turns, purpose: &str, pass| TurnEntry {
            when: "20261221_133000Z".into(),
            mirror: m,
            screw: screw.into(),
            turns,
            purpose: purpose.into(),
            before: None,
            after: None,
            expected: None,
            pass,
        };
        let (s, p) = (Mirror::Secondary, Mirror::Primary);
        // screws learned; secondary; primary; back to the secondary, which had
        // moved; primary again (nothing to do); locks; primary touched up
        for _ in 0..12 {
            d.log.push(entry(s, "X", 0.125, "knob-map test", 0));
        }
        let go = |d: &mut ReportData, m, from: f32, to: f32, screws: &[&str]| {
            let n = begin_pass(&mut d.passes, &d.log, m, (from, 0.0));
            for sc in screws {
                d.log.push(entry(m, sc, 0.25, "collimation", n));
            }
            d.passes[n - 1].end = (to, 0.0);
        };
        go(&mut d, s, 15.2, 0.9, &["X", "Y"]);
        go(&mut d, p, 11.7, 1.6, &["C"]);
        go(&mut d, s, 3.2, 0.3, &["Z"]);
        go(&mut d, p, 1.8, 1.8, &[]);
        d.log.push(entry(p, "A lock", 0.0, "snug lock", 0));
        go(&mut d, p, 2.9, 0.4, &["B"]);
        assert_eq!(d.passes.len(), 5);
        // carrying on with the same mirror is not another pass
        assert_eq!(begin_pass(&mut d.passes.clone(), &d.log, p, (0.4, 0.0)), 5);

        let (pages, _) = layout(&d);
        let texts = |k: usize| -> Vec<String> { pages[k].ops.iter().filter_map(|o| if let Op::Text { text, .. } = o { Some(text.clone()) } else { None }).collect() };
        let first = texts(0);
        for want in [
            "1. Secondary tilt",
            "2. Primary aim",
            "3. Secondary tilt, pass 2 (after primary aim)",
            "4. Primary aim, pass 2 (after secondary tilt)",
            "5. Primary aim, pass 3 (after locking)",
            "none needed",
            "15.2 px",
            "3.2 px",
        ] {
            assert!(first.iter().any(|t| t == want), "missing {want:?} on page 1: {first:?}");
        }
        // the moves of both secondary passes are in the log, each under its title
        let all: Vec<String> = (0..pages.len()).flat_map(texts).collect();
        let at = |w: &str| all.iter().rposition(|t| t == w).unwrap_or_else(|| panic!("missing {w:?}"));
        let (one, two) = (at("Secondary tilt"), at("Secondary tilt, pass 2 (after primary aim)"));
        assert!(one < at("S Y") && at("S Y") < at("P C") && at("P C") < two && two < at("S Z"), "{all:?}");
    }

    #[test]
    fn report_has_everything_and_paginates() {
        let (pages, images) = layout(&sample(8));
        assert_eq!(pages.len(), 1);
        assert_eq!(images.len(), 2);
        let texts: Vec<String> = pages[0]
            .ops
            .iter()
            .filter_map(|o| if let Op::Text { text, .. } = o { Some(text.clone()) } else { None })
            .collect();
        for want in ["Bright", "CAL", "Collimation report", "Primary tilt", "PASS", "FAIL", "INFO", "Turn log", "1/8 ccw", "5.0 px", "4.8 px", "Before (start of collimation)", "f/7.9"] {
            assert!(texts.iter().any(|t| t.contains(want)), "missing {want:?} in {texts:?}");
        }
        // a long turn log flows onto more pages, each numbered
        let (pages, _) = layout(&sample(150));
        assert!(pages.len() >= 3, "{}", pages.len());
        let last = pages.last().unwrap();
        assert!(last.ops.iter().any(|o| matches!(o, Op::Text { text, .. } if text == &format!("Page {} of {}", pages.len(), pages.len()))));
        // nothing is drawn off the page
        for p in &pages {
            for o in &p.ops {
                if let Op::Text { x, y, .. } = o {
                    assert!(*x >= 0.0 && *x < PAGE_W && *y > 0.0 && *y < PAGE_H);
                }
            }
        }
    }

    #[test]
    fn pdf_is_well_formed() {
        let n_pages = layout(&sample(30)).0.len();
        let pdf = build_pdf(&sample(30));
        assert!(pdf.starts_with(b"%PDF-1.4"));
        assert!(pdf.ends_with(b"%%EOF\n"));
        let s = String::from_utf8_lossy(&pdf);
        assert!(s.contains("/Type /Catalog") && s.contains(&format!("/Count {n_pages}")) && s.contains("/Subtype /Image"));
        assert_eq!(s.matches("/Subtype /Image").count(), 2);
        // the xref offset points at the xref table (work on bytes: images are binary)
        let find = |hay: &[u8], pat: &[u8]| hay.windows(pat.len()).rposition(|w| w == pat).unwrap();
        let sx = find(&pdf, b"startxref\n") + 10;
        let end = sx + pdf[sx..].iter().position(|&b| b == b'\n').unwrap();
        let off: usize = std::str::from_utf8(&pdf[sx..end]).unwrap().parse().unwrap();
        assert!(pdf[off..].starts_with(b"xref"));
        // every object offset in the table points at "N 0 obj"
        let xref = std::str::from_utf8(&pdf[off..]).unwrap();
        for (n, line) in xref.lines().skip(3).take(5).enumerate() {
            let o: usize = line[..10].parse().unwrap();
            assert!(pdf[o..].starts_with(format!("{} 0 obj", n + 1).as_bytes()), "object {}", n + 1);
        }
    }

    #[test]
    fn text_is_escaped_and_winansi() {
        assert_eq!(pdf_text("a(b)c\\"), b"a\\(b\\)c\\\\".to_vec());
        assert_eq!(pdf_text("5°—x≈"), vec![b'5', 0xB0, 0x97, b'x', b'~']);
    }

    #[test]
    fn crop_and_shrink() {
        let im = Img { w: 100, h: 80, rgb: vec![200; 100 * 80 * 3] };
        let c = im.crop_scale(50.0, 40.0, 30.0, 20);
        assert_eq!((c.w, c.h), (20, 20));
        assert!(c.rgb.iter().all(|&v| v == 200));
    }
}
