# Builds the plugin into nina/out/BrightCAL. Needs Rust and
# PowerShell 7 (its own C# compiler is used), and NINA 3 on this PC.
param([switch]$Quick, [string]$Out = "$PSScriptRoot\out\BrightCAL") # -Quick: for trying things out
$ErrorActionPreference = 'Stop'
$nina = (Get-ChildItem "$env:ProgramFiles\N.I.N.A*" -Directory)[0].FullName
New-Item -ItemType Directory -Force $out | Out-Null
$profile_ = if ($Quick) { 'quick' } else { 'release' }
cargo build --lib --profile $profile_ --manifest-path "$PSScriptRoot\core\Cargo.toml"
if ($LASTEXITCODE) { throw 'The Rust part did not build.' }
# not named .dll: NINA would try to load it as a plugin
Copy-Item "$PSScriptRoot\core\target\$profile_\brightcal_nina.dll" "$out\brightcal_nina.native" -Force
Add-Type -Path "$PSHOME\Microsoft.CodeAnalysis.dll", "$PSHOME\Microsoft.CodeAnalysis.CSharp.dll"
$refs = [Collections.Generic.List[Microsoft.CodeAnalysis.MetadataReference]]::new()
foreach ($f in Get-ChildItem $nina -Filter *.dll) {
    try { [void][Reflection.AssemblyName]::GetAssemblyName($f.FullName); $refs.Add([Microsoft.CodeAnalysis.MetadataReference]::CreateFromFile($f.FullName)) } catch { }
}
$trees = foreach ($src in (Get-ChildItem "$PSScriptRoot\plugin\*.cs").FullName) { [Microsoft.CodeAnalysis.CSharp.CSharpSyntaxTree]::ParseText([IO.File]::ReadAllText($src), $null, $src, [Text.Encoding]::UTF8) }
$opt = [Microsoft.CodeAnalysis.CSharp.CSharpCompilationOptions]::new([Microsoft.CodeAnalysis.OutputKind]::DynamicallyLinkedLibrary).WithAllowUnsafe($true).WithOptimizationLevel([Microsoft.CodeAnalysis.OptimizationLevel]::Release).WithPlatform([Microsoft.CodeAnalysis.Platform]::X64)
$c = [Microsoft.CodeAnalysis.CSharp.CSharpCompilation]::Create('BrightCAL.Nina', [Microsoft.CodeAnalysis.SyntaxTree[]]@($trees), $refs, $opt)
$dll = [IO.File]::Create("$out\BrightCAL.Nina.dll")
$res = $c.CreateDefaultWin32Resources($true, $false, $null, $null)
$r = $c.Emit($dll, $null, $null, $res)
$dll.Close()
$r.Diagnostics | Where-Object Severity -eq 'Error' | ForEach-Object { "$_" }
if (-not $r.Success) { throw 'The plugin did not build.' }
Get-ChildItem $out | Select-Object Name, Length
