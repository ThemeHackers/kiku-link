#Requires -Version 7.0
<#
.SYNOPSIS
One-step build of KikuLink: kikulink-core.exe, kikulink-driver.exe,
kikulink-island.exe and kikulink.exe; optionally the checks, the decoder
tool, the emulator test or the release files.

.DESCRIPTION
Run from any folder (PowerShell 7):

    pwsh ./build.ps1                  # release profile: target/release/*.exe
    pwsh ./build.ps1 -Debug           # dev profile: target/debug/*.exe
    pwsh ./build.ps1 -Test            # build, then the checks of a pull request
    pwsh ./build.ps1 -Decoder         # build, and tools/a2dp_decode -> build/a2dp_decode
    pwsh ./build.ps1 -Emu             # build, the decoder, then the emulator tests
    pwsh ./build.ps1 -Emu -Codecs sbc,ldac
    pwsh ./build.ps1 -Release -Arch x64   # installer/build-release.ps1 only

Switches combine (e.g. -Debug -Test -Emu); -Release takes only -Test and -Arch.

Steps:
  - `cargo build [--release] -p kikulink-core-exe -p kikulink-driver -p kikulink-ui -p kikulink-island`
    (kikulink-ui is the window, app/src/ui; kikulink-island is the island
    overlay process, app/src/island).
  - -Test: tools/check_identity.ps1, cargo fmt --check, clippy -D warnings,
    cargo test --workspace, python tools/check_lang.py, check_lproj.py and check_docs.py.
  - -Decoder (also -Emu): configures and builds tools/a2dp_decode (Release)
    in build/a2dp_decode with cmake from PATH, or else the CMake bundled with
    Visual Studio (found with vswhere).
  - -Emu: builds the emulated devices and runs the suite "codecs" of
    kikulink-emu-test against the core just built, output in
    tools/emu/out; -Codecs sbc,ldac runs only these cases (default: all).
  - -Release: only installer/build-release.ps1 -Arch <x64|arm64> (it builds
    everything itself; with -Test the checks run first).

Needs: Rust (rustup), Visual Studio 2022 or later with the C++ desktop
workload, the submodules under extern/; Python for -Test. See
docs/building.md.
#>
# No [CmdletBinding()]: it would add the common parameter -Debug
param(
    [switch]$Debug,
    [switch]$Test,
    [switch]$Decoder,
    [switch]$Emu,
    [switch]$Release,
    [ValidateSet('x64', 'arm64')]
    [string]$Arch = 'x64',
    [string[]]$Codecs = @()
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if ($args) { throw "unknown arguments: $args (see Get-Help $PSCommandPath)" }
if ($Release -and ($Debug -or $Decoder -or $Emu)) {
    throw '-Release builds by itself: it cannot be combined with -Debug, -Decoder or -Emu'
}
if ($Codecs -and -not $Emu) { throw '-Codecs is an option of -Emu' }

$repo = $PSScriptRoot

function Invoke-Checked([string]$what, [scriptblock]$cmd) {
    & $cmd
    if ($LASTEXITCODE -ne 0) { throw "$what failed (exit code $LASTEXITCODE)" }
}

function Write-Step([string]$text) {
    Write-Host ''
    Write-Host "==> $text" -ForegroundColor Cyan
}

# --- Prerequisites: fail before building anything ---
$missing = @()
if (-not (Get-Command cargo -ErrorAction Ignore)) {
    $missing += 'Rust (cargo) is not on PATH: install it with rustup (https://rustup.rs), then open a new terminal'
}
$submodules = Select-String -Path (Join-Path $repo '.gitmodules') -Pattern '^\s*path\s*=\s*(.+?)\s*$' |
    ForEach-Object { $_.Matches[0].Groups[1].Value }
$emptySubmodules = @($submodules | Where-Object {
        $dir = Join-Path $repo $_
        -not (Test-Path -LiteralPath $dir -PathType Container) -or
        -not (Get-ChildItem -LiteralPath $dir -Force | Where-Object Name -ne '.git' | Select-Object -First 1)
    })
if ($emptySubmodules) {
    $missing += "submodules missing ($($emptySubmodules -join ', ')): run ""git submodule update --init --recursive"""
}
if ($Test -and -not (Get-Command python -ErrorAction Ignore)) {
    $missing += 'Python is not on PATH (needed by -Test for tools/check_*.py): install Python 3.11 or later'
}
if ($missing) {
    $missing | ForEach-Object { Write-Host "error: $_" -ForegroundColor Red }
    throw 'missing prerequisites (see above)'
}

$cmake = $null
if ($Decoder -or $Emu) {
    $cmake = (Get-Command cmake -ErrorAction Ignore)?.Source
    if (-not $cmake) {
        $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
        if (Test-Path -LiteralPath $vswhere) {
            $cmake = & $vswhere -latest -prerelease -products * -find 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe' |
                Select-Object -First 1
        }
    }
    if (-not $cmake) {
        throw 'CMake not found (needed by -Decoder and -Emu): install it, or the Visual Studio component "C++ CMake tools for Windows"'
    }
}

$profileDir = if ($Debug) { 'debug' } else { 'release' }
$targetDir = $null
if (-not $Release) {
    # --- The three programs ---
    Write-Step "Programs: cargo build ($profileDir)"
    $cargoArgs = @('build', '--manifest-path', (Join-Path $repo 'Cargo.toml'),
        '-p', 'kikulink-core-exe', '-p', 'kikulink-driver', '-p', 'kikulink-ui', '-p', 'kikulink-island')
    if (-not $Debug) { $cargoArgs += '--release' }
    Invoke-Checked 'cargo build' { cargo @cargoArgs }

    $meta = cargo metadata --format-version 1 --no-deps --manifest-path (Join-Path $repo 'Cargo.toml') | ConvertFrom-Json
    $targetDir = Join-Path $meta.target_directory $profileDir
}

# --- The decoder tool (a CMake project of its own) ---
$decoderExe = Join-Path $repo 'build/a2dp_decode/Release/kikulink_decode.exe'
if ($Decoder -or $Emu) {
    Write-Step "Decoder: tools/a2dp_decode -> build/a2dp_decode ($cmake)"
    $decoderBuild = Join-Path $repo 'build/a2dp_decode'
    Invoke-Checked 'cmake configure' { & $cmake -S (Join-Path $repo 'tools/a2dp_decode') -B $decoderBuild }
    Invoke-Checked 'cmake build' { & $cmake --build $decoderBuild --config Release --parallel }
}

# --- Checks (as CI and CONTRIBUTING.md) ---
if ($Test) {
    $manifest = Join-Path $repo 'Cargo.toml'
    Write-Step 'KikuLink identity: tools/check_identity.ps1'
    Invoke-Checked 'check_identity.ps1' { & (Join-Path $repo 'tools/check_identity.ps1') }
    Write-Step 'cargo fmt --check'
    Invoke-Checked 'cargo fmt' { cargo fmt --all --check --manifest-path $manifest }
    Write-Step 'cargo clippy -D warnings'
    Invoke-Checked 'cargo clippy' { cargo clippy --workspace --all-targets --manifest-path $manifest -- -D warnings }
    Write-Step 'cargo test --workspace'
    Invoke-Checked 'cargo test' { cargo test --workspace --manifest-path $manifest }
    Write-Step 'Language files: tools/check_lang.py'
    Invoke-Checked 'check_lang.py' { python (Join-Path $repo 'tools/check_lang.py') }
    Write-Step 'macOS permission texts: tools/check_lproj.py'
    Invoke-Checked 'check_lproj.py' { python (Join-Path $repo 'tools/check_lproj.py') }
    Write-Step 'Documentation: tools/check_docs.py'
    Invoke-Checked 'check_docs.py' { python (Join-Path $repo 'tools/check_docs.py') }
}

# --- Emulator end-to-end test ---
if ($Emu) {
    Write-Step 'Emulator test: kikulink-emu-test'
    # Always optimized: the devices must keep the pace of the audio
    Invoke-Checked 'cargo build' {
        cargo build --release --manifest-path (Join-Path $repo 'Cargo.toml') `
            -p kikulink-emu -p kikulink-emu-headset -p kikulink-emu-test
    }
    $emuTest = Join-Path $meta.target_directory 'release/kikulink-emu-test.exe'
    $core = Join-Path $targetDir 'kikulink-core.exe'
    # "sbc,ldac" arrives as one string with pwsh -File: split it here
    $cases = @($Codecs -split '[,\s]+' | Where-Object { $_ } | ForEach-Object { "codecs/$_" })
    if (-not $cases) { $cases = @('codecs/*') }
    Invoke-Checked 'kikulink-emu-test' { & $emuTest @cases --kikulink $core --decoder $decoderExe }
}

# --- Release files ---
if ($Release) {
    Write-Step "Release: installer/build-release.ps1 -Arch $Arch"
    & (Join-Path $repo 'installer/build-release.ps1') -Arch $Arch
    return
}

Write-Host ''
Write-Host "Programs ($profileDir):" -ForegroundColor Green
foreach ($name in 'kikulink-core.exe', 'kikulink.exe', 'kikulink-driver.exe', 'kikulink-island.exe') {
    $exe = Get-Item -LiteralPath (Join-Path $targetDir $name)
    Write-Host ("  {0}  ({1:N1} MB)" -f $exe.FullName, ($exe.Length / 1MB))
}
if ($Decoder -or $Emu) {
    Write-Host "  $((Get-Item -LiteralPath $decoderExe).FullName)"
}
