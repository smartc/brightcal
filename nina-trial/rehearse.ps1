# Runs the trial in NINA with NINA's simulator camera, in a profile made for
# it and removed again. Real devices stay disconnected.
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'
$l = "$env:LOCALAPPDATA\NINA"
if (Get-Process NINA -ErrorAction SilentlyContinue) { throw 'NINA is running.' }
$id = [guid]::NewGuid().ToString()
$src = Get-ChildItem "$l\Profiles\*.profile" | Sort-Object LastWriteTime | Select-Object -Last 1
$x = [xml](Get-Content $src.FullName -Raw)
$r = $x.DocumentElement
$r.SelectSingleNode("*[local-name()='Id']").InnerText = $id
$r.SelectSingleNode("*[local-name()='Name']").InnerText = 'BrightCAL trial'
foreach ($n in $r.SelectNodes("*/*[local-name()='Id']")) { $n.InnerText = 'No_Device' }
$r.SelectSingleNode("*[local-name()='CameraSettings']/*[local-name()='Id']").InnerText = '4C0BBF74-0D95-41F6-AAD8-D6D58668CF2C'
$cfg = Get-ChildItem "$l\NINA_Url*\*\user.config" | Sort-Object LastWriteTime | Select-Object -Last 1
Copy-Item $cfg.FullName "$Folder\user.config.before" -Force
$x.Save("$l\Profiles\$id.profile")
Remove-Item "$Folder\rehearsal.txt", "$Folder\nina.png" -ErrorAction SilentlyContinue
$env:BRIGHTCAL_NINA_REHEARSAL = $Folder
$p = $null
try {
    $exe = (Get-ChildItem "$env:ProgramFiles\N.I.N.A*\NINA.exe")[0].FullName
    $p = Start-Process $exe -ArgumentList '-p', $id -PassThru
    $t = Get-Date
    while (-not $p.HasExited -and ((Get-Date) - $t).TotalSeconds -lt 240) {
        Start-Sleep 1
        if ((Test-Path "$Folder\rehearsal.txt") -and (Get-Content "$Folder\rehearsal.txt" -Raw) -match 'finished|FAILED|stopping|doing nothing') { break }
    }
    Start-Sleep 2
} finally {
    $env:BRIGHTCAL_NINA_REHEARSAL = $null
    if ($p -and -not $p.HasExited) { [void]$p.CloseMainWindow(); if (-not $p.WaitForExit(15000)) { $p.Kill(); 'had to stop NINA' } }
    Get-ChildItem "$l\Logs" | Sort-Object LastWriteTime | Select-Object -Last 1 | Copy-Item -Destination "$Folder\nina.log" -Force
    Remove-Item "$l\Profiles\$id.*" -Force
    Copy-Item "$Folder\user.config.before" $cfg.FullName -Force
}
if (Test-Path "$Folder\rehearsal.txt") { Get-Content "$Folder\rehearsal.txt" } else { 'the plugin never reported' }
'REHEARSAL OVER'
