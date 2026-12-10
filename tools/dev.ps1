<#
.SYNOPSIS
Audio-safe, isolated developer environment for KikuLink on Windows.

.DESCRIPTION
Prevents dev builds, checks, and UI previews from making an already-running
KikuLink / Bluetooth audio stream stutter:
  1. Runs Cargo / rustc / check processes at BelowNormal priority.
  2. Reserves the first N logical CPU cores (default 4 on >=8 cores, 2 on
     4..7 cores) for Windows Audio (audiodg.exe), USB DPCs, and the live
     KikuLink audio core, pinning build workers to the remaining cores.
  3. Caps CARGO_BUILD_JOBS (default 4 on >=8 cores, 2 on smaller CPUs) and
     enables CARGO_INCREMENTAL=1 for fast incremental rebuilds.
  4. Isolates UI/Core state inside .dev\ (gitignored) using KIKULINK_INSTANCE,
     KIKULINK_UI_IDENTIFIER, KIKULINK_CONFIG_DIR, KIKULINK_LOG, and
     KIKULINK_UI_DEMO (interactive sandbox snapshot with zero Bluetooth I/O).

.EXAMPLE
  powershell -File tools/dev.ps1
  # Builds and opens UI in interactive Liquid Glass demo sandbox (no BT/audio I/O)

  powershell -File tools/dev.ps1 -Mode flyout
  # Previews the Tray Flyout window directly in Liquid Glass demo sandbox

  powershell -File tools/dev.ps1 -Mode check-ui
  # Fast audio-safe check (identity, fmt, clippy & tests for UI/theme/settings/IPC)

  powershell -File tools/dev.ps1 -Mode check
  # Full tools/check.ps1 under BelowNormal priority + reserved audio cores

  powershell -File tools/dev.ps1 -Mode core
  # Runs an isolated dev core + UI pair (uses KIKULINK_INSTANCE=dev, .dev\config)

  powershell -File tools/dev.ps1 -Mode status
  # Shows CPU allocation, reserved audio cores, and running KikuLink processes
#>
[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [ValidateSet('ui', 'flyout', 'core', 'check-ui', 'check', 'build', 'test', 'status')]
    [string]$Mode = 'ui',

    [string]$Route = '',
    [string]$Package = '',
    [int]$Jobs = 0,
    [int]$ReserveCores = -1,
    [switch]$AllCores,
    [switch]$FreshSnapshot,
    [switch]$Detach,
    [string]$LogLevel = '',
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$ExtraArgs = @()
)

$ErrorActionPreference = 'Stop'

# `-NoProfile` skips user profile hooks; make a rustup-installed Cargo available
# without requiring the caller to adjust PATH first.
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
    $cargoBin = Join-Path $cargoHome 'bin'
    if (Test-Path -LiteralPath (Join-Path $cargoBin 'cargo.exe') -PathType Leaf) {
        $env:PATH = "$cargoBin$([System.IO.Path]::PathSeparator)$env:PATH"
    }
}

$repo = Split-Path -Parent $PSScriptRoot
$devDir = Join-Path $repo '.dev'
$configDir = Join-Path $devDir 'config'
$logDir = Join-Path $devDir 'logs'
$snapshotFile = Join-Path $devDir 'snapshot.json'
$fixtureFile = Join-Path $PSScriptRoot 'dev-snapshot.json'

$logicalCores = [Environment]::ProcessorCount
if ($AllCores) {
    $ReserveCores = 0
} elseif ($ReserveCores -lt 0) {
    if ($logicalCores -ge 8) { $ReserveCores = 4 }
    elseif ($logicalCores -ge 4) { $ReserveCores = 2 }
    else { $ReserveCores = 0 }
}
if ($ReserveCores -ge $logicalCores) {
    $ReserveCores = [Math]::Max(0, $logicalCores - 2)
}

$usableCores = [Math]::Max(1, $logicalCores - $ReserveCores)
if ($Jobs -le 0) {
    $Jobs = if ($logicalCores -ge 8) { [Math]::Min(4, $usableCores) } else { [Math]::Min(2, $usableCores) }
}

function Ensure-DevDirs {
    foreach ($d in @($devDir, $configDir, $logDir)) {
        if (-not (Test-Path $d)) {
            $null = New-Item -ItemType Directory -Path $d -Force
        }
    }
    if ($FreshSnapshot -or -not (Test-Path $snapshotFile)) {
        Copy-Item -Path $fixtureFile -Destination $snapshotFile -Force
    }
}

function Get-DevAffinityMask {
    $maxBits = [Math]::Min(63, $logicalCores)
    [long]$mask = 0
    for ($i = $ReserveCores; $i -lt $maxBits; $i++) {
        $mask = $mask -bor ([long]1 -shl $i)
    }
    if ($mask -eq 0) { $mask = 1 }
    return [IntPtr]::new($mask)
}

function Invoke-AudioSafe {
    param(
        [scriptblock]$Action,
        [switch]$Isolate
    )

    $proc = [System.Diagnostics.Process]::GetCurrentProcess()
    $origPriority = $proc.PriorityClass
    $origAffinity = $proc.ProcessorAffinity
    $origEnv = @{
        CARGO_BUILD_JOBS       = $env:CARGO_BUILD_JOBS
        CARGO_INCREMENTAL      = $env:CARGO_INCREMENTAL
        KIKULINK_INSTANCE      = $env:KIKULINK_INSTANCE
        KIKULINK_UI_IDENTIFIER = $env:KIKULINK_UI_IDENTIFIER
        KIKULINK_CONFIG_DIR    = $env:KIKULINK_CONFIG_DIR
        KIKULINK_LOG           = $env:KIKULINK_LOG
    }

    try {
        try { $proc.PriorityClass = [System.Diagnostics.ProcessPriorityClass]::BelowNormal } catch {}
        if ($ReserveCores -gt 0) {
            try { $proc.ProcessorAffinity = Get-DevAffinityMask } catch {}
        }
        $env:CARGO_BUILD_JOBS = "$Jobs"
        $env:CARGO_INCREMENTAL = '1'
        if ($Isolate) {
            $env:KIKULINK_INSTANCE = 'dev'
            $env:KIKULINK_UI_IDENTIFIER = 'io.github.themehackers.kikulink.dev'
            $env:KIKULINK_CONFIG_DIR = $configDir
            if ($LogLevel) { $env:KIKULINK_LOG = $LogLevel }
        }

        Push-Location $repo
        try {
            & $Action
        } finally {
            Pop-Location
        }
    } finally {
        try { $proc.PriorityClass = $origPriority } catch {}
        try { $proc.ProcessorAffinity = $origAffinity } catch {}
        foreach ($k in $origEnv.Keys) {
            if ($null -eq $origEnv[$k]) {
                Remove-Item -Path "Env:$k" -ErrorAction SilentlyContinue
            } else {
                Set-Item -Path "Env:$k" -Value $origEnv[$k]
            }
        }
    }
}

function Invoke-Checked([string]$Label, [scriptblock]$Cmd) {
    Write-Host "==> $Label" -ForegroundColor Cyan
    & $Cmd
    if ($LASTEXITCODE -ne 0) {
        throw "$Label failed (exit code $LASTEXITCODE)"
    }
}

function Stop-RepoProcesses {
    # A dev core or UI left running from an earlier run holds its own executable,
    # and cargo then cannot replace it: the link step fails with LNK1104 (or an
    # access denied on the exe). Stop only processes started from this
    # repository's target folder, never the installed app or its service.
    $target = Join-Path $repo 'target'
    $running = Get-CimInstance Win32_Process -Filter "Name LIKE 'kikulink%'" -ErrorAction SilentlyContinue
    foreach ($p in $running) {
        if ($p.ExecutablePath -and $p.ExecutablePath.StartsWith($target, [System.StringComparison]::OrdinalIgnoreCase)) {
            Write-Host "   Stopping stale dev process $($p.Name) (PID $($p.ProcessId))" -ForegroundColor Yellow
            Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
        }
    }
}

function Show-Status {
    Write-Host "KikuLink Dev Environment" -ForegroundColor Cyan
    Write-Host "  Logical CPUs    : $logicalCores"
    Write-Host "  Reserved Audio  : CPU 0..$($ReserveCores - 1) ($ReserveCores core(s) untouched by compiler)"
    Write-Host "  Build Worker CPUs: CPU $ReserveCores..$($logicalCores - 1) (CARGO_BUILD_JOBS=$Jobs, BelowNormal priority)"
    Write-Host "  Dev Instance    : KIKULINK_INSTANCE=dev"
    Write-Host "  Dev Config/Logs : $devDir"
    Write-Host "  Demo Snapshot   : $snapshotFile"
    $running = Get-Process -Name 'kikulink*' -ErrorAction SilentlyContinue
    if ($running) {
        Write-Host "  Active KikuLink Processes:" -ForegroundColor Yellow
        $running | Select-Object ProcessName, Id, PriorityClass | Format-Table -AutoSize
    } else {
        Write-Host "  Active KikuLink Processes: none"
    }
}

Ensure-DevDirs

# Every mode but status builds: a dev process left running would block the linker
if ($Mode -ne 'status') {
    Stop-RepoProcesses
}

switch ($Mode) {
    'status' {
        Show-Status
    }
    'ui' {
        Invoke-AudioSafe -Isolate -Action {
            Invoke-Checked "Building UI (jobs=$Jobs, reserved audio cores=$ReserveCores)" {
                cargo build -p kikulink-ui --features ui-demo --offline
            }
            $exe = Join-Path $repo 'target\debug\kikulink.exe'
            $env:KIKULINK_UI_DEMO = $snapshotFile
            if ($Route) { $env:KIKULINK_UI_ROUTE = $Route } else { Remove-Item Env:KIKULINK_UI_ROUTE -ErrorAction SilentlyContinue }
            try {
                Write-Host "==> Launching isolated Demo UI (no Bluetooth/audio core touched)" -ForegroundColor Green
                if ($Detach) {
                    Start-Process -FilePath $exe -WorkingDirectory $repo | Out-Null
                } else {
                    & $exe
                }
            } finally {
                Remove-Item Env:KIKULINK_UI_DEMO -ErrorAction SilentlyContinue
                Remove-Item Env:KIKULINK_UI_ROUTE -ErrorAction SilentlyContinue
            }
        }
    }
    'flyout' {
        Invoke-AudioSafe -Isolate -Action {
            Invoke-Checked "Building UI (jobs=$Jobs, reserved audio cores=$ReserveCores)" {
                cargo build -p kikulink-ui --features ui-demo --offline
            }
            $exe = Join-Path $repo 'target\debug\kikulink.exe'
            $env:KIKULINK_UI_DEMO = $snapshotFile
            $env:KIKULINK_UI_ROUTE = 'flyout'
            try {
                Write-Host "==> Launching isolated Tray Flyout preview" -ForegroundColor Green
                if ($Detach) {
                    Start-Process -FilePath $exe -WorkingDirectory $repo | Out-Null
                } else {
                    & $exe
                }
            } finally {
                Remove-Item Env:KIKULINK_UI_DEMO -ErrorAction SilentlyContinue
                Remove-Item Env:KIKULINK_UI_ROUTE -ErrorAction SilentlyContinue
            }
        }
    }
    'core' {
        Write-Host "NOTE: '-Mode core' starts a real dev core beside your installed app; avoid if only testing UI (use '-Mode ui')." -ForegroundColor Yellow
        Invoke-AudioSafe -Isolate -Action {
            Invoke-Checked "Building dev core & UI (jobs=$Jobs, reserved audio cores=$ReserveCores)" {
                cargo build -p kikulink-core-exe -p kikulink-ui --offline
            }
            $exe = Join-Path $repo 'target\debug\kikulink.exe'
            Write-Host "==> Launching isolated dev UI + core (KIKULINK_INSTANCE=dev)" -ForegroundColor Green
            if ($Detach) {
                Start-Process -FilePath $exe -WorkingDirectory $repo | Out-Null
            } else {
                & $exe
            }
        }
    }
    'check-ui' {
        Invoke-AudioSafe {
            $psExe = if (Get-Command pwsh -ErrorAction SilentlyContinue) { 'pwsh' } else { 'powershell' }
            Invoke-Checked "Identity check" { & $psExe -NoProfile -File (Join-Path $PSScriptRoot 'check_identity.ps1') }
            Invoke-Checked "Formatting check" { cargo fmt --all --check }
            Invoke-Checked "UI/theme/IPC clippy (jobs=$Jobs, BelowNormal)" {
                cargo clippy --locked -p ipc -p win-sys -p ui-model -p ui-host -p kikulink-core -p kikulink-ui --all-targets -- -D warnings
            }
            Invoke-Checked "UI/theme/settings unit tests (jobs=$Jobs, BelowNormal)" {
                cargo test --locked --offline -p ipc -p ui-model -p kikulink-ui -- --test-threads=2
            }
            $py = Get-Command python -ErrorAction SilentlyContinue
            if ($py -and ($py.Source -notlike '*\WindowsApps\*')) {
                Invoke-Checked "Language files check" { & $py.Source (Join-Path $PSScriptRoot 'check_lang.py') }
            } else {
                Invoke-Checked "Language files check (PowerShell JSON parity)" {
                    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
                    $en = [System.IO.File]::ReadAllText((Join-Path $repo 'app\lang\en.json'), $utf8NoBom) | ConvertFrom-Json
                    $enKeys = @($en.PSObject.Properties.Name) | Sort-Object
                    $files = Get-ChildItem (Join-Path $repo 'app\lang\*.json')
                    foreach ($f in $files) {
                        $obj = [System.IO.File]::ReadAllText($f.FullName, $utf8NoBom) | ConvertFrom-Json
                        $keys = @($obj.PSObject.Properties.Name) | Sort-Object
                        if (Compare-Object $enKeys $keys) {
                            throw "Language key mismatch in $($f.Name)"
                        }
                    }
                    Write-Host "Language files intact ($($files.Count) files, $($enKeys.Count) keys)."
                }
            }
            Write-Host "`nDev UI checks passed cleanly without starving audio." -ForegroundColor Green
        }
    }
    'check' {
        Invoke-AudioSafe {
            $psExe = if (Get-Command pwsh -ErrorAction SilentlyContinue) { 'pwsh' } else { 'powershell' }
            Invoke-Checked "Full PR check suite (jobs=$Jobs, reserved audio cores=$ReserveCores, BelowNormal)" {
                & $psExe -NoProfile -File (Join-Path $PSScriptRoot 'check.ps1')
            }
        }
    }
    'build' {
        Invoke-AudioSafe {
            $pkgs = if ($Package) { @('-p', $Package) } else { @('-p', 'kikulink-core-exe', '-p', 'kikulink-ui') }
            Invoke-Checked "Cargo build (jobs=$Jobs, reserved audio cores=$ReserveCores)" {
                cargo build --offline @pkgs @ExtraArgs
            }
        }
    }
    'test' {
        Invoke-AudioSafe {
            $pkgs = if ($Package) { @('-p', $Package) } else { @('-p', 'kikulink-ui') }
            Invoke-Checked "Cargo test (jobs=$Jobs, reserved audio cores=$ReserveCores)" {
                cargo test --locked --offline @pkgs @ExtraArgs -- --test-threads=2
            }
        }
    }
}
