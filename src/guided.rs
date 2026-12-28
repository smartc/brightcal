//! Guided Mode: the logic behind the step-by-step wizard, kept free of UI so
//! it can be unit-tested.
//!
//! * tolerance from the scope's focal ratio,
//! * which rings are which ("roles") and the three readings built from them,
//! * a settle detector (wait until readings stop moving between turns),
//! * the knob map (what one turn of each screw does to a reading) and the
//!   solver that turns a reading into concrete screw turns,
//! * the turn log and the saved session.
//!
//! Every reading is a single-frame offset: a ring's centre measured from the
//! focuser axis (found by the two-position calibration) or from another ring
//! in the same frame. Nothing is ever judged from the average of the A and B
//! positions, which always lands on the axis whatever the collimation.

use crate::detect::Circle;
use crate::layouts::Mirror;
use crate::overlay::find_ring;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::PathBuf;

pub type V2 = (f32, f32);

fn len(v: V2) -> f32 {
    (v.0 * v.0 + v.1 * v.1).sqrt()
}
fn sub(a: V2, b: V2) -> V2 {
    (a.0 - b.0, a.1 - b.1)
}
fn add(a: V2, b: V2) -> V2 {
    (a.0 + b.0, a.1 + b.1)
}
fn scale(a: V2, k: f32) -> V2 {
    (a.0 * k, a.1 * k)
}
fn dot(a: V2, b: V2) -> f32 {
    a.0 * b.0 + a.1 * b.1
}
fn cross(a: V2, b: V2) -> f32 {
    a.0 * b.1 - a.1 * b.0
}

// ---------------------------------------------------------------------------
// Scope and tolerance
// ---------------------------------------------------------------------------
/// The kind of telescope being collimated.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum ScopeKind {
    /// Ritchey-Chretien, GSO style: the focuser is fixed to the primary's
    /// support plate, so tilting the primary also tilts the focuser and camera.
    #[default]
    Rc,
    /// Newtonian (experimental: not yet tested on a real telescope).
    Newtonian,
}

impl ScopeKind {
    pub fn name(self) -> &'static str {
        match self {
            ScopeKind::Rc => "Ritchey-Chretien (GSO style, focuser on the primary plate)",
            ScopeKind::Newtonian => "Newtonian (experimental, not yet tested on a real scope)",
        }
    }
    pub fn short(self) -> &'static str {
        match self {
            ScopeKind::Rc => "Ritchey-Chretien",
            ScopeKind::Newtonian => "Newtonian (experimental)",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ScopeInfo {
    pub kind: ScopeKind,
    pub focal_mm: f32,
    pub aperture_mm: f32,
    /// Newtonian: the primary has a centre spot (donut) to aim at.
    pub centre_spot: bool,
    /// RC: the secondary has a centre ring mark.
    pub sec_mark: bool,
}

impl Default for ScopeInfo {
    fn default() -> Self {
        // a GSO 8" RC
        ScopeInfo { kind: ScopeKind::Rc, focal_mm: 1624.0, aperture_mm: 203.0, centre_spot: false, sec_mark: true }
    }
}

impl ScopeInfo {
    pub fn focal_ratio(&self) -> f32 {
        if self.aperture_mm > 0.0 {
            self.focal_mm / self.aperture_mm
        } else {
            0.0
        }
    }
    pub fn rc(&self) -> bool {
        self.kind == ScopeKind::Rc
    }
    /// A Newtonian with these figures.
    pub fn newtonian(focal_mm: f32, aperture_mm: f32, centre_spot: bool) -> Self {
        ScopeInfo { kind: ScopeKind::Newtonian, focal_mm, aperture_mm, centre_spot, sec_mark: false }
    }
    pub fn valid(&self) -> bool {
        self.aperture_mm >= 50.0 && self.aperture_mm <= 1600.0 && self.focal_ratio() >= 2.0 && self.focal_ratio() <= 15.0
    }
}

/// How far (mm, in the focal plane) the primary's axis may miss the focuser
/// axis before on-axis coma becomes visible: about F³/92 mm (the usual
/// diffraction-limited coma criterion). f/4 → 0.70 mm, f/5 → 1.36 mm,
/// f/6 → 2.35 mm, f/8 → 5.6 mm.
pub fn coma_tolerance_mm(f_ratio: f32) -> f32 {
    0.0109 * f_ratio.powi(3)
}

/// Convert a focal-plane decentre (mm) into pixels of the primary-tilt
/// reading (camera reflection measured from the primary's centre).
///
/// The camera sits near the focal plane, a focal length from the primary.
/// If the primary's axis misses it by δ, the camera sees its own reflection
/// where the mirror's normal points back at it: 2δ from the mirror centre,
/// while the centre itself appears δ the other way. The two are 2δ/f apart
/// in angle, and the mirror's radius D/2 spans (D/2)/f, so
/// separation_px = 4·δ·r_px / D, where r_px is the primary's radius in the
/// image.
pub fn decentre_mm_to_px(mm: f32, primary_r_px: f32, aperture_mm: f32) -> f32 {
    4.0 * mm * primary_r_px / aperture_mm.max(1.0)
}

pub fn px_to_decentre_mm(px: f32, primary_r_px: f32, aperture_mm: f32) -> f32 {
    px * aperture_mm / (4.0 * primary_r_px.max(1.0))
}

/// Pass limits for the three readings, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tolerances {
    pub sec_position: f32,
    pub sec_tilt: f32,
    pub pri_tilt: f32,
    pub decentre_mm: f32,
}

/// `primary_r_px` and `secondary_r_px`: radii of the primary reflection and
/// the secondary outline in the image.
/// As `tolerances`, halving the primary limit when the target is the
/// secondary's shadow (it moves half as far per unit of tilt).
pub fn tolerances_for(scope: &ScopeInfo, primary_r_px: f32, secondary_r_px: f32, shadow: bool) -> Tolerances {
    if scope.rc() {
        return tolerances_rc(secondary_r_px.max(primary_r_px));
    }
    let mut t = tolerances(scope, primary_r_px, secondary_r_px);
    if shadow {
        t.pri_tilt = (t.pri_tilt / 2.0).max(0.5);
    }
    t
}

pub fn tolerances(scope: &ScopeInfo, primary_r_px: f32, secondary_r_px: f32) -> Tolerances {
    let mm = coma_tolerance_mm(scope.focal_ratio());
    // never ask for less than half a pixel: detection can't do better
    let pri = decentre_mm_to_px(mm, primary_r_px, scope.aperture_mm).max(0.5);
    Tolerances {
        // Secondary placement is forgiving; centred within 3 % of its radius.
        sec_position: (0.03 * secondary_r_px).max(1.0),
        // Secondary tilt aims the axis at the primary's centre; 1 % of the
        // primary's diameter is ample. It is geometric, so it does not loosen
        // with the focal ratio the way the primary's coma limit does.
        sec_tilt: (0.02 * primary_r_px).max(0.75),
        pri_tilt: pri,
        decentre_mm: mm,
    }
}

/// RC limits (provisional), from the radius of the secondary's edge in the
/// image (the outer edge of the bright annulus).
///
/// * Secondary (autocollimation): the camera's reflection within 2 % of the
///   secondary's radius of its centre mark. This is the "blot on the dot"
///   test of the RCOS procedure; 2 % is about as well as a centre mark can be
///   judged by eye through a collimating telescope.
/// * Primary aim (GSO): the secondary centred on the camera axis within 4 %
///   of its radius. On a GSO RC the focuser is fixed to the primary's plate,
///   so this is only as good as the focuser's squareness to the mirror: a
///   rough setting, to be finished on a defocused star.
///
/// An aligned RC has no coma; misalignment adds coma that is about constant
/// across the field, and some mixes of secondary tilt and decentre cancel it
/// (the coma-free point), so no single pixel limit is exact. These are
/// working limits until a star test can confirm them.
pub fn tolerances_rc(secondary_edge_r_px: f32) -> Tolerances {
    let r = secondary_edge_r_px.max(1.0);
    Tolerances { sec_position: f32::INFINITY, sec_tilt: (0.02 * r).max(0.6), pri_tilt: (0.04 * r).max(1.0), decentre_mm: 0.0 }
}

/// Unevenness of the RC's bright annulus, as a percentage of its mean width:
/// how far the primary-baffle reflection sits from the centre of the
/// secondary's edge. RCOS judges the primary by this; on a GSO it barely
/// changes with the primary screws, so it is shown for information.
pub fn annulus_unevenness_pct(offset: V2, edge_r: f32, baffle_r: f32) -> f32 {
    let w = (edge_r - baffle_r).max(1.0);
    100.0 * len(offset) / w
}

// ---------------------------------------------------------------------------
// Rings and readings
// ---------------------------------------------------------------------------
/// Radius of each ring's role (0 = not assigned). Rings are matched to
/// roles by radius in every frame.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RingRoles {
    /// Focuser drawtube rim (outermost).
    pub drawtube: f32,
    /// Outline of the secondary mirror.
    pub secondary: f32,
    /// The primary mirror's edge, seen reflected in the secondary.
    pub primary: f32,
    /// What the primary aims back at the camera: the camera's own
    /// reflection (best) or the secondary's shadow.
    pub target: f32,
    /// The target is the secondary's shadow, which moves half as much as the
    /// camera's reflection for the same primary tilt.
    pub target_shadow: bool,
    /// RC roles are in use (see `RC_ROLE_NAMES`): `drawtube` is the tube end
    /// at the primary, `secondary` the secondary's edge (outer edge of the
    /// bright annulus), `baffle` the primary baffle's reflection (the dark
    /// disc), `target` the camera's reflection, `mark` the secondary's centre
    /// mark. `primary` is unused.
    pub rc: bool,
    pub baffle: f32,
    pub mark: f32,
}

pub const ROLE_NAMES: [&str; 4] = ["focuser rim", "secondary outline", "primary", "camera reflection"];
pub const RC_ROLE_NAMES: [&str; 5] = ["tube end", "secondary edge", "primary-baffle reflection", "camera reflection", "secondary mark"];

impl RingRoles {
    pub fn new(rc: bool) -> Self {
        RingRoles { rc, ..Default::default() }
    }
    /// Number of roles.
    pub fn n(&self) -> usize {
        if self.rc { 5 } else { 4 }
    }
    pub fn name(&self, i: usize) -> &'static str {
        if self.rc { RC_ROLE_NAMES[i.min(4)] } else { ROLE_NAMES[i.min(3)] }
    }
    /// The rings collimation needs. Newtonian: the primary and the target
    /// (the secondary's outline is optional: it is faint on many real views
    /// and only gives the information-only centring reading). RC: the
    /// secondary's edge and the camera's reflection (or, failing that, the
    /// primary baffle's reflection).
    pub fn complete(&self) -> bool {
        if self.rc {
            self.secondary > 0.0 && (self.target > 0.0 || self.baffle > 0.0)
        } else {
            self.primary > 0.0 && self.target > 0.0
        }
    }
    pub fn get(&self, i: usize) -> f32 {
        if self.rc {
            [self.drawtube, self.secondary, self.baffle, self.target, self.mark][i.min(4)]
        } else {
            [self.drawtube, self.secondary, self.primary, self.target][i.min(3)]
        }
    }
    pub fn set(&mut self, i: usize, r: f32) {
        match (self.rc, i) {
            (_, 0) => self.drawtube = r,
            (_, 1) => self.secondary = r,
            (false, 2) => self.primary = r,
            (true, 2) => self.baffle = r,
            (_, 3) => self.target = r,
            (true, _) => self.mark = r,
            (false, _) => self.target = r,
        }
    }
    /// Two roles given the same ring (by radius). Each role must be a
    /// different ring, or readings compare a ring with itself.
    pub fn conflict(&self) -> Option<String> {
        for i in 0..self.n() {
            for j in i + 1..self.n() {
                let (a, b) = (self.get(i), self.get(j));
                if a > 0.0 && b > 0.0 && same_ring(a, b) {
                    return Some(format!("The {} and the {} are set to the same ring.", self.name(i), self.name(j)));
                }
            }
        }
        None
    }
    /// Give role `i` radius `r`, clearing any other role that named the same ring.
    pub fn assign(&mut self, i: usize, r: f32) {
        for j in 0..self.n() {
            if j != i && self.get(j) > 0.0 && same_ring(self.get(j), r) {
                self.set(j, 0.0);
            }
        }
        self.set(i, r);
    }
}

/// Radii close enough to be the same ring (the matching rule used per frame).
pub fn same_ring(a: f32, b: f32) -> bool {
    (a - b).abs() <= 0.12 * a.max(b) + 2.0
}

/// First guess at the roles from the detected rings (largest first): the
/// drawtube is the largest, then the secondary outline, then the primary
/// reflection; the target is the smallest ring left. The user confirms.
pub fn guess_roles(rings: &[Circle], spot: Option<Circle>) -> RingRoles {
    // the centre spot sits on the primary: it can never be the target
    let mut r: Vec<f32> = rings.iter().filter(|c| !is_spot(c, spot)).map(|c| c.r).collect();
    r.sort_by(|a, b| b.partial_cmp(a).unwrap());
    let mut roles = RingRoles::default();
    match r.len() {
        0 => {}
        1 => roles.primary = r[0],
        2 => {
            roles.primary = r[0];
            roles.target = r[1];
        }
        3 => {
            // a focuser rim is ~2.5x the primary's image; a secondary ~1.8x
            if r[0] > 2.2 * r[1] {
                roles.drawtube = r[0];
            } else {
                roles.secondary = r[0];
            }
            roles.primary = r[1];
            roles.target = r[2];
        }
        _ => {
            roles.drawtube = r[0];
            roles.secondary = r[1];
            roles.primary = r[2];
            roles.target = *r.last().unwrap();
        }
    }
    // a big target ring is the secondary's shadow, not the camera's reflection
    roles.target_shadow = roles.primary > 0.0 && roles.target > 0.3 * roles.primary;
    roles
}

/// Mean brightness inside each ring, between it and the next smaller ring
/// (rings sorted largest first; same order in the result).
pub fn ring_brightness(gray: &[u8], w: usize, h: usize, rings: &[Circle]) -> Vec<f32> {
    let mut out = Vec::with_capacity(rings.len());
    for (i, c) in rings.iter().enumerate() {
        let inner = rings.get(i + 1).map(|n| n.r).unwrap_or(0.0);
        let (x0, x1) = ((c.x - c.r).max(0.0) as usize, ((c.x + c.r) as usize).min(w.saturating_sub(1)));
        let (y0, y1) = ((c.y - c.r).max(0.0) as usize, ((c.y + c.r) as usize).min(h.saturating_sub(1)));
        let step = ((c.r / 40.0) as usize).max(1);
        let (mut sum, mut n) = (0f64, 0f64);
        for y in (y0..=y1).step_by(step) {
            for x in (x0..=x1).step_by(step) {
                let d = ((x as f32 - c.x).powi(2) + (y as f32 - c.y).powi(2)).sqrt();
                // stay clear of both edges
                if d < c.r * 0.97 && d > inner * 1.05 + 1.0 {
                    sum += gray[y * w + x] as f64;
                    n += 1.0;
                }
            }
        }
        out.push(if n > 0.0 { (sum / n) as f32 } else { 0.0 });
    }
    out
}

/// Name the rings using brightness as well as size: the primary is the
/// bright disc (the brightest zone), the target is the next ring inside it
/// (the smallest one, i.e. the camera's reflection, if that is steady), the
/// ring just outside it is the secondary outline unless it is far bigger
/// (then it is the focuser rim). `lit` = `ring_brightness` for `rings`.
pub fn guess_roles_lit(rings: &[Circle], spot: Option<Circle>, lit: &[f32]) -> RingRoles {
    // A "spot" only counts if it is small and on the bright disc's centre
    // (the finder can catch the camera's reflection instead).
    let bright = rings.iter().zip(lit).max_by(|a, b| a.1.partial_cmp(b.1).unwrap()).map(|(c, _)| *c);
    let spot = spot.filter(|s| match bright {
        Some(p) => s.r <= 0.12 * p.r && ((s.x - p.x).powi(2) + (s.y - p.y).powi(2)).sqrt() <= 0.15 * p.r,
        None => false,
    });
    let mut v: Vec<(f32, f32)> = rings.iter().zip(lit).filter(|(c, _)| !is_spot(c, spot)).map(|(c, l)| (c.r, *l)).collect();
    v.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    if v.len() < 2 || lit.len() != rings.len() {
        return guess_roles(rings, spot);
    }
    // the primary: the brightest zone; the target is the smallest ring inside it
    let pi = (0..v.len()).max_by(|&a, &b| v[a].1.partial_cmp(&v[b].1).unwrap()).unwrap();
    let target = if pi + 1 < v.len() { v.last().unwrap().0 } else { 0.0 };
    let mut roles = RingRoles { primary: v[pi].0, target, ..Default::default() };
    if pi >= 1 {
        let outer = v[pi - 1].0;
        if outer > 2.2 * roles.primary {
            roles.drawtube = outer;
        } else {
            roles.secondary = outer;
            if pi >= 2 {
                roles.drawtube = v[0].0;
            }
        }
    }
    roles.target_shadow = roles.target > 0.3 * roles.primary;
    roles
}

/// RC: name the rings from size and brightness. The brightest zone lies
/// inside the secondary's edge (the primary mirror seen in the secondary);
/// inside it, a ring about half its size is the primary baffle's reflection
/// (the dark disc) and a smaller one the camera's reflection; a still smaller
/// one is the secondary's centre mark. The largest ring, well outside the
/// secondary, is the tube end at the primary. `lit` = `ring_brightness`.
pub fn guess_roles_rc(rings: &[Circle], lit: &[f32]) -> RingRoles {
    let mut roles = RingRoles::new(true);
    if rings.is_empty() || lit.len() != rings.len() {
        return roles;
    }
    let mut v: Vec<(f32, f32)> = rings.iter().zip(lit).map(|(c, l)| (c.r, *l)).collect();
    v.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    let bi = (0..v.len()).max_by(|&a, &b| v[a].1.partial_cmp(&v[b].1).unwrap()).unwrap();
    let edge = v[bi].0;
    roles.secondary = edge;
    for &(r, _) in &v[bi + 1..] {
        if roles.baffle == 0.0 && roles.target == 0.0 && r >= 0.3 * edge && r <= 0.8 * edge {
            roles.baffle = r;
        } else if roles.target == 0.0 && r < 0.3 * edge {
            roles.target = r;
        } else if roles.target > 0.0 && roles.mark == 0.0 && r < 0.7 * roles.target {
            roles.mark = r;
        }
    }
    if bi >= 1 && v[0].0 > 1.8 * edge {
        roles.drawtube = v[0].0;
    }
    roles
}

/// Name the rings for this kind of telescope.
pub fn guess_roles_for(kind: ScopeKind, rings: &[Circle], spot: Option<Circle>, lit: &[f32]) -> RingRoles {
    match kind {
        ScopeKind::Rc => guess_roles_rc(rings, lit),
        ScopeKind::Newtonian => guess_roles_lit(rings, spot, lit),
    }
}

/// Whether every ring that was named is found steadily (80 % of frames). A
/// ring nobody named (`radius` 0, e.g. an RC's camera reflection that isn't
/// seen as a ring) is not needed, so it can't hold the wizard up.
pub fn named_rings_hold(radii: [f32; 3], seen: [f32; 3]) -> bool {
    radii.iter().zip(seen).all(|(r, s)| *r <= 0.0 || s >= 0.8)
}

/// Ring radii voted over several frames: rings found in at least 70 % of
/// the frames are stable; any ring found in 30-70 % means the picture is not
/// steady enough to name rings automatically.
pub fn vote_rings(frames: &[Vec<f32>]) -> (Vec<f32>, bool) {
    let mut groups: Vec<(f32, usize)> = Vec::new();
    for f in frames {
        for &r in f {
            match groups.iter_mut().find(|(g, _)| same_ring(*g, r)) {
                Some(g) => {
                    g.0 = (g.0 * g.1 as f32 + r) / (g.1 + 1) as f32;
                    g.1 += 1;
                }
                None => groups.push((r, 1)),
            }
        }
    }
    let n = frames.len().max(1) as f32;
    let stable: Vec<f32> = groups.iter().filter(|g| g.1 as f32 >= 0.7 * n).map(|g| g.0).collect();
    let flicker = groups.iter().any(|g| (g.1 as f32) >= 0.3 * n && (g.1 as f32) < 0.7 * n);
    (stable, !flicker)
}

/// The spot finder also catches big dark discs. One that is too big to be a
/// centre spot but sits inside a brighter ring is the secondary's shadow (or
/// the camera's reflection) that the ring finder missed: add it as a ring.
pub fn add_dark_disc(rings: &[Circle], spot: Option<Circle>) -> Vec<Circle> {
    let mut out = rings.to_vec();
    let Some(s) = spot else { return out };
    let d = |p: &Circle| ((s.x - p.x).powi(2) + (s.y - p.y).powi(2)).sqrt();
    // small and centred in some ring (the primary): a real centre spot
    if rings.iter().any(|p| s.r <= 0.12 * p.r && d(p) <= 0.15 * p.r) {
        return out;
    }
    let host = rings
        .iter()
        .filter(|p| p.r > s.r / 0.8 && ((s.x - p.x).powi(2) + (s.y - p.y).powi(2)).sqrt() + s.r <= 1.05 * p.r)
        .min_by(|a, b| a.r.partial_cmp(&b.r).unwrap());
    if let Some(p) = host {
        if s.r >= 0.15 * p.r && !rings.iter().any(|c| same_ring(c.r, s.r)) {
            out.push(s);
            out.sort_by(|a, b| b.r.partial_cmp(&a.r).unwrap());
        }
    }
    out
}

/// A detected ring that is really the primary's centre spot (donut).
pub fn is_spot(c: &Circle, spot: Option<Circle>) -> bool {
    match spot {
        Some(s) => ((c.x - s.x).powi(2) + (c.y - s.y).powi(2)).sqrt() < 3.0 + 0.3 * s.r && c.r < 2.5 * s.r.max(1.0),
        None => false,
    }
}

/// The three readings, in image pixels (dx, dy). Each is an offset that
/// collimation drives to zero.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Readings {
    /// Secondary outline centre − axis.
    pub sec_position: Option<V2>,
    /// Primary reflection centre − axis.
    pub sec_tilt: Option<V2>,
    /// Target (camera reflection) centre − primary centre (centre spot if
    /// there is one, else the centre of the primary's reflected edge).
    pub pri_tilt: Option<V2>,
    pub primary_r: Option<f32>,
    pub secondary_r: Option<f32>,
    /// The primary reading came from the centre spot (Newtonian), or the
    /// secondary reading from the secondary's centre mark (RC).
    pub used_spot: bool,
    /// RC: primary-baffle reflection centre − secondary edge centre (how
    /// uneven the bright annulus is), and the two radii.
    pub annulus: Option<V2>,
    pub baffle_r: Option<f32>,
    /// Why readings are missing although rings are seen (e.g. two roles
    /// resolved to the same ring).
    pub problem: Option<String>,
}

pub fn readings(rings: &[Circle], spot: Option<Circle>, axis: V2, roles: &RingRoles, use_spot: bool) -> Readings {
    if let Some(why) = roles.conflict() {
        return Readings { problem: Some(why), ..Default::default() };
    }
    if roles.rc {
        return readings_rc(rings, spot, axis, roles, use_spot);
    }
    let get = |r: f32| if r > 0.0 { find_ring(rings, r) } else { None };
    let mut sec = get(roles.secondary);
    let mut pri = get(roles.primary);
    let mut tgt = get(roles.target);
    // The spot only counts if it is small and sits on the primary's centre;
    // otherwise the finder may have caught the camera's reflection instead.
    let spot = spot.filter(|s| match pri {
        Some(p) => s.r <= 0.12 * p.r && ((s.x - p.x).powi(2) + (s.y - p.y).powi(2)).sqrt() <= 0.15 * p.r,
        None => false,
    });
    if use_spot && tgt.map(|t| is_spot(&t, spot)).unwrap_or(false) {
        // measuring the spot against itself always reads ~0
        return Readings { problem: Some("The camera reflection is set to the centre spot. Pick the camera's reflection or the secondary's shadow.".into()), ..Default::default() };
    }
    // Two roles must never land on the same detected circle, even when their
    // radii differ a little: that would measure a ring against itself.
    let same = |a: &Option<Circle>, b: &Option<Circle>| matches!((a, b), (Some(x), Some(y)) if x == y);
    let mut problem = None;
    if same(&sec, &pri) || same(&sec, &tgt) || same(&pri, &tgt) {
        problem = Some("Two named rings matched the same detected ring. Name the rings again.".to_string());
        sec = None;
        pri = None;
        tgt = None;
    }
    let centre = match (use_spot, spot) {
        (true, Some(s)) => Some(((s.x, s.y), true)),
        _ => pri.map(|p| ((p.x, p.y), false)),
    };
    Readings {
        sec_position: sec.map(|c| sub((c.x, c.y), axis)),
        sec_tilt: pri.map(|c| sub((c.x, c.y), axis)),
        pri_tilt: match (tgt, centre) {
            (Some(t), Some((c, _))) => Some(sub((t.x, t.y), c)),
            _ => None,
        },
        primary_r: pri.map(|c| c.r),
        secondary_r: sec.map(|c| c.r),
        used_spot: matches!(centre, Some((_, true))) && tgt.is_some(),
        annulus: None,
        baffle_r: None,
        problem,
    }
}

/// RC readings (GSO style, focuser on the primary plate):
///
/// * `sec_tilt` (secondary, autocollimation): the camera's reflection (or,
///   without it, the primary baffle's reflection) measured from the
///   secondary's centre mark (or, without one, the centre of its edge). Zero
///   when the secondary faces the camera squarely. It does not use the axis.
/// * `pri_tilt` (primary aim): the secondary's edge centre measured from the
///   camera axis. The camera rides on the primary's plate, so this says where
///   the primary (and focuser) point: at the secondary's centre when zero.
/// * `annulus`: how uneven the bright annulus is (information).
///
/// `use_mark`: the scope's secondary has a centre mark; the spot finder's
/// small ring is taken as it when no ring was named for it. Without a ring
/// named for the camera's reflection, the spot finder's ring inside the
/// primary baffle's reflection is taken as the camera's reflection instead.
pub fn readings_rc(rings: &[Circle], spot: Option<Circle>, axis: V2, roles: &RingRoles, use_mark: bool) -> Readings {
    let get = |r: f32| if r > 0.0 { find_ring(rings, r) } else { None };
    let mut edge = get(roles.secondary);
    let mut baffle = get(roles.baffle);
    let mut cam = get(roles.target);
    let named_cam = roles.target > 0.0;
    let mut mark = get(roles.mark);
    let d = |a: &Circle, b: &Circle| ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt();
    if mark.is_none() && use_mark {
        // only with the camera's reflection found, so the spot can't be it
        mark = match (spot, edge, cam) {
            (Some(s), Some(e), Some(c)) if s.r <= 0.12 * e.r && d(&s, &e) <= 0.3 * e.r && s.r < 0.8 * c.r => Some(s),
            _ => None,
        };
    }
    let same = |a: &Option<Circle>, b: &Option<Circle>| matches!((a, b), (Some(x), Some(y)) if x == y);
    let mut problem = None;
    if same(&edge, &baffle) || same(&edge, &cam) || same(&baffle, &cam) || same(&mark, &cam) {
        problem = Some("Two named rings matched the same detected ring. Name the rings again.".to_string());
        edge = None;
        baffle = None;
        cam = None;
        mark = None;
    }
    let centre = |c: &Circle| (c.x, c.y);
    let reference = mark.or(edge);
    // one and the same feature in every frame: the two sit a px or so apart,
    // so swapping between them would look like the mirror moving
    let probe = if named_cam { cam } else { baffle };
    Readings {
        sec_position: None,
        sec_tilt: match (probe, reference) {
            (Some(p), Some(r)) => Some(sub(centre(&p), centre(&r))),
            _ => None,
        },
        pri_tilt: edge.map(|e| sub(centre(&e), axis)),
        primary_r: edge.map(|c| c.r),
        secondary_r: edge.map(|c| c.r),
        used_spot: mark.is_some() && probe.is_some(),
        annulus: match (baffle, edge) {
            (Some(b), Some(e)) => Some(sub(centre(&b), centre(&e))),
            _ => None,
        },
        baffle_r: baffle.map(|c| c.r),
        problem,
    }
}

/// Detection settings for Guided Mode: every ring from the focuser rim down
/// to the camera's reflection must be found, whatever the manual radius
/// limits were tuned for. Before the axis is known the overlay centre may be
/// stale (another camera), so it must not filter rings out either.
pub fn guided_detect(user: &crate::detect::DetectSettings, axis_known: bool, rc: bool) -> crate::detect::DetectSettings {
    let mut d = user.clone();
    // an RC's camera reflection is small (about 1 % of the frame height)
    d.min_r_pct = d.min_r_pct.min(if rc { 0.8 } else { 1.5 });
    d.max_r_pct = d.max_r_pct.max(55.0);
    d.max_circles = d.max_circles.max(8);
    // A badly collimated mirror puts the small inner rings far from the axis
    // (relative to their size), so the junk filter must stay loose; before
    // the axis is known it is off.
    d.max_offset_pct = if axis_known { d.max_offset_pct.max(150.0) } else { 0.0 };
    d
}

// ---------------------------------------------------------------------------
// Exposure guard
// ---------------------------------------------------------------------------
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Exposure {
    /// Most of the bright part is clipped at 255.
    Saturated,
    /// Hardly any light.
    TooDark,
    Ok,
}

/// Judge exposure from the gray pixels of the scope region: the 99.5th
/// percentile (bright features) and the share of clipped pixels.
pub fn judge_exposure(gray: &[u8]) -> (Exposure, u8, f32) {
    if gray.is_empty() {
        return (Exposure::TooDark, 0, 0.0);
    }
    let mut hist = [0u32; 256];
    for &v in gray {
        hist[v as usize] += 1;
    }
    let n = gray.len() as f32;
    let want = (n * 0.995) as u32;
    let mut acc = 0;
    let mut p995 = 255u8;
    for (i, c) in hist.iter().enumerate() {
        acc += c;
        if acc >= want {
            p995 = i as u8;
            break;
        }
    }
    let clipped = (hist[254] + hist[255]) as f32 / n * 100.0;
    let verdict = if clipped > 2.0 || (p995 >= 254 && clipped > 0.5) {
        Exposure::Saturated
    } else if p995 < 30 {
        Exposure::TooDark
    } else {
        Exposure::Ok
    };
    (verdict, p995, clipped)
}

// ---------------------------------------------------------------------------
// Settle detector
// ---------------------------------------------------------------------------
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Settle {
    /// Not enough samples yet.
    Waiting,
    /// Still moving.
    Moving,
    /// Steady: the mean reading.
    Settled(V2),
    /// Never settled within the time limit: the reading keeps creeping
    /// (loose screw, mirror shifting in its cell) or jumping.
    Drifting { rate_px_s: f32 },
}

/// A trend smaller than this (px across the window) is never a reason to wait.
pub const SETTLE_FLOOR_PX: f32 = 0.3;

/// Collects readings and says when they have stopped moving. Feed it every
/// new detection; times are seconds on any clock.
#[derive(Clone, Debug)]
pub struct Settler {
    samples: VecDeque<(f64, V2)>,
    started: Option<f64>,
    /// Steady = every sample in the window within this of the mean (px).
    pub jitter: f32,
    pub window_s: f64,
    pub timeout_s: f64,
}

impl Settler {
    pub fn new(jitter: f32) -> Self {
        Settler { samples: VecDeque::new(), started: None, jitter: jitter.max(0.25), window_s: 2.0, timeout_s: 25.0 }
    }

    pub fn reset(&mut self) {
        self.samples.clear();
        self.started = None;
    }

    pub fn push(&mut self, t: f64, p: V2) {
        if self.started.is_none() {
            self.started = Some(t);
        }
        self.samples.push_back((t, p));
        while self.samples.front().map(|s| t - s.0 > self.window_s * 1.5).unwrap_or(false) {
            self.samples.pop_front();
        }
    }

    /// Latest sample.
    pub fn last(&self) -> Option<V2> {
        self.samples.back().map(|s| s.1)
    }

    pub fn state(&self, now: f64) -> Settle {
        let Some(&(t_last, _)) = self.samples.back() else { return Settle::Waiting };
        let win: Vec<&(f64, V2)> = self.samples.iter().filter(|s| t_last - s.0 <= self.window_s).collect();
        let span = win.last().unwrap().0 - win[0].0;
        if win.len() < 4 || span < self.window_s * 0.6 {
            return Settle::Waiting;
        }
        let n = win.len() as f32;
        let mean = win.iter().fold((0.0, 0.0), |a, s| add(a, s.1));
        let mean = scale(mean, 1.0 / n);
        // spread of single frames: the 80th percentile, so a few noisy
        // frames (real cameras have them) can't hold the reading up forever
        let mut devs: Vec<f32> = win.iter().map(|s| len(sub(s.1, mean))).collect();
        devs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p80 = devs[((devs.len() - 1) as f32 * 0.8) as usize];
        // trend across the window (first third vs last third)
        let k = (win.len() / 3).max(1);
        let head = scale(win[..k].iter().fold((0.0, 0.0), |a, s| add(a, s.1)), 1.0 / k as f32);
        let tail = scale(win[win.len() - k..].iter().fold((0.0, 0.0), |a, s| add(a, s.1)), 1.0 / k as f32);
        let creep = len(sub(tail, head));
        // no trend worth waiting for: never less than SETTLE_FLOOR_PX, far
        // above what detection can resolve
        let still = creep <= (self.jitter * 0.8).max(SETTLE_FLOOR_PX);
        if still && p80 <= (2.0 * self.jitter).max(1.0) {
            return Settle::Settled(mean);
        }
        if now - self.started.unwrap_or(now) > self.timeout_s {
            if still {
                // noisy but not moving: the mean is good enough
                return Settle::Settled(mean);
            }
            return Settle::Drifting { rate_px_s: creep / (span as f32).max(0.1) };
        }
        Settle::Moving
    }
}

// ---------------------------------------------------------------------------
// Knob map
// ---------------------------------------------------------------------------
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub enum KnobFlag {
    /// The test turn moved the reading less than expected.
    NoMovement,
    /// Readings never settled after the test turn.
    Drifting,
    /// Undoing the test turn did not bring the reading back.
    NoReturn,
}

impl KnobFlag {
    pub fn advice(self) -> &'static str {
        match self {
            KnobFlag::NoMovement => {
                "This screw barely moved the image. Its lock may still be tight, the screw may not be touching \
                 (spinning freely), or the turn was too small. Check, then try a 1/4 turn."
            }
            KnobFlag::Drifting => {
                "The image kept drifting after this turn. Usually a loose screw, a spring that is too soft, or \
                 the mirror shifting (sagging) in its cell. Check the screw is snug and the mirror can't rock."
            }
            KnobFlag::NoReturn => {
                "Undoing the turn did not bring the image back. Expect some slack (backlash) when this screw \
                 changes direction, or the mirror shifted. The map is still usable."
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct KnobResponse {
    pub screw: String,
    /// Reading change for one full clockwise turn (px per turn).
    pub px_per_turn: V2,
    /// The test turn used (turns, + = clockwise from this mirror's end).
    pub test_turn: f32,
    pub flags: Vec<KnobFlag>,
}

impl KnobResponse {
    pub fn usable(&self) -> bool {
        !self.flags.contains(&KnobFlag::NoMovement) && len(self.px_per_turn) > 0.0
    }
}

/// Least movement (px) a test turn must produce to count.
pub const MIN_TEST_MOVE_PX: f32 = 0.75;

/// Build a screw's response from the settled reading before and after a
/// test turn of `turn` turns.
pub fn knob_response(screw: &str, before: V2, after: V2, turn: f32) -> KnobResponse {
    let d = sub(after, before);
    let mut flags = Vec::new();
    if len(d) < MIN_TEST_MOVE_PX {
        flags.push(KnobFlag::NoMovement);
    }
    KnobResponse { screw: screw.into(), px_per_turn: scale(d, 1.0 / turn), test_turn: turn, flags }
}

/// A test turn that moved the image less than this is too small to learn from
/// reliably: ask for more, the same way. A healthy screw's 1/8 turn (or 1/4 on
/// an RC's primary) moves the image 1 px or more.
pub const TEST_MORE_PX: f32 = 0.9;

/// Undoing the test turn should land within this of the start (px).
pub fn returned(before: V2, back: V2, test_move: f32) -> bool {
    len(sub(back, before)) <= (0.35 * test_move).max(0.75)
}

/// Problems with a whole mirror's map: can the screws move the reading in
/// every direction?
pub fn check_map(map: &[KnobResponse]) -> Vec<String> {
    let mut w = Vec::new();
    let usable: Vec<&KnobResponse> = map.iter().filter(|k| k.usable()).collect();
    if usable.len() < 2 {
        w.push("Fewer than two screws moved the image, so this mirror can't be steered. Redo the map.".into());
        return w;
    }
    let mut best = 0.0f32;
    for i in 0..usable.len() {
        for j in i + 1..usable.len() {
            let (a, b) = (usable[i].px_per_turn, usable[j].px_per_turn);
            best = best.max((cross(a, b) / (len(a) * len(b)).max(1e-6)).abs());
        }
    }
    if best < 0.35 {
        w.push("All screws push the image along nearly the same line, so it can't be steered sideways. Check for a slipping screw and redo the map.".into());
    }
    let mags: Vec<f32> = usable.iter().map(|k| len(k.px_per_turn)).collect();
    let (mn, mx) = (mags.iter().cloned().fold(f32::MAX, f32::min), mags.iter().cloned().fold(0.0f32, f32::max));
    if mx > 4.0 * mn {
        w.push("One screw moves the image far more than another. A screw may be loose or binding; the map will still work.".into());
    }
    w
}

// ---------------------------------------------------------------------------
// Solver: reading → screw turns
// ---------------------------------------------------------------------------
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Move {
    /// Index into the mirror's screw list.
    pub screw: usize,
    /// Turns; + = clockwise as seen from this mirror's end of the tube.
    pub turns: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub moves: Vec<Move>,
    /// Reading expected after the moves.
    pub predicted: V2,
    /// The moves were cut short (big error): expect more steps.
    pub partial: bool,
}

/// The smallest measured turn asked for (1/16, only while fine-tuning).
/// Anything smaller is a "touch": see `is_touch`.
pub const QUANTUM: f32 = 1.0 / 16.0;

/// The most a touch aims for: clearly less than 1/16 turn.
const TOUCH_MAX: f32 = 0.75 * QUANTUM;

/// A nudge smaller than 1/16 turn: nobody can turn that by numbers, so it is
/// worded "less than 1/16" and judged only by what the image does.
pub fn is_touch(turns: f32) -> bool {
    turns != 0.0 && turns.abs() < QUANTUM * 0.99
}

/// Turn amounts the app asks for: 1/8, 1/4 and 1/2 turn, plus 1/16 while
/// fine-tuning. Bigger moves are done as several steps.
pub fn allowed_turns(fine: bool) -> &'static [f32] {
    if fine {
        &[0.0625, 0.125, 0.25, 0.5]
    } else {
        &[0.125, 0.25, 0.5]
    }
}

/// Fine-tuning: within twice the tolerance, or the user asked for it.
pub fn is_fine(err_px: f32, tol_px: f32, asked: bool) -> bool {
    asked || err_px <= 2.0 * tol_px
}

/// Find screw turns that bring `err` (current reading) to zero, using the
/// learned px-per-turn of each screw (None = not usable). Prefers one or
/// two screws with the least total turning; no single screw turns more than
/// `max_turn` per step, and every turn is one of `allowed_turns(fine)`.
pub fn solve(map: &[Option<V2>], err: V2, max_turn: f32, fine: bool) -> Plan {
    let idx: Vec<(usize, V2)> = map.iter().enumerate().filter_map(|(i, v)| v.filter(|v| len(*v) > 1e-3).map(|v| (i, v))).collect();
    if idx.is_empty() || len(err) < 1e-6 {
        return Plan { moves: Vec::new(), predicted: err, partial: false };
    }
    let mean_v = idx.iter().map(|(_, v)| len(*v)).sum::<f32>() / idx.len() as f32;
    let target = scale(err, -1.0);
    // candidates: (moves, residual)
    let mut cands: Vec<(Vec<Move>, f32)> = Vec::new();
    for &(i, v) in &idx {
        let k = dot(target, v) / dot(v, v);
        let res = len(sub(target, scale(v, k)));
        cands.push((vec![Move { screw: i, turns: k }], res));
    }
    for a in 0..idx.len() {
        for b in a + 1..idx.len() {
            let ((i, u), (j, v)) = (idx[a], idx[b]);
            let det = cross(u, v);
            if det.abs() < 0.2 * len(u) * len(v) {
                continue; // nearly parallel: ill-conditioned
            }
            // ku·u + kv·v = target
            let ku = cross(target, v) / det;
            let kv = cross(u, target) / det;
            cands.push((vec![Move { screw: i, turns: ku }, Move { screw: j, turns: kv }], 0.0));
        }
    }
    // score in pixels: leftover error counts triple, turning costs its px
    let score = |c: &(Vec<Move>, f32)| 3.0 * c.1 + c.0.iter().map(|m| m.turns.abs()).sum::<f32>() * mean_v;
    cands.sort_by(|a, b| score(a).partial_cmp(&score(b)).unwrap());
    let (mut moves, _) = cands.remove(0);
    let biggest = moves.iter().map(|m| m.turns.abs()).fold(0.0f32, f32::max);
    let partial = biggest > max_turn;
    if partial {
        let k = max_turn / biggest;
        for m in &mut moves {
            m.turns *= k;
        }
    }
    let predict = |moves: &[Move]| {
        moves.iter().fold(err, |e, m| add(e, scale(map[m.screw].unwrap(), m.turns)))
    };
    // snap each turn to an allowed amount (or none): try every combination
    // and keep the one that leaves the least error, then the least turning
    let mut steps: Vec<f32> = vec![0.0];
    for &a in allowed_turns(fine).iter().filter(|&&a| a <= max_turn.max(allowed_turns(fine)[0]) + 1e-6) {
        steps.push(a);
        steps.push(-a);
    }
    let mut best: Option<(f32, f32, Vec<Move>)> = None;
    let n = moves.len();
    let combos = steps.len().pow(n as u32);
    for c in 0..combos {
        let mut k = c;
        let mut cand = Vec::new();
        for m in &moves {
            let t = steps[k % steps.len()];
            k /= steps.len();
            if t != 0.0 {
                cand.push(Move { screw: m.screw, turns: t });
            }
        }
        let e = len(predict(&cand));
        let cost: f32 = cand.iter().map(|m| m.turns.abs()).sum();
        let better = match &best {
            None => true,
            Some((be, bc, _)) => e < be - 0.05 || (e <= be + 0.05 && cost < *bc),
        };
        if better {
            best = Some((e, cost, cand));
        }
    }
    let mut q = best.map(|b| b.2).unwrap_or_default();
    // only keep the plan if it actually helps
    if !q.is_empty() && len(predict(&q)) >= len(err) {
        q.clear();
    }
    Plan { predicted: predict(&q), moves: q, partial }
}

/// Cut a plan down to the one screw move that helps most on its own (the
/// app asks for one screw at a time). Keeps the plan empty if none helps.
pub fn one_screw(map: &[Option<V2>], err: V2, plan: &mut Plan) {
    let after = |m: &Move| len(add(err, scale(map[m.screw].unwrap(), m.turns)));
    let best = plan.moves.iter().copied().filter(|m| after(m) < len(err)).min_by(|a, b| after(a).partial_cmp(&after(b)).unwrap());
    plan.moves = best.into_iter().collect();
    plan.predicted = plan.moves.iter().fold(err, |e, m| add(e, scale(map[m.screw].unwrap(), m.turns)));
}

/// The next single-screw move for `err`: a step from `allowed_turns`, else
/// (when every such step would overshoot) a touch of less than 1/16 turn, so
/// there is always a way to go on. Empty only without a usable screw or error.
pub fn next_move(map: &[Option<V2>], err: V2, max_turn: f32, tol: f32, asked: bool) -> Plan {
    let mut plan = solve(map, err, max_turn, is_fine(len(err), tol, asked));
    one_screw(map, err, &mut plan);
    if !plan.moves.is_empty() || len(err) < 1e-3 {
        return plan;
    }
    // any single screw, any step down to 1/16; then the ideal turn as a touch
    let usable = || map.iter().enumerate().filter_map(|(i, v)| v.filter(|v| len(*v) > 1e-3).map(|v| (i, v)));
    let after = |v: V2, t: f32| len(add(err, scale(v, t)));
    let mut best: Option<(usize, V2, f32)> = None;
    for (i, v) in usable() {
        for t in allowed_turns(true).iter().filter(|t| **t <= max_turn).flat_map(|t| [*t, -*t]) {
            if after(v, t) < len(err) - 0.05 && best.map(|(_, bv, bt)| after(v, t) < after(bv, bt)).unwrap_or(true) {
                best = Some((i, v, t));
            }
        }
    }
    if best.is_none() {
        for (i, v) in usable() {
            let t = (-dot(err, v) / dot(v, v)).clamp(-TOUCH_MAX, TOUCH_MAX);
            if t != 0.0 && best.map(|(_, bv, bt)| after(v, t) < after(bv, bt)).unwrap_or(true) {
                best = Some((i, v, t));
            }
        }
    }
    if let Some((screw, v, turns)) = best {
        plan.moves = vec![Move { screw, turns }];
        plan.predicted = add(err, scale(v, turns));
    }
    plan
}

/// As `next_move`, when some screws can't go every way: `ok` says whether a
/// turn is possible. None if no possible turn helps.
pub fn next_move_within(map: &[Option<V2>], err: V2, max_turn: f32, ok: impl Fn(usize, f32) -> bool) -> Option<Plan> {
    let mut best: Option<(f32, Move, V2)> = None;
    for (screw, v) in map.iter().enumerate().filter_map(|(i, v)| v.filter(|v| len(*v) > 1e-3).map(|v| (i, v))) {
        let touch = (-dot(err, v) / dot(v, v)).clamp(-TOUCH_MAX, TOUCH_MAX);
        for turns in allowed_turns(true).iter().filter(|t| **t <= max_turn).flat_map(|t| [*t, -*t]).chain([touch]) {
            let to = add(err, scale(v, turns));
            if turns != 0.0 && ok(screw, turns) && len(to) < len(err) - 0.05 && best.as_ref().map(|b| len(to) < b.0).unwrap_or(true) {
                best = Some((len(to), Move { screw, turns }, to));
            }
        }
    }
    best.map(|(_, m, predicted)| Plan { moves: vec![m], predicted, partial: false })
}

/// As `check_prediction`, for a touch: how far it went is up to the hand, so
/// only a clear move the wrong way is worth a warning.
pub fn check_touch(predicted_change: V2, observed_change: V2) -> Option<String> {
    let p = len(predicted_change);
    if p < 1e-6 || len(observed_change) < 1.0 || dot(observed_change, predicted_change) >= 0.0 {
        return None;
    }
    check_prediction(scale(predicted_change, 2.0 / p), observed_change)
}

/// After a single-screw move, blend what was seen into that screw's map
/// (screws often respond a little differently than the test turn showed).
pub fn refine(old: V2, turns: f32, observed: V2) -> V2 {
    if turns.abs() < QUANTUM * 0.99 || len(observed) < MIN_TEST_MOVE_PX {
        return old;
    }
    let seen = scale(observed, 1.0 / turns);
    scale(add(old, seen), 0.5)
}

/// Compare what a move did with what was predicted. Some(warning) if the
/// screws are no longer behaving like the map.
pub fn check_prediction(predicted_change: V2, observed_change: V2) -> Option<String> {
    let p = len(predicted_change);
    if p < 1.0 {
        return None;
    }
    let o = len(observed_change);
    let along = dot(observed_change, predicted_change) / p;
    if along < 0.0 {
        Some("The image moved the opposite way to what was expected. Check you turned the right screw, in the right direction as seen from that end of the tube. Redo the knob map if it happens again.".into())
    } else if o < 0.3 * p {
        Some("The image moved much less than expected. A lock grub may still be tight, or the screw took up slack (backlash) after changing direction.".into())
    } else if o > 3.0 * p {
        Some("The image moved much more than expected. The mirror may have shifted in its cell.".into())
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Text helpers
// ---------------------------------------------------------------------------
/// "1/8", "3/16", "1 1/4" (to the nearest 1/32 turn; the solver itself
/// only asks for 1/16, 1/8, 1/4 and 1/2), or "less than 1/16" for a touch.
pub fn fraction(turns: f32) -> String {
    if is_touch(turns) {
        return "less than 1/16".into();
    }
    let n = (turns.abs() * 32.0).round() as u32;
    let (whole, rest) = (n / 32, n % 32);
    let frac = if rest == 0 {
        String::new()
    } else {
        let g = gcd(rest, 32);
        format!("{}/{}", rest / g, 32 / g)
    };
    match (whole, frac.is_empty()) {
        (0, true) => "0".into(),
        (0, false) => frac,
        (w, true) => w.to_string(),
        (w, false) => format!("{w} {frac}"),
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// Where "clockwise" is judged from for each mirror's screws.
pub fn viewpoint(m: Mirror) -> &'static str {
    match m {
        Mirror::Primary => "seen from the BACK of the tube",
        Mirror::Secondary => "seen from the FRONT of the tube",
    }
}

/// "Turn B 1/8 clockwise" (the viewpoint is shown separately).
pub fn turn_short(screw: &str, turns: f32) -> String {
    let dir = if turns >= 0.0 { "clockwise" } else { "counter-clockwise" };
    if is_touch(turns) {
        return format!("Turn {screw} just a touch, LESS THAN 1/16 turn, {dir}");
    }
    format!("Turn {screw} {} {dir}", fraction(turns))
}

/// "Turn B 1/8 turn clockwise (seen from the BACK of the tube)".
pub fn turn_text(m: Mirror, screw: &str, turns: f32) -> String {
    let dir = if turns >= 0.0 { "clockwise" } else { "counter-clockwise" };
    let unit = if turns.abs() > 1.0 + 1e-3 { "turns" } else { "turn" };
    format!("Turn {screw} {} {unit} {dir} ({})", fraction(turns), viewpoint(m))
}

// ---------------------------------------------------------------------------
// Turn log and session
// ---------------------------------------------------------------------------
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TurnEntry {
    pub when: String,
    pub mirror: Mirror,
    pub screw: String,
    /// + = clockwise from that mirror's end.
    pub turns: f32,
    /// Why: "knob map test", "collimation", "undo", ...
    pub purpose: String,
    pub before: Option<V2>,
    pub after: Option<V2>,
    /// How far the image was expected to move (px), for collimation moves.
    #[serde(default)]
    pub expected: Option<f32>,
    /// Which adjustment pass it belongs to: 1 = `passes[0]`; 0 = none.
    #[serde(default)]
    pub pass: usize,
}

/// One go at adjusting a mirror. Going back to it later is another pass, so
/// the report can show each one, also when it turned out no turn was needed.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Pass {
    pub mirror: Mirror,
    pub start: V2,
    pub end: V2,
    /// Log entries made before this pass started.
    pub first_log: usize,
}

/// Start a pass on `m` with reading `v`, or carry on with the last one if it
/// was on the same mirror and nothing has been turned since. Returns its number (from 1).
pub fn begin_pass(passes: &mut Vec<Pass>, log: &[TurnEntry], m: Mirror, v: V2) -> usize {
    let n = passes.len();
    if let Some(p) = passes.last_mut().filter(|p| p.mirror == m) {
        if log.iter().skip(p.first_log).all(|e| e.pass == n) {
            p.end = v;
            return n;
        }
    }
    passes.push(Pass { mirror: m, start: v, end: v, first_log: log.len() });
    n + 1
}

/// "Secondary tilt, pass 2 (after primary aim)". `n` counts from 1.
pub fn pass_title(kind: ScopeKind, passes: &[Pass], log: &[TurnEntry], n: usize) -> String {
    let name = |m: Mirror| match (kind, m) {
        (_, Mirror::Secondary) => "Secondary tilt",
        (ScopeKind::Rc, Mirror::Primary) => "Primary aim",
        (ScopeKind::Newtonian, Mirror::Primary) => "Primary tilt",
    };
    let p = &passes[n - 1];
    let nth = passes[..n].iter().filter(|x| x.mirror == p.mirror).count();
    if nth == 1 {
        return name(p.mirror).to_string();
    }
    let prev = &passes[n - 2];
    let locked = log.iter().take(p.first_log).skip(prev.first_log).any(|e| e.purpose == "snug lock");
    let after = if locked { "locking".to_string() } else { name(prev.mirror).to_lowercase() };
    format!("{}, pass {nth} (after {after})", name(p.mirror))
}

impl TurnEntry {
    pub fn describe(&self) -> String {
        turn_text(self.mirror, &self.screw, self.turns).replacen("Turn ", "", 1)
    }
    /// How to take this turn back.
    pub fn undo_hint(&self) -> String {
        turn_text(self.mirror, &self.screw, -self.turns)
    }
}

/// The wizard's steps, in order.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    Welcome,
    Camera,
    Scope,
    Layout,
    Axis,
    Rings,
    KnobMap,
    SecPosition,
    SecTilt,
    PriTilt,
    Lock,
    Verify,
    StarTest,
}

impl Step {
    /// The steps shown. (SecPosition is kept only so older saved sessions
    /// load; it is folded into SecTilt as an information line.)
    pub const ALL: [Step; 12] = [
        Step::Welcome,
        Step::Camera,
        Step::Scope,
        Step::Layout,
        Step::Axis,
        Step::Rings,
        Step::KnobMap,
        Step::SecTilt,
        Step::PriTilt,
        Step::Lock,
        Step::Verify,
        Step::StarTest,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Step::Welcome => "Welcome",
            Step::Camera => "Camera & exposure",
            Step::Scope => "Your telescope",
            Step::Layout => "Mirror screws",
            Step::Rings => "Name the rings",
            Step::Axis => "Find the focuser axis",
            Step::KnobMap => "Learn the screws",
            Step::SecPosition => "Secondary position",
            Step::SecTilt => "Secondary tilt",
            Step::PriTilt => "Primary tilt",
            Step::Lock => "Lock up",
            Step::Verify => "Final check",
            Step::StarTest => "Star test",
        }
    }
    /// The title for this kind of telescope.
    pub fn title_for(self, kind: ScopeKind) -> &'static str {
        match (kind, self) {
            (ScopeKind::Rc, Step::PriTilt) => "Primary aim (rough)",
            _ => self.title(),
        }
    }
    pub fn is_calibration(self) -> bool {
        self <= Step::KnobMap
    }
    fn index(self) -> usize {
        let s = if self == Step::SecPosition { Step::SecTilt } else { self };
        Step::ALL.iter().position(|x| *x == s).unwrap_or(0)
    }
    pub fn number(self) -> usize {
        self.index() + 1
    }
    pub fn next(self) -> Step {
        let i = self.index();
        Step::ALL[(i + 1).min(Step::ALL.len() - 1)]
    }
    pub fn prev(self) -> Step {
        let i = self.index();
        Step::ALL[i.saturating_sub(1)]
    }
}

/// Where the wizard goes next. Back always wins and always lands on the
/// previous step; the wizard only moves forward when Continue is pressed (or
/// the test autopilot presses it, which stops for good once Back is used).
/// `resume`: the step to return to after a detour to the camera step.
pub fn navigate(step: Step, back: bool, forward: bool, resume: Option<Step>) -> Option<Step> {
    if back {
        return Some(step.prev());
    }
    if !forward {
        return None;
    }
    match resume {
        Some(r) if step == Step::Camera && r > step => Some(r),
        _ => Some(step.next()),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AxisRecord {
    pub x: f32,
    pub y: f32,
    pub angle_deg: f32,
    pub rms: f32,
    /// Centre of the largest ring when the axis was measured: if the camera
    /// is later moved, this no longer matches and the axis must be redone.
    pub tube_centre: Option<V2>,
    /// Radius of that ring (0 = unknown: no camera-moved check).
    #[serde(default)]
    pub tube_r: f32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct KnobMaps {
    pub primary: Vec<Option<KnobResponse>>,
    pub secondary: Vec<Option<KnobResponse>>,
}

impl KnobMaps {
    pub fn get(&self, m: Mirror) -> &Vec<Option<KnobResponse>> {
        match m {
            Mirror::Primary => &self.primary,
            Mirror::Secondary => &self.secondary,
        }
    }
    pub fn get_mut(&mut self, m: Mirror) -> &mut Vec<Option<KnobResponse>> {
        match m {
            Mirror::Primary => &mut self.primary,
            Mirror::Secondary => &mut self.secondary,
        }
    }
    /// Per-screw px-per-turn usable by the solver.
    pub fn vectors(&self, m: Mirror) -> Vec<Option<V2>> {
        self.get(m).iter().map(|k| k.as_ref().filter(|k| k.usable()).map(|k| k.px_per_turn)).collect()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Session {
    pub version: u32,
    pub step: Step,
    pub started: String,
    pub updated: String,
    pub camera: String,
    pub scope: ScopeInfo,
    pub layout_id: String,
    /// Rotation of the diagram labels (deg) for [primary, secondary].
    pub label_rotation: [f32; 2],
    pub roles: RingRoles,
    pub axis: Option<AxisRecord>,
    pub knobs: KnobMaps,
    pub log: Vec<TurnEntry>,
    /// Every adjustment pass, in order.
    pub passes: Vec<Pass>,
    /// Final readings (px) and verdict once verified.
    pub verified: Option<String>,
    /// Readings when collimation started and at the final check (secondary
    /// centring, secondary tilt, primary tilt), for the report.
    pub start_readings: [Option<V2>; 3],
    pub final_readings: [Option<V2>; 3],
    pub notes: Vec<String>,
}

impl Default for Session {
    fn default() -> Self {
        Session {
            version: 3,
            step: Step::Welcome,
            started: String::new(),
            updated: String::new(),
            camera: String::new(),
            scope: ScopeInfo::default(),
            layout_id: String::new(),
            label_rotation: [0.0, 0.0],
            roles: RingRoles::new(true),
            axis: None,
            knobs: KnobMaps::default(),
            log: Vec::new(),
            passes: Vec::new(),
            verified: None,
            start_readings: [None; 3],
            final_readings: [None; 3],
            notes: Vec::new(),
        }
    }
}

pub fn session_path() -> PathBuf {
    crate::settings::config_path().with_file_name("guided_session.json")
}

impl Session {
    pub fn load() -> Option<Session> {
        let s = std::fs::read_to_string(session_path()).ok()?;
        let mut x: Session = serde_json::from_str(&s).ok()?;
        x.migrate();
        Some(x)
    }
    /// v2: the 3+3 lock-screw layout is drawn 60° round (A upper left), so
    /// an older label rotation that did the same by hand is taken back out.
    pub fn migrate(&mut self) {
        if self.step == Step::SecPosition {
            self.step = Step::SecTilt;
        }
        if self.version < 2 {
            if self.layout_id == "3x3-locks" {
                self.label_rotation[0] += 60.0;
            }
            if let Some(a) = &mut self.axis {
                // older records measured the camera from whichever ring was largest
                a.tube_centre = None;
            }
            self.version = 2;
        }
        if self.version < 3 {
            // sessions before the telescope type picker were all run as Newtonians
            self.scope.kind = ScopeKind::Newtonian;
            self.version = 3;
        }
        self.sync_kind();
    }

    /// Keep the ring roles in step with the telescope type (a change of type
    /// clears them: the rings mean different things).
    pub fn sync_kind(&mut self) {
        let rc = self.scope.rc();
        if self.roles.rc != rc {
            self.roles = RingRoles::new(rc);
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let p = session_path();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(&p, serde_json::to_string_pretty(self).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }
    /// Keep the finished session under a dated name (never deletes it).
    pub fn archive(&self, stamp: &str) -> Result<PathBuf, String> {
        let p = session_path().with_file_name(format!("guided_session_{stamp}.json"));
        std::fs::write(&p, serde_json::to_string_pretty(self).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        Ok(p)
    }
}

// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, e: f32) -> bool {
        (a - b).abs() <= e
    }

    #[test]
    fn coma_tolerance_values() {
        assert!(approx(coma_tolerance_mm(4.0), 0.698, 0.01));
        assert!(approx(coma_tolerance_mm(5.0), 1.36, 0.01));
        assert!(approx(coma_tolerance_mm(6.0), 2.35, 0.01));
        assert!(approx(coma_tolerance_mm(8.0), 5.58, 0.02));
        // tolerance grows with the cube of the focal ratio
        assert!(approx(coma_tolerance_mm(10.0) / coma_tolerance_mm(5.0), 8.0, 1e-3));
    }

    #[test]
    fn tolerance_in_pixels() {
        // 200 mm f/5 (1000 mm), primary reflection 240 px in radius
        let s = ScopeInfo::newtonian(1000.0, 200.0, false);
        assert!(approx(s.focal_ratio(), 5.0, 1e-6));
        let t = tolerances(&s, 240.0, 300.0);
        // 1.3625 mm × 4 × 240 / 200 = 6.54 px
        assert!(approx(t.pri_tilt, 6.54, 0.02), "{t:?}");
        assert!(approx(t.decentre_mm, 1.3625, 1e-3));
        assert!(approx(px_to_decentre_mm(t.pri_tilt, 240.0, 200.0), t.decentre_mm, 1e-3));
        assert!(approx(t.sec_position, 9.0, 1e-3));
        assert!((t.sec_tilt - 4.8).abs() < 1e-3);
        // a slow scope loosens the primary limit, not the secondary's
        let f8 = ScopeInfo::newtonian(1600.0, 203.0, true);
        assert!((tolerances(&f8, 240.0, 300.0).sec_tilt - 4.8).abs() < 1e-3);
        // a fast 250 mm f/4 is much tighter
        let f4 = ScopeInfo::newtonian(1000.0, 250.0, true);
        let t4 = tolerances(&f4, 240.0, 300.0);
        assert!(approx(t4.pri_tilt, 0.698 * 4.0 * 240.0 / 250.0, 0.03), "{t4:?}");
        assert!(t4.pri_tilt < t.pri_tilt / 2.0);
        // never below half a pixel
        let f3 = ScopeInfo::newtonian(900.0, 300.0, true);
        assert!(tolerances(&f3, 30.0, 40.0).pri_tilt >= 0.5);
    }

    #[test]
    fn scope_validation() {
        assert!(ScopeInfo::newtonian(1200.0, 254.0, false).valid());
        assert!(!ScopeInfo::newtonian(0.0, 200.0, false).valid());
        assert!(!ScopeInfo::newtonian(1000.0, 10.0, false).valid());
    }

    /// Screw vectors of a 3-screw cell, 120° apart, `g` px per turn.
    fn three(g: f32, rot_deg: f32) -> Vec<Option<V2>> {
        (0..3)
            .map(|i| {
                let a = (rot_deg + 120.0 * i as f32).to_radians();
                Some((g * a.cos(), g * a.sin()))
            })
            .collect()
    }

    fn apply(map: &[Option<V2>], err: V2, p: &Plan) -> V2 {
        p.moves.iter().fold(err, |e, m| add(e, scale(map[m.screw].unwrap(), m.turns)))
    }

    #[test]
    fn solver_reaches_any_direction_with_three_screws() {
        let map = three(30.0, 35.0);
        for k in 0..24 {
            let a = (k as f32 * 15.0).to_radians();
            let err = (6.0 * a.cos(), 6.0 * a.sin());
            for fine in [false, true] {
                let p = solve(&map, err, 0.5, fine);
                assert!(!p.moves.is_empty());
                assert!(p.moves.len() <= 2);
                let after = apply(&map, err, &p);
                let limit = if fine { 2.0 } else { 3.0 };
                assert!(len(after) < limit, "dir {k}: {err:?} -> {after:?} via {:?}", p.moves);
                assert!(approx(len(sub(after, p.predicted)), 0.0, 1e-3));
                // only 1/8, 1/4, 1/2 (and 1/16 when fine-tuning)
                for m in &p.moves {
                    assert!(allowed_turns(fine).iter().any(|a| approx(m.turns.abs(), *a, 1e-6)), "{:?}", m);
                }
            }
        }
    }

    #[test]
    fn solver_uses_one_screw_when_error_lies_along_it() {
        let map = three(30.0, 0.0);
        // screw 1 points at 120°; an error the opposite way is fixed by +turns on screw 1
        let a = 120f32.to_radians();
        let err = (-7.5 * a.cos(), -7.5 * a.sin());
        let p = solve(&map, err, 1.0, false);
        assert_eq!(p.moves.len(), 1, "{:?}", p.moves);
        assert_eq!(p.moves[0].screw, 1);
        assert!(approx(p.moves[0].turns, 0.25, 1e-6));
    }

    #[test]
    fn solver_caps_big_moves_and_says_so() {
        let map = three(20.0, 10.0);
        let err = (90.0, -40.0);
        let p = solve(&map, err, 0.25, false);
        assert!(p.partial);
        assert!(p.moves.iter().all(|m| m.turns.abs() <= 0.25 + 1e-6));
        assert!(len(p.predicted) < len(err));
    }

    #[test]
    fn solver_with_four_screws_and_a_dead_one() {
        let mut map: Vec<Option<V2>> = (0..4).map(|i| {
            let a = (90.0 * i as f32 + 20.0f32).to_radians();
            Some((25.0 * a.cos(), 25.0 * a.sin()))
        }).collect();
        map[2] = None; // flagged during the knob map
        let err = (4.0, 9.0);
        let p = solve(&map, err, 0.5, true);
        assert!(p.moves.iter().all(|m| m.screw != 2));
        assert!(len(apply(&map, err, &p)) < 1.6);
    }

    #[test]
    fn solver_leaves_a_tiny_error_alone() {
        let map = three(30.0, 0.0);
        let p = solve(&map, (0.2, -0.1), 0.5, true);
        assert!(p.moves.is_empty());
        assert!(solve(&[None, None], (5.0, 5.0), 0.5, false).moves.is_empty());
        // 1.5 px with 30 px/turn screws: under half a 1/8 turn (3.75 px),
        // so nothing to do outside fine-tuning, but 1/16 (1.9 px) helps
        assert!(solve(&map, (1.5, 0.0), 0.5, false).moves.is_empty());
        assert!(!solve(&map, (1.5, 0.0), 0.5, true).moves.is_empty());
    }

    fn circ(x: f32, y: f32, r: f32) -> Circle {
        Circle { x, y, r, coverage: 1.0, rms: 0.1 }
    }

    #[test]
    fn rc_rings_are_named_by_size_and_brightness() {
        // the real GSO RC frame of 2026-12-19: 142, 104, 59 (bright inside), 29, 11
        let rings = vec![circ(1120.6, 511.5, 142.3), circ(1121.3, 513.4, 104.3), circ(1115.5, 512.8, 58.7), circ(1113.5, 514.2, 29.2), circ(1111.0, 515.0, 11.3)];
        let lit = [2.0, 8.0, 200.0, 6.0, 4.0];
        let r = guess_roles_rc(&rings, &lit);
        assert!(r.rc);
        assert_eq!((r.drawtube, r.secondary, r.baffle, r.target, r.mark), (142.3, 58.7, 29.2, 11.3, 0.0));
        assert!(r.complete() && r.conflict().is_none());
        // without the camera reflection ring: still complete (baffle reflection)
        let r2 = guess_roles_rc(&rings[..4], &lit[..4]);
        assert_eq!((r2.secondary, r2.baffle, r2.target), (58.7, 29.2, 0.0));
        assert!(r2.complete());
        // a mark smaller than the camera reflection
        let mut with_mark = rings.clone();
        with_mark.push(circ(1112.0, 514.0, 5.0));
        let r3 = guess_roles_rc(&with_mark, &[2.0, 8.0, 200.0, 6.0, 4.0, 3.0]);
        assert_eq!((r3.target, r3.mark), (11.3, 5.0));
        // names and slots
        assert_eq!(r.n(), 5);
        assert_eq!(r.name(2), "primary-baffle reflection");
        assert_eq!(r.get(4), 0.0);
        assert_eq!(guess_roles_for(ScopeKind::Rc, &rings, None, &lit), r);
    }

    #[test]
    fn an_unnamed_ring_does_not_block_the_wizard() {
        // realistic RC: the camera reflection isn't found as a ring
        assert!(named_rings_hold([61.0, 29.0, 0.0], [1.0, 1.0, 0.0]));
        assert!(!named_rings_hold([61.0, 29.0, 0.0], [1.0, 0.5, 0.0]));
        assert!(!named_rings_hold([61.0, 29.0, 11.0], [1.0, 1.0, 0.4]));
        assert!(named_rings_hold([0.0, 240.0, 43.0], [0.0, 0.9, 0.85]));
    }

    #[test]
    fn rc_readings_autocollimation_and_aim() {
        let axis = (1000.0, 500.0);
        let roles = RingRoles { rc: true, drawtube: 142.0, secondary: 59.0, baffle: 29.0, target: 11.0, mark: 5.0, ..Default::default() };
        let rings = vec![circ(1000.0, 500.0, 142.0), circ(1006.0, 497.0, 59.0), circ(1008.0, 498.0, 29.0), circ(1009.0, 499.0, 11.0), circ(1005.5, 497.5, 5.0)];
        let r = readings(&rings, None, axis, &roles, true);
        // secondary: camera reflection − mark; primary aim: secondary edge − axis
        assert_eq!(r.sec_tilt, Some((3.5, 1.5)));
        assert_eq!(r.pri_tilt, Some((6.0, -3.0)));
        assert_eq!(r.annulus, Some((2.0, 1.0)));
        assert!(r.used_spot && r.sec_position.is_none());
        // without a mark: from the centre of the secondary's edge
        let no_mark = RingRoles { mark: 0.0, ..roles };
        let r = readings(&rings[..4], None, axis, &no_mark, true);
        assert_eq!(r.sec_tilt, Some((3.0, 2.0)));
        // no camera reflection named: the baffle's reflection, whatever the
        // spot finder sees in some of the frames
        let no_cam = RingRoles { target: 0.0, mark: 0.0, ..roles };
        let r = readings(&rings[..3], Some(circ(1009.0, 499.0, 9.0)), axis, &no_cam, true);
        assert_eq!(r.sec_tilt, Some((2.0, 1.0)));
        // named but not seen in this frame: no reading, not another feature's
        assert_eq!(readings(&rings[..3], None, axis, &roles, true).sec_tilt, None);
        let r = readings(&rings[..3], None, axis, &no_cam, true);
        assert_eq!(r.sec_tilt, Some((2.0, 1.0)));
        // the tolerances follow the secondary's size, provisional and fixed
        let t = tolerances_for(&ScopeInfo::default(), 59.0, 59.0, false);
        assert!((t.sec_tilt - 1.18).abs() < 1e-3 && (t.pri_tilt - 2.36).abs() < 1e-3);
        assert!((annulus_unevenness_pct((3.0, 0.0), 59.0, 29.0) - 10.0).abs() < 1e-4);
    }

    #[test]
    fn back_reaches_every_step_and_nothing_moves_on_by_itself() {
        for (i, s) in Step::ALL.iter().enumerate() {
            // Back: the previous step, even if Continue fires in the same frame
            let want = Step::ALL[i.saturating_sub(1)];
            assert_eq!(navigate(*s, true, false, None), Some(want));
            assert_eq!(navigate(*s, true, true, Some(Step::Rings)), Some(want));
            // no button: stay
            assert_eq!(navigate(*s, false, false, Some(Step::Rings)), None);
        }
        // from Name the rings back to the exposure, one step at a time
        let mut s = Step::Rings;
        for want in [Step::Axis, Step::Layout, Step::Scope, Step::Camera] {
            s = navigate(s, true, false, None).unwrap();
            assert_eq!(s, want);
        }
        assert_eq!(navigate(s, false, true, None), Some(Step::Scope));
        // after "Adjust exposure", Continue returns to the rings
        assert_eq!(navigate(Step::Camera, false, true, Some(Step::Rings)), Some(Step::Rings));
    }

    #[test]
    fn scope_kind_and_old_sessions() {
        assert!(ScopeInfo::default().rc());
        assert!(Session::default().roles.rc);
        // a session saved before the type picker was a Newtonian one
        let mut old: Session = serde_json::from_str(r#"{"version":2,"step":"PriTilt","roles":{"primary":59.0,"target":11.0}}"#).unwrap();
        old.migrate();
        assert_eq!(old.scope.kind, ScopeKind::Newtonian);
        assert!(!old.roles.rc && old.roles.primary == 59.0);
        // changing the type clears the ring names
        old.scope.kind = ScopeKind::Rc;
        old.sync_kind();
        assert!(old.roles.rc && old.roles.primary == 0.0);
        assert_eq!(Step::PriTilt.title_for(ScopeKind::Rc), "Primary aim (rough)");
        assert_eq!(Step::PriTilt.title_for(ScopeKind::Newtonian), "Primary tilt");
    }

    #[test]
    fn missed_shadow_is_added_from_the_spot_finder() {
        let c = |x: f32, y: f32, r: f32| Circle { x, y, r, coverage: 1.0, rms: 0.1 };
        let rings = vec![c(977.0, 552.0, 156.0), c(983.0, 552.0, 110.0), c(989.0, 527.0, 61.0)];
        let shadow = c(1006.0, 512.0, 29.0);
        let all = add_dark_disc(&rings, Some(shadow));
        assert_eq!(all.len(), 4);
        assert_eq!(all[3], shadow);
        // a real centre spot (small, at the primary's centre) is not a ring
        assert_eq!(add_dark_disc(&rings, Some(c(989.0, 527.0, 5.0))).len(), 3);
        // nor is a spot centred in the primary, even inside a smaller ring
        let mut cam = rings.clone();
        cam.push(c(989.0, 527.0, 300.0));
        cam.push(c(990.0, 528.0, 20.0));
        assert_eq!(add_dark_disc(&cam, Some(c(989.0, 527.0, 9.0))).len(), 5);
        // nor is a disc outside every ring, or one already found
        assert_eq!(add_dark_disc(&rings, Some(c(400.0, 100.0, 29.0))).len(), 3);
        let mut with = rings.clone();
        with.push(c(1006.0, 512.0, 29.5));
        assert_eq!(add_dark_disc(&with, Some(shadow)).len(), 4);
    }

    #[test]
    fn there_is_always_a_next_move() {
        // sensitive screws, small leftover errors in every direction: where the
        // steps can't help, a touch of less than 1/16 the right way is offered
        let map = three(60.0, 35.0);
        let mut touches = 0;
        for k in 0..72 {
            let a = (k as f32 * 5.0).to_radians();
            for r in [0.4, 1.0, 1.8, 6.0, 25.0] {
                let err = (r * a.cos(), r * a.sin());
                for asked in [false, true] {
                    let p = next_move(&map, err, 0.5, 0.5, asked);
                    assert_eq!(p.moves.len(), 1, "stuck at {err:?}");
                    assert!(len(p.predicted) < len(err), "{err:?} -> {:?}", p.predicted);
                    let t = p.moves[0].turns;
                    if is_touch(t) {
                        touches += 1;
                    } else {
                        assert!(allowed_turns(true).iter().any(|x| approx(t.abs(), *x, 1e-6)), "{t}");
                    }
                }
            }
        }
        assert!(touches > 50, "{touches}");
        // nothing to do, or nothing to do it with
        assert!(next_move(&map, (0.0, 0.0), 0.5, 0.5, true).moves.is_empty());
        assert!(next_move(&[None, None], (5.0, 5.0), 0.5, 0.5, true).moves.is_empty());
        // a touch is judged by direction only
        assert_eq!(check_touch((0.3, 0.0), (2.5, 0.2)), None);
        assert_eq!(check_touch((0.3, 0.0), (-0.4, 0.0)), None);
        assert!(check_touch((0.3, 0.0), (-2.0, 0.0)).unwrap().contains("opposite"));
    }

    #[test]
    fn solver_only_uses_allowed_turns() {
        let map = three(30.0, 35.0);
        for k in 0..60 {
            let a = (k as f32 * 37.0).to_radians();
            let r = 1.0 + k as f32 * 0.9;
            for fine in [false, true] {
                let p = solve(&map, (r * a.cos(), r * a.sin()), 0.5, fine);
                for m in &p.moves {
                    assert!(allowed_turns(fine).iter().any(|x| approx(m.turns.abs(), *x, 1e-6)), "{fine} {:?}", m);
                }
            }
        }
        assert!(is_fine(3.0, 2.0, false) && !is_fine(5.0, 2.0, false) && is_fine(50.0, 2.0, true));
    }

    #[test]
    fn knob_response_and_flags() {
        let k = knob_response("B", (10.0, 5.0), (13.0, 1.0), 0.125);
        assert!(approx(k.px_per_turn.0, 24.0, 1e-4) && approx(k.px_per_turn.1, -32.0, 1e-4));
        assert!(k.usable());
        let dead = knob_response("C", (10.0, 5.0), (10.3, 5.2), 0.125);
        assert_eq!(dead.flags, vec![KnobFlag::NoMovement]);
        assert!(!dead.usable());
        assert!(returned((10.0, 5.0), (10.4, 5.3), 5.0));
        assert!(!returned((10.0, 5.0), (12.5, 5.0), 5.0));
    }

    #[test]
    fn map_check_finds_parallel_screws() {
        let k = |x: f32, y: f32| KnobResponse { screw: "?".into(), px_per_turn: (x, y), test_turn: 0.125, flags: vec![] };
        assert!(check_map(&[k(20.0, 0.0), k(-10.0, 17.0), k(-10.0, -17.0)]).is_empty());
        assert!(!check_map(&[k(20.0, 0.0), k(-20.0, 1.0), k(25.0, -1.0)]).is_empty());
        assert!(!check_map(&[k(20.0, 0.0)]).is_empty());
    }

    #[test]
    fn learned_map_round_trip_with_simulated_screws() {
        // Unknown "true" screws: learn them with 1/8-turn tests, then collimate.
        let truth = three(28.0, 47.0);
        let learned: Vec<Option<V2>> = truth
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let before = (3.0, -2.0);
                let after = add(before, scale(v.unwrap(), 0.125));
                Some(knob_response(&format!("{i}"), before, after, 0.125).px_per_turn)
            })
            .collect();
        let mut err = (14.0, -9.0);
        for _ in 0..6 {
            let fine = len(err) < 4.0;
            let p = solve(&learned, err, 0.5, fine);
            err = apply(&truth, err, &p);
        }
        assert!(len(err) < 1.0, "{err:?}");
    }

    #[test]
    fn refine_blends_single_moves() {
        let v = refine((20.0, 0.0), 0.25, (6.0, 1.0));
        assert!(approx(v.0, 22.0, 1e-4) && approx(v.1, 2.0, 1e-4));
        assert_eq!(refine((20.0, 0.0), 0.01, (6.0, 1.0)), (20.0, 0.0));
        assert!(check_prediction((5.0, 0.0), (4.5, 0.4)).is_none());
        assert!(check_prediction((5.0, 0.0), (-4.0, 0.0)).is_some());
        assert!(check_prediction((5.0, 0.0), (0.5, 0.0)).is_some());
    }

    #[test]
    fn settler_waits_settles_and_detects_drift() {
        let mut s = Settler::new(0.5);
        assert_eq!(s.state(0.0), Settle::Waiting);
        // moving
        for i in 0..20 {
            s.push(i as f64 * 0.2, (i as f32 * 0.5, 0.0));
        }
        assert_eq!(s.state(4.0), Settle::Moving);
        // then steady with a little noise
        s.reset();
        for i in 0..15 {
            let n = if i % 2 == 0 { 0.15 } else { -0.15 };
            s.push(10.0 + i as f64 * 0.2, (5.0 + n, 2.0 - n));
        }
        match s.state(13.0) {
            Settle::Settled(m) => assert!(len(sub(m, (5.0, 2.0))) < 0.1, "{m:?}"),
            o => panic!("{o:?}"),
        }
        // slow creep never settles and is reported after the timeout
        s.reset();
        for i in 0..200 {
            s.push(i as f64 * 0.2, (i as f32 * 0.08, 0.0));
        }
        assert!(matches!(s.state(40.0), Settle::Drifting { rate_px_s } if rate_px_s > 0.2));
    }

    #[test]
    fn settler_is_not_held_up_by_noise() {
        // a still reading with noisy frames (some up to 1.5 px off), like a
        // real camera: it must settle, not wait 25 s and report 0.04 px/s
        let mut s = Settler::new(0.4);
        let mut rng = 12345u64;
        let mut noise = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            ((rng % 1000) as f32 / 1000.0 - 0.5) * 1.0
        };
        let mut settled_at = None;
        for i in 0..200 {
            let t = i as f64 * 0.05;
            let big = if i % 9 == 0 { 3.0 } else { 1.0 };
            s.push(t, (5.0 + big * noise(), 2.0 + big * noise()));
            if let Settle::Settled(m) = s.state(t) {
                assert!(len(sub(m, (5.0, 2.0))) < 0.3, "{m:?}");
                settled_at = Some(t);
                break;
            }
        }
        assert!(settled_at.map(|t| t < 5.0).unwrap_or(false), "{settled_at:?}");
        // a tiny trend (0.04 px/s) is never drift
        let mut s = Settler::new(0.4);
        for i in 0..800 {
            s.push(i as f64 * 0.05, (i as f32 * 0.002, 0.0));
        }
        assert!(matches!(s.state(40.0), Settle::Settled(_)));
    }

    #[test]
    fn readings_and_roles() {
        let c = |x: f32, y: f32, r: f32| Circle::new(x, y, r);
        let rings = vec![c(600.0, 450.0, 440.0), c(612.0, 444.0, 300.0), c(605.0, 455.0, 240.0), c(615.0, 470.0, 43.0)];
        let roles = guess_roles(&rings, None);
        assert_eq!((roles.drawtube, roles.secondary, roles.primary, roles.target), (440.0, 300.0, 240.0, 43.0));
        let spot = Some(c(606.0, 456.0, 12.0));
        let axis = (600.0, 450.0);
        let r = readings(&rings, spot, axis, &roles, false);
        assert_eq!(r.sec_position, Some((12.0, -6.0)));
        assert_eq!(r.sec_tilt, Some((5.0, 5.0)));
        assert_eq!(r.pri_tilt, Some((10.0, 15.0)));
        assert!(!r.used_spot);
        let r = readings(&rings, spot, axis, &roles, true);
        assert_eq!(r.pri_tilt, Some((9.0, 14.0)));
        assert!(r.used_spot);
        // a "spot" that is really the camera's reflection (big, off centre) is ignored
        let wrong = Some(c(615.0, 470.0, 43.0));
        let r2 = readings(&rings, wrong, axis, &roles, true);
        assert!(!r2.used_spot);
        assert_eq!(r2.pri_tilt, Some((10.0, 15.0)));
                // without a spot detected, a centre-spot scope falls back to the primary's edge
        assert_eq!(readings(&rings, None, axis, &roles, true).pri_tilt, Some((10.0, 15.0)));
        assert_eq!(guess_roles(&rings[1..], None).secondary, 300.0);
        // a faint secondary outline missing: rim, primary, target
        let no_sec = vec![c(600.0, 450.0, 440.0), c(605.0, 455.0, 170.0), c(615.0, 470.0, 43.0)];
        let g = guess_roles(&no_sec, None);
        assert_eq!((g.drawtube, g.secondary, g.primary, g.target), (440.0, 0.0, 170.0, 43.0));
        assert!(g.complete());
    }

    /// Regression: with detection limited to small radii only one ring was
    /// found, every role pointed at it, and the final check compared the ring
    /// with itself (~0 px, "pass").
    #[test]
    fn duplicate_roles_never_measure() {
        let c = |x: f32, y: f32, r: f32| Circle::new(x, y, r);
        let one = vec![c(610.0, 470.0, 95.1)];
        let all_same = RingRoles { drawtube: 95.1, secondary: 95.1, primary: 95.0, target: 95.1, ..Default::default() };
        assert!(all_same.conflict().is_some());
        let r = readings(&one, None, (600.0, 450.0), &all_same, false);
        assert_eq!((r.sec_position, r.sec_tilt, r.pri_tilt), (None, None, None));
        assert!(r.problem.is_some());
        // radii that differ but resolve to the same detected circle
        let near = RingRoles { drawtube: 0.0, secondary: 0.0, primary: 100.0, target: 92.0, ..Default::default() };
        assert!(near.conflict().is_some());
        let apart = RingRoles { drawtube: 0.0, secondary: 300.0, primary: 130.0, target: 95.1, ..Default::default() };
        assert!(apart.conflict().is_none());
        let r = readings(&one, None, (600.0, 450.0), &apart, false);
        // a named ring that isn't found gives no reading (and no false pass)
        assert!(r.pri_tilt.is_none() && r.sec_tilt.is_none(), "{r:?}");
        // assigning a ring to a role takes it away from any other role
        let mut roles = RingRoles { drawtube: 445.0, secondary: 300.0, primary: 240.0, target: 95.0, ..Default::default() };
        roles.assign(3, 300.0);
        assert_eq!((roles.secondary, roles.target), (0.0, 300.0));
        assert!(roles.conflict().is_none());
        // a guess from distinct rings is always conflict-free
        let rings = vec![c(0.0, 0.0, 445.0), c(0.0, 0.0, 300.0), c(0.0, 0.0, 240.0), c(0.0, 0.0, 95.0), c(0.0, 0.0, 43.0)];
        assert!(guess_roles(&rings, None).conflict().is_none());
        // the centre spot (a small ring on the primary's centre) is never the target
        let spot = Some(c(0.0, 0.0, 14.0));
        let mut with_spot = rings.clone();
        with_spot.push(c(0.5, 0.0, 18.0));
        let g2 = guess_roles(&with_spot, spot);
        assert_eq!(g2.target, 43.0);
        assert!(!g2.target_shadow);
        let no_cam: Vec<Circle> = rings.iter().copied().filter(|c| c.r != 43.0).collect();
        let g3 = guess_roles(&no_cam, None);
        assert!(g3.target == 95.0 && g3.target_shadow);
        let t = tolerances(&ScopeInfo::newtonian(1000.0, 200.0, false), 240.0, 300.0);
        assert!((tolerances_for(&ScopeInfo::newtonian(1000.0, 200.0, false), 240.0, 300.0, true).pri_tilt - t.pri_tilt / 2.0).abs() < 1e-4);
        let roles = RingRoles { drawtube: 0.0, secondary: 300.0, primary: 240.0, target: 18.0, ..Default::default() };
        let r = readings(&with_spot, spot, (0.0, 0.0), &roles, true);
        assert!(r.pri_tilt.is_none() && r.problem.is_some());
    }

    #[test]
    fn guided_detection_widens_manual_limits() {
        // the settings that hid every big ring: max radius 16 % of the height
        let tight = crate::detect::DetectSettings { max_r_pct: 16.0, max_circles: 6, max_offset_pct: 60.0, ..Default::default() };
        let d = guided_detect(&tight, false, false);
        assert!(d.max_r_pct >= 55.0 && d.max_circles >= 8 && d.max_offset_pct == 0.0);
        assert_eq!(guided_detect(&tight, true, false).max_offset_pct, 150.0);
    }

    #[test]
    fn naming_by_brightness_and_votes() {
        let c = |r: f32| Circle::new(500.0, 400.0, r);
        // rim not found, shadow found: secondary 94, primary 53 (bright), shadow 25
        let rings = vec![c(136.0), c(94.0), c(53.0), c(25.0)];
        let lit = vec![8.0, 12.0, 220.0, 15.0];
        let r = guess_roles_lit(&rings, None, &lit);
        assert_eq!((r.drawtube, r.secondary, r.primary, r.target), (136.0, 94.0, 53.0, 25.0));
        // the shadow missing: three rings, still the primary is the bright one
        let r = guess_roles_lit(&rings[..3], None, &lit[..3]);
        assert_eq!((r.secondary, r.primary, r.target), (94.0, 53.0, 0.0));
        assert!(!r.complete(), "with no ring inside the primary there is no target yet");
        // the size-only guess would have shifted every name by one
        let old = guess_roles(&rings[..3], None);
        assert_eq!(old.primary, 94.0);
        // votes: a ring seen in half the frames means "not steady"
        let frames: Vec<Vec<f32>> = (0..10).map(|i| if i % 2 == 0 { vec![136.0, 94.0, 53.0, 25.0] } else { vec![136.0, 94.0, 53.0] }).collect();
        let (stable, steady) = vote_rings(&frames);
        assert_eq!(stable.len(), 3);
        assert!(!steady);
        let (stable, steady) = vote_rings(&vec![vec![136.0, 94.0, 53.0, 25.0]; 10]);
        assert_eq!(stable.len(), 4);
        assert!(steady);
    }

    #[test]
    fn session_migration() {
        let mut s: Session = serde_json::from_str(r#"{"version":1,"layout_id":"3x3-locks","label_rotation":[-60.0,0.0],
            "axis":{"x":1.0,"y":2.0,"angle_deg":180.0,"rms":0.1,"tube_centre":[5.0,6.0]}}"#).unwrap();
        s.migrate();
        assert_eq!(s.label_rotation, [0.0, 0.0]);
        assert_eq!(s.axis.as_ref().unwrap().tube_centre, None);
        assert_eq!(s.version, 3);
        assert_eq!(s.scope.kind, ScopeKind::Newtonian);
    }

    #[test]
    fn exposure_guard() {
        let mut g = vec![10u8; 10_000];
        assert_eq!(judge_exposure(&g).0, Exposure::TooDark);
        for v in g.iter_mut().take(1500) {
            *v = 180;
        }
        assert_eq!(judge_exposure(&g).0, Exposure::Ok);
        for v in g.iter_mut().take(600) {
            *v = 255;
        }
        assert_eq!(judge_exposure(&g).0, Exposure::Saturated);
    }

    #[test]
    fn fractions_and_instructions() {
        assert_eq!(fraction(0.125), "1/8");
        assert_eq!(fraction(-0.1875), "3/16");
        assert_eq!(fraction(1.25), "1 1/4");
        // under 1/16 there is no number to turn by
        assert_eq!(fraction(0.03125), "less than 1/16");
        assert_eq!(fraction(0.0625), "1/16");
        assert_eq!(fraction(0.0), "0");
        assert_eq!(turn_short("B", 0.02), "Turn B just a touch, LESS THAN 1/16 turn, clockwise");
        assert_eq!(turn_text(Mirror::Secondary, "X", -0.02), "Turn X less than 1/16 turn counter-clockwise (seen from the FRONT of the tube)");
        assert_eq!(fraction(2.0), "2");
        assert_eq!(turn_short("C", -0.5), "Turn C 1/2 counter-clockwise");
        assert_eq!(turn_text(Mirror::Primary, "B", 0.125), "Turn B 1/8 turn clockwise (seen from the BACK of the tube)");
        assert_eq!(turn_text(Mirror::Secondary, "X", -0.25), "Turn X 1/4 turn counter-clockwise (seen from the FRONT of the tube)");
        let e = TurnEntry { when: String::new(), mirror: Mirror::Primary, screw: "A".into(), turns: 0.0625, purpose: "collimation".into(), before: None, after: None, expected: None, pass: 0 };
        assert_eq!(e.undo_hint(), "Turn A 1/16 turn counter-clockwise (seen from the BACK of the tube)");
    }

    #[test]
    fn steps_and_session_round_trip() {
        assert_eq!(Step::Welcome.prev(), Step::Welcome);
        assert_eq!(Step::KnobMap.next(), Step::SecTilt);
        assert!(Step::KnobMap.is_calibration() && !Step::SecTilt.is_calibration());
        assert_eq!(Step::ALL.len(), 12);
        assert_eq!(Step::SecPosition.next(), Step::PriTilt);
        let mut old: Session = serde_json::from_str(r#"{"version":2,"step":"SecPosition"}"#).unwrap();
        old.migrate();
        assert_eq!(old.step, Step::SecTilt);
        let mut s = Session { step: Step::PriTilt, layout_id: "3x3-locks".into(), ..Default::default() };
        s.knobs.primary = vec![Some(knob_response("A", (0.0, 0.0), (3.0, 0.0), 0.125)), None];
        let j = serde_json::to_string(&s).unwrap();
        let back: Session = serde_json::from_str(&j).unwrap();
        assert_eq!(back, s);
        // older or partial files still load
        let partial: Session = serde_json::from_str(r#"{"step":"Axis"}"#).unwrap();
        assert_eq!(partial.step, Step::Axis);
    }
}
