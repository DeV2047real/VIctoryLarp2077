<#
.SYNOPSIS
Builds the Spotify radio mod (third_party/vi_radio, GTA VI Spotify Radio 0.3.2-rc.1 by c4k3ss, MIT) and
puts it where the runner loads mods from.

.DESCRIPTION
Built with the `bundled` feature: the mod's self-update is switched off (it never contacts GitHub, downloads,
or replaces itself); a new version comes with this repository. The result, vi_radio.asi, is copied to
%LOCALAPPDATA%\larp\mods, which victorylarp2077.exe / victory.exe load at every start, however the game is
started (VI Launcher included). On the wheel the station is called Bluetooth. LARP_NO_MODS=1 turns all mods off; deleting the file removes the station.

.PARAMETER NoInstall
Build only; leave the file in target\vi_radio\release\vi_radio.dll.

.EXAMPLE
.\tools\build-spotify-radio.ps1
#>
param([switch]$NoInstall)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$manifest = Join-Path $root 'third_party\vi_radio\Cargo.toml'
$target = Join-Path $root 'target\vi_radio'
. (Join-Path $PSScriptRoot 'private-paths.ps1')

# cargo writes its progress to stderr: Windows PowerShell 5.1 would take that for an error under Stop.
$ErrorActionPreference = 'Continue'
Invoke-PrivateBuild { cargo build --release --locked --features bundled --manifest-path $manifest --target-dir $target 2>&1 | ForEach-Object { "$_" } }
$ErrorActionPreference = 'Stop'
if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
$dll = Join-Path $target 'release\vi_radio.dll'
Assert-NoUserFolder $dll
if ($NoInstall) { Write-Host "Built $dll"; return }

$mods = Join-Path $env:LOCALAPPDATA 'larp\mods'
New-Item -ItemType Directory -Force $mods | Out-Null
Copy-Item $dll (Join-Path $mods 'vi_radio.asi') -Force
Write-Host "Installed $(Join-Path $mods 'vi_radio.asi'): the station is on the radio wheel from the next start."
