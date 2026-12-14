<#
.SYNOPSIS
  Compiles packaging/inno/mdmail.iss with Inno Setup (the release workflow, CI and a local build
  all use this). Output: <Out>\mdmail-Setup-<Version>.exe.

.EXAMPLE
  cargo build --release
  pwsh tools/build-inno.ps1 -Version 0.1.0                 # dist\mdmail-Setup-0.1.0.exe
  pwsh tools/build-inno.ps1 -Version 0.1.0-beta.1 -Out target\inno-scratch

  Looks for ISCC.exe on PATH, then under Program Files (Inno Setup 5, 6, 7). When none is there and
  this runs in CI ($env:CI), installs it with Chocolatey; a local run never installs anything.
  -Exe names another mdmail.exe (default target\release\mdmail.exe); a stand-in file is enough
  to check that the script compiles. -Servo names a folder with the Servo message engine
  (mdmail_servo.dll, libEGL.dll, libGLESv2.dll), installed next to the exe; without it there is
  none.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Version,
    [string]$Exe = '',
    [string]$Out = '',
    [string]$Servo = ''
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$Version = $Version.TrimStart('v')
if ($Version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$') { throw "version '$Version' is not X.Y.Z[-pre]" }
if ($Exe -eq '') { $Exe = Join-Path $root 'target\release\mdmail.exe' }
if (-not (Test-Path -LiteralPath $Exe -PathType Leaf)) { throw "$Exe does not exist (cargo build --release first)" }
if ($Out -eq '') { $Out = Join-Path $root 'dist' }
New-Item -ItemType Directory -Force $Out | Out-Null

function Find-Iscc {
    $c = Get-Command iscc.exe -ErrorAction SilentlyContinue
    if ($c) { return $c.Source }
    $pf = @(${env:ProgramFiles(x86)}, $env:ProgramFiles, "$env:LOCALAPPDATA\Programs") | Where-Object { $_ }
    foreach ($d in $pf) {
        $f = Get-ChildItem -Path (Join-Path $d 'Inno Setup *\ISCC.exe') -ErrorAction SilentlyContinue | Sort-Object FullName | Select-Object -Last 1
        if ($f) { return $f.FullName }
    }
    $null
}
$iscc = Find-Iscc
if (-not $iscc -and $env:CI) {
    choco install innosetup -y --no-progress
    $iscc = Find-Iscc
}
if (-not $iscc) { throw 'ISCC.exe (Inno Setup) not found; install Inno Setup, or run this in CI' }

$exeFull = (Resolve-Path -LiteralPath $Exe).Path
$outFull = (Resolve-Path -LiteralPath $Out).Path
$defines = @("/DAppVersion=$Version", "/DExeSource=$exeFull")
if ($Servo -ne '') {
    foreach ($f in 'mdmail_servo.dll', 'libEGL.dll', 'libGLESv2.dll') {
        if (-not (Test-Path -LiteralPath (Join-Path $Servo $f) -PathType Leaf)) { throw "$Servo has no $f" }
    }
    $defines += "/DServoSource=$((Resolve-Path -LiteralPath $Servo).Path)"
}
& $iscc /Q @defines "/O$outFull" (Join-Path $root 'packaging\inno\mdmail.iss')
if ($LASTEXITCODE -ne 0) { throw "ISCC failed with exit code $LASTEXITCODE" }
$setup = Join-Path $outFull "mdmail-Setup-$Version.exe"
if (-not (Test-Path -LiteralPath $setup)) { throw "$setup was not produced" }
Write-Host "build-inno: $setup"
