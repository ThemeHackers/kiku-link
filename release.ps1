#Requires -Version 7.2
<#
.SYNOPSIS
Builds, signs, publishes, and verifies a KikuLink release from the repository root.

.DESCRIPTION
Stores and resumes per-step progress in <OutDir>\release-session.json so an
interrupted build, upload, channel promote, or verification can continue from the
last completed checkpoint. Pass -NewSession to discard prior session state and
start from scratch.

.EXAMPLE
pwsh ./release.ps1                         # build x64 + arm64, then publish once
pwsh ./release.ps1 -Arch x64               # publish x64 only
pwsh ./release.ps1 -NewSession             # clear session and rebuild/republish all
pwsh ./release.ps1 -ImportUpdaterKey       # one-time updater-key setup
pwsh ./release.ps1 -GeneratePublishToken   # one-time publish-token setup
#>
[CmdletBinding()]
param(
    [ValidateSet('both', 'x64', 'arm64')]
    [string]$Arch = 'both',
    [string]$OutDir,
    [string]$PublicBase = $(if ($env:KIKULINK_UPDATE_BASE_URL) { $env:KIKULINK_UPDATE_BASE_URL } else { 'https://nkmtfozqyohlzzrqjzwt.supabase.co/storage/v1/object/public/kikulink-releases' }),
    [string]$FunctionUrl = $(if ($env:KIKULINK_PUBLISH_URL) { $env:KIKULINK_PUBLISH_URL } else { 'https://nkmtfozqyohlzzrqjzwt.supabase.co/functions/v1/publish-release' }),
    [ValidateRange(0, 20)]
    [int]$KeepVersions = $(if ($env:KIKULINK_KEEP_VERSIONS) { [int]$env:KIKULINK_KEEP_VERSIONS } else { 5 }),
    [long]$MaxUploadBytes = $(if ($env:KIKULINK_MAX_UPLOAD_BYTES) { [long]$env:KIKULINK_MAX_UPLOAD_BYTES } else { 50MB }),
    [switch]$ImportUpdaterKey,
    [switch]$GeneratePublishToken,
    [switch]$ForceChannels,
    [switch]$NoPromote,
    [switch]$SkipSymbols,
    [switch]$AllowUnsigned,
    [switch]$NewSession
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$repo = $PSScriptRoot
if (-not $OutDir) { $OutDir = Join-Path $repo 'target/dist' }
$OutDir = [IO.Path]::GetFullPath($OutDir)
$PublicBase = $PublicBase.Trim().TrimEnd('/')
$pwsh = (Get-Command pwsh -ErrorAction Stop).Source
$signScript = Join-Path $repo 'installer/sign-and-publish.ps1'
$publishScript = Join-Path $repo 'installer/publish-supabase.ps1'
. (Join-Path $repo 'installer/release-session.ps1')

function Invoke-PwshScript([string]$Path, [string[]]$Arguments) {
    & $pwsh -NoProfile -File $Path @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$(Split-Path $Path -Leaf) failed (exit code $LASTEXITCODE)"
    }
}

if ($ImportUpdaterKey -and $GeneratePublishToken) {
    throw 'Choose either -ImportUpdaterKey or -GeneratePublishToken per run.'
}
if ($ImportUpdaterKey) {
    Invoke-PwshScript $signScript @('-Import')
    return
}
if ($GeneratePublishToken) {
    Invoke-PwshScript $publishScript @('-GenerateToken')
    return
}

$branch = (& git -C $repo branch --show-current).Trim()
if ($LASTEXITCODE -ne 0) {
    throw 'Could not determine the current Git branch.'
}
if ($branch -ne 'main') {
    throw "Release publishing is only allowed from main (current branch: '$branch'). Merge and test dev-main into main before publishing."
}
$worktreeState = @(& git -C $repo status --porcelain --untracked-files=all)
if ($LASTEXITCODE -ne 0) {
    throw 'Could not verify the Git working tree.'
}
if ($worktreeState.Count -gt 0) {
    throw "Release publishing requires a clean working tree. Commit or remove local changes first:`n$($worktreeState -join "`n")"
}

# Authenticode is required to publish: an unsigned release disables the
# service installer's same-signer check on user machines (the elevated
# setup tool then copies program files with no signature proof). Local
# builds via build.ps1/build-release.ps1 stay unsigned-capable; only
# publishing needs the certificate (or the explicit -AllowUnsigned).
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

$architectures = if ($Arch -eq 'both') { @('x64', 'arm64') } else { @($Arch) }
$versionText = Get-Content -Raw (Join-Path $repo 'Cargo.toml')
if ($versionText -notmatch '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
    throw 'No [workspace.package] version found in Cargo.toml.'
}
$version = $Matches[1]
$tag = "v$version"
$manifestPath = Join-Path $OutDir 'latest.json'
$channelMetaPath = Join-Path $OutDir 'channel-release.json'

$commit = (& git -C $repo rev-parse HEAD).Trim()
if ($LASTEXITCODE -ne 0 -or -not $commit) {
    throw 'Could not determine the current Git commit.'
}
$shortCommit = $commit.Substring(0, [Math]::Min(8, $commit.Length))
$updaterPubKeySha = Get-UpdaterPubKeySha256
$expectUpdaterSigned = [bool]$updaterPubKeySha
$authThumb = if ($AllowUnsigned) { '' } else { $signThumb.ToUpperInvariant() }

$sessionPath = Get-ReleaseSessionPath -OutDir $OutDir
if ($NewSession) {
    Clear-ReleaseSession -OutDir $OutDir -IncludeBuildManifests
    Write-Host "[session] Cleared previous session state (-NewSession)." -ForegroundColor Yellow
}

$session = Read-ReleaseSession -SessionPath $sessionPath
if ($session) {
    $compat = Test-ReleaseSessionCompatibility -Session $session -Version $version -Commit $commit `
        -PublicBase $PublicBase -UpdaterPubKeySha256 $updaterPubKeySha `
        -AuthenticodeThumbprint $authThumb -AllowUnsigned ([bool]$AllowUnsigned)
    if (-not $compat.Compatible) {
        Write-Host "[session] Starting fresh session ($($compat.Reason))." -ForegroundColor Yellow
        Clear-ReleaseSession -OutDir $OutDir -IncludeBuildManifests
        $session = $null
    }
}

if ($null -eq $session) {
    $session = New-EmptyReleaseSession -Version $version -Tag $tag -Commit $commit `
        -PublicBase $PublicBase -UpdaterPubKeySha256 $updaterPubKeySha `
        -AuthenticodeThumbprint $authThumb -AllowUnsigned ([bool]$AllowUnsigned)
    Save-ReleaseSession -Session $session -SessionPath $sessionPath
} else {
    Write-Host "`n==> Release session ($sessionPath)" -ForegroundColor Cyan
    Write-Host "  $tag ($shortCommit) | $(Format-ReleaseSessionSummary -Session $session -Architectures $architectures)"
    if (Test-ReleaseSessionCompleted -Session $session -OutDir $OutDir -Version $version `
            -PublicBase $PublicBase -FunctionUrl $FunctionUrl -Architectures $architectures `
            -ExpectSigned $expectUpdaterSigned -NoPromote ([bool]$NoPromote) `
            -ForceChannels ([bool]$ForceChannels) -SkipSymbols ([bool]$SkipSymbols) `
            -KeepVersions $KeepVersions -MaxUploadBytes $MaxUploadBytes) {
        Write-Host "`nRelease session for KikuLink $version ($shortCommit) is already completed." -ForegroundColor Green
        Write-Host "Manifest: $PublicBase/$tag/latest.json"
        Write-Host 'Pass -NewSession to rebuild and republish from scratch.' -ForegroundColor DarkGray
        return
    }
}

# Keep the release URL consistent in the manifest and in publisher validation.
$previousUpdateBase = $env:KIKULINK_UPDATE_BASE_URL
$env:KIKULINK_UPDATE_BASE_URL = $PublicBase
try {
    foreach ($targetArch in $architectures) {
        Write-Host "`n==> Build and sign $version ($targetArch)" -ForegroundColor Cyan
        $buildCheck = Test-ArchBuildVerified -Session $session -OutDir $OutDir -Version $version `
            -Arch $targetArch -PublicBase $PublicBase -ExpectSigned $expectUpdaterSigned
        if ($buildCheck.Verified) {
            Write-Host "  [session] Skipping build/sign for $targetArch ($($buildCheck.Reason))." -ForegroundColor Green
            continue
        }
        if ($session['phases']['build'].Contains($targetArch)) {
            Write-Host "  [session] Rebuilding $targetArch ($($buildCheck.Reason))." -ForegroundColor Yellow
        }
        $session['phases']['build'][$targetArch] = [ordered]@{
            status    = 'in_progress'
            startedAt = (Get-Date).ToUniversalTime().ToString('o')
        }
        Save-ReleaseSession -Session $session -SessionPath $sessionPath

        Invoke-PwshScript $signScript @(
            '-Arch', $targetArch,
            '-OutDir', $OutDir,
            '-PublicBase', $PublicBase,
            '-Repo', 'ThemeHackers/kiku-link',
            '-BuildOnly'
        )

        Set-ArchBuildCompleted -Session $session -OutDir $OutDir -Version $version `
            -Arch $targetArch -ExpectSigned $expectUpdaterSigned
        Save-ReleaseSession -Session $session -SessionPath $sessionPath
    }
} finally {
    if ($null -eq $previousUpdateBase) {
        Remove-Item Env:KIKULINK_UPDATE_BASE_URL -ErrorAction SilentlyContinue
    } else {
        $env:KIKULINK_UPDATE_BASE_URL = $previousUpdateBase
    }
}

if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
    throw "Missing $manifestPath after build."
}
if (-not (Test-Path -LiteralPath $channelMetaPath -PathType Leaf)) {
    throw "Missing $channelMetaPath after build."
}
$localManifest = Get-Content -Raw -LiteralPath $manifestPath | ConvertFrom-Json
if ([string]$localManifest.version -ne $version) {
    throw "latest.json version is $($localManifest.version), expected $version."
}
foreach ($targetArch in $architectures) {
    $platform = @{ x64 = 'windows-x86_64'; arm64 = 'windows-aarch64' }[$targetArch]
    $localEntry = $localManifest.platforms.PSObject.Properties[$platform].Value
    if ($null -eq $localEntry -or [string]::IsNullOrWhiteSpace([string]$localEntry.signature)) {
        throw "latest.json has no signed $platform entry."
    }
    if (-not ([string]$localEntry.url).StartsWith("$PublicBase/$tag/")) {
        throw "latest.json $platform URL is outside $PublicBase/$tag/."
    }
}

Write-Host "`n==> Publish complete release to Supabase" -ForegroundColor Cyan
$publishArgs = @(
    '-DistDir', $OutDir,
    '-FunctionUrl', $FunctionUrl,
    '-KeepVersions', [string]$KeepVersions,
    '-MaxUploadBytes', [string]$MaxUploadBytes
)
if ($ForceChannels) { $publishArgs += '-ForceChannels' }
if ($NoPromote) { $publishArgs += '-NoPromote' }
if ($SkipSymbols) { $publishArgs += '-SkipSymbols' }
Invoke-PwshScript $publishScript $publishArgs

# Verify the public artifacts and, unless requested otherwise, the channel pointers.
$prerelease = $version.Contains('-')
$preIds = if ($prerelease) { $version.Substring($version.IndexOf('-') + 1).Split('+')[0].Split('.') } else { @() }
$channels = if (-not $prerelease) { @('stable', 'beta', 'alpha') }
    elseif ($preIds -contains 'alpha') { @('alpha') }
    else { @('beta', 'alpha') }
$nonce = [guid]::NewGuid().ToString('N')
$headers = @{ 'Cache-Control' = 'no-cache, no-store'; Pragma = 'no-cache' }

if (-not $NoPromote) {
    Write-Host "`n==> Verify channel pointers" -ForegroundColor Cyan
    foreach ($channel in $channels) {
        $channelUrl = "$PublicBase/channels/$channel.json"
        $remoteChannel = Invoke-RestMethod -Uri "${channelUrl}?verify=$nonce" -Headers $headers -TimeoutSec 60
        if ([string]$remoteChannel.version -ne $version -or
            [string]$remoteChannel.manifest_url -ne "$PublicBase/$tag/latest.json" -or
            [bool]$remoteChannel.prerelease -ne $prerelease) {
            throw "Published channels/$channel.json does not match $version."
        }
        Write-Host "  OK  $channel -> $version" -ForegroundColor Green
    }
}

$remoteManifestUrl = "$PublicBase/$tag/latest.json"
$remoteManifest = Invoke-RestMethod -Uri "${remoteManifestUrl}?verify=$nonce" -Headers $headers -TimeoutSec 60
if ([string]$remoteManifest.version -ne $version) {
    throw "$remoteManifestUrl reports version $($remoteManifest.version), expected $version."
}
foreach ($targetArch in $architectures) {
    $platform = @{ x64 = 'windows-x86_64'; arm64 = 'windows-aarch64' }[$targetArch]
    $localEntry = $localManifest.platforms.PSObject.Properties[$platform].Value
    $remoteProperty = $remoteManifest.platforms.PSObject.Properties[$platform]
    if ($null -eq $remoteProperty -or [string]$remoteProperty.Value.signature -ne [string]$localEntry.signature) {
        throw "$remoteManifestUrl has a missing or mismatched $platform signature."
    }
    $head = Invoke-WebRequest -Method Head -Uri ([string]$remoteProperty.Value.url) -TimeoutSec 180
    if ($head.StatusCode -ne 200) {
        throw "$($remoteProperty.Value.url) answered HTTP $($head.StatusCode)."
    }
    Write-Host "  OK  $platform artifact is reachable" -ForegroundColor Green
}

Write-Host "`nPublished KikuLink $version ($($architectures -join ', '))." -ForegroundColor Green
Write-Host "Manifest: $remoteManifestUrl"

$sessionAfterPublish = Read-ReleaseSession -SessionPath $sessionPath
if ($sessionAfterPublish) { $session = $sessionAfterPublish }
$manifestSha = Get-FileSha256Hex -Path $manifestPath
$verifiedArchs = New-Object 'System.Collections.Generic.List[string]'
$prevVerify = $session['phases']['verify']
if ([string]($prevVerify['manifestSha256'] ?? '') -eq $manifestSha -and $prevVerify.Contains('architectures')) {
    foreach ($existingArch in @($prevVerify['architectures'])) {
        if ($existingArch -and -not $verifiedArchs.Contains([string]$existingArch)) {
            $verifiedArchs.Add([string]$existingArch)
        }
    }
}
foreach ($targetArch in $architectures) {
    if (-not $verifiedArchs.Contains($targetArch)) {
        $verifiedArchs.Add($targetArch)
    }
}
$session['phases']['verify'] = [ordered]@{
    status         = 'completed'
    architectures  = @($verifiedArchs)
    manifestSha256 = $manifestSha
    noPromote      = [bool]$NoPromote
    publicBase     = $PublicBase
    completedAt    = (Get-Date).ToUniversalTime().ToString('o')
}
if ($NoPromote) {
    $session['status'] = 'uploaded_not_promoted'
    $session['completedAt'] = $null
} else {
    $session['status'] = 'completed'
    $session['completedAt'] = (Get-Date).ToUniversalTime().ToString('o')
}
Save-ReleaseSession -Session $session -SessionPath $sessionPath
Write-Host "Session:  $sessionPath ($($session['status']))" -ForegroundColor DarkGray
