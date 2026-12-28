BrightCAL panel for NINA
========================
BrightCAL's star test inside NINA, using the equipment that is connected in
NINA. The screens are the same as in the BrightCAL app, in the colours of your
NINA theme. A red NINA theme makes the star picture red as well. It needs NINA
3.2 or newer. It replaces the "BrightCAL trial" speed test.

It has been tested with a simulated telescope only. On the first clear night,
watch the telescope while it moves.

Install
 1. Close NINA.
 2. Press Win+R, enter %LOCALAPPDATA%\NINA and open the folder Plugins, then
    3.0.0 in it (make them if they are missing).
 3. Copy the folder "BrightCAL" (with its two files) into 3.0.0.
 4. If there is a folder "BrightCAL trial", delete it.
 5. Start NINA, open Imaging, then the tab "BrightCAL". If it isn't there,
    click the ring icon at the top left, beside "Info".

Before the first night: practise
 Press "Practise with BrightCAL's simulator". Nothing real is used.

On a clear night
 1. Connect the camera, focuser and mount in NINA (filter wheel and rotator
    too if you have them). Close the BrightCAL app.
 2. Stop guiding, loops and sequences: BrightCAL needs the camera to itself.
    While it works, NINA's own exposures are held back.
 3. Point NINA at a bright star high in the sky and away from the meridian,
    roughly in focus.
 4. In the BrightCAL panel, check the equipment and press "Use this
    equipment". Then follow the steps.

What it moves
 The focuser, the filter wheel, and the mount by small amounts to keep the
 star in place. The mount turns further only if you let BrightCAL pick the
 star. BrightCAL never moves the dome or roof: open it yourself first. (If you
 have told NINA to make a dome follow the mount, NINA still does that.)
 "Stop" in the panel stops the current move and exposure.

Differences from the app
 It learns the screws anew the first time, because NINA's pictures may be
 turned or mirrored compared with the app's. Reports go to Documents\BrightCAL.

If something goes wrong
 Send these two files: BrightCAL-NINA.log from %APPDATA%\BrightCAL, and the
 newest log from %LOCALAPPDATA%\NINA\Logs.

Remove
 Close NINA and delete the folder "BrightCAL" from Plugins\3.0.0.
