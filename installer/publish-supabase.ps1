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
-KeepVersions 0 to disable pruning, -SkipSymbols to keep only the files the
installer and updater need in the bucket (archive symbols elsewhere), or
-NewSession to clear recorded upload/promote/prune session state.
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
    [switch]$NewSession,
    [ValidateRange(0, 20)]
    [int]$KeepVersions = $(if ($env:KIKULINK_KEEP_VERSIONS) { [int]$env:KIKULINK_KEEP_VERSIONS } else { 5 }),
    [long]$MaxUploadBytes = $(if ($env:KIKULINK_MAX_UPLOAD_BYTES) { [long]$env:KIKULINK_MAX_UPLOAD_BYTES } else { 50MB })
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

. (Join-Path $PSScriptRoot 'release-session.ps1')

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

$gitCommit = (& git -C $repo rev-parse HEAD).Trim()
if ($LASTEXITCODE -ne 0 -or -not $gitCommit) {
    throw 'Could not determine the current Git commit.'
}

$sessionPath = Get-ReleaseSessionPath -OutDir $DistDir
$sessionCacheDir = Get-ReleaseSessionCacheDir -OutDir $DistDir
$session = if ($NewSession) {
    $existing = Read-ReleaseSession -SessionPath $sessionPath
    if ($existing -and [string]$existing['version'] -eq $version -and [string]$existing['tag'] -eq $tag -and [string]$existing['commit'] -eq $gitCommit) {
        Write-Host '[session] Clearing publish state in release session (-NewSession).' -ForegroundColor Yellow
        $existing['status'] = 'in_progress'
        $existing['completedAt'] = $null
        $existing['phases']['upload'] = [ordered]@{ tag = $tag; functionUrl = $FunctionUrl; files = [ordered]@{}; repacked = [ordered]@{}; skipped = [ordered]@{} }
        $existing['phases']['promote'] = [ordered]@{}
        $existing['phases']['prune'] = [ordered]@{}
        $existing['phases']['verify'] = [ordered]@{}
        $existing
    } else {
        $null
    }
} else {
    Read-ReleaseSession -SessionPath $sessionPath
}
if ($NewSession -and (Test-Path -LiteralPath $sessionCacheDir)) {
    Remove-Item -LiteralPath $sessionCacheDir -Recurse -Force -ErrorAction SilentlyContinue
}
if ($null -eq $session -or [string]$session['version'] -ne $version -or [string]$session['tag'] -ne $tag -or [string]$session['commit'] -ne $gitCommit) {
    $session = New-EmptyReleaseSession -Version $version -Tag $tag -Commit $gitCommit
}
Normalize-ReleaseSession -Session $session
$uploadPhase = $session['phases']['upload']
if ([string]$uploadPhase['tag'] -ne $tag -or [string]$uploadPhase['functionUrl'] -ne $FunctionUrl) {
    $session['phases']['upload'] = [ordered]@{
        tag         = $tag
        functionUrl = $FunctionUrl
        files       = [ordered]@{}
        repacked    = [ordered]@{}
        skipped     = [ordered]@{}
    }
    $session['phases']['promote'] = [ordered]@{}
    $session['phases']['prune'] = [ordered]@{}
    $uploadPhase = $session['phases']['upload']
    if (Test-Path -LiteralPath $sessionCacheDir) {
        Remove-Item -LiteralPath $sessionCacheDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
$uploadPhase['tag'] = $tag
$uploadPhase['functionUrl'] = $FunctionUrl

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
$versionFiles = @(Get-ReleaseArtifactFiles -OutDir $DistDir -Version $version -SkipSymbols:$SkipSymbols)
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

# Respect the bucket's per-file limit and skip files already uploaded cleanly
# in the current session (matching local SHA-256 and byte length).
$fileNames = @()
$pendingNames = @()
$skippedNames = @()
$fileMap = @{}
$sourceMeta = @{}
$expectedHashes = @{}
$expectedSizes = @{}
$limitMb = [math]::Round($MaxUploadBytes / 1MB, 1)
$recordedFiles = $uploadPhase['files']
$skippedOptional = $uploadPhase['skipped']

foreach ($f in $uploadFiles) {
    $sourceSize = [long]$f.Length
    $sourceSha = Get-FileSha256Hex -Path $f.FullName
    if ($recordedFiles.Contains($f.Name) -and ($recordedFiles[$f.Name] -is [System.Collections.IDictionary])) {
        $rec = $recordedFiles[$f.Name]
        $recSourceSize = [long]($rec['sourceSize'] ?? -1)
        $recSourceSha = ([string]($rec['sourceSha256'] ?? '')).ToLowerInvariant()
        $recUploadSize = [long]($rec['uploadSize'] ?? -1)
        $recUploadSha = ([string]($rec['uploadSha256'] ?? '')).ToLowerInvariant()
        if ($recSourceSize -eq $sourceSize -and $recSourceSha -eq $sourceSha -and $recUploadSize -ge 0 -and $recUploadSize -le $MaxUploadBytes -and $recUploadSha) {
            if ($skippedOptional.Contains($f.Name)) {
                $skippedOptional.Remove($f.Name)
            }
            $fileNames += $f.Name
            $skippedNames += $f.Name
            $expectedHashes[$f.Name] = $recUploadSha
            $expectedSizes[$f.Name] = $recUploadSize
            continue
        }
    }

    $uploadSource = $f
    $uploadSize = $sourceSize
    $uploadSha = $sourceSha
    if ($f.Length -gt $MaxUploadBytes) {
        if ($f.Name -like '*-symbols.zip') {
            if ($skippedOptional.Contains($f.Name) -and ($skippedOptional[$f.Name] -is [System.Collections.IDictionary])) {
                $skipRec = $skippedOptional[$f.Name]
                if ([long]($skipRec['sourceSize'] ?? -1) -eq $sourceSize -and
                    ([string]($skipRec['sourceSha256'] ?? '')).ToLowerInvariant() -eq $sourceSha -and
                    [long]($skipRec['maxUploadBytes'] ?? -1) -ge $MaxUploadBytes) {
                    Write-Host "  [session] Skipping oversized optional $($f.Name) (still $([string]($skipRec['repackedMb'] ?? $limitMb)) MB > $limitMb MB after LZMA)" -ForegroundColor DarkGray
                    continue
                }
            }
            $repackedMap = $uploadPhase['repacked']
            $cachedUsed = $false
            if ($repackedMap.Contains($f.Name) -and ($repackedMap[$f.Name] -is [System.Collections.IDictionary])) {
                $rep = $repackedMap[$f.Name]
                $cacheFileName = [string]($rep['cacheFile'] ?? '')
                $cachePath = if ($cacheFileName) { Join-Path $sessionCacheDir $cacheFileName } else { '' }
                if ($cachePath -and (Test-Path -LiteralPath $cachePath -PathType Leaf) -and
                    [long]($rep['sourceSize'] ?? -1) -eq $sourceSize -and
                    ([string]($rep['sourceSha256'] ?? '')).ToLowerInvariant() -eq $sourceSha) {
                    $cachedItem = Get-Item -LiteralPath $cachePath
                    $repUploadSize = [long]($rep['uploadSize'] ?? -1)
                    if ([long]$cachedItem.Length -eq $repUploadSize -and $repUploadSize -le $MaxUploadBytes) {
                        $cachedSha = Get-FileSha256Hex -Path $cachedItem.FullName
                        if ($cachedSha -eq ([string]($rep['uploadSha256'] ?? '')).ToLowerInvariant()) {
                            $uploadSource = $cachedItem
                            $uploadSize = $repUploadSize
                            $uploadSha = $cachedSha
                            $cachedUsed = $true
                            Write-Host "  [session] Reusing cached LZMA $($f.Name) ($('{0:N1}' -f ($uploadSize / 1MB)) MB)" -ForegroundColor DarkGray
                        }
                    }
                }
            }
            if (-not $cachedUsed) {
                Write-Warning "$($f.Name) is $('{0:N1}' -f ($f.Length / 1MB)) MB, over the $limitMb MB upload limit: repacking with LZMA..."
                if (-not (Test-Path -LiteralPath $sessionCacheDir -PathType Container)) {
                    New-Item -ItemType Directory -Force -Path $sessionCacheDir | Out-Null
                }
                $cachedZip = Join-Path $sessionCacheDir $f.Name
                try {
                    New-LzmaZip -SourceZip $f.FullName -DestinationZip $cachedZip
                    $packed = Get-Item -LiteralPath $cachedZip
                    if ($packed.Length -gt $MaxUploadBytes) {
                        $packedMb = '{0:N1}' -f ($packed.Length / 1MB)
                        $skippedOptional[$f.Name] = [ordered]@{
                            sourceSize     = $sourceSize
                            sourceSha256   = $sourceSha
                            maxUploadBytes = $MaxUploadBytes
                            repackedSize   = [long]$packed.Length
                            repackedMb     = $packedMb
                            skippedAt      = (Get-Date).ToUniversalTime().ToString('o')
                        }
                        throw "still $packedMb MB after LZMA"
                    }
                    if ($skippedOptional.Contains($f.Name)) {
                        $skippedOptional.Remove($f.Name)
                    }
                    $uploadSource = $packed
                    $uploadSize = [long]$packed.Length
                    $uploadSha = Get-FileSha256Hex -Path $packed.FullName
                    $uploadPhase['repacked'][$f.Name] = [ordered]@{
                        sourceSize   = $sourceSize
                        sourceSha256 = $sourceSha
                        cacheFile    = $f.Name
                        uploadSize   = $uploadSize
                        uploadSha256 = $uploadSha
                    }
                    Save-ReleaseSession -Session $session -SessionPath $sessionPath
                    Write-Host "  Repacked $($f.Name): $('{0:N1}' -f ($f.Length / 1MB)) MB -> $('{0:N1}' -f ($packed.Length / 1MB)) MB"
                } catch {
                    Write-Warning "Skipping optional $($f.Name): $($_.Exception.Message)"
                    Remove-Item -LiteralPath $cachedZip -Force -ErrorAction SilentlyContinue
                    if ($uploadPhase['repacked'].Contains($f.Name)) {
                        $uploadPhase['repacked'].Remove($f.Name)
                    }
                    Save-ReleaseSession -Session $session -SessionPath $sessionPath
                    continue
                }
            }
        } else {
            throw "$($f.Name) is $('{0:N1}' -f ($f.Length / 1MB)) MB, over the $limitMb MB upload limit, and only *-symbols.zip can be repacked."
        }
    }
    if ($skippedOptional.Contains($f.Name)) {
        $skippedOptional.Remove($f.Name)
    }

    $fileNames += $f.Name
    $pendingNames += $f.Name
    $fileMap[$f.Name] = $uploadSource
    $sourceMeta[$f.Name] = [ordered]@{
        sourceSize   = $sourceSize
        sourceSha256 = $sourceSha
        uploadSize   = $uploadSize
        uploadSha256 = $uploadSha
    }
    $expectedHashes[$f.Name] = $uploadSha
    $expectedSizes[$f.Name] = $uploadSize
}
if ($fileNames.Count -eq 0) {
    throw "No uploadable release file found in $DistDir."
}

Write-Host "`n==> Upload KikuLink $tag" -ForegroundColor Cyan
if ($pendingNames.Count -eq 0) {
    Write-Host "  [session] All $($fileNames.Count) file(s) already uploaded and match local hashes; skipping upload." -ForegroundColor Green
} else {
    if ($skippedNames.Count -gt 0) {
        Write-Host "  [session] Skipping $($skippedNames.Count) already-uploaded file(s): $($skippedNames -join ', ')" -ForegroundColor DarkGray
    }
    Write-Host "Requesting signed upload URLs for $($pendingNames.Count) file(s)..."

    $signResp = Invoke-PublishFunction @{
        action  = 'sign'
        version = $version
        tag     = $tag
        files   = $pendingNames
    }

    foreach ($u in @($signResp.uploads)) {
        $name = [string]$u.name
        $local = $fileMap[$name]
        $meta = $sourceMeta[$name]
        $mb = '{0:N1}' -f ($local.Length / 1MB)
        Write-Host ("  Uploading {0,-55} {1,7} MB" -f $name, $mb) -ForegroundColor DarkGray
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
            throw "Upload failed for ${name}: $detail"
        }

        $uploadPhase['files'][$name] = [ordered]@{
            sourceSize   = [long]$meta['sourceSize']
            sourceSha256 = [string]$meta['sourceSha256']
            uploadSize   = [long]$meta['uploadSize']
            uploadSha256 = [string]$meta['uploadSha256']
            uploadedAt   = (Get-Date).ToUniversalTime().ToString('o')
        }
        if ($uploadPhase['repacked'].Contains($name)) {
            $uploadPhase['repacked'].Remove($name)
        }
        Save-ReleaseSession -Session $session -SessionPath $sessionPath
    }
}

if (Test-Path -LiteralPath $sessionCacheDir) {
    Remove-Item -LiteralPath $sessionCacheDir -Recurse -Force -ErrorAction SilentlyContinue
}
$uploadPhase['repacked'] = [ordered]@{}
Save-ReleaseSession -Session $session -SessionPath $sessionPath

$shouldPromote = -not $NoPromote -and $hasLatestJson
if (-not $shouldPromote) {
    $reason = if ($NoPromote) { '-NoPromote' } else { 'no latest.json (unsigned build)' }
    Write-Host "`nUploaded KikuLink $tag to Supabase Storage." -ForegroundColor Green
    Write-Host "Channels not promoted: $reason"
    Write-Host "Files: $($fileNames.Count)"
    return
}

$bindingKey = Get-PublishBindingKey -FileNames $fileNames -ExpectedHashes $expectedHashes -ExpectedSizes $expectedSizes `
    -ShouldPromote $shouldPromote -ManifestUrl ([string]$channelMeta.url) -Notes ([string]$channelMeta.notes)

Write-Host "`n==> Verify artifacts and promote channels" -ForegroundColor Cyan
$promoState = $session['phases']['promote']
$alreadyPromoted = ([string]($promoState['status'] ?? '') -eq 'completed') -and
    ([string]($promoState['tag'] ?? '') -eq $tag) -and
    ([string]($promoState['functionUrl'] ?? '') -eq $FunctionUrl) -and
    ([string]($promoState['bindingKey'] ?? '') -eq $bindingKey) -and
    (-not $ForceChannels -or [bool]($promoState['wasForced'] ?? $false))

if ($alreadyPromoted) {
    Write-Host '  [session] Channels already promoted for exact manifest & uploaded artifacts; skipping promote.' -ForegroundColor Green
    $updatedChannels = @(if ($promoState.Contains('updatedChannels') -and $null -ne $promoState['updatedChannels']) { $promoState['updatedChannels'] })
    if ($updatedChannels.Count -gt 0) {
        Write-Host "  Updated channels: $($updatedChannels -join ', ')"
    }
    Write-Host "  Public manifest: $($promoState['manifestUrl'])"
} else {
    try {
        $promoteResp = Invoke-PublishFunction @{
            action         = 'promote'
            version        = $version
            tag            = $tag
            url            = [string]$channelMeta.url
            notes          = [string]$channelMeta.notes
            expectedFiles  = $fileNames
            expectedHashes = $expectedHashes
            expectedSizes  = $expectedSizes
            forceChannels  = [bool]$ForceChannels
        }
    } catch {
        $errMsg = $_.Exception.Message
        if ($skippedNames.Count -gt 0 -and $errMsg -match 'missing uploaded file\(s\)|uploaded objects do not match the binding') {
            $invalidated = @()
            foreach ($cand in $skippedNames) {
                if ($errMsg -match [regex]::Escape($cand)) {
                    $uploadPhase['files'].Remove($cand)
                    $invalidated += $cand
                }
            }
            if ($invalidated.Count -eq 0) {
                foreach ($cand in $skippedNames) {
                    $uploadPhase['files'].Remove($cand)
                }
                $invalidated = $skippedNames
            }
            $session['phases']['promote'] = [ordered]@{}
            Save-ReleaseSession -Session $session -SessionPath $sessionPath
            Write-Warning "[session] Remote verification rejected resumed upload(s); invalidated session records for: $($invalidated -join ', '). Re-run to re-upload them."
        }
        throw
    }

    $updatedCh = @(if ($null -ne $promoteResp.PSObject.Properties['updatedChannels'] -and $null -ne $promoteResp.updatedChannels) { $promoteResp.updatedChannels })
    $skippedCh = @(if ($null -ne $promoteResp.PSObject.Properties['skippedChannels'] -and $null -ne $promoteResp.skippedChannels) { $promoteResp.skippedChannels })
    $session['phases']['promote'] = [ordered]@{
        status          = 'completed'
        tag             = $tag
        functionUrl     = $FunctionUrl
        bindingKey      = $bindingKey
        wasForced       = [bool]$ForceChannels
        manifestUrl     = [string]$promoteResp.manifestUrl
        updatedChannels = $updatedCh
        skippedChannels = $skippedCh
        completedAt     = (Get-Date).ToUniversalTime().ToString('o')
    }
    $session['phases']['prune'] = [ordered]@{}
    Save-ReleaseSession -Session $session -SessionPath $sessionPath

    Write-Host "`nPublished KikuLink $($promoteResp.tag)!" -ForegroundColor Green
    if ($updatedCh.Count -gt 0) {
        Write-Host "  Updated channels: $($updatedCh -join ', ')"
    }
    if ($skippedCh.Count -gt 0) {
        foreach ($s in $skippedCh) {
            Write-Host "  Skipped channel '$($s.channel)' (current $($s.currentVersion) > $version)"
        }
    }
    Write-Host "  Public manifest: $($promoteResp.manifestUrl)"
}

# Keep the 1 GB Free-plan bucket bounded. The function never deletes the
# release just published or one a channel still points at. A pruning failure
# must not turn a successful publish into a failed command.
if ($KeepVersions -gt 0) {
    $pruneState = $session['phases']['prune']
    $alreadyPruned = ([string]($pruneState['status'] ?? '') -eq 'completed') -and
        ([string]($pruneState['tag'] ?? '') -eq $tag) -and
        ([string]($pruneState['functionUrl'] ?? '') -eq $FunctionUrl) -and
        ([string]($pruneState['bindingKey'] ?? '') -eq $bindingKey) -and
        ([int]($pruneState['keepVersions'] ?? 0) -ge $KeepVersions)
    if ($alreadyPruned) {
        Write-Host "`n==> Prune old releases (keep $KeepVersions plus channel-referenced)" -ForegroundColor Cyan
        Write-Host '  [session] Already pruned for this release; skipping.' -ForegroundColor Green
    } else {
        Write-Host "`n==> Prune old releases (keep $KeepVersions plus channel-referenced)" -ForegroundColor Cyan
        try {
            $pruneResp = Invoke-PublishFunction @{
                action  = 'prune'
                version = $version
                tag     = $tag
                keep    = $KeepVersions
            }
            $deleted = @(if ($null -ne $pruneResp.PSObject.Properties['deletedTags'] -and $null -ne $pruneResp.deletedTags) { $pruneResp.deletedTags })
            if ($deleted.Count -gt 0) {
                Write-Host "  Deleted old releases: $($deleted -join ', ') ($($pruneResp.deletedFiles) files)"
            } else {
                Write-Host '  No old releases to delete.'
            }
            $rawFailed = @(if ($null -ne $pruneResp.PSObject.Properties['failedTags'] -and $null -ne $pruneResp.failedTags) { $pruneResp.failedTags })
            $pruneFailures = @($rawFailed | Where-Object { $_ })
            foreach ($failure in $pruneFailures) {
                Write-Warning "Could not prune $($failure.tag): $($failure.error)"
            }
            $hasIndexError = ($null -ne $pruneResp.PSObject.Properties['releaseIndexError']) -and [bool]$pruneResp.releaseIndexError
            if ($pruneFailures.Count -eq 0 -and -not $hasIndexError) {
                $session['phases']['prune'] = [ordered]@{
                    status       = 'completed'
                    tag          = $tag
                    functionUrl  = $FunctionUrl
                    bindingKey   = $bindingKey
                    keepVersions = $KeepVersions
                    completedAt  = (Get-Date).ToUniversalTime().ToString('o')
                }
                Save-ReleaseSession -Session $session -SessionPath $sessionPath
            }
        } catch {
            Write-Warning "Published $tag, but pruning old releases failed: $($_.Exception.Message)"
        }
    }
}
