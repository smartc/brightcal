//! The simulated telescope for NINA's side: the plugin can show it to NINA as
//! a camera, focuser, filter wheel, rotator and mount. A star test on those
//! goes through all of NINA's own code, as with real equipment.

use crate::host::{world, PixelSink};
use std::ffi::c_void;

/// Read a value: 0 focuser, 1 filter, 2 angle, 3 RA, 4 dec, 5 width, 6 height,
/// 7 gain, 8 tracking, 9 primary off, 10 secondary off, 11 coma %.
#[no_mangle]
pub extern "C" fn bc_sim_get(what: i32) -> f64 {
    let w = world();
    let w = w.lock().unwrap_or_else(|e| e.into_inner());
    match what {
        0 => w.focuser as f64,
        1 => w.filter as f64,
        2 => w.angle,
        3 => w.ra,
        4 => w.dec,
        5 => w.w as f64,
        6 => w.h as f64,
        7 => w.gain as f64,
        8 => w.tracking as u8 as f64,
        9 => w.primary.0.hypot(w.primary.1) as f64,
        10 => w.secondary.0.hypot(w.secondary.1) as f64,
        11 => w.coma_pct() as f64,
        _ => 0.0,
    }
}

/// Set a value (numbers as above). The mount is a little off after a slew of
/// more than a degree, like a real one.
#[no_mangle]
pub extern "C" fn bc_sim_set(what: i32, a: f64, b: f64) {
    let w = world();
    let mut w = w.lock().unwrap_or_else(|e| e.into_inner());
    match what {
        0 => {
            let d = a as i32 - w.focuser;
            w.move_focuser(d);
        }
        1 => w.filter = a as usize,
        3 => {
            let far = (b - w.dec).abs() > 1.0 || (a - w.ra).abs() > 0.1;
            (w.ra, w.dec) = (a, if far { b + 40.0 / 3600.0 } else { b });
        }
        7 => w.gain = (a as i32).clamp(0, 300),
        8 => w.tracking = a != 0.0,
        _ => {}
    }
}

/// Take a picture; width 0 = all of it.
///
/// # Safety
/// `sink` takes `ctx`.
#[no_mangle]
pub unsafe extern "C" fn bc_sim_shoot(x: i32, y: i32, w: i32, h: i32, exp: f64, sink: PixelSink, ctx: *mut c_void) {
    let roi = (w > 0).then_some((x.max(0) as usize, y.max(0) as usize, w as usize, h as usize));
    let r = world().lock().unwrap_or_else(|e| e.into_inner()).shoot(roi, 1, exp);
    sink(ctx, r.data.as_ptr(), r.w as u32, r.h as u32, r.max as u32);
}
