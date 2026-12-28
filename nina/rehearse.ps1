# Runs a whole star test in NINA with BrightCAL's simulated telescope, in a
# profile made for it and removed again. No real device is selected in it.
param([Parameter(Mandatory)][string]$Folder, [int]$Seed = 11, [int]$Seconds = 420, [int]$CloseAfter = 0, [string]$Without = '', [switch]$Click)
$ErrorActionPreference = 'Stop'
$l = "$env:LOCALAPPDATA\NINA"
if (Get-Process NINA -ErrorAction SilentlyContinue) { throw 'NINA is running.' }
New-Item -ItemType Directory -Force $Folder | Out-Null
# Windows draws nothing while nobody is connected to this PC's screen. This
# makes NINA draw anyway, so that a rehearsal works then too.
Add-Type -Path "$PSHOME\Microsoft.CodeAnalysis.dll", "$PSHOME\Microsoft.CodeAnalysis.CSharp.dll"
$exe = (Get-ChildItem "$env:ProgramFiles\N.I.N.A*\NINA.exe")[0].FullName
$refs = 'System.Private.CoreLib.dll', 'System.Runtime.dll' | ForEach-Object { [Microsoft.CodeAnalysis.MetadataReference]::CreateFromFile("$(Split-Path $exe)\$_") }
$tree = [Microsoft.CodeAnalysis.CSharp.CSharpSyntaxTree]::ParseText('internal class StartupHook { public static void Initialize() { System.AppContext.SetSwitch("Switch.System.Windows.Media.ShouldRenderEvenWhenNoDisplayDevicesAreAvailable", true); } }')
$dll = [IO.File]::Create("$Folder\hook.dll")
$h = [Microsoft.CodeAnalysis.CSharp.CSharpCompilation]::Create('hook', [Microsoft.CodeAnalysis.SyntaxTree[]]@($tree), [Microsoft.CodeAnalysis.MetadataReference[]]$refs, [Microsoft.CodeAnalysis.CSharp.CSharpCompilationOptions]::new([Microsoft.CodeAnalysis.OutputKind]::DynamicallyLinkedLibrary)).Emit($dll, $null, $null, $null)
$dll.Close()
if (-not $h.Success) { throw "$($h.Diagnostics)" }
$id = [guid]::NewGuid().ToString()
$src = Get-ChildItem "$l\Profiles\*.profile" | Sort-Object LastWriteTime | Select-Object -Last 1
$x = [xml](Get-Content $src.FullName -Raw)
$r = $x.DocumentElement
$r.SelectSingleNode("*[local-name()='Id']").InnerText = $id
$r.SelectSingleNode("*[local-name()='Name']").InnerText = 'BrightCAL rehearsal'
foreach ($n in $r.SelectNodes("*/*[local-name()='Id']")) { $n.InnerText = 'No_Device' }
foreach ($k in @{ CameraSettings = 'Camera'; FocuserSettings = 'Focuser'; FilterWheelSettings = 'FilterWheel'; RotatorSettings = 'Rotator'; TelescopeSettings = 'Mount' }.GetEnumerator()) {
    $r.SelectSingleNode("*[local-name()='$($k.Key)']/*[local-name()='Id']").InnerText = "BrightCALsim_$($k.Value)"
}
# NINA would stop and ask about the site's position
$r.SelectSingleNode("*[local-name()='TelescopeSettings']/*[local-name()='TelescopeLocationSyncDirection']").InnerText = 'NOSYNC'
$r.SelectSingleNode("*[local-name()='TelescopeSettings']/*[local-name()='TimeSync']").InnerText = 'false'
$cfg = Get-ChildItem "$l\NINA_Url*\*\user.config" | Sort-Object LastWriteTime | Select-Object -Last 1
Copy-Item $cfg.FullName "$Folder\user.config.before" -Force
$x.Save("$l\Profiles\$id.profile")
Remove-Item "$Folder\rehearsal.txt", "$Folder\report.pdf" -ErrorAction SilentlyContinue
$set = @{ DOTNET_STARTUP_HOOKS = "$Folder\hook.dll"; BRIGHTCAL_STAR_REHEARSAL = $Folder; BRIGHTCAL_STAR_AUTO = $(if ($Click) { '' } else { '1' }); BRIGHTCAL_REPORT_OUT = "$Folder\report.pdf"; BRIGHTCAL_SIM_SEED = "$Seed"; BRIGHTCAL_REHEARSAL_WITHOUT = $Without }
foreach ($k in $set.Keys) { if ($set[$k]) { Set-Item "env:$k" $set[$k] } }
$p = $null
try {
    $p = Start-Process $exe -ArgumentList '-p', $id -PassThru
    $t = Get-Date
    while (-not $p.HasExited -and ((Get-Date) - $t).TotalSeconds -lt $Seconds) {
        Start-Sleep 1
        if ($CloseAfter -and ((Get-Date) - $t).TotalSeconds -gt $CloseAfter) { 'closing NINA in the middle of the test'; break }
        if ((Test-Path "$Folder\rehearsal.txt") -and (Get-Content "$Folder\rehearsal.txt" -Raw) -match 'PASS|FAILED') { break }
    }
    Start-Sleep 2
} finally {
    foreach ($k in $set.Keys) { Remove-Item "env:$k" -ErrorAction SilentlyContinue }
    if ($p -and -not $p.HasExited) { $c = Get-Date; [void]$p.CloseMainWindow(); if ($p.WaitForExit(25000)) { "NINA closed in $([int]((Get-Date) - $c).TotalSeconds) s" } else { $p.Kill(); 'had to stop NINA' } }
    Get-ChildItem "$l\Logs" | Sort-Object LastWriteTime | Select-Object -Last 1 | Copy-Item -Destination "$Folder\nina.log" -Force
    Remove-Item "$l\Profiles\$id.*" -Force
    Copy-Item "$Folder\user.config.before" $cfg.FullName -Force
}
if (Test-Path "$Folder\rehearsal.txt") { Get-Content "$Folder\rehearsal.txt" } else { 'the plugin never reported' }
'REHEARSAL OVER'
