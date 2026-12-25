#Requires -Version 7.2
<#
.SYNOPSIS
Publishes a built KikuLink release (`target/dist`) to Cloudflare R2 via the
`kikulink-releases` Worker (`POST /publish-release`, HMAC-SHA256 signed).

.DESCRIPTION
Reuses the same DPAPI-encrypted publish token (`%USERPROFILE%\.kikulink\publish-token.dpapi`)
and release session checkpointing as `installer/publish-supabase.ps1`, without
the 50 MB per-file limit of Supabase Free.
#>
[CmdletBinding()]
param(
    [string]$DistDir,
    [string]$FunctionUrl = $(if ($env:KIKULINK_PUBLISH_URL) { $env:KIKULINK_PUBLISH_URL } else { 'https://kikulink-releases.themehackers.workers.dev/publish-release' }),
    [string]$TokenFile = $(Join-Path $env:USERPROFILE '.kikulink/publish-token.dpapi'),
    [switch]$ForceChannels,
    [switch]$NoPromote,
    [switch]$SkipSymbols,
    [switch]$NewSession,
    [ValidateRange(0, 20)]
    [int]$KeepVersions = $(if ($env:KIKULINK_KEEP_VERSIONS) { [int]$env:KIKULINK_KEEP_VERSIONS } else { 2 }),
    [long]$MaxUploadBytes = $(if ($env:KIKULINK_MAX_UPLOAD_BYTES) { [long]$env:KIKULINK_MAX_UPLOAD_BYTES } else { 256MB })
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

& (Join-Path $PSScriptRoot 'publish-supabase.ps1') `
    -DistDir $DistDir `
    -FunctionUrl $FunctionUrl `
    -TokenFile $TokenFile `
    -ForceChannels:$ForceChannels `
    -NoPromote:$NoPromote `
    -SkipSymbols:$SkipSymbols `
    -NewSession:$NewSession `
    -KeepVersions $KeepVersions `
    -MaxUploadBytes $MaxUploadBytes
