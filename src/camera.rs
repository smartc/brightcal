//! Camera backends.
//!
//! Every camera, whatever drives it, is opened into a `source::Source`
//! (controls keyed by name, blocking frame reads). This module adds the layer
//! above that: a `CameraBackend` per driver family that can list its cameras
//! and open one. The app's camera picker lists every camera from every
//! backend.
//!
//! Standard control keys every backend should use where it can:
//! `exposure` (milliseconds) and `gain`. Other keys are backend specific.

use crate::source::Source;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackendKind {
    Simulator,
    /// Any camera with an ASCOM driver (ZWO, QHY, Player One, ToupTek, ...).
    Ascom,
    /// Generic USB Video Class cameras (webcams, Arducam UVC boards).
    Uvc,
}

impl BackendKind {
    pub fn label(self) -> &'static str {
        match self {
            BackendKind::Simulator => "Simulator",
            BackendKind::Ascom => "ASCOM",
            BackendKind::Uvc => "USB (UVC)",
        }
    }
}

/// One camera that can be opened.
#[derive(Clone, Debug, PartialEq)]
pub struct CameraInfo {
    pub backend: BackendKind,
    /// Index within the backend's own list.
    pub index: i32,
    pub name: String,
    /// Backend-specific id (the ASCOM driver's ProgID).
    pub id: String,
}

impl CameraInfo {
    pub fn label(&self) -> String {
        match self.backend {
            BackendKind::Simulator => "Simulator".into(),
            BackendKind::Ascom => format!("{}  [ASCOM]", self.name),
            k => format!("{}  [{} #{}]", self.name, k.label(), self.index),
        }
    }
}

/// What is known about the sensor. Pixel size is optional: UVC cameras
/// don't report it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SensorInfo {
    pub width: usize,
    pub height: usize,
    pub pixel_um: Option<f32>,
    pub color: bool,
}

pub trait CameraBackend {
    fn kind(&self) -> BackendKind;
    /// Cameras currently present. Err explains why the backend is unavailable.
    fn list(&self) -> Result<Vec<CameraInfo>, String>;
    fn open(&self, cam: &CameraInfo) -> Result<Box<dyn Source>, String>;
}

pub struct SimBackend;

impl CameraBackend for SimBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Simulator
    }
    fn list(&self) -> Result<Vec<CameraInfo>, String> {
        Ok(vec![CameraInfo { backend: BackendKind::Simulator, index: 0, name: "Simulator".into(), id: String::new() }])
    }
    fn open(&self, _: &CameraInfo) -> Result<Box<dyn Source>, String> {
        Ok(crate::source::simulator())
    }
}

pub struct AscomBackend;

impl CameraBackend for AscomBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Ascom
    }
    fn list(&self) -> Result<Vec<CameraInfo>, String> {
        Ok(crate::ascom::drivers()?
            .into_iter()
            .enumerate()
            .map(|(i, (progid, name))| CameraInfo { backend: BackendKind::Ascom, index: i as i32, name, id: progid })
            .collect())
    }
    #[cfg(windows)]
    fn open(&self, cam: &CameraInfo) -> Result<Box<dyn Source>, String> {
        crate::ascom::AscomSource::open(&cam.id, &cam.name).map(|s| Box::new(s) as Box<dyn Source>)
    }
    #[cfg(not(windows))]
    fn open(&self, _: &CameraInfo) -> Result<Box<dyn Source>, String> {
        Err("ASCOM cameras are Windows only".into())
    }
}

pub struct UvcBackend;

impl CameraBackend for UvcBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Uvc
    }
    #[cfg(all(windows, feature = "uvc"))]
    fn list(&self) -> Result<Vec<CameraInfo>, String> {
        Ok(crate::uvc::list()?
            .into_iter()
            .enumerate()
            .map(|(i, name)| CameraInfo { backend: BackendKind::Uvc, index: i as i32, name, id: String::new() })
            .collect())
    }
    #[cfg(not(all(windows, feature = "uvc")))]
    fn list(&self) -> Result<Vec<CameraInfo>, String> {
        Err("USB (UVC) cameras are only supported on Windows builds with the `uvc` feature".into())
    }
    #[cfg(all(windows, feature = "uvc"))]
    fn open(&self, cam: &CameraInfo) -> Result<Box<dyn Source>, String> {
        crate::uvc::UvcSource::open(cam.index as u32, &cam.name).map(|s| Box::new(s) as Box<dyn Source>)
    }
    #[cfg(not(all(windows, feature = "uvc")))]
    fn open(&self, _: &CameraInfo) -> Result<Box<dyn Source>, String> {
        Err("USB (UVC) support is not built in".into())
    }
}

pub fn backends() -> Vec<Box<dyn CameraBackend>> {
    vec![Box::new(SimBackend), Box::new(AscomBackend), Box::new(UvcBackend)]
}

/// Every camera from every backend, plus a status line per backend.
pub fn list_all() -> (Vec<CameraInfo>, Vec<String>) {
    let mut cams = Vec::new();
    let mut status = Vec::new();
    for b in backends() {
        match b.list() {
            Ok(l) => {
                if b.kind() != BackendKind::Simulator {
                    status.push(format!("{}: {} camera(s)", b.kind().label(), l.len()));
                }
                cams.extend(l);
            }
            Err(e) => status.push(format!("{}: {e}", b.kind().label())),
        }
    }
    (cams, status)
}

pub fn open(cam: &CameraInfo) -> Result<Box<dyn Source>, String> {
    let b = backends().into_iter().find(|b| b.kind() == cam.backend).ok_or("unknown backend")?;
    b.open(cam)
}

/// The camera to start with: the last real camera used if present; after
/// a ZWO camera used through the old ZWO SDK backend (names like "ZWO
/// ASI290MC"), the ZWO ASCOM driver; else the simulator. ASCOM and UVC
/// cameras are otherwise only picked if used last, so a laptop webcam or an
/// ASCOM simulator is never chosen by surprise.
pub fn preferred(cams: &[CameraInfo], last: &str) -> Option<CameraInfo> {
    let zwo_before = last.starts_with("ZWO ASI");
    // the simulator is never preferred over a real camera
    cams.iter()
        .find(|c| !last.is_empty() && c.name == last && c.backend != BackendKind::Simulator)
        .or_else(|| {
            cams.iter().find(|c| zwo_before && c.backend == BackendKind::Ascom && c.id.to_ascii_lowercase().contains("asicamera"))
        })
        .or_else(|| cams.iter().find(|c| c.backend == BackendKind::Simulator))
        .cloned()
}

/// The "... for me (simulator)" helpers move the simulator's mirrors. They
/// are offered only while the simulator itself is the connected camera.
pub fn sim_tools_allowed(selected: Option<BackendKind>, connected: bool) -> bool {
    connected && selected == Some(BackendKind::Simulator)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam(b: BackendKind, i: i32, n: &str) -> CameraInfo {
        CameraInfo { backend: b, index: i, name: n.into(), id: String::new() }
    }

    #[test]
    fn simulator_helpers_only_with_the_simulator() {
        assert!(sim_tools_allowed(Some(BackendKind::Simulator), true));
        assert!(!sim_tools_allowed(Some(BackendKind::Simulator), false));
        assert!(!sim_tools_allowed(Some(BackendKind::Ascom), true));
        assert!(!sim_tools_allowed(Some(BackendKind::Uvc), true));
        assert!(!sim_tools_allowed(None, true));
    }

    #[test]
    fn preferred_never_picks_a_webcam_by_surprise() {
        let cams = vec![
            cam(BackendKind::Simulator, 0, "Simulator"),
            cam(BackendKind::Uvc, 0, "Integrated Webcam"),
            cam(BackendKind::Uvc, 1, "Arducam USB Camera"),
        ];
        assert_eq!(preferred(&cams, "").unwrap().backend, BackendKind::Simulator);
        assert_eq!(preferred(&cams, "Arducam USB Camera").unwrap().index, 1);
        // ASCOM drivers (including ASCOM simulators) are not picked by surprise
        let mut with_ascom = cams.clone();
        with_ascom.push(CameraInfo { backend: BackendKind::Ascom, index: 0, name: "Camera V3 simulator".into(), id: "ASCOM.Simulator.Camera".into() });
        with_ascom.push(CameraInfo { backend: BackendKind::Ascom, index: 1, name: "ASI Camera (1)".into(), id: "ASCOM.ASICamera2.Camera".into() });
        assert_eq!(preferred(&with_ascom, "gone").unwrap().backend, BackendKind::Simulator);
        assert_eq!(preferred(&with_ascom, "ASI Camera (1)").unwrap().id, "ASCOM.ASICamera2.Camera");
        // settings from the old ZWO SDK backend move to the ZWO ASCOM driver
        assert_eq!(preferred(&with_ascom, "ZWO ASI290MC").unwrap().id, "ASCOM.ASICamera2.Camera");
    }
}
