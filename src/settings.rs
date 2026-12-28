//! Persistent settings (JSON) and PNG writing.

use crate::detect::{Circle, DetectSettings};
use crate::imgproc::ProcSettings;
use crate::overlay::OverlaySettings;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Settings {
    pub proc: ProcSettings,
    pub overlay: OverlaySettings,
    pub detect: DetectSettings,
    pub sdk_path: String,
    pub snapshot_dir: String,
    /// Saved camera control values, keyed by camera name then control key.
    pub camera_controls: HashMap<String, HashMap<String, (f64, bool)>>,
    pub user_circles: Vec<Circle>,
    pub last_source: String,
    pub version: u32,
    /// Exposure is driven by the app, metering only the scope region.
    pub scope_ae: bool,
    pub scope_ae_target: f32,
    /// Brightness percentile the scope AE meters (99.5 = protect highlights).
    pub scope_ae_pct: f32,
    pub scope_ae_max_ms: f32,
    /// Classic window with every panel, instead of Guided Mode (the default).
    pub manual_mode: bool,
    /// In Guided Mode, also draw the full measuring overlay.
    pub guided_full_overlay: bool,
    /// Chosen mirror layout (see layouts.rs).
    pub guided_layout: String,
    pub guided_scope: crate::guided::ScopeInfo,
    /// Star test equipment: device type -> (id, name).
    pub star_devices: HashMap<String, (String, String)>,
    /// Filter used for the star test, by name.
    pub star_filter: String,
    /// Star test: look at both sides of focus, not only the one the star is on.
    pub star_both_sides: bool,
    /// Star test exposure in seconds, 0 = the app decides.
    pub star_exposure: f64,
}

pub const SETTINGS_VERSION: u32 = 3;

pub const APP_NAME: &str = "BrightCAL";

pub fn config_path() -> PathBuf {
    // A settings file next to the exe wins (portable mode); the old name too.
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in ["BrightCAL.json", "ocal-rs.json"] {
                let p = dir.join(name);
                if p.is_file() {
                    return p;
                }
            }
        }
    }
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join(APP_NAME).join("settings.json")
}

/// First run as BrightCAL: copy settings, saved sessions and layouts from
/// the old OCAL-rs folder. The old files are left where they are.
pub fn migrate_from_ocal() -> Option<String> {
    let base = dirs::config_dir()?;
    let (old, new) = (base.join("ocal-rs"), base.join(APP_NAME));
    if !old.is_dir() || new.join("settings.json").exists() || config_path().parent() != Some(new.as_path()) {
        return None;
    }
    std::fs::create_dir_all(&new).ok()?;
    let mut copied = Vec::new();
    for e in std::fs::read_dir(&old).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let keep = name == "settings.json" || name == "layouts.json" || (name.starts_with("guided_session") && name.ends_with(".json"));
        if keep && !new.join(&name).exists() && std::fs::copy(e.path(), new.join(&name)).is_ok() {
            copied.push(name);
        }
    }
    Some(format!("copied {} from {} to {}", copied.join(", "), old.display(), new.display()))
}

impl Settings {
    pub fn load() -> Settings {
        std::fs::read_to_string(config_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .map(|mut s: Settings| {
                if s.version < 2 {
                    // v2: defaults suited to small collimation views (short lenses)
                    s.detect.min_r_pct = 1.5;
                    s.overlay.circles_fit = true;
                    s.scope_ae = true;
                    s.scope_ae_target = 200.0;
                    s.proc.hot_pixels = true;
                }
                if s.version < 3 {
                    s.proc.log_display = true;
                    s.scope_ae_pct = 99.5;
                    s.scope_ae_max_ms = 1000.0;
                }
                s.version = SETTINGS_VERSION;
                s
            })
            .unwrap_or_else(Settings::fresh)
    }

    pub fn fresh() -> Settings {
        Settings {
            version: SETTINGS_VERSION,
            scope_ae: true,
            scope_ae_target: 200.0,
            scope_ae_pct: 99.5,
            scope_ae_max_ms: 1000.0,
            ..Default::default()
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let p = config_path();
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let s = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&p, s).map_err(|e| e.to_string())
    }

    pub fn snapshot_dir(&self) -> PathBuf {
        if !self.snapshot_dir.trim().is_empty() {
            return PathBuf::from(&self.snapshot_dir);
        }
        dirs::picture_dir().unwrap_or_else(|| PathBuf::from(".")).join(APP_NAME)
    }
}

pub fn write_png(path: &Path, w: usize, h: usize, rgb: &[u8]) -> Result<(), String> {
    if let Some(d) = path.parent() {
        if !d.as_os_str().is_empty() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
    }
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().map_err(|e| e.to_string())?;
    wr.write_image_data(rgb).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_from_before_night_mode_was_dropped_still_loads() {
        let s: Settings = serde_json::from_str(r#"{"night_mode": true, "star_filter": "R"}"#).unwrap();
        assert_eq!(s.star_filter, "R");
    }
}
