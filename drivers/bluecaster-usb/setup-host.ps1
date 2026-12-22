<#
.SYNOPSIS
Installs what building and debugging BlueCasterUsb needs on the development PC.

.DESCRIPTION
Each step is skipped when its tool is already there. Uses winget, so Windows
asks for administrator rights for the SDK, WDK and LLVM installers.

- Windows SDK 10.0.26100 with Debugging Tools for Windows (kd.exe, cdb.exe)
- Windows Driver Kit 10.0.26100 (kernel-mode headers and libraries)
- LLVM 17.0.6 (libclang for bindgen; windows-drivers-rs names 17 because
  LLVM 18 breaks ARM64 bindings), and LIBCLANG_PATH for the current user
- cargo-wdk (the windows-drivers-rs build flow; see README.md "Building")

Nothing here turns on test signing or loads a driver on this PC.

.PARAMETER Check
Only report what is installed.
#>
[CmdletBinding()]
param([switch]$Check)

$ErrorActionPreference = 'Stop'
$Kits      = "${env:ProgramFiles(x86)}\Windows Kits\10"
$SdkVer    = '10.0.26100.0'
$LlvmVer   = '17.0.6'
$LlvmBin   = "$env:ProgramFiles\LLVM\bin"

function Write-Step([string]$Text) { Write-Host "==> $Text" -ForegroundColor Cyan }

function Get-State {
    [ordered]@{
        'Debugging Tools (kd.exe)' = Test-Path "$Kits\Debuggers\x64\kd.exe"
        "WDK $SdkVer (km headers)" = Test-Path "$Kits\Include\$SdkVer\km\wdm.h"
        "KMDF headers"             = [bool](Get-ChildItem "$Kits\Include\wdf\kmdf" -ErrorAction SilentlyContinue)
        "LLVM $LlvmVer libclang"   = (Test-Path "$LlvmBin\libclang.dll") -and
                                     ((& "$LlvmBin\clang.exe" --version 2>$null | Select-Object -First 1) -match [regex]::Escape($LlvmVer))
        'LIBCLANG_PATH (user)'     = [Environment]::GetEnvironmentVariable('LIBCLANG_PATH', 'User') -eq $LlvmBin
        'cargo-wdk'                = [bool](Get-Command cargo-wdk -ErrorAction SilentlyContinue)
    }
}

function Show-State {
    foreach ($e in (Get-State).GetEnumerator()) {
        $mark = if ($e.Value) { 'OK     ' } else { 'missing' }
        $color = if ($e.Value) { 'Green' } else { 'Yellow' }
        Write-Host ("  {0}  {1}" -f $mark, $e.Key) -ForegroundColor $color
    }
}

function Invoke-Winget([string[]]$WingetArgs) {
    & winget @WingetArgs --accept-package-agreements --accept-source-agreements --disable-interactivity
    # 0: done. -1978335189: already installed, no newer version.
    if ($LASTEXITCODE -notin 0, -1978335189) { throw "winget $($WingetArgs -join ' ') failed ($LASTEXITCODE)." }
}

Write-Step 'Current state'
Show-State
if ($Check) { return }

$state = Get-State

if (-not $state['Debugging Tools (kd.exe)']) {
    Write-Step 'Debugging Tools for Windows (Windows SDK feature)'
    # An SDK installed earlier keeps its installer in the Package Cache; adding
    # one feature through it is quicker than a new SDK install.
    $setup = Get-ChildItem 'C:\ProgramData\Package Cache' -Recurse -Filter winsdksetup.exe -ErrorAction SilentlyContinue |
             Where-Object { $_.VersionInfo.ProductVersion -like '10.1.26100.*' } |
             Sort-Object { [version]$_.VersionInfo.ProductVersion } -Descending | Select-Object -First 1
    if ($setup) {
        $p = Start-Process $setup.FullName -ArgumentList '/features', 'OptionId.WindowsDesktopDebuggers', '/quiet', '/norestart' `
             -Verb RunAs -Wait -PassThru
        if ($p.ExitCode -notin 0, 3010) { throw "winsdksetup failed ($($p.ExitCode))." }
    } else {
        Invoke-Winget @('install', '--id', 'Microsoft.WindowsSDK.10.0.26100', '--exact', '--override',
                        '/features OptionId.WindowsDesktopDebuggers OptionId.DesktopCPPx64 OptionId.SigningTools /quiet /norestart')
    }
}

if (-not $state["WDK $SdkVer (km headers)"] -or -not $state['KMDF headers']) {
    Write-Step 'Windows Driver Kit'
    Invoke-Winget @('install', '--id', 'Microsoft.WindowsWDK.10.0.26100', '--exact')
}

if (-not $state["LLVM $LlvmVer libclang"]) {
    Write-Step "LLVM $LlvmVer"
    if (Test-Path "$LlvmBin\clang.exe") {
        Write-Host "Another LLVM is in $env:ProgramFiles\LLVM; winget replaces it with $LlvmVer." -ForegroundColor Yellow
    }
    Invoke-Winget @('install', '--id', 'LLVM.LLVM', '--exact', '--version', $LlvmVer, '--force')
}

if (-not $state['LIBCLANG_PATH (user)']) {
    Write-Step 'LIBCLANG_PATH'
    [Environment]::SetEnvironmentVariable('LIBCLANG_PATH', $LlvmBin, 'User')
    $env:LIBCLANG_PATH = $LlvmBin
}

if (-not $state['cargo-wdk']) {
    Write-Step 'cargo-wdk'
    & cargo install --locked cargo-wdk
    if ($LASTEXITCODE -ne 0) { throw 'cargo install cargo-wdk failed.' }
}

Write-Step 'Result'
Show-State
Write-Host ''
Write-Host 'Open a new terminal so LIBCLANG_PATH applies, then build: cd drivers\bluecaster-usb; cargo wdk build --profile release --sign-mode off' -ForegroundColor Green
