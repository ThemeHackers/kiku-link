# Windows x64, PowerShell 7. Build and verify the optional converter.
# -BuildCore also builds a separate release core. No installation or driver changes.
[CmdletBinding()]
param([switch]$BuildCore)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$source = Join-Path $root 'crates/processing/pipeline/blood'
$target = Join-Path $root 'target/blood-pcm'
$stage = Join-Path $target 'verify'
$dll = 'bluecaster-pcm-v1.dll'
$oldCpu = $env:BLOOD_CPU

function Invoke-PcmTool {
    param([string]$Program, [string[]]$Arguments)
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program exited with $LASTEXITCODE" }
}

if (!$IsWindows -or [System.Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture -ne 'X64') {
    throw 'Blood PCM needs Windows x64.'
}
if ((blood --version) -notmatch '^blood 0\.0\.28\b') { throw 'Use Blood 0.0.28 for this module.' }
New-Item -ItemType Directory -Force -Path $stage, (Join-Path $stage 'without-dll') | Out-Null
Push-Location $source
try {
    $env:BLOOD_CPU = 'x86-64-v3'
    Invoke-PcmTool blood @('check', '--offline')
    Invoke-PcmTool blood @('lint')
    Invoke-PcmTool blood @('build', 'pcm', '--offline', '--emit', 'cdylib', '--release',
        '--emit-header', (Join-Path $stage 'pcm.h'), '-o', (Join-Path $stage $dll))
    $check = Join-Path $stage 'verify.exe'
    Invoke-PcmTool rustc @('--edition', '2024', '--cfg', 'feature="blood-pcm"', '-O', 'verify.rs', '-o', $check)
    $without = Join-Path $stage 'without-dll/verify.exe'
    Copy-Item -LiteralPath $check -Destination $without -Force
    Invoke-PcmTool $without @('--missing')
    Write-Output 'Rust default CPU vs Blood x86-64-v3'
    Invoke-PcmTool $check @()
    # install() above verified the host CPU. Give Rust the same instruction set.
    $matched = Join-Path $stage 'verify-v3.exe'
    Invoke-PcmTool rustc @('--edition', '2024', '--cfg', 'feature="blood-pcm"', '-O',
        '-C', 'target-cpu=x86-64-v3', 'verify.rs', '-o', $matched)
    Write-Output 'Rust x86-64-v3 vs Blood x86-64-v3'
    Invoke-PcmTool $matched @()
    if ($BuildCore) {
        Set-Location $root
        Invoke-PcmTool cargo @('build', '--locked', '--release', '--target-dir', $target,
            '-p', 'bluecaster-core-exe', '--features', 'blood-pcm')
        Copy-Item -LiteralPath (Join-Path $stage $dll) -Destination (Join-Path $target 'release') -Force
        Write-Output "Hybrid core and DLL in $target\release"
    }
} finally {
    $env:BLOOD_CPU = $oldCpu
    Pop-Location
}
