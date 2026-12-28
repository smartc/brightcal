# BrightCAL how-to guide

BrightCAL collimates a telescope with a small camera in the focuser. It is built for **Ritchey-Chretien (RC) telescopes of the GSO style**, where the focuser is fixed to the primary mirror's plate. It finds the focuser's axis, learns what each of your mirror screws does, then tells you which screw to turn, which way and how far, and measures after every move. Newtonian support is **experimental**: it has not yet been tested on a real telescope.

## What you need

- A camera in the focuser instead of an eyepiece: a ZWO, QHY, Player One, ToupTek or similar astronomy camera with a short lens (around 2.5 mm), or a USB (UVC) camera such as an Arducam board.
- Camera drivers: for astronomy cameras, the free ASCOM Platform (ascom-standards.org) and your camera maker's ASCOM driver. USB (UVC) cameras need nothing extra.
- Even light in the tube: a lamp or a white sheet at the front of the tube, not shining into the camera.
- The right tools for your mirror screws. Allow 30 to 60 minutes the first time.

## The picture (Ritchey-Chretien)

Looking through the focuser of a GSO-style RC, the camera sees a set of nested circles. BrightCAL finds them and colours the ones it measures: yellow, blue, magenta and green.

![The view through the focuser of a GSO-style RC (realistic simulator), with each part labelled](view_rc_labelled.svg)

From the outside in:

- **Tube end at the primary**: the outermost faint ring. On a GSO RC it is fixed to the primary's plate, like the focuser and the camera, so it stays put when you turn the primary screws. BrightCAL uses it to notice if the camera is moved in its holder.
- **Inside the primary baffle tube** and the **edge in the primary baffle tube**: the dim grey wall you look through, and a faint ring inside it. Also fixed to the camera. Not measured.
- **Secondary baffle**: the dark band around the secondary.
- **Secondary edge** (yellow): the outer edge of the bright annulus. This is the secondary mirror's edge; inside it you see the primary mirror. Nothing of the secondary can show outside the bright area.
- **Primary mirror seen in the secondary**: the bright annulus, lit by light from the front of the tube. The room and the faint **spider vanes** show in it.
- **Primary baffle reflection** (blue): the large dark disc inside the annulus: the primary's baffle and locking collar seen in the secondary.
- **Camera reflection** (magenta): the small ring in the dark disc: the camera seen in the secondary.
- **Secondary centre mark** (green): the small ring marked at the secondary's centre, if your secondary has one.
- **Sensor noise, hot pixels and dark corners**: normal for these cameras; BrightCAL ignores them.

When you turn a primary screw on a GSO RC, the focuser and camera tilt with the mirror. In the picture the tube end and baffle edge stay still, while the whole secondary (its edge, the dark disc and the camera reflection) moves across the view. This was measured on a real GSO RC: half a turn of one primary screw moved the secondary's rings about 3 px and the tube end not at all.

## How it measures (Ritchey-Chretien)

- **The focuser axis.** A camera lens is never exactly on the focuser's axis, so BrightCAL finds the axis itself: it records the view, you turn the whole camera holder about half a turn in the focuser, and it records again. On a GSO RC this is the axis of the primary's plate and focuser.
- **Secondary (autocollimation).** The secondary faces the camera squarely when the camera's reflection sits on the secondary's centre mark (or, without a mark, on the centre of the secondary's edge). This is the "blot on the dot" check of the RCOS procedure, and it does not depend on the camera axis.
- **Primary aim (rough).** The primary points at the secondary when the secondary's edge is centred on the camera axis. Because the focuser rides on the primary's plate, this is only as good as the focuser's squareness to the mirror, so it is a rough setting. Finish on a star.
- **Annulus evenness** (information). RCOS judges the primary by how even the bright annulus is. On a GSO RC it hardly changes when the primary screws are turned (about 0.2 px per half turn on a real scope), so BrightCAL shows it for information only.
- **Single-frame readings.** Every reading is measured within one frame. The average of the two holder positions is never used.
- **Tolerances (provisional).** Secondary: the camera reflection within 2 % of the secondary's radius of its centre. Primary aim: the secondary centred within 4 % of its radius. An aligned RC has no coma; misalignment adds coma that is about the same across the field, and some mixes of secondary tilt and decentre cancel it, so no pixel limit is exact. These limits are working values until a star test confirms them.
- **Clockwise** is always as seen from that screw's end of the tube: primary screws from behind the mirror, secondary screws from the front.

## Step by step

1. **Welcome**: what you need.
2. **Camera & exposure**: pick the camera. BrightCAL sets the exposure and waits until at least three rings are found.
3. **Your telescope**: the telescope type (Ritchey-Chretien by default; Newtonian is experimental), focal length, aperture, and whether the secondary has a centre mark.
4. **Mirror screws**: pick the layout that matches your telescope. The GSO RC default is 3 primary screws with lock screws, and 3 secondary screws around a centre bolt, which is never touched. Label the screws with these letters.
5. **Find the focuser axis**: Record A, turn the whole holder half a turn in the focuser, Record B. BrightCAL rejects an unclean rotation and asks you to redo it.
6. **Name the rings**: check the coloured labels. To fix one, press Pick and click that ring's edge. Each ring may have only one name.
7. **Learn the screws**: loosen all the primary's lock screws once, then give each screw a 1/8 test turn (more if the image hardly moves) and undo it. BrightCAL learns which way each screw moves the image and flags screws that don't move, keep drifting or don't come back.
8. **Secondary tilt**: one screw at a time, BrightCAL shows the screw to turn and how far to bring the camera reflection onto the secondary's centre. Turns are always 1/8, 1/4 or 1/2 turn; a bigger correction is done as several moves, and only when fine-tuning (within about twice the tolerance, or after *Fine-tune anyway*) can it ask for 1/16. If even 1/16 would go too far, it asks for *just a touch, less than 1/16 turn*: nudge the screw and let BrightCAL measure what it did. After each turn it measures and tells you whether the image moved as expected.
9. **Primary aim (rough)**: the same for the primary, centring the secondary on the camera axis. Keep the locks loose. Turning the primary moves the secondary reading a little too, so BrightCAL sends you back to the secondary if it drifts.
10. **Lock up**: snug all the lock screws together, a little on each in turn, while BrightCAL watches; it warns if the image moves more than 1.5 px.
11. **Final check**: steady readings, then a PDF report with before and after pictures.
12. **Star test**: on a steady night, finish on a star (see below). *Do the guided star test* takes you there.

## Reading the final check and report

- **PASS / FAIL** for each mirror, with its pixel limit (provisional for RC telescopes). On a GSO RC a primary PASS is still a rough setting: the star test has the last word.
- **INFO** marks a number that is shown for information and never adjusted.
- **Annulus evenness**, in percent, for information.
- **The report** lists the telescope, camera, layout, axis result, start and final readings, and before and after pictures. *Adjustments, in order* shows every pass on each mirror, so if BrightCAL sent you back to the secondary you see both passes. The turn log has every turn under its pass, with the movement measured against expected.

## Finishing on a star (Ritchey-Chretien)

**The guided star test** (choose *Star test* when BrightCAL opens) does this with you, using your imaging camera and, if you have them, the focuser, mount, filter wheel and rotator through ASCOM. It centres and defocuses a star, measures the shadow, names the screw and the amount, and brings the star back after each turn. It is new and has only been tried on the simulator, so treat its limits (3 % in the centre, 5 % in the corners) as provisional. Stop autoguiding first, and try *Practise with BrightCAL's simulator* indoors.

By hand: let the telescope cool. Then:

1. **Centre of the field, primary**: defocus a star in the centre with your imaging camera. Adjust the primary until its rings, and the secondary's shadow, are concentric. Use 1/16 turn or less at a time and re-centre the star after each touch.
2. **Corners, secondary**: look at stars in the corners. If they are unequal, balance them with small secondary adjustments.
3. Changing one mirror upsets the other a little, so go back and forth if needed. If the stars already look good, change nothing.

This is the procedure Deep Sky Instruments publishes for RC telescopes: remove coma in the centre with the primary, then balance the corners with the secondary, and repeat. High Point Scientific's guide covers small RCs in more detail (see *Help & resources*).

## Newtonian telescopes (experimental)

Newtonian support has not yet been tested on a real telescope. Pick Newtonian on the telescope step. The rings then mean different things:

![The view down a Newtonian focuser (realistic simulator), with each part labelled](view_newtonian_labelled.svg)

- **Secondary tilt** centres the primary's reflection (blue) on the focuser axis.
- **Primary tilt** centres the camera's reflection (magenta), or the secondary's dark shadow, on the primary's centre (its centre spot if it has one).
- **Secondary centring** (the secondary's outline from the axis) is shown for information only.
- The primary limit follows the usual coma rule of about F³/92 mm at the focus (f/5: 1.36 mm, f/8: 5.6 mm); secondary tilt passes within 2 % of the primary's radius.

## Tips

- If rings are not found, check the lighting and exposure, or use Reset ring detection on the camera step.
- Never move the camera after the axis step. If it is removed or turned, BrightCAL warns you; redo the axis and screw steps.
- A screw that moves the image much more or less than expected usually means backlash (slack when a screw changes direction), a tight lock or a mirror shifting in its cell.
- The **simulator** (with a *Realistic* option under Advanced) lets you practise the whole process without a telescope. It follows the telescope type you pick.

## Help & resources

Published articles and manuals, also behind **Help** in the app:

- High Point Scientific, *Mastering Small Ritchey-Chretien Collimation for Astrophotography*: A walk through collimating a small RC, from the bench to the star test. https://www.highpointscientific.com/astronomy-hub/post/how-tos/mastering-small-ritchey-chretien-collimation-astrophotography
- Deep Sky Instruments, *A Procedure for Collimating Ritchey-Chretien and Other Cassegrain Telescopes*: Finishing on stars with a camera: primary for the centre, secondary for the corners. http://www.deepskyinstruments.com/truerc/docs/DSI_Collimation_Procedure_Ver_1.0.pdf
- RC Optical Systems, *Ritchey-Chretien Alignment & Collimation*: What you see through the focuser and how to set each mirror by it. http://www.rcopticalsystems.com/support/images/rcos_alignment_collimation.pdf
- iOptron, *Photron RC telescope manual*: Collimating a GSO-style RC with a Cheshire: the screws and what each does. https://www.ioptron.com/v/Manuals/611X_RC_Manual.pdf
- ASCOM Initiative, *ASCOM Platform*: Needed for ZWO and other astronomy cameras. https://ascom-standards.org/
- ZWO, *ASI Cameras Software Manual (Windows)*: Installing the ASI camera and ASCOM drivers. https://i.zwoastro.com/zwo-website/manuals/ZWO_ASI_Cameras_Software_Manual_EN(Windows).pdf
- Publications of the Astronomical Society of the Pacific, *Generic Misalignment Aberration Patterns in Wide-Field Telescopes*: The theory: how tilted mirrors cause coma and astigmatism. https://iopscience.iop.org/article/10.1086/661111

## Sources for how BrightCAL works

- RC Optical Systems, *Ritchey-Chretien Alignment & Collimation* tech sheet (the view through the focuser, blot on the dot, even annulus): rcopticalsystems.com/support/images/rcos_alignment_collimation.pdf
- *Collimating GSO Ritchey-Chretien Telescopes* (the GSO focuser on the primary's support plate; secondary centred on its ring mark; primary finished on a star): lambermont.dyndns.org/astro/rc/
- Steve's Adventures in AstroLand, *Collimating my GSO RC8 telescope*: stevesastro.blogspot.com/2013/05/collimating-my-gso-rc8-telescope.html
- Misalignment coma in two-mirror telescopes and the coma-free point: Schroeder, *Astronomical Optics*; arXiv:1009.0708.
