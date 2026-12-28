//! The whole star test without NINA: a stand-in for the plugin that hands
//! over the simulated telescope through the same functions. Presses the main
//! buttons by itself and saves each new screen as a picture.
//!   cargo run --profile quick --example whole -- <folder> [width] [height]
use brightcal_nina::{host, simulated::*, *};
use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, AtomicI64, Ordering::Relaxed};
use std::time::{Duration, Instant};

static GOAL: AtomicI32 = AtomicI32::new(i32::MIN);
static BUSY_TILL: AtomicI64 = AtomicI64::new(0);

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}
unsafe extern "C" fn state(k: i32, n: *mut f64, say: host::TextSink, ctx: *mut c_void) -> i32 {
    let n = std::slice::from_raw_parts_mut(n, 16);
    let moving = now() < BUSY_TILL.load(Relaxed);
    if !moving && GOAL.load(Relaxed) != i32::MIN {
        bc_sim_set(0, GOAL.swap(i32::MIN, Relaxed) as f64, 0.0);
    }
    let v: Vec<f64> = match k {
        0 => vec![bc_sim_get(5), bc_sim_get(6), 7.52, 0.001, 60.0, 0.0, 300.0, bc_sim_get(7), 0.0, 16.0, 1.0],
        1 => vec![bc_sim_get(0), 60000.0, moving as u8 as f64, 0.0],
        2 => vec![bc_sim_get(1)],
        3 => vec![bc_sim_get(2), 0.0],
        _ => vec![bc_sim_get(3), bc_sim_get(4), 0.0, bc_sim_get(8), 0.0, 1.0, 2.2, 50.4, 0.0],
    };
    n[..v.len()].copy_from_slice(&v);
    let t = if k == 2 { "BrightCAL simulator\nL\nR\nG\nB\nHa" } else { "BrightCAL simulator" };
    say(ctx, t.as_ptr(), t.len());
    1
}
unsafe extern "C" fn run(_: i32, cmd: i32, a: f64, b: f64, _: host::TextSink, _: *mut c_void) -> i32 {
    match cmd {
        1 => {
            BUSY_TILL.store(now() + 100, Relaxed);
            GOAL.store(a as i32, Relaxed);
        }
        2 => bc_sim_set(1, a, 0.0),
        3 | 4 => bc_sim_set(3, a, b),
        5 => bc_sim_set(8, 1.0, 0.0),
        _ => {}
    }
    1
}
unsafe extern "C" fn shoot(x: i32, y: i32, w: i32, h: i32, exp: f64, _: i32, _: *const u8, px: host::PixelSink, _: host::TextSink, ctx: *mut c_void) -> i32 {
    bc_sim_shoot(x, y, w, h, exp, px, ctx);
    1
}

/// Presses "Use this equipment", then "Next: find a star" with the mouse, all in one go and with pauses.
unsafe fn mouse() -> bool {
    let table = host::Table { state, run, shoot };
    let mut all = true;
    for slow in [false, true] {
        let s = bc_open(&table, 1624.0);
        let mut f = std::mem::zeroed::<Frame>();
        let fp = &mut f as *mut Frame;
        let draw = |n: usize| {
            for _ in 0..n {
                bc_draw(s, 700, 560, 1.0, fp);
                std::thread::sleep(Duration::from_millis(30));
            }
        };
        draw(20);
        for k in [0, 1, 2, -1, 0, 1, 2] {
            if k < 0 {
                draw(40);
                continue;
            }
            bc_event(s, k, 526.0, 383.0, 0, std::ptr::null(), 0);
            if slow {
                draw(3);
            }
        }
        draw(20);
        let mut b = [0u8; 200];
        let k = bc_text(s, 1, b.as_mut_ptr(), 200);
        let label = String::from_utf8_lossy(&b[..k]).into_owned();
        println!("click, slow {slow}: {label}");
        if let Some(to) = std::env::args().nth(2) {
            let px = std::slice::from_raw_parts(f.px, 700 * 560 * 4);
            let rgb: Vec<u8> = px.chunks_exact(4).flat_map(|c| [c[2], c[1], c[0]]).collect();
            settings::write_png(std::path::Path::new(&to), 700, 560, &rgb).unwrap();
        }
        all &= label.starts_with("StarFind");
        bc_close(s);
    }
    println!("{}", if all { "PASS" } else { "FAIL" });
    all
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(a.get(1).expect("folder"));
    std::fs::create_dir_all(&dir).unwrap();
    let n = |i: usize, d: u32| a.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    let (w, h) = (n(2, 1100), n(3, 780));
    // "click" as the folder: only checks that the mouse works
    let click = a[1] == "click";
    if click {
        std::fs::remove_dir(&dir).ok();
        std::process::exit(!unsafe { mouse() } as i32);
    }
    std::env::set_var("BRIGHTCAL_STAR_AUTO", "1");
    std::env::set_var("BRIGHTCAL_REPORT_OUT", dir.join("report.pdf"));
    if std::env::var("BRIGHTCAL_SIM_SEED").is_err() {
        std::env::set_var("BRIGHTCAL_SIM_SEED", "11");
    }
    let table = host::Table { state, run, shoot };
    let t0 = Instant::now();
    let (mut last, mut count, mut times) = (String::new(), 0, Vec::new());
    unsafe {
        let s = bc_open(&table, 1624.0);
        assert!(!s.is_null());
        // BRIGHTCAL_THEME=background,text,button,its text,selected,border
        if let Ok(t) = std::env::var("BRIGHTCAL_THEME") {
            let c: Vec<u32> = t.split(',').map(|v| u32::from_str_radix(v, 16).unwrap()).collect();
            assert_eq!(c.len(), 6);
            bc_theme(s, c.as_ptr());
        }
        while t0.elapsed() < Duration::from_secs(400) && !dir.join("report.pdf").exists() {
            let mut f = std::mem::zeroed::<Frame>();
            let t = Instant::now();
            assert_eq!(bc_draw(s, w, h, 1.0, &mut f), 1, "drawing failed");
            times.push(t.elapsed().as_secs_f32() * 1000.0);
            let mut b = [0u8; 200];
            let k = bc_text(s, 1, b.as_mut_ptr(), 200);
            let label = String::from_utf8_lossy(&b[..k]).into_owned();
            // the second picture of a screen: things have settled
            if label != last {
                count = 0;
                last = label.clone();
                println!("{:6.1} s  {label}", t0.elapsed().as_secs_f32());
            }
            count += 1;
            if count == 6 {
                let px = std::slice::from_raw_parts(f.px, (w * h * 4) as usize);
                let rgb: Vec<u8> = px.chunks_exact(4).flat_map(|c| [c[2], c[1], c[0]]).collect();
                settings::write_png(&dir.join(format!("{label}.png")), w as usize, h as usize, &rgb).unwrap();
            }
            std::thread::sleep(Duration::from_millis(60));
        }
        bc_close(s);
    }
    times.sort_by(f32::total_cmp);
    println!("drawing: median {:.1} ms, slowest {:.1} ms", times[times.len() / 2], times[times.len() - 1]);
    println!("left over: primary {:.2}, secondary {:.2}, coma {:.1} %", bc_sim_get(9), bc_sim_get(10), bc_sim_get(11));
    let ok = dir.join("report.pdf").exists() && bc_sim_get(11) < 5.0;
    println!("{}", if ok { "PASS" } else { "FAIL" });
    std::process::exit(!ok as i32);
}
