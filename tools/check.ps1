#requires -Version 5.1
<#
    Local code-health check for KikuLink (there is no hosted CI).

    Runs the checks the removed GitHub Actions workflow used to run:
      cargo fmt --all --check
      cargo clippy --workspace --all-targets --locked -- -D warnings
      cargo test  --workspace --locked --no-fail-fast

    Usage:
      pwsh tools/check.ps1            # fmt + clippy + test
      pwsh tools/check.ps1 -SkipTests # fmt + clippy only
#>
[CmdletBinding()]
param(
    [switch]$SkipTests
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
Push-Location $repo
try {
    $results = [ordered]@{}

    Write-Host '== cargo fmt --all --check ==' -ForegroundColor Cyan
    cargo fmt --all --check
    $results['fmt'] = $LASTEXITCODE

    Write-Host '== cargo clippy --workspace --all-targets --locked -- -D warnings ==' -ForegroundColor Cyan
    cargo clippy --workspace --all-targets --locked -- -D warnings
    $results['clippy'] = $LASTEXITCODE

    if (-not $SkipTests) {
        Write-Host '== cargo test --workspace --locked --no-fail-fast ==' -ForegroundColor Cyan
        cargo test --workspace --locked --no-fail-fast
        $results['test'] = $LASTEXITCODE
    }

    Write-Host ''
    $failed = $results.GetEnumerator() | Where-Object { $_.Value -ne 0 }
    if ($failed) {
        foreach ($f in $failed) {
            Write-Host ("FAILED: {0} (exit {1})" -f $f.Key, $f.Value) -ForegroundColor Red
        }
        exit 1
    }
    Write-Host 'All checks passed.' -ForegroundColor Green
    exit 0
}
finally {
    Pop-Location
}