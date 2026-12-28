//! Minimal append-only log file next to the settings (BrightCAL.log).

use std::io::Write;
use std::sync::Mutex;
use std::time::Instant;

static LOG: Mutex<Option<(std::fs::File, Instant)>> = Mutex::new(None);

pub fn init() {
    init_as("BrightCAL.log");
}

pub fn init_as(file: &str) {
    let path = crate::settings::config_path().with_file_name(file);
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

/// Now, as 20261220_214112Z.
pub fn timestamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    // civil-from-days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}{m:02}{d:02}_{:02}{:02}{:02}Z", tod / 3600, tod / 60 % 60, tod % 60)
}
