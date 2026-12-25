#requires -Version 5.1
<#
    Local code-health check for KikuLink (there is no hosted CI).

    Runs the checks the removed GitHub Actions workflow used to run:
      tools/check_identity.ps1        # KikuLink names after upstream merges
      cargo fmt --all --check
      cargo clippy --workspace --all-targets --locked -- -D warnings
      cargo test  --workspace --locked --no-fail-fast

    Usage:
      pwsh tools/check.ps1            # identity + fmt + clippy + test
      pwsh tools/check.ps1 -SkipTests # identity + fmt + clippy only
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

    Write-Host '== KikuLink identity: tools/check_identity.ps1 ==' -ForegroundColor Cyan
    & (Join-Path $PSScriptRoot 'check_identity.ps1')
    $results['identity'] = $LASTEXITCODE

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

    $issPath = Join-Path $PSScriptRoot '..\installer\KikuLink.iss'
    if (Test-Path $issPath) {
        Write-Host '== installer/KikuLink.iss check ==' -ForegroundColor Cyan
        $issText = Get-Content -Raw -Path $issPath
        $issOk = $true
        foreach ($section in @('[Setup]', '[Files]', '[Icons]', '[Run]')) {
            if ($issText -notmatch [regex]::Escape($section)) {
                Write-Host "Missing section $section in $issPath" -ForegroundColor Red
                $issOk = $false
            }
        }
        if ($issOk) {
            $iscc = Get-Command ISCC.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -First 1
            if (-not $iscc) {
                $iscc = @(
                    "${env:ProgramFiles(x86)}\Inno Setup 7\ISCC.exe",
                    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
                ) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
            }
            $pkgDir = Join-Path $PSScriptRoot '..\target\pkg'
            if ($iscc -and (Test-Path $pkgDir)) {
                $tmpOut = Join-Path ([System.IO.Path]::GetTempPath()) 'kikulink-iscc-check'
                & $iscc "/O$tmpOut" '/DAppVersion=0.0.0-check' '/DAppVersionNumeric=0.0.0.0' "/DPkgDir=$pkgDir" $issPath
                $results['installer'] = $LASTEXITCODE
                if (Test-Path $tmpOut) { Remove-Item -Recurse -Force $tmpOut -ErrorAction SilentlyContinue }
            }
            else {
                Write-Host 'installer/KikuLink.iss sections verified (ISCC compile skipped: no built pkg dir)' -ForegroundColor DarkGray
                $results['installer'] = 0
            }
        }
        else {
            $results['installer'] = 1
        }
    }

    Write-Host '== Language files check (app/lang/*.json) ==' -ForegroundColor Cyan
    $langDir = Join-Path $PSScriptRoot '..\app\lang'
    $enPath = Join-Path $langDir 'en.json'
    $enObj = [System.IO.File]::ReadAllText($enPath, [System.Text.Encoding]::UTF8) | ConvertFrom-Json
    $enDict = @{}
    foreach ($p in $enObj.PSObject.Properties) { $enDict[$p.Name] = [string]$p.Value }
    $convRe = [regex]'%(?:%|[-+#0]*\d*(?:\.\d+)?(?:ll|l|z|h)?[diuxXfFeEgGcsp])'
    $hintRe = [regex]'^tooltip\.|[._](?:help|hint|tip|tooltip)$'
    $langErrors = 0
    foreach ($k in $enDict.Keys) {
        $limit = if ($k -in @('tooltip.codec_fallback_help', 'tooltip.codec_fallback_help_system')) { 188 } else { 120 }
        if ($hintRe.IsMatch($k) -and $enDict[$k].Length -gt $limit) {
            Write-Host ("en.json hint too long: {0} ({1} > {2})" -f $k, $enDict[$k].Length, $limit) -ForegroundColor Red
            $langErrors++
        }
    }
    foreach ($lf in (Get-ChildItem -Path $langDir -Filter '*.json' | Sort-Object Name)) {
        $obj = [System.IO.File]::ReadAllText($lf.FullName, [System.Text.Encoding]::UTF8) | ConvertFrom-Json
        $d = @{}
        foreach ($p in $obj.PSObject.Properties) { $d[$p.Name] = [string]$p.Value }
        $missing = @($enDict.Keys | Where-Object { -not $d.ContainsKey($_) })
        if ($missing.Count -gt 0) {
            Write-Host ("{0}: missing {1} keys (e.g. {2})" -f $lf.Name, $missing.Count, ($missing[0..([Math]::Min(4, $missing.Count - 1))] -join ', ')) -ForegroundColor Red
            $langErrors += $missing.Count
        }
        foreach ($k in $enDict.Keys) {
            if ($d.ContainsKey($k)) {
                $eMatches = $convRe.Matches($enDict[$k]) | ForEach-Object { $_.Value }
                $lMatches = $convRe.Matches($d[$k]) | ForEach-Object { $_.Value }
                $eNorm = (@($eMatches | Where-Object { $_ -ne '%%' }) + @($eMatches | Where-Object { $_ -eq '%%' })) -join '|'
                $lNorm = (@($lMatches | Where-Object { $_ -ne '%%' }) + @($lMatches | Where-Object { $_ -eq '%%' })) -join '|'
                if ($eNorm -ne $lNorm) {
                    Write-Host ("{0}: printf conversion mismatch in {1}" -f $lf.Name, $k) -ForegroundColor Red
                    $langErrors++
                }
            }
        }
    }
    if ($langErrors -eq 0) {
        Write-Host ("Language files intact ({0} files, {1} keys)." -f (Get-ChildItem -Path $langDir -Filter '*.json').Count, $enDict.Count)
        $results['lang'] = 0
    }
    else {
        $results['lang'] = 1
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