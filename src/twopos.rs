//! Two-position axis calibration.
//!
//! Rotating the camera assembly in the focuser rotates the whole image about
//! one point: the image of the rotation (focuser) axis. Averaging a feature's
//! two positions therefore ALWAYS gives that point, whatever the collimation,
//! so it says nothing about the mirrors. What the rotation does give is the
//! axis. Collimation is then each feature's distance from the axis in a single
//! frame, which must be the same in both positions if the rotation was clean.
//!
//! This module fits the rotation (angle + centre) to the rings recorded in
//! positions A and B, rejects rings that do not follow it (near rings shifted
//! by parallax when the lens is off the rotation axis), and reports each
//! ring's distance from the axis in both positions.

use crate::detect::Circle;

#[derive(Clone, Copy, Debug)]
pub struct Feature {
    pub r: f32,
    pub x: f32,
    pub y: f32,
    pub n: u32,
}

/// Average several detection results into stable features (matched by radius
/// and centre). Features seen in fewer than half the samples are dropped.
pub fn average(samples: &[Vec<Circle>]) -> Vec<Feature> {
    let mut feats: Vec<Feature> = Vec::new();
    for s in samples {
        for c in s {
            match feats.iter_mut().find(|f| {
                (f.r - c.r).abs() < 0.08 * f.r + 2.0 && ((f.x - c.x).powi(2) + (f.y - c.y).powi(2)).sqrt() < 0.25 * f.r + 4.0
            }) {
                Some(f) => {
                    let n = f.n as f32;
                    f.r = (f.r * n + c.r) / (n + 1.0);
                    f.x = (f.x * n + c.x) / (n + 1.0);
                    f.y = (f.y * n + c.y) / (n + 1.0);
                    f.n += 1;
                }
                None => feats.push(Feature { r: c.r, x: c.x, y: c.y, n: 1 }),
            }
        }
    }
    let need = (samples.len() as u32).div_ceil(2).max(1);
    feats.retain(|f| f.n >= need);
    feats.sort_by(|a, b| b.r.partial_cmp(&a.r).unwrap());
    feats
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct Ring {
    pub r: f32,
    pub a: (f32, f32),
    pub b: (f32, f32),
    /// Distance from the axis in position A and in position B.
    pub dist_a: f32,
    pub dist_b: f32,
    /// How far B is from where the fitted rotation puts A (px).
    pub residual: f32,
    /// Used in the fit (follows the rotation).
    pub used: bool,
}

#[derive(Clone, Debug)]
pub struct Solution {
    pub axis: (f32, f32),
    pub angle_deg: f32,
    pub rms: f32,
    pub rings: Vec<Ring>,
}

/// Rigid 2-D fit B ≈ R(θ)·A + t over the given point pairs.
fn fit(pairs: &[((f32, f32), (f32, f32))]) -> Option<(f32, (f32, f32))> {
    let n = pairs.len() as f64;
    if n < 1.0 {
        return None;
    }
    let (mut ax, mut ay, mut bx, mut by) = (0f64, 0f64, 0f64, 0f64);
    for (a, b) in pairs {
        ax += a.0 as f64;
        ay += a.1 as f64;
        bx += b.0 as f64;
        by += b.1 as f64;
    }
    let (ax, ay, bx, by) = (ax / n, ay / n, bx / n, by / n);
    let (mut sc, mut ss) = (0f64, 0f64);
    for (a, b) in pairs {
        let (pax, pay) = (a.0 as f64 - ax, a.1 as f64 - ay);
        let (pbx, pby) = (b.0 as f64 - bx, b.1 as f64 - by);
        sc += pax * pbx + pay * pby;
        ss += pax * pby - pay * pbx;
    }
    // With a single pair (or concentric rings) the angle is undetermined:
    // assume the intended half turn.
    let theta = if sc.abs() + ss.abs() < 1e-6 { std::f64::consts::PI } else { ss.atan2(sc) };
    let (c, s) = (theta.cos(), theta.sin());
    let tx = bx - (c * ax - s * ay);
    let ty = by - (s * ax + c * ay);
    Some((theta as f32, (tx as f32, ty as f32)))
}

fn rot(theta: f32, t: (f32, f32), p: (f32, f32)) -> (f32, f32) {
    let (c, s) = (theta.cos(), theta.sin());
    (c * p.0 - s * p.1 + t.0, s * p.0 + c * p.1 + t.1)
}

/// Fit the rotation between positions A and B and locate the axis.
pub fn solve(a: &[Feature], b: &[Feature]) -> Option<Solution> {
    // pair rings by radius
    let mut pairs: Vec<(f32, (f32, f32), (f32, f32))> = Vec::new();
    let mut used_b = vec![false; b.len()];
    for fa in a {
        let best = b
            .iter()
            .enumerate()
            .filter(|(i, fb)| !used_b[*i] && (fb.r - fa.r).abs() < 0.08 * fa.r + 2.0)
            .min_by(|x, y| (x.1.r - fa.r).abs().partial_cmp(&(y.1.r - fa.r).abs()).unwrap());
        if let Some((i, fb)) = best {
            used_b[i] = true;
            pairs.push(((fa.r + fb.r) / 2.0, (fa.x, fa.y), (fb.x, fb.y)));
        }
    }
    if pairs.is_empty() {
        return None;
    }
    // Robust fit: every pair of rings (and every single ring, assuming a half
    // turn) proposes a rotation; keep the one most rings agree with, then
    // refine on those. A near ring that ignores the rotation (parallax) or a
    // mis-detection cannot drag the axis.
    let pts: Vec<((f32, f32), (f32, f32))> = pairs.iter().map(|p| (p.1, p.2)).collect();
    let residuals = |m: (f32, (f32, f32))| -> Vec<f32> {
        pts.iter()
            .map(|(a, b)| {
                let q = rot(m.0, m.1, *a);
                ((q.0 - b.0).powi(2) + (q.1 - b.1).powi(2)).sqrt()
            })
            .collect()
    };
    const INLIER: f32 = 2.5;
    let mut best: Option<(usize, f32, (f32, (f32, (f32, f32))))> = None;
    let mut consider = |m: (f32, (f32, f32))| {
        let res = residuals(m);
        let inl = res.iter().filter(|&&r| r < INLIER).count();
        let cost: f32 = res.iter().map(|r| r.min(INLIER)).sum();
        if best.map(|(n, c, _)| inl > n || (inl == n && cost < c)).unwrap_or(true) {
            best = Some((inl, cost, (0.0, m)));
        }
    };
    for i in 0..pts.len() {
        if let Some(m) = fit(&[pts[i]]) {
            consider(m);
        }
        for j in i + 1..pts.len() {
            if let Some(m) = fit(&[pts[i], pts[j]]) {
                consider(m);
            }
        }
    }
    let (_, _, (_, initial)) = best?;
    let init_res = residuals(initial);
    let use_: Vec<bool> = init_res.iter().map(|&r| r < INLIER).collect();
    let sel: Vec<_> = pts.iter().zip(&use_).filter(|(_, u)| **u).map(|(p, _)| *p).collect();
    let model = if sel.is_empty() { initial } else { fit(&sel)? };
    let (theta, t) = model;
    // axis: fixed point of the rotation, (I - R) P = t
    let (c, s) = (theta.cos(), theta.sin());
    let (m00, m01, m10, m11) = (1.0 - c, s, -s, 1.0 - c);
    let det = m00 * m11 - m01 * m10;
    if det.abs() < 1e-3 {
        return None; // no real rotation happened
    }
    let px = (t.0 * m11 - m01 * t.1) / det;
    let py = (m00 * t.1 - m10 * t.0) / det;
    let mut rings = Vec::new();
    let mut ss = 0.0;
    let mut nu = 0;
    for (p, u) in pairs.iter().zip(&use_) {
        let q = rot(theta, t, p.1);
        let residual = ((q.0 - p.2 .0).powi(2) + (q.1 - p.2 .1).powi(2)).sqrt();
        if *u {
            ss += residual * residual;
            nu += 1;
        }
        rings.push(Ring {
            r: p.0,
            a: p.1,
            b: p.2,
            dist_a: ((p.1 .0 - px).powi(2) + (p.1 .1 - py).powi(2)).sqrt(),
            dist_b: ((p.2 .0 - px).powi(2) + (p.2 .1 - py).powi(2)).sqrt(),
            residual,
            used: *u,
        });
    }
    let mut ang = theta.to_degrees();
    if ang < 0.0 {
        ang += 360.0;
    }
    Some(Solution { axis: (px, py), angle_deg: ang, rms: (ss / nu.max(1) as f32).sqrt(), rings })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(r: f32, x: f32, y: f32) -> Feature {
        Feature { r, x, y, n: 1 }
    }

    #[test]
    fn half_turn_recovers_axis_and_decentration() {
        let p = (500.0, 400.0);
        // rings at known offsets from the axis
        let offs = [(100.0, (0.0, 0.0)), (60.0, (5.0, -3.0)), (25.0, (9.0, 4.0))];
        let a: Vec<_> = offs.iter().map(|(r, o)| f(*r, p.0 + o.0, p.1 + o.1)).collect();
        let b: Vec<_> = offs.iter().map(|(r, o)| f(*r, p.0 - o.0, p.1 - o.1)).collect();
        let s = solve(&a, &b).unwrap();
        assert!((s.axis.0 - p.0).abs() < 1e-2 && (s.axis.1 - p.1).abs() < 1e-2, "{:?}", s.axis);
        assert!((s.angle_deg - 180.0).abs() < 0.1);
        let r25 = s.rings.iter().find(|r| r.r == 25.0).unwrap();
        assert!((r25.dist_a - (81.0f32 + 16.0).sqrt()).abs() < 1e-2);
        assert!((r25.dist_a - r25.dist_b).abs() < 1e-2);
    }

    #[test]
    fn parallax_ring_is_rejected() {
        let p = (500.0, 400.0);
        let offs = [(60.0, (5.0, -3.0)), (40.0, (-4.0, 6.0)), (25.0, (9.0, 4.0))];
        let mut a: Vec<_> = offs.iter().map(|(r, o)| f(*r, p.0 + o.0, p.1 + o.1)).collect();
        let mut b: Vec<_> = offs.iter().map(|(r, o)| f(*r, p.0 - o.0, p.1 - o.1)).collect();
        // near ring that stays put in the image (lens offset parallax)
        a.insert(0, f(140.0, 520.0, 410.0));
        b.insert(0, f(140.0, 520.0, 410.0));
        let s = solve(&a, &b).unwrap();
        assert!((s.axis.0 - p.0).abs() < 0.5 && (s.axis.1 - p.1).abs() < 0.5, "{:?}", s.axis);
        assert!(!s.rings.iter().find(|r| r.r == 140.0).unwrap().used);
    }

    #[test]
    fn not_quite_half_turn() {
        let p = (300.0, 200.0);
        let th = 170f32.to_radians();
        let offs = [(90.0, (2.0, 1.0)), (50.0, (-6.0, 3.0)), (20.0, (8.0, -5.0))];
        let a: Vec<_> = offs.iter().map(|(r, o)| f(*r, p.0 + o.0, p.1 + o.1)).collect();
        let b: Vec<_> = offs
            .iter()
            .map(|(r, o)| f(*r, p.0 + th.cos() * o.0 - th.sin() * o.1, p.1 + th.sin() * o.0 + th.cos() * o.1))
            .collect();
        let s = solve(&a, &b).unwrap();
        assert!((s.axis.0 - p.0).abs() < 0.05 && (s.axis.1 - p.1).abs() < 0.05, "{:?}", s.axis);
        assert!((s.angle_deg - 170.0).abs() < 0.1);
    }

    /// Real readings from 2026-12-19 (ASI290, 2.5 mm lens, camera turned in its holder).
    #[test]
    fn real_session_readings() {
        let a = vec![f(142.3, 1120.6, 511.5), f(104.3, 1121.3, 513.4), f(58.7, 1115.5, 512.8), f(29.2, 1113.5, 514.2), f(11.3, 1111.0, 515.0)];
        let b = vec![f(142.2, 1132.5, 533.9), f(104.4, 1131.4, 530.9), f(58.7, 1137.2, 531.1), f(29.1, 1139.3, 529.7), f(11.3, 1141.6, 528.5)];
        let s = solve(&a, &b).unwrap();
        println!("axis {:?} angle {:.1} rms {:.2}", s.axis, s.angle_deg, s.rms);
        for r in &s.rings {
            println!("r {:6.1}  A {:5.1}  B {:5.1}  res {:4.1}  used {}", r.r, r.dist_a, r.dist_b, r.residual, r.used);
        }
        assert!((s.angle_deg - 180.0).abs() < 20.0);
    }
}
