<#
.SYNOPSIS
Publishes a built KikuLink release (`target/dist`) to Supabase Storage via the
`publish-release` Edge Function (HMAC-SHA256 signed, zero S3/admin keys on PC).

.DESCRIPTION
One-time setup (stores your publish token encrypted with Windows DPAPI under
`%USERPROFILE%\.kikulink\publish-token.dpapi`, outside the git repository):

    pwsh installer/publish-supabase.ps1 -GenerateToken   # generates a 256-bit token & saves it
    # or if you already created KIKULINK_PUBLISH_TOKEN in Supabase:
    pwsh installer/publish-supabase.ps1 -SaveToken

Release workflow (single command, no AWS CLI or keys needed on the command line):

    pwsh installer/publish-supabase.ps1 -DistDir target/dist

How it works:
  1. Signs `{ action: "sign", version, tag, files }` with HMAC-SHA256 + Unix
     timestamp (`KIKULINK_PUBLISH_TOKEN` is never transmitted on the wire).
  2. Streams each artifact directly to Supabase Storage via short-lived Signed
     Upload URLs (HTTP PUT, raw binary, immutable cache headers).
  3. Calls `{ action: "promote", ... }` so the Edge Function verifies all files
     and `latest.json`, then updates `channels/{stable|beta|alpha}.json` with best-effort rollback if a pointer write fails.

The bucket's per-file limit (50 MB on Supabase Free) is handled automatically:
a *-symbols.zip that is too large is repacked with LZMA, and skipped with a
warning if it still does not fit. Use -NoPromote to upload without touching the
channel pointers. A build without latest.json is uploaded but never promoted:
a channel must not point at a manifest that does not exist.

The project's 1 GB storage is kept bounded too: after a successful promote the
oldest `v<version>/` folders are deleted, keeping the newest -KeepVersions
(default 3) plus any tag still referenced by `channels/*.json`. Use
-KeepVersions 0 to disable pruning, or -SkipSymbols to keep only the files the
installer and updater need in the bucket (archive symbols elsewhere).
#>
[CmdletBinding()]
param(
    [string]$DistDir,
    [string]$FunctionUrl = $(if ($env:KIKULINK_PUBLISH_URL) { $env:KIKULINK_PUBLISH_URL } else { 'https://nkmtfozqyohlzzrqjzwt.supabase.co/functions/v1/publish-release' }),
    [string]$TokenFile = $(Join-Path $env:USERPROFILE '.kikulink/publish-token.dpapi'),
    [switch]$SaveToken,
    [switch]$GenerateToken,
    [switch]$ForceChannels,
    [switch]$NoPromote,
    [switch]$SkipSymbols,
    [ValidateRange(0, 20)]
    [int]$KeepVersions = $(if ($env:KIKULINK_KEEP_VERSIONS) { [int]$env:KIKULINK_KEEP_VERSIONS } else { 3 }),
    [long]$MaxUploadBytes = $(if ($env:KIKULINK_MAX_UPLOAD_BYTES) { [long]$env:KIKULINK_MAX_UPLOAD_BYTES } else { 50MB })
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# Lock the token folder and file to this user and SYSTEM (see
# sign-and-publish.ps1's copy): DPAPI blobs keep their meaning only
# while other accounts cannot read them in the first place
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

function Save-ProtectedToken([string]$PlainToken, [string]$Path) {
    $trimmed = $PlainToken.Trim()
    if ($trimmed.Length -lt 16) {
        throw 'Token must be at least 16 characters (recommended: 64 hex chars via -GenerateToken).'
    }
    $dir = Split-Path -Path $Path -Parent
    if ($dir -and -not (Test-Path -LiteralPath $dir)) {
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
    }
    $secure = ConvertTo-SecureString -String $trimmed -AsPlainText -Force
    $encrypted = ConvertFrom-SecureString -SecureString $secure
    Set-Content -LiteralPath $Path -Value $encrypted -Encoding ascii
    if ($dir) { Set-PrivateAcl $dir }
    Set-PrivateAcl $Path
}

function Read-ProtectedToken([string]$Path) {
    if ($env:KIKULINK_PUBLISH_TOKEN -and $env:KIKULINK_PUBLISH_TOKEN.Trim().Length -gt 0) {
        return $env:KIKULINK_PUBLISH_TOKEN.Trim()
    }
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "No publish token found. Run 'pwsh installer/publish-supabase.ps1 -GenerateToken' (or -SaveToken), or set `$env:KIKULINK_PUBLISH_TOKEN."
    }
    $encrypted = (Get-Content -Raw -LiteralPath $Path).Trim()
    $secure = ConvertTo-SecureString -String $encrypted
    $bstr = [System.Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
    try {
        return [System.Runtime.InteropServices.Marshal]::PtrToStringBSTR($bstr).Trim()
    } finally {
        [System.Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr)
    }
}

if ($GenerateToken) {
    $bytes = New-Object byte[] 32
    $rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
    try {
        $rng.GetBytes($bytes)
    } finally {
        $rng.Dispose()
    }
    $newToken = ([System.BitConverter]::ToString($bytes) -replace '-', '').ToLowerInvariant()
    Save-ProtectedToken -PlainToken $newToken -Path $TokenFile
    Write-Host "`n==> Publish token ready" -ForegroundColor Cyan
    Write-Host "Saved 256-bit token (DPAPI-encrypted) to: $TokenFile" -ForegroundColor Green
    Write-Host ''
    Write-Host 'Next, set this secret on your Supabase project once:'
    Write-Host "  supabase secrets set KIKULINK_PUBLISH_TOKEN=$newToken"
    Write-Host '  supabase functions deploy publish-release'
    return
}

if ($SaveToken) {
    $secure = Read-Host -Prompt 'Enter KIKULINK_PUBLISH_TOKEN' -AsSecureString
    $bstr = [System.Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
    try {
        $plain = [System.Runtime.InteropServices.Marshal]::PtrToStringBSTR($bstr)
    } finally {
        [System.Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr)
    }
    Save-ProtectedToken -PlainToken $plain -Path $TokenFile
    Write-Host "`n==> Publish token ready" -ForegroundColor Cyan
    Write-Host "Saved token (DPAPI-encrypted) to: $TokenFile" -ForegroundColor Green
    return
}

$repo = Split-Path $PSScriptRoot -Parent
$branch = (& git -C $repo branch --show-current).Trim()
if ($LASTEXITCODE -ne 0) {
    throw 'Could not determine the current Git branch.'
}
if ($branch -ne 'main') {
    throw "Publishing is only allowed from main (current branch: '$branch')."
}
$worktreeState = @(& git -C $repo status --porcelain --untracked-files=all)
if ($LASTEXITCODE -ne 0) {
    throw 'Could not verify the Git working tree.'
}
if ($worktreeState.Count -gt 0) {
    throw "Publishing requires a clean working tree. Commit or remove local changes first:`n$($worktreeState -join "`n")"
}
if (-not $DistDir) { $DistDir = Join-Path $repo 'target/dist' }
$DistDir = [IO.Path]::GetFullPath($DistDir)

$channelMetaPath = Join-Path $DistDir 'channel-release.json'
if (-not (Test-Path -LiteralPath $channelMetaPath -PathType Leaf)) {
    throw "Missing ${channelMetaPath}. Run installer/build-release.ps1 first."
}
$channelMeta = Get-Content -Raw -LiteralPath $channelMetaPath -Encoding utf8 | ConvertFrom-Json
$version = [string]$channelMeta.version
$tag = [string]$channelMeta.tag
if (-not $version -or -not $tag) {
    throw "Invalid ${channelMetaPath}: missing version or tag."
}

$token = Read-ProtectedToken -Path $TokenFile

function Compute-HmacSha256Hex([string]$Secret, [string]$Timestamp, [byte[]]$BodyBytes) {
    $utf8 = [System.Text.UTF8Encoding]::new($false)
    $prefixBytes = $utf8.GetBytes("${Timestamp}.")
    $message = New-Object byte[] ($prefixBytes.Length + $BodyBytes.Length)
    [System.Buffer]::BlockCopy($prefixBytes, 0, $message, 0, $prefixBytes.Length)
    [System.Buffer]::BlockCopy($BodyBytes, 0, $message, $prefixBytes.Length, $BodyBytes.Length)

    $hmac = [System.Security.Cryptography.HMACSHA256]::new($utf8.GetBytes($Secret))
    try {
        $sig = $hmac.ComputeHash($message)
        return ([System.BitConverter]::ToString($sig) -replace '-', '').ToLowerInvariant()
    } finally {
        $hmac.Dispose()
    }
}

function Invoke-PublishFunction([hashtable]$Payload) {
    $utf8 = [System.Text.UTF8Encoding]::new($false)
    $json = $Payload | ConvertTo-Json -Depth 6 -Compress
    $bodyBytes = $utf8.GetBytes($json)
    $ts = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds().ToString()
    $sig = Compute-HmacSha256Hex -Secret $token -Timestamp $ts -BodyBytes $bodyBytes

    $headers = @{
        'x-publish-timestamp' = $ts
        'x-publish-signature' = $sig
    }
    try {
        return Invoke-RestMethod -Method Post -Uri $FunctionUrl -Headers $headers -ContentType 'application/json; charset=utf-8' -Body $bodyBytes -TimeoutSec 60
    } catch {
        $detail = $_.Exception.Message
        if ($_.ErrorDetails -and $_.ErrorDetails.Message) {
            $detail = "$detail -- $($_.ErrorDetails.Message)"
        }
        throw "Edge Function call ($($Payload.action)) failed: $detail"
    }
}

# The tar that writes a zip with LZMA: Windows' own bsdtar (System32\tar.exe).
# The GNU tar that Git for Windows puts on PATH when PowerShell is started from
# Git Bash reads zips but cannot write them and has no --options, so it must not
# be picked up: prefer System32, then any bsdtar on PATH. KIKULINK_TAR overrides.
function Find-Bsdtar {
    $candidates = @()
    if ($env:KIKULINK_TAR) { $candidates += $env:KIKULINK_TAR }
    $candidates += (Join-Path $env:SystemRoot 'System32\tar.exe')
    $candidates += @(Get-Command tar -All -ErrorAction SilentlyContinue | ForEach-Object { $_.Source })
    foreach ($candidate in $candidates) {
        if (-not $candidate -or -not (Test-Path -LiteralPath $candidate -PathType Leaf)) { continue }
        $version = (& $candidate --version 2>&1 | Out-String)
        if ($LASTEXITCODE -eq 0 -and $version -match 'bsdtar') { return $candidate }
    }
    throw 'no bsdtar found (Windows ships one as %SystemRoot%\System32\tar.exe): cannot repack the symbols zip with LZMA. Set $env:KIKULINK_TAR to a bsdtar, or publish with -SkipSymbols.'
}

# Repacks a zip with LZMA (smaller than Deflate) into another zip, keeping the
# entry names. bsdtar writes the archive; no extra tools are needed.
function New-LzmaZip([string]$SourceZip, [string]$DestinationZip) {
    $tar = Find-Bsdtar
    $work = Join-Path ([IO.Path]::GetTempPath()) ("kikulink-repack-" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Force -Path $work | Out-Null
    try {
        Expand-Archive -LiteralPath $SourceZip -DestinationPath $work -Force
        $entries = @(Get-ChildItem -LiteralPath $work -File -Recurse | ForEach-Object {
            $_.FullName.Substring($work.Length).TrimStart([char[]]@('\', '/')) -replace '\\', '/'
        })
        if ($entries.Count -eq 0) {
            throw "no files in $SourceZip"
        }
        Remove-Item -LiteralPath $DestinationZip -Force -ErrorAction SilentlyContinue
        & $tar -a -cf $DestinationZip --options zip:compression=lzma -C $work @entries
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $DestinationZip -PathType Leaf)) {
            throw "tar failed to create $DestinationZip (exit code $LASTEXITCODE)"
        }
        $packed = @(& $tar -tf $DestinationZip)
        if ($LASTEXITCODE -ne 0) {
            throw "tar failed to list $DestinationZip"
        }
        $missing = @($entries | Where-Object { $_ -notin $packed })
        if ($missing.Count -gt 0) {
            throw "repacked zip is missing: $($missing -join ', ')"
        }
    } finally {
        Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
    }
}

# Collect release artifacts in $DistDir
$uploadFiles = @()
$versionFiles = @(Get-ChildItem -LiteralPath $DistDir -File | Where-Object {
    $_.Name -like "KikuLink-$version-*" -and
    -not ($SkipSymbols -and $_.Name -like '*-symbols.zip')
} | Sort-Object Name)
if ($versionFiles.Count -eq 0) {
    if ($SkipSymbols) {
        throw "No KikuLink-$version-* files (other than symbols) found in $DistDir."
    }
    throw "No KikuLink-$version-* files found in $DistDir."
}
$uploadFiles += $versionFiles

$latestJsonPath = Join-Path $DistDir 'latest.json'
$hasLatestJson = Test-Path -LiteralPath $latestJsonPath -PathType Leaf
if ($hasLatestJson) {
    $uploadFiles += (Get-Item -LiteralPath $latestJsonPath)
} else {
    Write-Warning 'No latest.json found (unsigned build): in-app updates will not work, and the channel pointers will not be promoted.'
}

# Respect the bucket's per-file limit. The setup and the portable zip are
# required; an oversized symbols zip is optional and gets repacked or skipped.
$fileNames = @()
$fileMap = @{}
$tempUploads = @()
$limitMb = [math]::Round($MaxUploadBytes / 1MB, 1)
foreach ($f in $uploadFiles) {
    $source = $f
    if ($f.Length -gt $MaxUploadBytes) {
        if ($f.Name -like '*-symbols.zip') {
            Write-Warning "$($f.Name) is $('{0:N1}' -f ($f.Length / 1MB)) MB, over the $limitMb MB upload limit: repacking with LZMA..."
            $tempZip = Join-Path ([IO.Path]::GetTempPath()) ("kikulink-upload-" + [guid]::NewGuid().ToString('N') + ".zip")
            try {
                New-LzmaZip -SourceZip $f.FullName -DestinationZip $tempZip
                $packed = Get-Item -LiteralPath $tempZip
                if ($packed.Length -gt $MaxUploadBytes) {
                    throw "still $('{0:N1}' -f ($packed.Length / 1MB)) MB after LZMA"
                }
                $source = $packed
                $tempUploads += $tempZip
                Write-Host "  Repacked $($f.Name): $('{0:N1}' -f ($f.Length / 1MB)) MB -> $('{0:N1}' -f ($packed.Length / 1MB)) MB"
            } catch {
                Write-Warning "Skipping optional $($f.Name): $($_.Exception.Message)"
                Remove-Item -LiteralPath $tempZip -Force -ErrorAction SilentlyContinue
                continue
            }
        } else {
            throw "$($f.Name) is $('{0:N1}' -f ($f.Length / 1MB)) MB, over the $limitMb MB upload limit, and only *-symbols.zip can be repacked."
        }
    }
    $fileNames += $f.Name
    $fileMap[$f.Name] = $source
}
if ($fileNames.Count -eq 0) {
    throw "No uploadable release file found in $DistDir."
}

Write-Host "`n==> Upload KikuLink $tag" -ForegroundColor Cyan
Write-Host "Requesting signed upload URLs for $($fileNames.Count) file(s)..."

# Bound to the promote call below: the Edge Function refuses to promote
# anything whose uploaded bytes do not hash (small files) and size
# (all files) to what was sent from here
$expectedHashes = @{}
$expectedSizes = @{}

try {
    $signResp = Invoke-PublishFunction @{
        action  = 'sign'
        version = $version
        tag     = $tag
        files   = $fileNames
    }

    foreach ($u in $signResp.uploads) {
        $local = $fileMap[$u.name]
        $mb = '{0:N1}' -f ($local.Length / 1MB)
        Write-Host ("  Uploading {0,-55} {1,7} MB" -f $u.name, $mb) -ForegroundColor DarkGray
        $putHeaders = @{
            'cache-control' = [string]$u.cacheControl
            'x-upsert'      = 'true'
        }
        try {
            Invoke-RestMethod -Method Put -Uri ([string]$u.signedUrl) -InFile $local.FullName -ContentType ([string]$u.contentType) -Headers $putHeaders -TimeoutSec 600 | Out-Null
        } catch {
            $detail = $_.Exception.Message
            if ($_.ErrorDetails -and $_.ErrorDetails.Message) {
                $detail = "$detail -- $($_.ErrorDetails.Message)"
            }
            throw "Upload failed for $($u.name): $detail"
        }
        $expectedHashes[[string]$u.name] = (Get-FileHash -LiteralPath $local.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        $expectedSizes[[string]$u.name] = [long]$local.Length
    }
} finally {
    foreach ($t in $tempUploads) {
        Remove-Item -LiteralPath $t -Force -ErrorAction SilentlyContinue
    }
}

$shouldPromote = -not $NoPromote -and $hasLatestJson
if (-not $shouldPromote) {
    $reason = if ($NoPromote) { '-NoPromote' } else { 'no latest.json (unsigned build)' }
    Write-Host "`nUploaded KikuLink $tag to Supabase Storage." -ForegroundColor Green
    Write-Host "Channels not promoted: $reason"
    Write-Host "Files: $($fileNames.Count)"
    return
}

Write-Host "`n==> Verify artifacts and promote channels" -ForegroundColor Cyan
$promoteResp = Invoke-PublishFunction @{
    action        = 'promote'
    version       = $version
    tag           = $tag
    url           = [string]$channelMeta.url
    notes         = [string]$channelMeta.notes
    expectedFiles = $fileNames
    expectedHashes = $expectedHashes
    expectedSizes = $expectedSizes
    forceChannels = [bool]$ForceChannels
}

Write-Host "`nPublished KikuLink $($promoteResp.tag)!" -ForegroundColor Green
if ($promoteResp.updatedChannels -and $promoteResp.updatedChannels.Count -gt 0) {
    Write-Host "  Updated channels: $($promoteResp.updatedChannels -join ', ')"
}
if ($promoteResp.skippedChannels -and $promoteResp.skippedChannels.Count -gt 0) {
    foreach ($s in $promoteResp.skippedChannels) {
        Write-Host "  Skipped channel '$($s.channel)' (current $($s.currentVersion) > $version)"
    }
}
Write-Host "  Public manifest: $($promoteResp.manifestUrl)"

# Keep the 1 GB Free-plan bucket bounded. The function never deletes the
# release just published or one a channel still points at. A pruning failure
# must not turn a successful publish into a failed command.
if ($KeepVersions -gt 0) {
    Write-Host "`n==> Prune old releases (keep $KeepVersions plus channel-referenced)" -ForegroundColor Cyan
    try {
        $pruneResp = Invoke-PublishFunction @{
            action  = 'prune'
            version = $version
            tag     = $tag
            keep    = $KeepVersions
        }
        $deleted = @($pruneResp.deletedTags)
        if ($deleted.Count -gt 0) {
            Write-Host "  Deleted old releases: $($deleted -join ', ') ($($pruneResp.deletedFiles) files)"
        } else {
            Write-Host '  No old releases to delete.'
        }
        foreach ($failure in @($pruneResp.failedTags)) {
            if ($failure) {
                Write-Warning "Could not prune $($failure.tag): $($failure.error)"
            }
        }
    } catch {
        Write-Warning "Published $tag, but pruning old releases failed: $($_.Exception.Message)"
    }
}
