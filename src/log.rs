//! Minimal append-only log file next to the settings (BrightCAL.log).

use std::io::Write;
use std::sync::Mutex;
use std::time::Instant;

static LOG: Mutex<Option<(std::fs::File, Instant)>> = Mutex::new(None);

pub fn init() {
    let path = crate::settings::config_path().with_file_name("BrightCAL.log");
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    // keep the log small: start fresh if it has grown past 1 MB
    let append = std::fs::metadata(&path).map(|m| m.len() < 1_000_000).unwrap_or(false);
    let f = std::fs::OpenOptions::new().create(true).write(true).append(append).truncate(!append).open(&path);
    if let Ok(f) = f {
        *LOG.lock().unwrap() = Some((f, Instant::now()));
        log(&format!("---- BrightCAL {} started (pid {})", env!("CARGO_PKG_VERSION"), std::process::id()));
    }
    // record crashes (panics) in the log, with where they happened
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log(&format!("PANIC: {info}"));
        default(info);
    }));
}

pub fn log(msg: &str) {
    if let Ok(mut g) = LOG.lock() {
        if let Some((f, t0)) = g.as_mut() {
            let _ = writeln!(f, "[{:9.3}] {msg}", t0.elapsed().as_secs_f32());
        }
    }
    if std::env::var("BRIGHTCAL_DEBUG").is_ok() {
        eprintln!("{msg}");
    }
}
