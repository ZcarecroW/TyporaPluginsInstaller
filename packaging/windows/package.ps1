<#
.SYNOPSIS
  Builds Plugin Keeper's release artifacts into dist\: the portable zip, the MSI (when the WiX
  Toolset v5 is installed) and SHA256SUMS.txt.

.DESCRIPTION
  Run from anywhere:  packaging\windows\package.ps1 [-SkipBuild]

  The artifacts are not code-signed. Windows SmartScreen warns about unsigned downloads; the
  release notes must say so. Install WiX with:  dotnet tool install --global wix --version 5.0.2
  (the script adds the matching WixToolset.UI.wixext itself).
#>
param(
    # Use the release binaries that are already in target\release.
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
Set-Location $root

# The one place the version lives is the workspace manifest.
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"$' | Select-Object -First 1).Matches[0].Groups[1].Value
if (-not $version) { throw 'No version found in Cargo.toml.' }
$name = "pluginkeeper-$version-windows-x64"

if (-not $SkipBuild) {
    cargo build --release --locked -p pluginkeeper -p pluginkeeper-cli
    if ($LASTEXITCODE -ne 0) { throw 'The release build failed.' }
}

$release = Join-Path $root 'target\release'
$dist = Join-Path $root 'dist'
$stage = Join-Path $dist $name
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Force $stage | Out-Null

# The window program must be a GUI program (no console flashes up), the CLI a console program.
function Get-Subsystem([string]$exe) {
    $bytes = [IO.File]::ReadAllBytes($exe)
    $pe = [BitConverter]::ToInt32($bytes, 0x3C)
    [BitConverter]::ToUInt16($bytes, $pe + 0x5C)
}
$expected = @{ 'pluginkeeper.exe' = 2; 'pluginkeeper-cli.exe' = 3 }
foreach ($exe in $expected.Keys) {
    $path = Join-Path $release $exe
    if (-not (Test-Path $path)) { throw "$exe is missing from target\release." }
    $subsystem = Get-Subsystem $path
    if ($subsystem -ne $expected[$exe]) { throw "$exe has PE subsystem $subsystem, expected $($expected[$exe])." }
    # The C runtime is linked in (.cargo\config.toml): nothing may need the VC++ redistributable,
    # which the MSI does not install. Its DLL names would appear in the import table.
    $text = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($path))
    if ($text -match '(?i)(vcruntime|msvcp)\d+[_a-z0-9]*\.dll') { throw "$exe needs $($Matches[0]): the C runtime is not linked in." }
    Copy-Item $path $stage
}
Copy-Item README.md, LICENSE, ATTRIBUTION.md $stage
Copy-Item assets\app-icon\pluginkeeper.ico $stage

$artifacts = @()

$zip = Join-Path $dist "$name-portable.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
# The icon file is only needed to build the installer.
Compress-Archive -Path (Get-ChildItem $stage -Exclude 'pluginkeeper.ico') -DestinationPath $zip
$artifacts += $zip

# Plain text to a small RTF document for the installer's licence page. LICENSE is wrapped at
# 80 columns for a terminal; the page's box is narrower, so each paragraph (lines up to a blank
# line) becomes one line that the box wraps, in the dialogs' typeface.
function ConvertTo-Rtf([string] $Text) {
    $paragraphs = $Text.Replace("`r`n", "`n").Trim() -split '\n[ \t]*\n' | ForEach-Object {
        (($_ -split '\n' | ForEach-Object { $_.Trim() }) -join ' ') -replace ' {2,}', ' '
    }
    $escaped = ($paragraphs -join "`n").Replace('\', '\\').Replace('{', '\{').Replace('}', '\}')
    $escaped = [regex]::Replace($escaped, '[^\x00-\x7F]', {
            param($m) $code = [int][char]$m.Value; if ($code -gt 32767) { $code -= 65536 }; '\u{0}?' -f $code
        })
    $escaped = $escaped.Replace("`n", "\par\par`r`n")
    "{\rtf1\ansi\ansicpg1252\deff0{\fonttbl{\f0\fswiss Segoe UI;}}\f0\fs16`r`n$escaped\par}"
}

$wix = Get-Command wix -ErrorAction SilentlyContinue
if ($wix) {
    $msi = Join-Path $dist "$name.msi"
    if (Test-Path $msi) { Remove-Item $msi -Force }
    $work = Join-Path $root 'target\packaging'
    if (Test-Path $work) { Remove-Item $work -Recurse -Force }
    New-Item -ItemType Directory -Force $work | Out-Null
    $rtf = Join-Path $work 'License.rtf'
    Set-Content -Path $rtf -Value (ConvertTo-Rtf (Get-Content -Raw LICENSE)) -Encoding ascii -NoNewline
    $wixVersion = ((& $wix.Source --version) -split '\+')[0].Trim()
    # The dialogs come from the UI extension, which must match the WiX version. Without -g it is
    # kept in .wix\extensions under the current folder: the scratch folder, not the profile.
    Push-Location $work
    try {
        & $wix.Source extension add "WixToolset.UI.wixext/$wixVersion"
        if ($LASTEXITCODE -ne 0) { throw "The WiX UI extension $wixVersion could not be added." }
        & $wix.Source build (Join-Path $root 'packaging\windows\pluginkeeper.wxs') -arch x64 -ext WixToolset.UI.wixext `
            -d "Version=$version" -d "Stage=$stage" -d "LicenseRtf=$rtf" -pdbtype none -intermediatefolder (Join-Path $work 'obj') -o $msi
        if ($LASTEXITCODE -ne 0) { throw 'The installer build failed.' }
        # Windows Installer's own checks (ICE). ICE61 warns about AllowSameVersionUpgrades,
        # which is intended; any error fails the build.
        & $wix.Source msi validate $msi
        if ($LASTEXITCODE -ne 0) { throw 'The installer failed its ICE validation.' }
    } finally { Pop-Location }
    $artifacts += $msi
} else {
    Write-Warning 'The WiX Toolset is not installed: no MSI was built. dotnet tool install --global wix --version 5.0.2'
}

$sums = Join-Path $dist 'SHA256SUMS.txt'
$artifacts | ForEach-Object { '{0}  {1}' -f (Get-FileHash $_ -Algorithm SHA256).Hash.ToLower(), (Split-Path $_ -Leaf) } | Set-Content -Path $sums -Encoding ascii
$artifacts += $sums

Write-Warning 'The artifacts are not code-signed. Windows SmartScreen will warn on first start.'
$artifacts | ForEach-Object { Get-Item $_ | Select-Object Name, Length }
