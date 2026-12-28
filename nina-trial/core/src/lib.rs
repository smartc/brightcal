//! The bridge between NINA (C#) and BrightCAL's own measuring code, which is
//! the very file the app uses, not a copy.
#![allow(dead_code)]

#[path = "../../../src/star.rs"]
pub mod star;
#[path = "../../../src/star_sim.rs"]
pub mod star_sim;
pub mod guided {
    pub type V2 = (f32, f32);
}
pub mod layouts {
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Mirror {
        Primary,
        Secondary,
    }
}

use star::{Raw, Stack};
use std::time::Instant;

#[derive(Default)]
pub struct Ctx {
    stack: Stack,
    picture: Vec<u8>,
    side: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Reading {
    /// Star in this frame's pixels.
    pub x: f32,
    pub y: f32,
    pub r: f32,
    /// Shadow offset of the averaged picture, percent of the star's radius.
    pub off_x: f32,
    pub off_y: f32,
    pub off: f32,
    pub frames: u32,
    /// Sides of the averaged picture (px).
    pub side: u32,
    pub clipped: u32,
    /// 0 no star, 1 a star but no clean ring, 2 a ring.
    pub state: u32,
}

#[no_mangle]
pub extern "C" fn bc_new() -> *mut Ctx {
    Box::into_raw(Box::default())
}

/// # Safety
/// `c` comes from `bc_new` and is not used again.
#[no_mangle]
pub unsafe extern "C" fn bc_free(c: *mut Ctx) {
    if !c.is_null() {
        drop(Box::from_raw(c));
    }
}

/// Measure one frame and add it to the average of the last `keep`. Returns 0,
/// or -1 if the input makes no sense or the code failed.
///
/// # Safety
/// `data` holds w*h values; `c` and `out` are valid.
#[no_mangle]
pub unsafe extern "C" fn bc_frame(c: *mut Ctx, data: *const u16, w: u32, h: u32, max: u16, expect_r: f32, keep: u32, out: *mut Reading) -> i32 {
    if c.is_null() || data.is_null() || out.is_null() || w < 32 || h < 32 {
        return -1;
    }
    let (w, h) = (w as usize, h as usize);
    let data = std::slice::from_raw_parts(data, w * h).to_vec();
    let c = &mut *c;
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| frame(c, data, w, h, max, expect_r, keep))) {
        Ok(r) => {
            *out = r;
            0
        }
        Err(_) => -1,
    }
}

pub fn frame(c: &mut Ctx, data: Vec<u16>, w: usize, h: usize, max: u16, expect_r: f32, keep: u32) -> Reading {
    let raw = Raw { w, h, x0: 0, y0: 0, full_w: w, full_h: h, bin: 1, max, data, t0: Instant::now() };
    let Some(b) = star::find_stars(&raw, expect_r.max(2.0), 4).into_iter().next().map(|b| star::tighten(&raw, b)) else {
        return Reading::default();
    };
    let one = star::measure(&raw, b.x, b.y, b.r);
    let (x, y, r) = one.map(|d| (d.x, d.y, d.r)).unwrap_or((b.x, b.y, b.r));
    c.stack.add(&raw, x, y, r, keep);
    let mean = c.stack.measure(&raw, r);
    let pic = c.stack.picture(&raw);
    let (side, _, rgb) = star::stretch(&pic, 0, 0, pic.w, pic.h, 1);
    c.picture = rgb.into_iter().step_by(3).collect();
    c.side = side as u32;
    let mut o = Reading { x, y, r, frames: c.stack.frames, side: c.side, state: 1, ..Default::default() };
    if let Some(d) = mean {
        let p = d.offset_pct();
        (o.off_x, o.off_y, o.off) = (p.0, p.1, star::mag(p));
        (o.clipped, o.state) = (d.clipped as u32, 2);
    }
    o
}

/// The averaged picture, 8-bit grey. Returns its side, or 0 if it won't fit.
///
/// # Safety
/// `buf` holds `cap` bytes; `c` is valid.
#[no_mangle]
pub unsafe extern "C" fn bc_picture(c: *const Ctx, buf: *mut u8, cap: u32) -> u32 {
    if c.is_null() || buf.is_null() || (*c).picture.len() > cap as usize {
        return 0;
    }
    std::ptr::copy_nonoverlapping((&(*c).picture).as_ptr(), buf, (&(*c).picture).len());
    (*c).side
}
