# Puts the BrightCAL panel into this PC's NINA (close NINA first).
$ErrorActionPreference = 'Stop'
if (Get-Process NINA -ErrorAction SilentlyContinue) { throw 'Close NINA first.' }
$from = @("$PSScriptRoot\BrightCAL", "$PSScriptRoot\out\BrightCAL") | Where-Object { Test-Path $_ } | Select-Object -First 1
$to = "$env:LOCALAPPDATA\NINA\Plugins\3.0.0\BrightCAL"
New-Item -ItemType Directory -Force $to | Out-Null
Copy-Item "$from\*" $to -Force
Get-ChildItem $to | Unblock-File
"Installed in $to. Start NINA, open Imaging, and look for the BrightCAL panel."
if (Test-Path "$to trial") { "The old speed test is still there too. To remove it, delete the folder `"$to trial`"." }
