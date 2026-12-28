# BrightCAL

BrightCAL is guided electronic collimation software for **Ritchey-Chretien telescopes of the GSO style** (the focuser fixed to the primary mirror's plate). Newtonian support is **experimental**: it has not yet been tested on a real telescope. It is written in Rust as a single portable `.exe`. Any astronomy camera with an ASCOM driver (ZWO, QHY, Player One, ToupTek...) or a USB (UVC) camera such as an Arducam board serves as the collimation camera in the focuser (developed with ZWO **ASI120MC / ASI290 + 2.5 mm lens**). It was previously called OCAL-rs; on first run it copies the old settings and saved sessions across (the old files are kept). A built-in simulator lets you try everything without a telescope.

## Features

- **Guided Mode**: a step-by-step wizard that calibrates the app to your scope, then tells you which screw to turn, which way and how far (see below).
- **Live view** from ASCOM cameras (any maker with an ASCOM driver) and from USB (UVC) cameras through Windows Media Foundation (built into Windows). The camera picker lists every camera found; the ASCOM Chooser and each driver's own setup dialog are one click away.
- **Camera controls** built from what the camera reports: exposure, gain, offset, white balance, USB bandwidth, high-speed mode, auto-exposure and binning. Settings are remembered per camera.
- **Collimation overlay**: crosshair (rotatable to match the spider vanes, optional centre gap) and concentric reference circles (count, first radius, spacing, colour, width).
- **Automatic circle detection** with sub-pixel fitting. It finds the drawtube edge, the secondary outline, the primary reflection, the secondary's reflection, the camera's own reflection, and the **primary centre spot**. Spider vanes and mirror clips are rejected automatically.
- **Results table** showing each circle's offset (dx, dy, distance, % of radius) from the overlay centre or from the largest circle. Rows are coloured against a tolerance. **Magnified error arrows** make small misalignments visible.
- **Two-position axis calibration**: record position A, rotate the whole camera assembly about half a turn *in the focuser*, record position B. The app fits the rotation (angle and centre) to every ring. The centre of rotation is the focuser axis. Rings that don't follow the rotation (usually near rings showing parallax) are flagged and left out. For each ring it reports the distance from the axis in both positions, which must agree if the rotation was clean.
- **Fixed-ring reference**: measure every ring from a chosen ring fixed to the tube (drawtube rim or secondary outline) in the current frame. This cancels camera wobble.
- **User circles**: drag a circle over any feature and it snaps to the edge.
- **Image tools**: flip, barrel-distortion correction (for short lenses), frame averaging, auto stretch, brightness/contrast/gamma, invert, false colour.
- **Snapshots**: an annotated PNG plus the raw PNG, saved to `Pictures\BrightCAL`. Saved PNGs can be reopened later for analysis ("Open image…").
- **Simulator**: a synthetic view down the focuser of a GSO-style RC or a Newtonian, with sliders for secondary position/tilt, primary tilt, camera off-axis offset and camera rotation, and a *Realistic* option.

## Guided Mode

The app opens on a choice: **Bench collimation** (this section), **Star test** (below) or **Manual mode** (the classic window). *Start* in the top bar comes back to it. Guided Mode has a slim top bar (step progress, camera status, **Night** for a red display, **Advanced**), the live view, and one step card on the right with a single main button. **Advanced** opens a drawer with snapshots, the step list, the turn log, every manual panel and *Switch to manual mode* (the classic window, which has a **Guided mode** button to come back). Screenshots of each step are in `docs/ui/`. Everything is saved as you go to `guided_session.json` next to the settings, and the app offers to resume an unfinished session. Starting a new one keeps the old file under a dated name.

**Calibration**

1. **Welcome**: what you need. Light the tube evenly from the front. The secondary's centre bolt is not adjusted.
2. **Camera & exposure**: pick the camera. The exposure guard warns when the scope is clipped white or too dark, offers one-click fixes, and waits until at least 3 rings are detected. *Reset ring detection to defaults* helps when settings tuned for another camera hide rings.
3. **Your telescope**: the telescope type (**Ritchey-Chretien, GSO style**, the default, or **Newtonian, experimental**), focal length and aperture. RC: say whether the secondary has a centre mark (without one, the centre of the secondary's edge is used). Newtonian: say whether the primary has a centre spot (optional instructions for adding one).
4. **Mirror screws**: pick the layout and check the diagrams. The primary is drawn as seen from the **back** of the tube, the secondary as seen from the **front**. Built in: 3+3 with lock screws on the primary and a centre bolt on the secondary (A/B/C, X/Y/Z), 4+4 (A/B/C/D, W/X/Y/Z), and 3+3 spring-loaded. To add more, put a JSON list of layouts in `layouts.json` next to the settings, in the same shape as `src/layouts.rs`.
5. **Find the focuser axis**: Record A, rotate the whole camera holder about half a turn in the focuser, Record B. The result is rejected, with the reason, unless the rotation is within 30° of a half turn, the fit error is ≤ 1.5 px and at least 2 rings followed the rotation. The camera must then stay put; the app warns if the view shifts by more than 5 px.
6. **Name the rings**. RC: tube end (optional), secondary edge (outer edge of the bright annulus), primary-baffle reflection (the dark disc), camera reflection, secondary mark (optional). Newtonian: secondary outline, primary (seen in the secondary) and camera reflection, with an optional focuser rim. The app names them from 16 frames by size and brightness, colours them on the image and shows how steadily each is found; if they flicker it asks you to Pick. Each role must be a different ring.
7. **Learn the screws** (knob map): loosen all the primary's lock screws once, then for each screw turn it 1/8, wait for the image to settle, then undo the turn. This measures what one turn does. Screws that don't move the image, that never settle (a loose screw, or the mirror shifting in its cell), or that don't return on undo (backlash) are flagged with advice.

**Collimation**

8. **Secondary tilt** and 9. **Primary tilt** (RC: **Primary aim (rough)**): the app turns the settled reading into instructions from the knob map, e.g. *Turn B 1/8 turn clockwise (seen from the BACK of the tube)*. One screw per move, always 1/8, 1/4 or 1/2 turn (1/16 is used only when fine-tuning: within about twice the tolerance, or after *Fine-tune anyway*); bigger corrections take several moves. When even 1/16 would overshoot it asks for *just a touch, less than 1/16 turn*, so you can always go on, and judges it only by what the image does. Each move comes with the screw highlighted on the diagram and the expected image movement. After you press *Done, I turned it* it waits for the image to settle, reports how far the image moved against what it predicted, refines the map, and warns if the screws stop behaving like the map.
10. **Lock up**: snug all the lock screws together, a little on each in turn, while the app watches. It warns live if the image moves more than 1.5 px, and offers to retry or re-adjust.
11. **Final check**: settled single-frame readings against the tolerances. PASS or FAIL for each mirror. RC: the limits are provisional, and annulus evenness is information. Newtonian: secondary centring as information. Then a snapshot and the report.
12. **Star test** reminder. RC: adjust the primary on a defocused star in the centre of the field, then balance the corners with small secondary adjustments, going back and forth if needed. *Do the guided star test* opens the star test below.

## Star test (new, tried on the simulator only)

Finishes the collimation of a Ritchey-Chretien on a real star with the imaging camera. All equipment is reached through ASCOM: camera (needed), focuser, mount, filter wheel and rotator (optional). *Practise with BrightCAL's simulator* runs the whole thing on a made-up sky.

1. **Equipment**: choose the drivers and connect.
2. **Find and defocus a star**: pick a well-placed bright star. The mount goes there, the filter is set (red if there is one) and the star is centred. The app then checks whether the star is already a ring (60 to 280 px wide). If so it is used as it is and the focuser stays put; if not, you defocus it by hand or let the app make a ring about 100 px wide.
3. **Learn the screws**: loosen the primary's locks and choose *One side of focus* (the default) or *Both sides*. With both, the star is measured on both sides of focus once: the part of the shadow's offset that flips is the telescope's own and is taken out of the readings, the part that stays is coma. This needs the same distance of focuser travel on both sides of focus; if there isn't enough, the app says so and goes on with one side. Then A, B and C get a 1/16 test turn each.
4. **Centre star**: one screw at a time, at most 1/8 turn, until the secondary's shadow is centred within 3 % of the star's radius. After *Done, I turned it* the mount brings the star back to the middle and the focuser restores its size before measuring.
   *Fine-tune* (optional, also for the corners) goes on inside the limit with turns of 1/16 or less, aiming for 1 % (corners 2 %). It stops by itself at the goal, when what is left is too small to tell from the scatter of the readings, or after three turns without a gain; *Stop fine-tuning* ends it at any time. The limits for a pass stay the same. It is best done after the corners, and with both sides of focus: with one side, the telescope's own offset is still in the reading.
   *Skip this step* leaves the centre star, the corners or the last look at the centre star as they are and goes on towards the report. The report names skipped steps, and a reading from before the last turn is shown as *not re-measured*, never as a pass.
5. **Lock the primary** and check that nothing moved.
6. **Corner stars**: stars all over the frame are measured for stretch. The symmetric part is normal for an RC; the part that differs between opposite corners is taken out with the secondary, to within 5 %. Never the centre bolt.
7. **Final check**: the centre star again, the other side of focus, and a PDF report.

**Measure first, then decide:** *Only measure* reads the centre star (with the locks still tight) or the corners without asking for a turn. *Adjust the primary* or *Adjust the secondary* then starts the turns, if you want them. *Skip the corners* on the lock step goes straight to the final check.

**Tight screws:** every turn has a *too tight to turn* button. Put the screw back where it was; the app then learns that screw the other way, or adjusts with other turns, and does not ask for that direction again until there is room. *Give all the screws more room* loosens all the screws of a mirror equally, 1/8 turn at a time, then finds focus again. It is not offered for a mirror held by a centre bolt. Learning turns go the opposite way to the last time, so that they don't pile up.

**Done** on the final check ends the star test. If there is no report yet, or the focuser is still away from focus, it asks about that first.

**Focus** is found once and then only used: turned screws or a misread star never change it. The app measures it the first time it needs it, or you set it: *Advanced* shows the focuser's position and range as a bar with focus marked, and has *Go to* a position, *Go to focus*, *Set as focus*, *Use current position as focus* and *Measure focus*. A position you set is never changed by the app. It is remembered for the next session with the same focuser. If the star grows when it should shrink, the app undoes the move and says so.

**Exposure and gain** can be changed at any time, also while the app is busy; they apply from the next frame.

The limits are provisional. An off-axis guider cannot guide on defocused stars: stop guiding, the app re-centres the star itself. `BrightCAL.exe --selftest-star [seed]` runs the whole test on the simulator without a window (`--fine` adds fine-tuning).

**Clockwise** is always as seen by someone looking at that screw from its own end of the tube: from behind the primary for A/B/C, from the front for X/Y/Z. The same physical twist is therefore "clockwise" at one end and "counter-clockwise" at the other.

**Readings** are offsets in a single frame, never the average of the A and B positions (that average always falls on the axis).

Ritchey-Chretien (GSO style). The focuser and camera ride on the primary's plate, so turning a primary screw shifts the whole view of the secondary while the tube end stays put (measured on a real GSO RC: about 3 px per half turn):

| Reading | What is measured |
|---|---|
| Secondary (autocollimation) | camera reflection centre − secondary's centre mark (or the centre of its edge); independent of the axis |
| Primary aim (rough) | secondary edge centre − camera axis |
| Annulus evenness (information) | primary-baffle reflection centre − secondary edge centre, as % of the annulus width |

Newtonian (experimental):

| Reading | What is measured |
|---|---|
| Secondary position | secondary outline centre − focuser axis |
| Secondary tilt | primary reflection centre − focuser axis |
| Primary tilt | camera reflection centre − primary centre (centre spot, or the centre of the primary's reflected edge) |

**RC tolerances (provisional).** Secondary: within 2 % of the secondary's radius; primary aim: within 4 %. An aligned RC has no coma; misalignment adds field-constant coma, and mixes of secondary tilt and decentre about the coma-free point cancel it, so these are working limits until a star test confirms them. Sources: the RC Optical Systems alignment tech sheet, *Collimating GSO Ritchey-Chretien Telescopes* (lambermont.dyndns.org/astro/rc/), and Schroeder, *Astronomical Optics*.

**Newtonian tolerance.** The primary may miss the focuser axis by about F³/92 mm at the focus (f/4: 0.70 mm, f/5: 1.36 mm, f/6: 2.35 mm). The camera near the focus sees its own reflection 2δ/f away from the mirror centre, so in the image this becomes `4·δ·r_primary_px / D` pixels. Secondary tilt passes within 2 % of the primary's image radius, secondary position within 3 % of the secondary's radius. When the target is the secondary's shadow rather than the camera's reflection, the primary limit is halved (the shadow moves half as far).

**Report**: at the final check (and the star-test step) *Create report* opens a preview of a PDF report: telescope, camera, mirror layout, axis calibration, the start and final readings with their limits and PASS/FAIL, every adjustment pass in order (also when the app sent you back to a mirror), a before picture (start of collimation) and an after picture (final check) with the rings drawn on, and the whole turn log with measured against expected movement. *Save PDF* writes it (default: the snapshot folder).

**Simulator helpers**: the *... for me (simulator)* buttons appear only while the simulator is the connected camera, never with an ASCOM or USB camera.

**Turn log**: every turn is logged with before/after readings and how to undo it (*Turn A 1/16 turn counter-clockwise …*).

In the simulator, every step has a *… for me (simulator)* button that applies the turn to a hidden screw model.

### USB (UVC) cameras

These are generic webcams and Arducam UVC boards. Exposure uses the camera's own steps, which are powers of two (… 1/64, 1/32 s …), so it snaps to the nearest one. The app picks the largest video mode that still runs at 10 fps or more. Pixel size isn't reported over UVC; Guided Mode doesn't need it.

## Camera drivers

BrightCAL ships no camera vendor code. Install what your camera needs:

- **Astronomy cameras (ZWO, QHY, Player One, ToupTek/Altair/Omegon, SVBony, ...)**: install the free [ASCOM Platform](https://ascom-standards.org/) and then your camera maker's ASCOM camera driver (ZWO: "ASCOM driver" on zwoastro.com/software). The camera then appears in BrightCAL's camera list as "... [ASCOM]". *ASCOM Chooser...* picks one with ASCOM's own dialog and *Driver setup...* opens the driver's settings (gain presets, USB bandwidth, etc.). Colour sensors are debayered by 2x2 super-pixels (half resolution, which is plenty here); use binning for a faster live view.
- **USB (UVC) cameras, including Arducam boards and webcams**: nothing to install.
- **Simulator**: always available.

## Running on another PC

1. Copy `BrightCAL.exe` to a folder.
2. Install the camera drivers above.
3. Run `BrightCAL.exe`. It reconnects to the camera you used last, or starts with the simulator.

Settings live in `%APPDATA%\BrightCAL\settings.json`. For a fully portable setup, create an empty `BrightCAL.json` next to the exe and settings will be kept there instead.

## Building from source

Install Rust from <https://rustup.rs>, then:

```powershell
cargo build --release
```

The executable ends up in `target\release\BrightCAL.exe`.

- **MSVC toolchain** (the rustup default): needs the Visual Studio Build Tools with the C++ workload.
- **GNU toolchain** (what this was built with; no Visual Studio needed): install with `rustup-init.exe --default-host x86_64-pc-windows-gnu`, and add a MinGW-w64 `bin` folder to `PATH` while building. [WinLibs](https://winlibs.com/) (UCRT, x86_64) works; it supplies the `dlltool` and `as` that some crates need. `.cargo/config.toml` links the CRT statically, so the .exe needs only standard Windows DLLs.
- If the project sits in a very long path and build scripts fail with "cannot find the file specified", set `CARGO_TARGET_DIR` to a short folder such as `C:\t`.

Building without UVC support: `cargo build --release --no-default-features`. ASCOM and UVC support are Windows only; elsewhere only the simulator and saved images are available.

## Help & resources

Published articles and manuals, also behind **Help** in the app:

- High Point Scientific, *Mastering Small Ritchey-Chretien Collimation for Astrophotography*: A walk through collimating a small RC, from the bench to the star test. <https://www.highpointscientific.com/astronomy-hub/post/how-tos/mastering-small-ritchey-chretien-collimation-astrophotography>
- Deep Sky Instruments, *A Procedure for Collimating Ritchey-Chretien and Other Cassegrain Telescopes*: Finishing on stars with a camera: primary for the centre, secondary for the corners. <http://www.deepskyinstruments.com/truerc/docs/DSI_Collimation_Procedure_Ver_1.0.pdf>
- RC Optical Systems, *Ritchey-Chretien Alignment & Collimation*: What you see through the focuser and how to set each mirror by it. <http://www.rcopticalsystems.com/support/images/rcos_alignment_collimation.pdf>
- iOptron, *Photron RC telescope manual*: Collimating a GSO-style RC with a Cheshire: the screws and what each does. <https://www.ioptron.com/v/Manuals/611X_RC_Manual.pdf>
- ASCOM Initiative, *ASCOM Platform*: Needed for ZWO and other astronomy cameras. <https://ascom-standards.org/>
- ZWO, *ASI Cameras Software Manual (Windows)*: Installing the ASI camera and ASCOM drivers. <https://i.zwoastro.com/zwo-website/manuals/ZWO_ASI_Cameras_Software_Manual_EN(Windows).pdf>
- Publications of the Astronomical Society of the Pacific, *Generic Misalignment Aberration Patterns in Wide-Field Telescopes*: The theory: how tilted mirrors cause coma and astigmatism. <https://iopscience.iop.org/article/10.1086/661111>

## Roadmap

- Star test tried on a real telescope, and for telescopes other than RCs.
- Newtonian mode tested on a real telescope.

## Collimating with it (manual mode)

1. **Mount the camera** in the focuser in place of an eyepiece. Light the tube from the front, or put a light behind the secondary.
2. **Expose**: start around 5–30 ms, gain 30–60. Turn on *Average frames* (4–8) if the image is noisy.
3. **Find the axis** (Calibration panel). Press *Record A*. Rotate the **whole camera assembly** about half a turn in the focuser (not the camera inside its holder), then press *Record B*. Check that the rotation is near 180° and the fit error is under about 1.5 px. Then press *Use axis as overlay centre*. The quick alternative is *Centre on largest detected circle*, which centres on the drawtube edge.

   > **Important:** averaging a ring's A and B positions always gives the axis, whatever the collimation, because the whole image rotates about it. Collimation is each ring's distance from the axis *in a single frame*. The Results table shows exactly that once the axis is the overlay centre.
4. **Secondary placement**: centre the secondary outline under the focuser. In the Results table, the secondary's circle should show offset ≈ 0.
5. **Secondary tilt**: adjust the secondary's tilt screws until the primary reflection is concentric with the overlay. Primary clips should look evenly spaced.
6. **Primary tilt**: adjust the primary's screws until the centre spot sits on the overlay centre, concentric with the reflection of the camera itself. The magenta arrows (× magnification) show which way to go.
7. Press **Ctrl+S** to save a before/after record.

Offsets are in camera pixels: dx > 0 means the feature is right of the reference, dy > 0 means below.

### Camera tips

- ASCOM delivers each frame as a full image transfer, so live view is a few to about 15 frames per second depending on the camera, exposure and USB. For USB 2.0 cameras like the ASI120, lower the USB bandwidth in the driver's setup dialog if frames time out.
- Use **2×2 binning** for a faster, less noisy live view, and 1×1 for final checks.
- Short lenses like a 2.5 mm barrel-distort the image. The *Lens distortion k1* slider (Image panel) straightens it. Concentric circles stay concentric about the lens axis, so this is cosmetic unless you measure far off-centre.
- The lens's optical axis is rarely centred on the sensor. That is exactly what step 3 (rotation calibration) corrects.

## Controls

| Action | How |
|---|---|
| Zoom | Mouse wheel (around the cursor) |
| Pan | Right/middle drag, or left drag with the *Pan* tool |
| Fit / 1:1 | Double-click or `F` / `1` |
| Move overlay centre | *Set centre* tool and click, arrow keys (0.5 px; Shift = 10 px), or type values in the Overlay panel |
| Add a reference circle | *Circle* tool: drag from centre to edge (snaps to the nearest edge) |
| Freeze frame | `Space` |
| Snapshot | `Ctrl+S` |
| Full screen | `F11` |

## Command-line helpers

- `BrightCAL.exe --selftest`: render the simulator, run detection and compare against the known geometry.
- `BrightCAL.exe --list-cameras`: list every camera from every backend.
- `BrightCAL.exe --probe-camera <name>`: open a camera whose name contains `<name>`, list its controls, try two exposures and read frames. Prints numbers only; no image is saved.
- `BrightCAL.exe --selftest-guided [--newtonian] [--realistic --seed N] [--report out.pdf]`: (a GSO-style RC unless `--newtonian`) run the whole Guided Mode flow against the simulator (axis, ring names, knob map, solver, locks, final check, checked against the simulator's true mirror tilts); exit code 0 = pass. With `--report`, also writes a sample PDF report.
- `BrightCAL.exe --write-icon assets/BrightCAL.ico`: regenerate the app icon from the logo (it is embedded into the exe when `windres` is on the PATH).
- `BrightCAL.exe --selftest2pos`: simulate a half-turn of the camera and check that the two-position tool recovers the axis and each ring's offset.
- `BrightCAL.exe --grab out.png [frames]`: open the camera with the saved settings, average a few frames, release the camera, then print each ring's offset and save an annotated and a raw PNG. Run it from a console that captures output (Git Bash, or `cmd /c`); PowerShell won't show the output of a Windows GUI program.
- `BrightCAL.exe --detect file.png [min% max% sensitivity]`: run detection on a saved frame.
- `BrightCAL.exe --shot out.png [--camera]`: screenshot the window after 4 s and quit. Uses the simulator unless `--camera` is given.

## Source layout

| File | Purpose |
|---|---|
| `src/ascom.rs` | ASCOM cameras (COM late binding: driver list, Chooser, live frames, Bayer) |
| `src/source.rs` | Frame sources (still image) and the capture thread |
| `src/sim.rs` | Collimation simulator |
| `src/imgproc.rs` | Flips, undistortion, stacking, display levels |
| `src/detect.rs` | Circle detection and sub-pixel refinement (background thread) |
| `src/twopos.rs` | Two-position axis calibration (robust rotation fit) |
| `src/camera.rs` | Camera backends (simulator, ASCOM, UVC) behind one trait; the camera picker list |
| `src/uvc.rs` | USB (UVC) cameras through Windows Media Foundation |
| `src/layouts.rs` | Mirror screw layouts (data) and their diagrams |
| `src/guided.rs` | Guided Mode logic: tolerances, readings, settle detector, knob map, solver, turn log, session |
| `src/guided_ui.rs` | Guided Mode wizard (UI) |
| `src/guided_selftest.rs` | `--selftest-guided` |
| `src/report.rs` | Report layout, PDF writer and preview |
| `src/logo.rs` | The BrightCAL logo (screen, PDF, icon); `assets/logo-2b.svg`, `assets/logo-2b-night.svg` |
| `src/theme.rs` | Colours and styling (brand accent defined once) |
| `src/log.rs` | Log file (`%APPDATA%\\BrightCAL\\BrightCAL.log`), including crashes and camera stalls |
| `src/overlay.rs` | Overlay drawing, shared by the screen and snapshots |
| `src/raster.rs` | Small anti-aliased rasteriser |
| `src/app.rs` | egui user interface |
| `src/settings.rs` | JSON settings and PNG output |

## Licence

BrightCAL — guided electronic collimation for Newtonian telescopes.
Copyright (C) 2026 Corey Smart

This program is free software: you can redistribute it and/or modify it under the terms of the GNU General Public License as published by the Free Software Foundation, version 3 (GPL-3.0-only). It is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See [LICENSE](LICENSE) for the full text.

Third-party crates and embedded fonts keep their own licences, all compatible with GPL-3.0; see [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt) (regenerate with `tools/third_party_licenses.py`). Camera drivers (ASCOM Platform, vendor ASCOM drivers) are installed separately by the user and are not part of BrightCAL.
