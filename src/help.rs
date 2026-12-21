//! Help & resources: officially published articles and manuals (no forum
//! posts or personal pages), opened in the default browser.

use crate::theme;
use eframe::egui::{self, RichText};

pub struct Resource {
    pub publisher: &'static str,
    pub title: &'static str,
    pub about: &'static str,
    pub url: &'static str,
}

const fn r(publisher: &'static str, title: &'static str, about: &'static str, url: &'static str) -> Resource {
    Resource { publisher, title, about, url }
}

pub const RESOURCES: [Resource; 7] = [
    r(
        "High Point Scientific",
        "Mastering Small Ritchey-Chretien Collimation for Astrophotography",
        "A walk through collimating a small RC, from the bench to the star test.",
        "https://www.highpointscientific.com/astronomy-hub/post/how-tos/mastering-small-ritchey-chretien-collimation-astrophotography",
    ),
    r(
        "Deep Sky Instruments",
        "A Procedure for Collimating Ritchey-Chretien and Other Cassegrain Telescopes",
        "Finishing on stars with a camera: primary for the centre, secondary for the corners.",
        "http://www.deepskyinstruments.com/truerc/docs/DSI_Collimation_Procedure_Ver_1.0.pdf",
    ),
    r(
        "RC Optical Systems",
        "Ritchey-Chretien Alignment & Collimation",
        "What you see through the focuser and how to set each mirror by it.",
        "http://www.rcopticalsystems.com/support/images/rcos_alignment_collimation.pdf",
    ),
    r(
        "iOptron",
        "Photron RC telescope manual",
        "Collimating a GSO-style RC with a Cheshire: the screws and what each does.",
        "https://www.ioptron.com/v/Manuals/611X_RC_Manual.pdf",
    ),
    r("ASCOM Initiative", "ASCOM Platform", "Needed for ZWO and other astronomy cameras.", "https://ascom-standards.org/"),
    r(
        "ZWO",
        "ASI Cameras Software Manual (Windows)",
        "Installing the ASI camera and ASCOM drivers.",
        "https://i.zwoastro.com/zwo-website/manuals/ZWO_ASI_Cameras_Software_Manual_EN(Windows).pdf",
    ),
    r(
        "Publications of the Astronomical Society of the Pacific",
        "Generic Misalignment Aberration Patterns in Wide-Field Telescopes",
        "The theory: how tilted mirrors cause coma and astigmatism.",
        "https://iopscience.iop.org/article/10.1086/661111",
    ),
];

/// Open a web page in the default browser. (egui's own links do nothing in
/// this build: that needs an extra library.)
pub fn open_url(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    #[cfg(windows)]
    let cmd = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn();
    #[cfg(not(windows))]
    let cmd = std::process::Command::new("xdg-open").arg(url).spawn();
    if let Err(e) = cmd {
        crate::log::log(&format!("could not open {url}: {e}"));
    }
}

/// The Help window; clears `show` when it is closed.
pub fn window(ctx: &egui::Context, show: &mut bool) {
    if !*show {
        return;
    }
    let max_h = (ctx.content_rect().height() - 140.0).max(200.0);
    egui::Window::new(RichText::new("Help & resources").strong())
        .collapsible(false)
        .resizable(false)
        .default_size([560.0, max_h.min(640.0)])
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .open(show)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical().max_height(max_h).show(ui, |ui| {
                ui.label(RichText::new("Published articles and manuals. They open in your browser.").size(13.5).color(theme::muted()));
                for x in &RESOURCES {
                    ui.add_space(8.0);
                    if ui.link(RichText::new(x.title).size(15.0).color(theme::accent())).on_hover_text(x.url).clicked() {
                        open_url(x.url);
                    }
                    ui.label(RichText::new(format!("{}. {}", x.publisher, x.about)).size(13.0).color(theme::muted()));
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_and_readme_list_every_resource() {
        let docs = [include_str!("../README.md"), include_str!("../docs/guide/GUIDE.md")];
        for x in &RESOURCES {
            assert!(x.url.starts_with("http") && !x.url.contains(' '));
            for d in docs {
                assert!(d.contains(x.url), "missing {}", x.url);
            }
        }
        for d in docs {
            assert!(!d.to_lowercase().contains("cloudynights") && !d.contains("Cloudy Nights"));
        }
    }
}
