<#
.SYNOPSIS
Puts a test-signed driver package beside a locally built bluecaster-driver.exe.
For the test VM only.

.DESCRIPTION
Not part of a release: installer\build-release.ps1 -DriverPackageDir takes only
packages that Microsoft signed, and refuses this one.

1. Builds the driver (cargo wdk build, unsigned).
2. Signs a copy with the test VM's certificate (test-vm\vm.ps1 sign, which needs
   test-vm\vm.config.psd1 and the certificate from vm.ps1 kit).
3. Copies the .inf, .sys and .cat to <AppDir>\driver, where
   bluecaster-driver.exe and the service set-up look for the package.

Copy <AppDir>'s programs and the driver folder to the test VM to try binding or
the service there. For the driver on its own, test-vm\vm.ps1 deploy is enough.
Windows on a normal PC refuses the package, because it does not trust the test
certificate. Nothing here installs or loads the driver.

.PARAMETER AppDir
The folder of bluecaster-driver.exe. Default: target\release of this checkout
(cargo build --release -p bluecaster-driver).

.PARAMETER SkipBuild
Takes the package of the last build.

.PARAMETER Remove
Only deletes <AppDir>\driver.

.EXAMPLE
.\package-dev.ps1
.\package-dev.ps1 -Remove
#>
[CmdletBinding()]
param(
    [string]$AppDir,
    [switch]$SkipBuild,
    [switch]$Remove
)

$ErrorActionPreference = 'Stop'
$Repo = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
if (-not $AppDir) { $AppDir = Join-Path $Repo 'target\release' }
$Helper = Join-Path $AppDir 'bluecaster-driver.exe'
$Dest   = Join-Path $AppDir 'driver'
$Files  = 'bluecasterusb.inf', 'bluecasterusb.sys', 'bluecasterusb.cat'

function Write-Step([string]$Text) { Write-Host "==> $Text" -ForegroundColor Cyan }

# Only a folder that holds nothing but the package is replaced or deleted.
function Remove-Package {
    if (-not (Test-Path $Dest)) { return }
    $other = Get-ChildItem $Dest -Recurse -Force | Where-Object { $_.Name -notin $Files }
    if ($other) { throw "$Dest holds other files too. Delete it yourself if it can go." }
    Remove-Item $Dest -Recurse -Force
}

if ($Remove) {
    Remove-Package
    Write-Host "No driver package in $AppDir."
    return
}

if (-not (Test-Path $Helper)) {
    throw "No $Helper. Build it first: cargo build --release -p bluecaster-driver"
}

if (-not $SkipBuild) {
    Write-Step 'Building the driver'
    Push-Location $PSScriptRoot
    try { & cargo wdk build --profile release --sign-mode off } finally { Pop-Location }
    if ($LASTEXITCODE -ne 0) { throw "cargo wdk build failed ($LASTEXITCODE). See README.md, Prerequisites." }
}

Write-Step 'Signing with the test VM''s certificate'
& (Join-Path $PSScriptRoot 'test-vm\vm.ps1') sign
$Signed = Join-Path $PSScriptRoot 'test-vm\out\pkg'
foreach ($f in $Files) {
    if (-not (Test-Path (Join-Path $Signed $f))) { throw "No $f in $Signed (Package in vm.config.psd1)." }
}

Write-Step "Copying to $Dest"
Remove-Package
New-Item -ItemType Directory -Path $Dest | Out-Null
foreach ($f in $Files) { Copy-Item (Join-Path $Signed $f) $Dest }
Write-Host ''
Write-Host 'Test-signed package ready, for the test VM only.' -ForegroundColor Green
