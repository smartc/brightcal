//! Mirror screw layouts and their diagrams.
//!
//! Layouts are data: the built-in ones below, plus any listed in
//! `layouts.json` next to the settings file (same JSON shape as `Layout`), so
//! more can be added without rebuilding.
//!
//! "Clockwise" is always judged by someone looking at the screws from their
//! own end of the tube: primary screws from the BACK, secondary screws from
//! the FRONT. The diagrams are drawn from those same viewpoints, with the
//! focuser at the top.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum Mirror {
    Primary,
    Secondary,
}

impl Mirror {
    pub fn name(self) -> &'static str {
        match self {
            Mirror::Primary => "primary",
            Mirror::Secondary => "secondary",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Screw {
    pub label: String,
    /// Position around the mirror: degrees clockwise from the focuser
    /// direction, as seen in this mirror's diagram.
    pub angle_deg: f32,
    /// Has a smaller locking screw (grub) beside it.
    #[serde(default)]
    pub lock: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MirrorLayout {
    pub screws: Vec<Screw>,
    /// Secondary held by a centre bolt (sets height and rotation).
    #[serde(default)]
    pub centre_bolt: bool,
    /// Screws work against springs (no locks).
    #[serde(default)]
    pub springs: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Layout {
    pub id: String,
    pub name: String,
    pub description: String,
    pub primary: MirrorLayout,
    pub secondary: MirrorLayout,
}

impl Layout {
    pub fn mirror(&self, m: Mirror) -> &MirrorLayout {
        match m {
            Mirror::Primary => &self.primary,
            Mirror::Secondary => &self.secondary,
        }
    }
}

fn screws(labels: &[&str], start: f32, lock: bool) -> Vec<Screw> {
    let step = 360.0 / labels.len() as f32;
    labels
        .iter()
        .enumerate()
        .map(|(i, l)| Screw { label: l.to_string(), angle_deg: start + step * i as f32, lock })
        .collect()
}

pub const DEFAULT_LAYOUT: &str = "3x3-locks";

pub fn builtin() -> Vec<Layout> {
    vec![
        Layout {
            id: DEFAULT_LAYOUT.into(),
            name: "3 + 3, primary with lock screws".into(),
            description: "Primary: 3 large adjustment screws A/B/C, each with a smaller locking grub screw beside it. \
                          Secondary: 3 tilt screws X/Y/Z around a centre bolt."
                .into(),
            // A upper left, B upper right, C at the bottom (seen from the back)
            primary: MirrorLayout { screws: screws(&["A", "B", "C"], -60.0, true), centre_bolt: false, springs: false },
            secondary: MirrorLayout { screws: screws(&["X", "Y", "Z"], 0.0, false), centre_bolt: true, springs: false },
        },
        Layout {
            id: "4x4".into(),
            name: "4 + 4".into(),
            description: "Primary: 4 adjustment screws A/B/C/D. Secondary: 4 tilt screws W/X/Y/Z.".into(),
            primary: MirrorLayout { screws: screws(&["A", "B", "C", "D"], 0.0, false), centre_bolt: false, springs: false },
            secondary: MirrorLayout { screws: screws(&["W", "X", "Y", "Z"], 0.0, false), centre_bolt: false, springs: false },
        },
        Layout {
            id: "3x3-springs".into(),
            name: "3 + 3, spring-loaded primary (no locks)".into(),
            description: "Primary: 3 spring-loaded knobs A/B/C, no lock screws. Secondary: 3 tilt screws X/Y/Z around a centre bolt.".into(),
            primary: MirrorLayout { screws: screws(&["A", "B", "C"], 0.0, false), centre_bolt: false, springs: true },
            secondary: MirrorLayout { screws: screws(&["X", "Y", "Z"], 0.0, false), centre_bolt: true, springs: false },
        },
    ]
}

/// Built-in layouts plus any from `layouts.json` (a JSON list of layouts).
pub fn all() -> (Vec<Layout>, Option<String>) {
    let mut v = builtin();
    let path = crate::settings::config_path().with_file_name("layouts.json");
    let mut err = None;
    if let Ok(s) = std::fs::read_to_string(&path) {
        match serde_json::from_str::<Vec<Layout>>(&s) {
            Ok(extra) => {
                for l in extra {
                    if l.primary.screws.len() >= 3 && l.secondary.screws.len() >= 3 && !v.iter().any(|b| b.id == l.id) {
                        v.push(l);
                    }
                }
            }
            Err(e) => err = Some(format!("{}: {e}", path.display())),
        }
    }
    (v, err)
}


// ---------------------------------------------------------------------------
// Diagram
// ---------------------------------------------------------------------------
use egui::{Color32, FontId, Pos2, Shape, Stroke, Vec2};

pub struct DiagramStyle {
    pub highlight: Option<usize>,
    /// Show a curved arrow for a clockwise (+1) or counter-clockwise (-1) turn on the highlighted screw.
    pub turn_dir: f32,
    /// Highlight the lock beside this screw instead of the screw.
    pub highlight_lock: bool,
    /// Extra rotation of the screw positions (deg), to match the scope.
    pub rotate_deg: f32,
    /// Highlight every lock screw (with the turn arrow on each).
    pub all_locks: bool,
}

impl Default for DiagramStyle {
    fn default() -> Self {
        DiagramStyle { highlight: None, turn_dir: 0.0, highlight_lock: false, rotate_deg: 0.0, all_locks: false }
    }
}


fn arc(c: Pos2, r: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    let n = 24;
    (0..=n).map(|i| {
        let a = a0 + (a1 - a0) * i as f32 / n as f32;
        c + Vec2::new(a.sin(), -a.cos()) * r
    }).collect()
}

/// Curved arrow around `c`. dir > 0 = clockwise on screen.
fn turn_arrow(p: &egui::Painter, c: Pos2, r: f32, dir: f32, col: Color32) {
    let (a0, a1) = if dir >= 0.0 { (-1.3f32, 1.3f32) } else { (1.3f32, -1.3f32) };
    let pts = arc(c, r, a0, a1);
    let tip = *pts.last().unwrap();
    let prev = pts[pts.len() - 2];
    p.add(Shape::line(pts, Stroke::new(2.5, col)));
    let d = (tip - prev).normalized();
    let n = Vec2::new(-d.y, d.x);
    p.add(Shape::convex_polygon(vec![tip + d * 7.0, tip - d * 3.0 + n * 6.0, tip - d * 3.0 - n * 6.0], col, Stroke::NONE));
}

/// Draw one mirror's screws, viewed from that mirror's end of the tube with
/// the focuser at the top. Returns the height used.
pub fn draw(ui: &mut egui::Ui, m: Mirror, layout: &MirrorLayout, style: &DiagramStyle, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(size, size * 0.76 + 30.0 + 56.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let vis = ui.visuals();
    let fg = vis.strong_text_color();
    let weak = vis.weak_text_color();
    let tube_r = size * 0.38;
    let c = Pos2::new(rect.center().x, rect.top() + 30.0 + tube_r);
    // tube wall
    p.circle_stroke(c, tube_r, Stroke::new(3.0, weak));
    match m {
        Mirror::Primary => {
            // mirror in its cell
            p.circle_filled(c, tube_r * 0.72, crate::theme::grey(45));
            p.circle_stroke(c, tube_r * 0.72, Stroke::new(1.0, weak));
        }
        Mirror::Secondary => {
            // spider vanes and the secondary holder
            for k in 0..4 {
                let a = std::f32::consts::FRAC_PI_4 + k as f32 * std::f32::consts::FRAC_PI_2;
                let d = Vec2::new(a.cos(), a.sin());
                p.line_segment([c + d * tube_r * 0.30, c + d * tube_r], Stroke::new(1.5, weak));
            }
            p.circle_filled(c, tube_r * 0.42, crate::theme::grey(55));
            p.circle_stroke(c, tube_r * 0.42, Stroke::new(1.0, weak));
            if layout.centre_bolt {
                p.circle_filled(c, 5.0, crate::theme::grey(150));
            }
        }
    }
    let screw_r = match m {
        Mirror::Primary => tube_r * 0.86,
        Mirror::Secondary => tube_r * 0.27,
    };
    let big = match m {
        Mirror::Primary => 12.0,
        Mirror::Secondary => 6.5,
    };
    for (i, s) in layout.screws.iter().enumerate() {
        let a = (s.angle_deg + style.rotate_deg).to_radians();
        let dir = Vec2::new(a.sin(), -a.cos());
        let pos = c + dir * screw_r;
        let hi = style.highlight == Some(i);
        let col = if hi && !style.highlight_lock { crate::theme::highlight() } else { crate::theme::grey(200) };
        p.circle_filled(pos, big, col);
        p.circle_stroke(pos, big, Stroke::new(1.0, crate::theme::grey(0)));
        if s.lock {
            let la = a + 0.30;
            let lp = c + Vec2::new(la.sin(), -la.cos()) * screw_r;
            let lit = (hi && style.highlight_lock) || style.all_locks;
            let lcol = if lit { crate::theme::highlight() } else { crate::theme::grey(140) };
            let lr = if style.all_locks { 6.5 } else { 4.5 };
            p.circle_filled(lp, lr, lcol);
            p.circle_stroke(lp, lr, Stroke::new(1.0, crate::theme::grey(0)));
            if style.all_locks && style.turn_dir != 0.0 {
                turn_arrow(&p, lp, lr + 8.0, style.turn_dir, crate::theme::highlight());
            }
        }
        // label beside the screw, clear of the arrow around it
        let clear = if hi && style.turn_dir != 0.0 { 1.0 } else { 0.0 };
        let lab_r = match m {
            Mirror::Primary => screw_r - big - 12.0 - 13.0 * clear,
            Mirror::Secondary => tube_r * 0.42 + 12.0 + 8.0 * clear,
        };
        let lp = c + dir * lab_r;
        p.text(lp, egui::Align2::CENTER_CENTER, &s.label, FontId::proportional(if hi { 20.0 } else { 17.0 }), if hi { crate::theme::highlight() } else { fg });
        if hi && style.turn_dir != 0.0 {
            let target = if style.highlight_lock && s.lock {
                let la = a + 0.30;
                c + Vec2::new(la.sin(), -la.cos()) * screw_r
            } else {
                pos
            };
            turn_arrow(&p, target, big + 9.0, style.turn_dir, crate::theme::highlight());
        }
    }
    let (title, view) = match m {
        Mirror::Primary => ("PRIMARY", "seen from the BACK of the tube"),
        Mirror::Secondary => ("SECONDARY", "seen from the FRONT of the tube"),
    };
    // same caption block under every diagram, sized to fit the width
    let ty = c.y + tube_r + 6.0;
    let k = (size / 190.0).clamp(0.75, 1.0);
    p.text(Pos2::new(c.x, ty), egui::Align2::CENTER_TOP, title, FontId::proportional(13.0 * k), fg);
    p.text(Pos2::new(c.x, ty + 15.0 * k), egui::Align2::CENTER_TOP, view, FontId::proportional(11.0 * k), fg);
    let mut legend = String::new();
    if layout.screws.iter().any(|s| s.lock) {
        legend.push_str("small dot = lock screw   ");
    }
    if layout.springs {
        legend.push_str("spring-loaded   ");
    }
    if layout.centre_bolt {
        legend.push_str("centre dot = centre bolt   ");
    }
    if !legend.is_empty() {
        p.text(Pos2::new(c.x, ty + 29.0 * k), egui::Align2::CENTER_TOP, legend.trim_end(), FontId::proportional(10.0 * k), weak);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_layouts() {
        let l = builtin();
        assert_eq!(l[0].id, DEFAULT_LAYOUT);
        let labels = |m: &MirrorLayout| m.screws.iter().map(|s| s.label.clone()).collect::<Vec<_>>().join("");
        assert_eq!(labels(&l[0].primary), "ABC");
        assert!(l[0].primary.screws.iter().all(|s| s.lock));
        assert_eq!(labels(&l[0].secondary), "XYZ");
        assert!(l[0].secondary.centre_bolt && !l[0].primary.centre_bolt);
        assert_eq!(labels(&l[1].primary), "ABCD");
        assert_eq!(labels(&l[1].secondary), "WXYZ");
        assert!(l[2].primary.springs && l[2].primary.screws.iter().all(|s| !s.lock));
        // evenly spaced
        assert_eq!(l[1].primary.screws[1].angle_deg, 90.0);
        assert_eq!(l[0].primary.screws[0].angle_deg, -60.0);
        assert_eq!(l[0].primary.screws[2].angle_deg, 180.0);
    }

    #[test]
    fn layouts_are_plain_json() {
        let j = serde_json::to_string(&builtin()).unwrap();
        let back: Vec<Layout> = serde_json::from_str(&j).unwrap();
        assert_eq!(back, builtin());
        // a hand-written extra layout with defaults left out
        let extra = r#"[{"id":"tri","name":"Tri","description":"d",
            "primary":{"screws":[{"label":"1","angle_deg":0},{"label":"2","angle_deg":120},{"label":"3","angle_deg":240}]},
            "secondary":{"screws":[{"label":"x","angle_deg":0},{"label":"y","angle_deg":120},{"label":"z","angle_deg":240}],"centre_bolt":true}}]"#;
        let l: Vec<Layout> = serde_json::from_str(extra).unwrap();
        assert!(!l[0].primary.screws[0].lock && l[0].secondary.centre_bolt);
    }
}
