# Builds the trial plugin into nina-trial/out/BrightCAL trial. Needs Rust and
# PowerShell 7 (its own C# compiler is used), and NINA 3 on this PC.
$ErrorActionPreference = 'Stop'
$nina = (Get-ChildItem "$env:ProgramFiles\N.I.N.A*" -Directory)[0].FullName
$out = "$PSScriptRoot\out\BrightCAL trial"
New-Item -ItemType Directory -Force $out | Out-Null
cargo build --release --manifest-path "$PSScriptRoot\core\Cargo.toml"
if ($LASTEXITCODE) { throw 'The Rust part did not build.' }
# not named .dll: NINA would try to load it as a plugin
Copy-Item "$PSScriptRoot\core\target\release\brightcal_core.dll" "$out\brightcal_core.native" -Force
Add-Type -Path "$PSHOME\Microsoft.CodeAnalysis.dll", "$PSHOME\Microsoft.CodeAnalysis.CSharp.dll"
$refs = [Collections.Generic.List[Microsoft.CodeAnalysis.MetadataReference]]::new()
foreach ($f in Get-ChildItem $nina -Filter *.dll) {
    try { [void][Reflection.AssemblyName]::GetAssemblyName($f.FullName); $refs.Add([Microsoft.CodeAnalysis.MetadataReference]::CreateFromFile($f.FullName)) } catch { }
}
$src = "$PSScriptRoot\plugin\BrightCalTrial.cs"
$tree = [Microsoft.CodeAnalysis.CSharp.CSharpSyntaxTree]::ParseText([IO.File]::ReadAllText($src), $null, $src, [Text.Encoding]::UTF8)
$opt = [Microsoft.CodeAnalysis.CSharp.CSharpCompilationOptions]::new([Microsoft.CodeAnalysis.OutputKind]::DynamicallyLinkedLibrary).WithAllowUnsafe($true).WithOptimizationLevel([Microsoft.CodeAnalysis.OptimizationLevel]::Release).WithPlatform([Microsoft.CodeAnalysis.Platform]::X64)
$c = [Microsoft.CodeAnalysis.CSharp.CSharpCompilation]::Create('BrightCAL.Nina.Trial', [Microsoft.CodeAnalysis.SyntaxTree[]]@($tree), $refs, $opt)
$dll = [IO.File]::Create("$out\BrightCAL.Nina.Trial.dll")
$res = $c.CreateDefaultWin32Resources($true, $false, $null, $null)
$r = $c.Emit($dll, $null, $null, $res)
$dll.Close()
$r.Diagnostics | Where-Object Severity -eq 'Error' | ForEach-Object { "$_" }
if (-not $r.Success) { throw 'The plugin did not build.' }
Get-ChildItem $out | Select-Object Name, Length
