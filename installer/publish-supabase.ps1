<#
.SYNOPSIS
Publishes a built BlueCaster release (`target/dist`) to Supabase Storage via the
`publish-release` Edge Function (HMAC-SHA256 signed, zero S3/admin keys on PC).

.DESCRIPTION
One-time setup (stores your publish token encrypted with Windows DPAPI under
`%USERPROFILE%\.bluecaster\publish-token.dpapi`, outside the git repository):

    pwsh installer/publish-supabase.ps1 -GenerateToken   # generates a 256-bit token & saves it
    # or if you already created BLUECASTER_PUBLISH_TOKEN in Supabase:
    pwsh installer/publish-supabase.ps1 -SaveToken

Release workflow (single command, no AWS CLI or keys needed on the command line):

    pwsh installer/publish-supabase.ps1 -DistDir target/dist

How it works:
  1. Signs `{ action: "sign", version, tag, files }` with HMAC-SHA256 + Unix
     timestamp (`BLUECASTER_PUBLISH_TOKEN` is never transmitted on the wire).
  2. Streams each artifact directly to Supabase Storage via short-lived Signed
     Upload URLs (HTTP PUT, raw binary, immutable cache headers).
  3. Calls `{ action: "promote", ... }` so the Edge Function verifies all files
     and `latest.json`, then atomically updates `channels/{stable|beta|alpha}.json`.
#>
[CmdletBinding()]
param(
    [string]$DistDir,
    [string]$FunctionUrl = $(if ($env:BLUECASTER_PUBLISH_URL) { $env:BLUECASTER_PUBLISH_URL } else { 'https://nkmtfozqyohlzzrqjzwt.supabase.co/functions/v1/publish-release' }),
    [string]$TokenFile = $(Join-Path $env:USERPROFILE '.bluecaster/publish-token.dpapi'),
    [switch]$SaveToken,
    [switch]$GenerateToken,
    [switch]$ForceChannels
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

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
}

function Read-ProtectedToken([string]$Path) {
    if ($env:BLUECASTER_PUBLISH_TOKEN -and $env:BLUECASTER_PUBLISH_TOKEN.Trim().Length -gt 0) {
        return $env:BLUECASTER_PUBLISH_TOKEN.Trim()
    }
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "No publish token found. Run 'pwsh installer/publish-supabase.ps1 -GenerateToken' (or -SaveToken), or set `$env:BLUECASTER_PUBLISH_TOKEN."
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
    Write-Host "Saved new 256-bit publish token (DPAPI-encrypted) to: $TokenFile"
    Write-Host ''
    Write-Host 'Next, set this secret on your Supabase project once:'
    Write-Host "  supabase secrets set BLUECASTER_PUBLISH_TOKEN=$newToken"
    Write-Host '  supabase functions deploy publish-release'
    return
}

if ($SaveToken) {
    $secure = Read-Host -Prompt 'Enter BLUECASTER_PUBLISH_TOKEN' -AsSecureString
    $bstr = [System.Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
    try {
        $plain = [System.Runtime.InteropServices.Marshal]::PtrToStringBSTR($bstr)
    } finally {
        [System.Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr)
    }
    Save-ProtectedToken -PlainToken $plain -Path $TokenFile
    Write-Host "Saved publish token (DPAPI-encrypted) to: $TokenFile"
    return
}

$repo = Split-Path $PSScriptRoot -Parent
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

# Collect release artifacts in $DistDir
$uploadFiles = @()
$versionFiles = @(Get-ChildItem -LiteralPath $DistDir -File | Where-Object { $_.Name -like "BlueCaster-$version-*" } | Sort-Object Name)
if ($versionFiles.Count -eq 0) {
    throw "No BlueCaster-$version-* files found in $DistDir."
}
$uploadFiles += $versionFiles

$latestJsonPath = Join-Path $DistDir 'latest.json'
if (Test-Path -LiteralPath $latestJsonPath -PathType Leaf) {
    $uploadFiles += (Get-Item -LiteralPath $latestJsonPath)
} else {
    Write-Warning 'No latest.json found (unsigned build): in-app updates will not work for this release.'
}

$fileNames = @($uploadFiles | ForEach-Object { $_.Name })
$fileMap = @{}
foreach ($f in $uploadFiles) { $fileMap[$f.Name] = $f }

Write-Host "Publishing BlueCaster $tag via Edge Function ($FunctionUrl)"
Write-Host "  Requesting signed upload URLs for $($fileNames.Count) file(s)..."

$signResp = Invoke-PublishFunction @{
    action  = 'sign'
    version = $version
    tag     = $tag
    files   = $fileNames
}

foreach ($u in $signResp.uploads) {
    $local = $fileMap[$u.name]
    $mb = '{0:N1}' -f ($local.Length / 1MB)
    Write-Host "  Uploading $($u.name) ($mb MB) -> $($u.path)"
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
}

Write-Host '  Verifying artifacts & promoting channel manifests on server...'
$promoteResp = Invoke-PublishFunction @{
    action        = 'promote'
    version       = $version
    tag           = $tag
    url           = [string]$channelMeta.url
    notes         = [string]$channelMeta.notes
    expectedFiles = $fileNames
    forceChannels = [bool]$ForceChannels
}

Write-Host ''
Write-Host "Published BlueCaster $($promoteResp.tag)!"
if ($promoteResp.updatedChannels -and $promoteResp.updatedChannels.Count -gt 0) {
    Write-Host "  Updated channels: $($promoteResp.updatedChannels -join ', ')"
}
if ($promoteResp.skippedChannels -and $promoteResp.skippedChannels.Count -gt 0) {
    foreach ($s in $promoteResp.skippedChannels) {
        Write-Host "  Skipped channel '$($s.channel)' (current $($s.currentVersion) > $version)"
    }
}
Write-Host "  Public manifest: $($promoteResp.manifestUrl)"
