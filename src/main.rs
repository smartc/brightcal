#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod ascom;
mod camera;
mod guide;
mod help;
mod host;
mod guided;
mod guided_selftest;
mod layouts;
mod detect;
mod imgproc;
mod log;
mod logo;
mod overlay;
mod raster;
mod report;
mod rig;
mod settings;
mod sim;
mod sim_real;
mod source;
mod star;
mod star_engine;
mod star_flow;
mod star_sim;
mod star_ui;
mod theme;
mod twopos;
#[cfg(all(windows, feature = "uvc"))]
mod uvc;
mod widgets;

fn main() -> eframe::Result {
    let migrated = settings::migrate_from_ocal();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--list-cameras") {
        let (cams, status) = camera::list_all();
        for st in status {
            println!("{st}");
        }
        for c in cams {
            println!("  {}", c.label());
        }
        return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--probe-camera") {
        probe_camera(args.get(i + 1).map(|s| s.as_str()).unwrap_or(""));
        return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--grab") {
        log::init();
        grab(&args[i + 1..]);
        return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--detect") {
        detect_file(&args[i + 1..]);
        return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--guide") {
        let dir = std::path::PathBuf::from(args.get(i + 1).cloned().unwrap_or_else(|| "docs/guide".into()));
        if let Err(e) = guide::write(&dir) {
            println!("guide: {e}");
        }
        return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--sim-sheet") {
        sim_sheet(&args[i + 1..]);
        return Ok(());
    }
    if let Some(i) = args.iter().position(|a| a == "--write-icon") {
        let p = args.get(i + 1).cloned().unwrap_or_else(|| "BrightCAL.ico".into());
        match std::fs::write(&p, logo::ico(&[16, 24, 32, 48, 64, 256])) {
            Ok(()) => println!("wrote {p}"),
            Err(e) => println!("{e}"),
        }
        return Ok(());
    }
    if args.iter().any(|a| a == "--selftest-guided") {
        let report = args.iter().position(|a| a == "--report").and_then(|i| args.get(i + 1)).map(std::path::PathBuf::from);
        let realistic = args.iter().any(|a| a == "--realistic");
        let seed = args.iter().position(|a| a == "--seed").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(42u64);
        let rc = !args.iter().any(|a| a == "--newtonian");
        let ok = guided_selftest::run(report.as_deref(), realistic.then_some(seed), rc);
        std::process::exit(if ok { 0 } else { 1 });
    }
    if let Some(i) = args.iter().position(|a| a == "--selftest-star") {
        let seed = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(11);
        let r = star_flow::selftest(seed, args.get(i + 2).and_then(|v| v.parse().ok()).unwrap_or(0.0), args.iter().any(|a| a == "--secondary-first"), !args.iter().any(|a| a == "--one-side"), args.iter().any(|a| a == "--fine"), &mut |s| println!("{s}"));
        println!("{}", match &r { Ok(()) => "PASS".into(), Err(e) => format!("FAIL: {e}") });
        std::process::exit(if r.is_ok() { 0 } else { 1 });
    }
    if let Some(i) = args.iter().position(|a| a == "--probe-focuser") {
        let ok = probe_focuser(args.get(i + 1).map(String::as_str).unwrap_or(""), args.get(i + 2).and_then(|v| v.parse().ok()));
        std::process::exit(if ok { 0 } else { 1 });
    }
    if args.iter().any(|a| a == "--selftest2pos") {
        selftest_twopos();
        return Ok(());
    }
    if args.iter().any(|a| a == "--selftest") {
        selftest();
        return Ok(());
    }
    log::init();
    if let Some(m) = migrated {
        log::log(&format!("migrated from OCAL-rs: {m}"));
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(concat!("BrightCAL ", env!("CARGO_PKG_VERSION"), " — electronic collimator"))
            .with_inner_size([1400.0, 900.0])
            .with_min_inner_size([900.0, 600.0])
            .with_icon(std::sync::Arc::new(egui::IconData { rgba: logo::rgba(64, false), width: 64, height: 64 })),
        ..Default::default()
    };
    eframe::run_native("BrightCAL", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}

/// Headless check: render the simulator, run detection, print the result.
fn selftest() {
    use source::Source;
    let mut sim = sim::Simulator::new();
    let f = sim.read().unwrap().unwrap();
    let mut p = imgproc::Processor::default();
    let out = p.process(&f, &imgproc::ProcSettings::default());
    let s = detect::DetectSettings::default();
    let t = std::time::Instant::now();
    let h = out.h as f32;
    let circles = detect::detect_in(
        &out.gray,
        out.w,
        out.h,
        (0, 0, out.w, out.h),
        s.min_r_pct / 100.0 * h,
        s.max_r_pct / 100.0 * h,
        s.max_circles,
        s.sensitivity,
    );
    println!("detect: {:.1} ms", t.elapsed().as_secs_f32() * 1000.0);
    for c in &circles {
        println!("  x={:7.2} y={:7.2} r={:7.2} cov={:.2} rms={:.2}", c.x, c.y, c.r, c.coverage, c.rms);
    }
    let r = 0.12 * h;
    let (cx, cy) = (657.6f32, 469.3f32);
    let spot = detect::detect_in(
        &out.gray,
        out.w,
        out.h,
        ((cx - r) as usize, (cy - r) as usize, (cx + r) as usize, (cy + r) as usize),
        3.0,
        0.025 * h,
        1,
        s.sensitivity,
    );
    println!("spot: {:?}", spot.first());
    println!("expected: tube (665,462) r441.6 | sec (676.5,456.2) r297.6 | primary (657.6,469.3) r240 | shadow (668.4,486.1) r96 | cam (679.2,502.9) r43/31 | donut (657.6,469.3) r13.4");
    settings::write_png(std::path::Path::new("selftest.png"), out.w, out.h, &out.rgb).unwrap();
}

/// `--probe-focuser <ASCOM id> [steps]`: drive a real focuser the way the star
/// test does (with the simulated camera). Without steps it only reads. With
/// steps: that far and back, then a move past each end of travel, which must
/// be refused without any movement.
fn probe_focuser(id: &str, steps: Option<i32>) -> bool {
    use rig::{Kind, State, SIM};
    use star_engine::{Engine, Job, Learned};
    use std::time::{Duration, Instant};
    let world = std::sync::Arc::new(std::sync::Mutex::new(star_sim::World::new(1)));
    let choices = [(Kind::Camera, SIM.to_string(), "Simulator".to_string()), (Kind::Focuser, id.to_string(), id.to_string())];
    let mut e = Engine::start(&choices, Learned::default(), 1624.0, world, true, || {});
    e.live.store(false, std::sync::atomic::Ordering::Relaxed);
    let t = Instant::now();
    let read = |e: &Engine| match e.state(Kind::Focuser) {
        Some(State::Focuser { pos, max, moving, step_um }) => Some((pos, max, moving, step_um)),
        _ => None,
    };
    while read(&e).is_none() {
        if let Some(Err(x)) = e.device(Kind::Focuser).and_then(|d| d.status()) {
            println!("not connected: {x}");
            return false;
        }
        if t.elapsed() > Duration::from_secs(20) {
            println!("no answer from {id:?}");
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let (start, max, moving, um) = read(&e).unwrap();
    println!("connected in {:.1} s: position {start}, travel 0 to {max}, moving {moving}, step size {um:?} um", t.elapsed().as_secs_f32());
    let Some(n) = steps else { return true };
    let mut ok = true;
    // do one job; print the positions passed on the way
    let mut go = |by: i32, want: Option<i32>| {
        let from = read(&e).map(|s| s.0);
        println!("move by {by:+}");
        let (id, t) = (e.ask(Job::Step(by)), Instant::now());
        let (mut seen, mut ran) = (from, false);
        let r = loop {
            if let Some((p, _, m, _)) = read(&e) {
                ran |= m;
                if Some(p) != seen {
                    println!("  {:5.2} s  {p}{}", t.elapsed().as_secs_f32(), if m { "  moving" } else { "" });
                    seen = Some(p);
                }
            }
            if let Some(r) = e.answer(id) {
                break r;
            }
            std::thread::sleep(Duration::from_millis(30));
        };
        // the driver's own word, after a fresh look
        std::thread::sleep(Duration::from_millis(1200));
        let at = read(&e).map(|s| s.0);
        let good = match want {
            Some(w) => r.is_ok() && at.map(|a| (a - w).abs() <= 2).unwrap_or(false),
            None => r.is_err() && at == from && !ran,
        };
        println!("  {} after {:.1} s: {r:?}, now at {at:?}", if good { "OK" } else { "NOT AS EXPECTED" }, t.elapsed().as_secs_f32());
        ok &= good;
        r.is_ok() || want.is_none()
    };
    if go(n, Some(start + n)) {
        go(-n, Some(start));
    }
    go(max - start + 1000, None);
    go(-start - 1000, None);
    println!("{}", if ok { "PASS" } else { "FAIL" });
    ok
}

/// `--probe-camera <name part>`: open a camera through its backend, list its
/// controls, change the exposure and read frames. Prints numbers only; no
/// image is saved.
fn probe_camera(want: &str) {
    let (cams, _) = camera::list_all();
    let Some(cam) = cams.iter().find(|c| c.backend != camera::BackendKind::Simulator && c.name.to_lowercase().contains(&want.to_lowercase())) else {
        println!("no camera matching {want:?}; found: {:?}", cams.iter().map(|c| c.label()).collect::<Vec<_>>());
        return;
    };
    println!("opening {}", cam.label());
    let t = std::time::Instant::now();
    let mut src = match camera::open(cam) {
        Ok(x) => x,
        Err(e) => return println!("open failed: {e}"),
    };
    println!("opened in {:.0} ms, sensor {:?}", t.elapsed().as_secs_f32() * 1000.0, src.sensor());
    for c in src.controls() {
        println!("  {:<16} {:>10.3} .. {:<10.3} value {:<10.3} auto={} (auto-capable {})", c.key, c.min, c.max, c.value, c.auto, c.auto_capable);
    }
    let mean = |f: &source::Frame| f.data.iter().map(|&v| v as f64).sum::<f64>() / f.data.len().max(1) as f64;
    let grab = |src: &mut Box<dyn source::Source>, label: &str| {
        let t = std::time::Instant::now();
        let mut n = 0;
        let mut last = None;
        while n < 15 && t.elapsed().as_secs() < 10 {
            if let Ok(Some(f)) = src.read() {
                n += 1;
                last = Some(f);
            }
        }
        match last {
            Some(f) => println!("{label}: {n} frames {}x{}x{} in {:.1}s, mean level {:.1}", f.w, f.h, f.channels, t.elapsed().as_secs_f32(), mean(&f)),
            None => println!("{label}: no frames"),
        }
    };
    grab(&mut src, "as opened");
    if let Some(e) = src.controls().into_iter().find(|c| c.key == "exposure") {
        for ms in [e.min.max(1.0), (e.min * e.max).sqrt()] {
            let r = src.set_control("exposure", ms, false);
            let now = src.controls().into_iter().find(|c| c.key == "exposure").map(|c| (c.value, c.auto));
            println!("set exposure {ms:.3} ms manual -> {r:?}, now {now:?}");
            grab(&mut src, "  after");
        }
        let r = src.set_control("exposure", e.value, e.auto);
        println!("restored exposure {:.3} ms auto={} -> {r:?}", e.value, e.auto);
    }
}

/// `--detect file.png [min_r_pct max_r_pct sensitivity]`: run detection on a saved frame.
fn detect_file(a: &[String]) {
    use source::Source;
    let Some(path) = a.first() else {
        println!("usage: --detect file.png [min_r_pct max_r_pct sensitivity]");
        return;
    };
    let mut src = match source::ImageSource::open(std::path::Path::new(path)) {
        Ok(s) => s,
        Err(e) => {
            println!("{e}");
            return;
        }
    };
    let f = src.read().unwrap().unwrap();
    let out = imgproc::Processor::default().process(&f, &imgproc::ProcSettings::default());
    let mut s = detect::DetectSettings::default();
    if let Some(v) = a.get(1).and_then(|v| v.parse().ok()) { s.min_r_pct = v; }
    if let Some(v) = a.get(2).and_then(|v| v.parse().ok()) { s.max_r_pct = v; }
    if let Some(v) = a.get(3).and_then(|v| v.parse().ok()) { s.sensitivity = v; }
    let h = out.h as f32;
    let t = std::time::Instant::now();
    let circles = detect::detect_in(&out.gray, out.w, out.h, (0, 0, out.w, out.h),
        s.min_r_pct / 100.0 * h, s.max_r_pct / 100.0 * h, s.max_circles, s.sensitivity);
    println!("{} circles in {:.1} ms (min {}%, max {}%, sens {})", circles.len(), t.elapsed().as_secs_f32() * 1000.0, s.min_r_pct, s.max_r_pct, s.sensitivity);
    for c in &circles {
        println!("  x={:7.2} y={:7.2} r={:7.2} cov={:.2} rms={:.2}", c.x, c.y, c.r, c.coverage, c.rms);
    }
}

/// `--grab out.png [frames] [--sim]`: open the camera with the saved settings,
/// average a few frames, close it again, run detection and print a report
/// relative to the saved overlay centre. Writes out.png (annotated) and
/// out_raw.png. One-shot use avoids leaving the camera open between steps.
fn grab(a: &[String]) {
    use source::Source;
    let Some(out) = a.first().map(std::path::PathBuf::from) else {
        println!("usage: --grab out.png [frames] [--sim]");
        return;
    };
    let n: usize = a.get(1).and_then(|v| v.parse().ok()).unwrap_or(3).max(1);
    let s = settings::Settings::load();
    let mut src: Box<dyn Source> = if a.iter().any(|x| x == "--sim") {
        source::simulator()
    } else {
        // the last camera used
        let (cams, status) = camera::list_all();
        let pick = camera::preferred(&cams, &s.last_source).filter(|c| c.backend != camera::BackendKind::Simulator);
        let Some(cam) = pick else {
            return println!("ERROR: no camera found ({})", status.join("; "));
        };
        match camera::open(&cam) {
            Ok(c) => c,
            Err(e) => return println!("ERROR: open failed: {e}"),
        }
    };
    let name = src.name();
    if let Some(saved) = s.camera_controls.get(&name) {
        for (k, (v, auto)) in saved {
            let _ = src.set_control(k, *v, *auto);
        }
    }
    let exp = src.controls().iter().find(|c| c.key == "exposure").map(|c| c.value).unwrap_or(0.0);
    let gain = src.controls().iter().find(|c| c.key == "gain").map(|c| c.value).unwrap_or(0.0);
    println!("camera: {name}  exposure {exp} ms  gain {gain}  averaging {n} frames");
    // Discard the first frame (may predate the exposure change), then average n.
    let mut got: Vec<source::Frame> = Vec::new();
    let mut skipped = false;
    let mut last_ok = std::time::Instant::now();
    let mut level = 0;
    while got.len() < n {
        match src.read() {
            Ok(Some(f)) => {
                last_ok = std::time::Instant::now();
                if !skipped {
                    skipped = true;
                } else {
                    got.push(f);
                }
            }
            Ok(None) => {}
            Err(e) => println!("read error: {e}"),
        }
        if last_ok.elapsed() > src.stall_timeout() {
            level += 1;
            if level > 3 {
                return println!("ERROR: camera is not delivering frames (tried restarting {} times)", level - 1);
            }
            println!("no frames, restarting camera stream (attempt {level})");
            if let Err(e) = src.recover(level) {
                println!("restart failed: {e}");
            }
            last_ok = std::time::Instant::now();
        }
    }
    drop(src); // release the camera before the slow work
    let f0 = &got[0];
    let mut acc = vec![0u32; f0.data.len()];
    for f in &got {
        for (a, &v) in acc.iter_mut().zip(f.data.iter()) {
            *a += v as u32;
        }
    }
    let frame = source::Frame {
        data: acc.iter().map(|&v| (v / got.len() as u32) as u8).collect(),
        ..f0.clone()
    };
    let p = imgproc::Processor::default().process(&frame, &s.proc);
    let d = &s.detect;
    let h = p.h as f32;
    let circles = detect::detect_in(&p.gray, p.w, p.h, (0, 0, p.w, p.h),
        d.min_r_pct / 100.0 * h, d.max_r_pct / 100.0 * h, d.max_circles, d.sensitivity);
    let (cx, cy) = s.overlay.center.map(|c| (c[0], c[1])).unwrap_or((p.w as f32 / 2.0, p.h as f32 / 2.0));
    let peak = p.gray.iter().copied().max().unwrap_or(0);
    let sat = p.gray.iter().filter(|&&v| v >= 250).count() as f32 / p.gray.len() as f32 * 100.0;
    println!("frame {}x{}  peak {peak}  saturated {sat:.1}%", p.w, p.h);
    println!("overlay centre ({cx:.1}, {cy:.1})   dx>0 = right, dy>0 = down");
    println!("  #   radius      x       y      dx      dy   offset  cov");
    for (i, c) in circles.iter().enumerate() {
        let (dx, dy) = (c.x - cx, c.y - cy);
        println!("  {:<2} {:7.1} {:7.1} {:7.1} {:+7.1} {:+7.1} {:7.1}  {:.2}", i + 1, c.r, c.x, c.y, dx, dy, (dx * dx + dy * dy).sqrt(), c.coverage);
    }
    // annotated image
    let mut rgb = p.rgb.clone();
    let st = overlay::OverlayState { w: p.w, h: p.h, center: (cx, cy), detected: &circles, spot: None, user: &[], draft: None, marks: &[] };
    {
        let mut pen = overlay::ImagePen { img: raster::RgbImage { w: p.w, h: p.h, px: &mut rgb }, scale: 1.5 };
        overlay::draw(&mut pen, &s.overlay, &st);
    }
    let raw = out.with_file_name(format!("{}_raw.png", out.file_stem().unwrap_or_default().to_string_lossy()));
    let r = settings::write_png(&out, p.w, p.h, &rgb).and_then(|_| settings::write_png(&raw, p.w, p.h, &p.raw_rgb));
    match r {
        Ok(()) => println!("saved {} and {}", out.display(), raw.display()),
        Err(e) => println!("save failed: {e}"),
    }
}

/// Simulator check of the two-position axis tool: render at camera rotation 0
/// and 180 degrees, detect, fit, compare with the simulator's known geometry.
fn selftest_twopos() {
    use source::Source;
    let shot = |rot: f64| {
        let mut sim = sim::Simulator::new();
        sim.set_control("rot", rot, false).unwrap();
        let f = sim.read().unwrap().unwrap();
        let p = imgproc::Processor::default().process(&f, &imgproc::ProcSettings::default());
        let s = detect::DetectSettings::default();
        let h = p.h as f32;
        let c = detect::detect_in(&p.gray, p.w, p.h, (0, 0, p.w, p.h), s.min_r_pct / 100.0 * h, s.max_r_pct / 100.0 * h, s.max_circles, s.sensitivity);
        twopos::average(&[c])
    };
    let (a, b) = (shot(0.0), shot(180.0));
    let sol = twopos::solve(&a, &b).expect("no solution");
    println!("axis ({:.2}, {:.2})  expected (665.00, 462.00)", sol.axis.0, sol.axis.1);
    println!("rotation {:.1} deg, fit rms {:.2} px", sol.angle_deg, sol.rms);
    println!("  ring r   off-axis A  off-axis B  residual  used");
    for r in &sol.rings {
        println!("  {:6.1}   {:9.2}   {:9.2}   {:7.2}   {}", r.r, r.dist_a, r.dist_b, r.residual, r.used);
    }
    println!("expected off-axis: tube 0.0 | secondary 12.9 | primary refl 10.4 | shadow 24.3 | cam refl 43.3 | donut 10.4");
}

/// `--sim-sheet out_dir [real.png]`: comparison sheets for the docs. Writes
/// variations.png (four realistic random starts), plain_vs_realistic.png and,
/// given a real frame, compare.png (real crop | realistic simulator crop).
/// The real frame is only placed beside the simulator for comparison.
fn sim_sheet(a: &[String]) {
    use source::Source;
    let dir = std::path::PathBuf::from(a.first().cloned().unwrap_or_else(|| ".".into()));
    let _ = std::fs::create_dir_all(&dir);
    let side = 460usize;
    // crop a square around the brightest region's centroid
    let crop = |f: &source::Frame, cx: f32, cy: f32| -> report::Img {
        let rgb = if f.channels == 3 { f.data.clone() } else { f.data.iter().flat_map(|&v| [v, v, v]).collect() };
        report::Img { w: f.w, h: f.h, rgb }.crop_scale(cx, cy, side as f32 / 2.0, side)
    };
    let real_frame = |seed: u64| -> (source::Frame, (f32, f32)) {
        let mut sim = sim::Simulator::new();
        sim.set_control("seed", seed as f64, false).unwrap();
        sim.set_control("realistic", 1.0, false).unwrap();
        sim.set_control("exposure", 20.0, false).unwrap();
        let f = sim.read().unwrap().unwrap();
        let c = sim.controls();
        let g = |k: &str| c.iter().find(|s| s.key == k).map(|s| s.value as f32).unwrap_or(0.0);
        (f, (sim_real::W as f32 / 2.0 + g("cam_x"), sim_real::H as f32 / 2.0 + g("cam_y")))
    };
    let tile = |imgs: &[report::Img], cols: usize| -> report::Img {
        let rows = imgs.len().div_ceil(cols);
        let gap = 8;
        let (w, h) = (cols * side + (cols + 1) * gap, rows * side + (rows + 1) * gap);
        let mut rgb = vec![40u8; w * h * 3];
        for (k, im) in imgs.iter().enumerate() {
            let (ox, oy) = (gap + (k % cols) * (side + gap), gap + (k / cols) * (side + gap));
            for y in 0..im.h.min(side) {
                for x in 0..im.w.min(side) {
                    let s = (y * im.w + x) * 3;
                    let d = ((oy + y) * w + ox + x) * 3;
                    rgb[d..d + 3].copy_from_slice(&im.rgb[s..s + 3]);
                }
            }
        }
        report::Img { w, h, rgb }
    };
    let save = |name: &str, im: &report::Img| {
        let p = dir.join(name);
        match settings::write_png(&p, im.w, im.h, &im.rgb) {
            Ok(()) => println!("wrote {}", p.display()),
            Err(e) => println!("{e}"),
        }
    };
    let vars: Vec<report::Img> = [3u64, 11, 27, 42].iter().map(|&s| { let (f, c) = real_frame(s); crop(&f, c.0, c.1) }).collect();
    save("variations.png", &tile(&vars, 2));
    let mut plain = sim::Simulator::new();
    let pf = plain.read().unwrap().unwrap();
    let pc = plain.controls();
    let g = |k: &str| pc.iter().find(|s| s.key == k).map(|s| s.value as f32).unwrap_or(0.0);
    let p_img = {
        let rgb = pf.data.clone();
        report::Img { w: pf.w, h: pf.h, rgb }.crop_scale(640.0 + g("cam_x"), 480.0 + g("cam_y"), 470.0, side)
    };
    save("plain_vs_realistic.png", &tile(&[p_img, vars[3].clone()], 2));
    if let Some(real) = a.get(1) {
        match source::ImageSource::open(std::path::Path::new(real)) {
            Ok(mut src) => {
                let f = src.read().unwrap().unwrap();
                // centroid of the bright pixels = the scope
                let (mut sx, mut sy, mut n) = (0f64, 0f64, 0f64);
                for y in 0..f.h {
                    for x in 0..f.w {
                        let i = (y * f.w + x) * f.channels;
                        if f.data[i] > 120 {
                            sx += x as f64;
                            sy += y as f64;
                            n += 1.0;
                        }
                    }
                }
                let (cx, cy) = if n > 0.0 { ((sx / n) as f32, (sy / n) as f32) } else { (f.w as f32 / 2.0, f.h as f32 / 2.0) };
                let (sf, sc) = real_frame(42);
                save("compare.png", &tile(&[crop(&f, cx, cy), crop(&sf, sc.0, sc.1)], 2));
            }
            Err(e) => println!("{e}"),
        }
    }
}
