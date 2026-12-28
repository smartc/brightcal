BrightCAL trial plugin for NINA
===============================
It answers one question: how quickly does NINA deliver small cropped pictures
from this camera? It only takes pictures. It never moves the focuser, the
mount or the filter wheel. It needs NINA 3.2 or newer.

Install
 1. Close NINA.
 2. Press Win+R, enter %LOCALAPPDATA%\NINA and open the folder Plugins, then
    3.0.0 in it (make them if they are missing).
 3. Copy the folder "BrightCAL trial" (with its two files) into 3.0.0.
 4. Start NINA. The plugin is listed under Plugins, Installed.

Speed test (no star needed: daylight, or the cap on)
 1. Connect the camera in NINA as usual. Close BrightCAL first.
 2. Open Imaging, then the tab "BrightCAL trial". If it isn't there, click the
    ring icon at the top left, beside "Info".
 3. Leave the exposure at 0.5 and press Speed test. It takes 1 to 3 minutes.
 4. The table is also saved in Documents\BrightCAL\nina-speed-test.txt.

"extra ms" is the time each picture takes on top of its exposure.

With a star (a clear night)
 Point at a bright star, defocus it to a ring, and press Start. The averaged
 ring and the shadow's offset appear. Run the speed test again too: it then
 also checks that the crop lands on the star.

Remove
 Close NINA and delete the folder "BrightCAL trial" from Plugins\3.0.0.
