#Requires -Version 7.2
<#
.SYNOPSIS
Keeps the updater key under %USERPROFILE%\.kikulink (DPAPI) and builds a
signed release, then publishes it to Supabase, in one run.

.DESCRIPTION
One-time set-up. Put the two files here (the same names installer/README.md
gives the key pair):

    %USERPROFILE%\.kikulink\updater.key     the private key (TAURI_SIGNING_PRIVATE_KEY)
    %USERPROFILE%\.kikulink\updater.pub     its public key (KIKULINK_UPDATER_PUBKEY)

then import them once:

    pwsh installer/sign-and-publish.ps1 -Import

The import asks for the key's password (hidden, no echo), proves the pair on a
throw-away file with tools/sign-update, and only then stores the key and the
password DPAPI-encrypted (CurrentUser) as `updater-key.dpapi` and
`updater-password.dpapi` next to the publish token. The plain
`updater.key` is removed once the DPAPI copy is stored and proven
(-DeletePlainKey kept for a custom -KeyFile elsewhere); keep a backup
of it offline, without it a later key change cannot be undone. The
folder and its DPAPI files get a tightened ACL (this user + SYSTEM).

Every release after that, one command:

    pwsh installer/sign-and-publish.ps1

It decrypts the stored key into this process only, builds target/dist for
-Arch (signing the installer), checks the generated latest.json, publishes
through the publish-release Edge Function (the HMAC token in
publish-token.dpapi) and reads the result back from the public bucket.

Neither the key nor the password is ever printed or written outside
%USERPROFILE%\.kikulink.
#>
[CmdletBinding()]
param(
    [switch]$Import,
    [ValidateSet('x64', 'arm64')]
    [string]$Arch = 'x64',
    [string]$OutDir,
    [switch]$BuildOnly,
    [string]$KeyFile,
    [string]$PubFile,
    [switch]$DeletePlainKey,
    [switch]$AllowUnsigned,
    [string]$Repo = 'ThemeHackers/kiku-link',
    [string]$PublicBase = 'https://nkmtfozqyohlzzrqjzwt.supabase.co/storage/v1/object/public/kikulink-releases'
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# The DPAPI files are only as private as their ACL: lock the folder (and
# each file written) to this user and SYSTEM, inherited protection off,
# so a copied profile tree still cannot be read by other accounts
function Set-PrivateAcl([string]$Path) {
    try {
        $sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
        $perm = if ((Get-Item -LiteralPath $Path).PSIsContainer) { '(OI)(CI)F' } else { 'F' }
        & icacls.exe $Path /inheritance:r /grant:r "*${sid}:$perm" "*S-1-5-18:$perm" | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "icacls failed on ${Path}" }
    } catch {
        Write-Warning "could not tighten the ACL on ${Path}: $($_.Exception.Message)"
    }
}

$stateDir = Join-Path $env:USERPROFILE '.kikulink'
if (-not (Test-Path -LiteralPath $stateDir -PathType Container)) {
    New-Item -ItemType Directory -Force -Path $stateDir | Out-Null
}
Set-PrivateAcl $stateDir
foreach ($existing in (Get-ChildItem -LiteralPath $stateDir -File -ErrorAction SilentlyContinue)) {
    Set-PrivateAcl $existing.FullName
}
if (-not $KeyFile) { $KeyFile = Join-Path $stateDir 'updater.key' }
if (-not $PubFile) { $PubFile = Join-Path $stateDir 'updater.pub' }
$keyDpapi = Join-Path $stateDir 'updater-key.dpapi'
$pwDpapi = Join-Path $stateDir 'updater-password.dpapi'
$pwNone = Join-Path $stateDir 'updater-password.none'

$repoName = $Repo
$repo = Split-Path $PSScriptRoot -Parent
if (-not $Import -and -not $BuildOnly) {
    $branch = (& git -C $repo branch --show-current).Trim()
    if ($LASTEXITCODE -ne 0) {
        throw 'Could not determine the current Git branch.'
    }
    if ($branch -ne 'main') {
        throw "Release publishing is only allowed from main (current branch: '$branch')."
    }
    $worktreeState = @(& git -C $repo status --porcelain --untracked-files=all)
    if ($LASTEXITCODE -ne 0) {
        throw 'Could not verify the Git working tree.'
    }
    if ($worktreeState.Count -gt 0) {
        throw "Release publishing requires a clean working tree. Commit or remove local changes first:`n$($worktreeState -join "`n")"
    }
    # Publishing (this script used directly) needs Authenticode, like
    # release.ps1: an unsigned release disables the service installer's
    # same-signer check. -BuildOnly above stays allowed unsigned.
    if ($AllowUnsigned) {
        Write-Warning 'Publishing UNSIGNED (no Authenticode): the service installer will not check signer identity. Deliberate use only.'
    } else {
        $signThumb = ($env:KIKULINK_SIGN_THUMBPRINT ?? '') -replace '\s', ''
        if (-not $signThumb) {
            throw "Authenticode signing is required to publish. Set KIKULINK_SIGN_THUMBPRINT to the thumbprint of your code-signing certificate in Cert:\CurrentUser\My (set-thumbprint.ps1 creates a self-signed one; a CA-issued OV/EV or Azure Artifact Signing certificate is trusted by Windows instead) and KIKULINK_SIGN_TIMESTAMP_URL (see .env.example), or pass -AllowUnsigned for a deliberate unsigned publish."
        }
        if (-not $env:KIKULINK_SIGN_TIMESTAMP_URL) {
            throw 'KIKULINK_SIGN_TIMESTAMP_URL must be set with KIKULINK_SIGN_THUMBPRINT (signatures need a time stamp).'
        }
    }
}
if (-not $OutDir) { $OutDir = Join-Path $repo 'target/dist' }
$OutDir = [IO.Path]::GetFullPath($OutDir)

function Save-Dpapi([string]$Plain, [string]$Path) {
    $secure = ConvertTo-SecureString -String $Plain -AsPlainText -Force
    ConvertFrom-SecureString -SecureString $secure | Set-Content -LiteralPath $Path -Encoding ascii
    Set-PrivateAcl $Path
}

function Read-Dpapi([string]$Path) {
    $encrypted = (Get-Content -Raw -LiteralPath $Path).Trim()
    $secure = ConvertTo-SecureString -String $encrypted
    $bstr = [System.Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
    try {
        return [System.Runtime.InteropServices.Marshal]::PtrToStringBSTR($bstr).Trim()
    } finally {
        [System.Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr)
    }
}

function ConvertTo-Plain([securestring]$Secure) {
    $bstr = [System.Runtime.InteropServices.Marshal]::SecureStringToBSTR($Secure)
    try {
        return [System.Runtime.InteropServices.Marshal]::PtrToStringBSTR($bstr)
    } finally {
        [System.Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr)
    }
}

function Assert-True([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
}

# The workspace version is the release version (every program takes it)
$cargoToml = Get-Content -Raw (Join-Path $repo 'Cargo.toml')
if ($cargoToml -notmatch '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
    throw 'no [workspace.package] version in Cargo.toml'
}
$version = $Matches[1]
$tag = "v$version"
$platform = @{ x64 = 'windows-x86_64'; arm64 = 'windows-aarch64' }[$Arch]

if ($Import) {
    foreach ($f in $KeyFile, $PubFile) {
        if (-not (Test-Path -LiteralPath $f -PathType Leaf)) {
            throw "Missing $f`nPut the private key at $KeyFile and its .pub at $PubFile (or pass -KeyFile/-PubFile), then run -Import again."
        }
    }
    $keyContent = (Get-Content -Raw -LiteralPath $KeyFile).Trim()
    $pubContent = (Get-Content -Raw -LiteralPath $PubFile).Trim()
    Assert-True ($keyContent.Length -gt 0) "$KeyFile is empty"
    Assert-True ($pubContent.Length -gt 0) "$PubFile is empty"

    $password = ConvertTo-Plain (Read-Host -Prompt "Password of $(Split-Path $KeyFile -Leaf) (Enter only if it has none)" -AsSecureString)

    # Prove key + password + public key on a throw-away file before storing
    # anything: a wrong password would otherwise only show at the end of a build
    $env:TAURI_SIGNING_PRIVATE_KEY = $keyContent
    [Environment]::SetEnvironmentVariable('TAURI_SIGNING_PRIVATE_KEY_PATH', $null)
    if ($password) { $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = $password }
    else { Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue }
    $cargoArgs = @('run', '--quiet', '--locked', '--manifest-path', (Join-Path $repo 'Cargo.toml'), '-p', 'sign-update', '--')
    $probe = Join-Path ([IO.Path]::GetTempPath()) "kikulink-sign-probe-$([guid]::NewGuid().ToString('N')).txt"
    Set-Content -LiteralPath $probe -Value 'probe' -Encoding ascii
    try {
        Write-Host "Checking the key pair on $version..."
        & cargo @cargoArgs sign --app-version $version $probe
        Assert-True ($LASTEXITCODE -eq 0) 'sign-update could not sign with this key: the key or its password is wrong'
        & cargo @cargoArgs verify --app-version $version --pubkey $pubContent $probe
        Assert-True ($LASTEXITCODE -eq 0) "$PubFile does not belong to this private key"
    } finally {
        Remove-Item -LiteralPath $probe, "$probe.sig" -ErrorAction SilentlyContinue
        Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY -ErrorAction SilentlyContinue
        Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue
    }

    Save-Dpapi $keyContent $keyDpapi
    if ($password) {
        Save-Dpapi $password $pwDpapi
        Remove-Item -LiteralPath $pwNone -ErrorAction SilentlyContinue
    } else {
        Set-Content -LiteralPath $pwNone -Value 'the key has no password' -Encoding ascii
        Remove-Item -LiteralPath $pwDpapi -ErrorAction SilentlyContinue
    }
    # The proven DPAPI copy is now the key's home: the plain file beside
    # it would let anyone with the folder sign anywhere. Remove it by
    # default (a custom -KeyFile elsewhere needs the explicit opt-in)
    $isDefaultKey = [IO.Path]::GetFullPath($KeyFile) -eq [IO.Path]::GetFullPath((Join-Path $stateDir 'updater.key'))
    $removedPlain = $false
    if ($DeletePlainKey -or $isDefaultKey) {
        Remove-Item -LiteralPath $KeyFile -ErrorAction SilentlyContinue
        $removedPlain = $true
    }
    Write-Host ''
    Write-Host "Key pair verified and stored under ${stateDir}:"
    Write-Host "  $(Split-Path $keyDpapi -Leaf)      (DPAPI, CurrentUser)"
    if ($password) {
        Write-Host "  $(Split-Path $pwDpapi -Leaf)      (DPAPI, CurrentUser)"
    } else {
        Write-Host "  $(Split-Path $pwNone -Leaf)      (the key has no password)"
    }
    Write-Host "  $(Split-Path $PubFile -Leaf)          the public key read at every build"
    if ($removedPlain) { Write-Host "Removed the plain key: $KeyFile (keep your offline backup)" }
    Write-Host ''
    Write-Host "Release:  pwsh installer/sign-and-publish.ps1 -Arch $Arch"
    return
}

# --- Build + publish -------------------------------------------------------
Assert-True (Test-Path -LiteralPath $keyDpapi -PathType Leaf) "No stored key: put the pair in $stateDir and run 'pwsh installer/sign-and-publish.ps1 -Import' once"
Assert-True (Test-Path -LiteralPath $PubFile -PathType Leaf) "Missing $PubFile (KIKULINK_UPDATER_PUBKEY): put it back or pass -PubFile"

$env:KIKULINK_UPDATER_PUBKEY = $PubFile
$env:TAURI_SIGNING_PRIVATE_KEY = Read-Dpapi $keyDpapi
[Environment]::SetEnvironmentVariable('TAURI_SIGNING_PRIVATE_KEY_PATH', $null)
try {
    if (Test-Path -LiteralPath $pwDpapi -PathType Leaf) {
        $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = Read-Dpapi $pwDpapi
    } else {
        Assert-True (Test-Path -LiteralPath $pwNone -PathType Leaf) "Neither $pwDpapi nor $pwNone exists: run -Import again"
        Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue
    }

    Write-Host "`n==> Build KikuLink $version | $Arch" -ForegroundColor Cyan
    Write-Host "Output: $OutDir"
    & (Join-Path $PSScriptRoot 'build-release.ps1') -Arch $Arch -OutDir $OutDir -Repo $repoName
} finally {
    Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY, Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue
}

$manifestPath = Join-Path $OutDir 'latest.json'
Assert-True (Test-Path -LiteralPath $manifestPath -PathType Leaf) "No ${manifestPath}: the build was not signed (check the key password)"
$manifest = Get-Content -Raw $manifestPath | ConvertFrom-Json -AsHashtable
Assert-True ([string]$manifest.version -eq $version) "latest.json says $($manifest.version), the workspace says $version"
$platforms = $manifest.platforms
# -AsHashtable gives a dictionary (its keys are not PSObject properties)
$hasPlatform = if ($platforms -is [System.Collections.IDictionary]) {
    $platforms.Contains([string]$platform)
} else {
    $null -ne $platforms.PSObject.Properties[$platform]
}
Assert-True $hasPlatform "latest.json has no $platform entry"
$entry = $platforms[$platform]
Assert-True (-not [string]::IsNullOrWhiteSpace([string]$entry.signature)) "latest.json has no signature for $platform"
Assert-True (([string]$entry.url).StartsWith("$PublicBase/$tag/")) "latest.json points outside $PublicBase/$tag/: $($entry.url)"

if ($BuildOnly) {
    Write-Host "`nBuilt and verified KikuLink $version ($platform); publication deferred." -ForegroundColor Green
    return
}

Write-Host "`n==> Publish release" -ForegroundColor Cyan
& (Join-Path $PSScriptRoot 'publish-supabase.ps1') -DistDir $OutDir

# Read the result back from the public bucket: what users' update check sees.
# The channels follow the version, as channelsForVersion() in the Edge Function
# (supabase/functions/publish-release/logic.ts) selects them: an alpha
# pre-release updates alpha only, any other pre-release beta and alpha, and a
# stable version all three
$manifestUrl = "$PublicBase/$tag/latest.json"
$prerelease = $version.Contains('-')
$preIds = if ($prerelease) { $version.Substring($version.IndexOf('-') + 1).Split('+')[0].Split('.') } else { @() }
$channels = if (-not $prerelease) { @('stable', 'beta', 'alpha') }
    elseif ($preIds -contains 'alpha') { @('alpha') }
    else { @('beta', 'alpha') }
$verificationNonce = [guid]::NewGuid().ToString('N')
$noCacheHeaders = @{ 'Cache-Control' = 'no-cache, no-store'; Pragma = 'no-cache' }
Write-Host "`n==> Verify published release" -ForegroundColor Cyan
Write-Host "Checking $($channels.Count) channel pointer(s)..."
foreach ($ch in $channels) {
    $channelUrl = "$PublicBase/channels/$ch.json"
    $published = Invoke-RestMethod -Uri "${channelUrl}?verify=$verificationNonce" -Headers $noCacheHeaders -TimeoutSec 60
    Assert-True ([string]$published.version -eq $version) "channels/$ch.json says $($published.version), not ${version}"
    Assert-True ([string]$published.manifest_url -eq $manifestUrl) "channels/$ch.json points at $($published.manifest_url)"
    Assert-True ([bool]$published.prerelease -eq $prerelease) "channels/$ch.json says prerelease=$($published.prerelease)"
    Write-Host "  OK  ${ch}: $version" -ForegroundColor Green
}

$remote = Invoke-RestMethod -Uri "${manifestUrl}?verify=$verificationNonce" -Headers $noCacheHeaders -TimeoutSec 60
Assert-True ([string]$remote.version -eq $version) "$manifestUrl says $($remote.version)"
$remoteEntry = $remote.platforms.PSObject.Properties[$platform].Value
Assert-True ($null -ne $remoteEntry) "$manifestUrl has no $platform entry"
Assert-True ([string]$remoteEntry.signature -eq [string]$entry.signature) "$manifestUrl carries a different signature than the local build"

$head = Invoke-WebRequest -Method Head -Uri ([string]$remoteEntry.url) -TimeoutSec 180
Assert-True ($head.StatusCode -eq 200) "$($remoteEntry.url) answered $($head.StatusCode)"

Write-Host "`nPublished KikuLink $version ($platform)" -ForegroundColor Green
Write-Host 'Channels:'
foreach ($ch in $channels) {
    Write-Host "  $PublicBase/channels/$ch.json"
}
Write-Host "  manifest: $manifestUrl"
Write-Host "  setup:    $($remoteEntry.url)"
