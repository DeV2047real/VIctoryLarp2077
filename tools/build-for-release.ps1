<#
.SYNOPSIS
Builds what a release carries, the runner and the radio mod, without this PC's user folder in either.

.DESCRIPTION
A plain `cargo build` writes the paths of the packages' sources into the program, and with them the name of the
Windows account that built it. This writes ~ in its place and then looks through both files; it fails if the name
is still there. Results: target\release\victorylarp2077.exe and target\vi_radio\release\vi_radio.dll.

.EXAMPLE
.\tools\build-for-release.ps1
#>
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'private-paths.ps1')

# cargo writes its progress to stderr: Windows PowerShell 5.1 would take that for an error under Stop.
$ErrorActionPreference = 'Continue'
Push-Location $root
try { Invoke-PrivateBuild { cargo build --release --locked -p larp 2>&1 | ForEach-Object { "$_" } } } finally { Pop-Location }
$ErrorActionPreference = 'Stop'
if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
Assert-NoUserFolder (Join-Path $root 'target\release\victorylarp2077.exe')

& (Join-Path $PSScriptRoot 'build-spotify-radio.ps1') -NoInstall
