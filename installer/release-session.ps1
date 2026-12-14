<#
.SYNOPSIS
Shared release session state and artifact-verification helpers for release.ps1
and installer/publish-supabase.ps1.
#>

function Ensure-SessionMap {
    param(
        [Parameter(Mandatory)][System.Collections.IDictionary]$Parent,
        [Parameter(Mandatory)][string]$Key
    )

    if (-not $Parent.Contains($Key) -or -not ($Parent[$Key] -is [System.Collections.IDictionary])) {
        $Parent[$Key] = [ordered]@{}
    }
    return $Parent[$Key]
}

function ConvertTo-SessionHashtable {
    param([AllowNull()]$Value)

    if ($null -eq $Value) {
        return $null
    }
    if ($Value -is [System.Collections.IDictionary]) {
        $copy = [ordered]@{}
        foreach ($entry in $Value.GetEnumerator()) {
            $copy[[string]$entry.Key] = ConvertTo-SessionHashtable $entry.Value
        }
        return $copy
    }
    if ($Value -is [System.Collections.IEnumerable] -and -not ($Value -is [string])) {
        $items = New-Object 'System.Collections.Generic.List[object]'
        foreach ($item in $Value) {
            [void]$items.Add((ConvertTo-SessionHashtable $item))
        }
        return ,$items.ToArray()
    }
    return $Value
}

function Get-ReleaseSessionPath {
    param([Parameter(Mandatory)][string]$OutDir)
    return Join-Path $OutDir 'release-session.json'
}

function Get-ReleaseSessionCacheDir {
    param([Parameter(Mandatory)][string]$OutDir)
    return Join-Path $OutDir '.session-cache'
}

function Get-FileSha256Hex {
    param([Parameter(Mandatory)][string]$Path)
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Get-StringSha256Hex {
    param([AllowEmptyString()][string]$Text = '')
    $bytes = [System.Text.UTF8Encoding]::new($false).GetBytes($Text)
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $hash = $sha.ComputeHash($bytes)
        return ([System.BitConverter]::ToString($hash) -replace '-', '').ToLowerInvariant()
    } finally {
        $sha.Dispose()
    }
}

function Get-UpdaterPubKeySha256 {
    param(
        [string]$StateDir = $(Join-Path $env:USERPROFILE '.kikulink'),
        [string]$ExplicitPubKey = $env:KIKULINK_UPDATER_PUBKEY
    )

    $pubFile = Join-Path $StateDir 'updater.pub'
    $dpapiKey = Join-Path $StateDir 'updater-key.dpapi'
    if ((Test-Path -LiteralPath $dpapiKey -PathType Leaf) -and (Test-Path -LiteralPath $pubFile -PathType Leaf)) {
        $content = (Get-Content -Raw -LiteralPath $pubFile).Trim()
        if ($content) { return Get-StringSha256Hex -Text $content }
    }
    if ($ExplicitPubKey) {
        if (Test-Path -LiteralPath $ExplicitPubKey -PathType Leaf) {
            $content = (Get-Content -Raw -LiteralPath $ExplicitPubKey).Trim()
            if ($content) { return Get-StringSha256Hex -Text $content }
        }
        return Get-StringSha256Hex -Text $ExplicitPubKey.Trim()
    }
    return ''
}

function Clear-ReleaseSession {
    param(
        [Parameter(Mandatory)][string]$OutDir,
        [switch]$IncludeBuildManifests
    )

    $sessionPath = Get-ReleaseSessionPath -OutDir $OutDir
    if (Test-Path -LiteralPath $sessionPath) {
        Remove-Item -LiteralPath $sessionPath -Force -ErrorAction SilentlyContinue
    }
    $cacheDir = Get-ReleaseSessionCacheDir -OutDir $OutDir
    if (Test-Path -LiteralPath $cacheDir) {
        Remove-Item -LiteralPath $cacheDir -Recurse -Force -ErrorAction SilentlyContinue
    }
    if ($IncludeBuildManifests) {
        # Prevent stale platform entries from another commit/key from mixing into latest.json.
        foreach ($name in @('latest.json', 'channel-release.json')) {
            $p = Join-Path $OutDir $name
            if (Test-Path -LiteralPath $p) {
                Remove-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue
            }
        }
    }
}

function New-EmptyReleaseSession {
    param(
        [Parameter(Mandatory)][string]$Version,
        [Parameter(Mandatory)][string]$Tag,
        [Parameter(Mandatory)][string]$Commit,
        [string]$PublicBase = '',
        [string]$UpdaterPubKeySha256 = '',
        [string]$AuthenticodeThumbprint = '',
        [bool]$AllowUnsigned = $false
    )

    $now = (Get-Date).ToUniversalTime().ToString('o')
    return [ordered]@{
        schemaVersion          = 1
        version                = $Version
        tag                    = $Tag
        commit                 = $Commit
        publicBase             = $PublicBase
        updaterPubKeySha256    = $UpdaterPubKeySha256
        authenticodeThumbprint = $AuthenticodeThumbprint.ToUpperInvariant()
        allowUnsigned          = $AllowUnsigned
        status                 = 'in_progress'
        createdAt              = $now
        updatedAt              = $now
        completedAt            = $null
        phases                 = [ordered]@{
            build   = [ordered]@{}
            upload  = [ordered]@{
                tag         = $Tag
                functionUrl = ''
                files       = [ordered]@{}
                repacked    = [ordered]@{}
                skipped     = [ordered]@{}
            }
            promote = [ordered]@{}
            prune   = [ordered]@{}
            verify  = [ordered]@{}
        }
    }
}

function Normalize-ReleaseSession {
    param([Parameter(Mandatory)][System.Collections.IDictionary]$Session)

    $phases = Ensure-SessionMap -Parent $Session -Key 'phases'
    [void](Ensure-SessionMap -Parent $phases -Key 'build')
    $upload = Ensure-SessionMap -Parent $phases -Key 'upload'
    if (-not $upload.Contains('tag')) { $upload['tag'] = [string]($Session['tag'] ?? '') }
    if (-not $upload.Contains('functionUrl')) { $upload['functionUrl'] = '' }
    [void](Ensure-SessionMap -Parent $upload -Key 'files')
    [void](Ensure-SessionMap -Parent $upload -Key 'repacked')
    [void](Ensure-SessionMap -Parent $upload -Key 'skipped')
    [void](Ensure-SessionMap -Parent $phases -Key 'promote')
    [void](Ensure-SessionMap -Parent $phases -Key 'prune')
    [void](Ensure-SessionMap -Parent $phases -Key 'verify')
}

function Read-ReleaseSession {
    param([Parameter(Mandatory)][string]$SessionPath)

    if (-not (Test-Path -LiteralPath $SessionPath -PathType Leaf)) {
        return $null
    }
    try {
        $raw = Get-Content -Raw -LiteralPath $SessionPath -Encoding utf8
        if ([string]::IsNullOrWhiteSpace($raw)) { return $null }
        $parsed = $raw | ConvertFrom-Json -AsHashtable
        if (-not ($parsed -is [System.Collections.IDictionary])) { return $null }
        if ($parsed.Contains('schemaVersion') -and [int]$parsed['schemaVersion'] -ne 1) {
            Write-Warning "Unsupported release session schema ($($parsed['schemaVersion'])); starting a fresh session."
            return $null
        }
        $normalized = ConvertTo-SessionHashtable $parsed
        Normalize-ReleaseSession -Session $normalized
        return $normalized
    } catch {
        Write-Warning "Could not read release session (${SessionPath}): $($_.Exception.Message). Starting a fresh session."
        return $null
    }
}

function Save-ReleaseSession {
    param(
        [Parameter(Mandatory)][System.Collections.IDictionary]$Session,
        [Parameter(Mandatory)][string]$SessionPath
    )

    Normalize-ReleaseSession -Session $Session
    $Session['updatedAt'] = (Get-Date).ToUniversalTime().ToString('o')
    $dir = Split-Path -Path $SessionPath -Parent
    if ($dir -and -not (Test-Path -LiteralPath $dir -PathType Container)) {
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
    }
    $tmp = "$SessionPath.tmp.$([guid]::NewGuid().ToString('N'))"
    try {
        $json = $Session | ConvertTo-Json -Depth 10
        Set-Content -LiteralPath $tmp -Value $json -Encoding utf8NoBOM
        Move-Item -LiteralPath $tmp -Destination $SessionPath -Force
    } finally {
        if (Test-Path -LiteralPath $tmp) {
            Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
        }
    }
}

function Test-ReleaseSessionCompatibility {
    param(
        [Parameter(Mandatory)][System.Collections.IDictionary]$Session,
        [Parameter(Mandatory)][string]$Version,
        [Parameter(Mandatory)][string]$Commit,
        [Parameter(Mandatory)][string]$PublicBase,
        [AllowEmptyString()][string]$UpdaterPubKeySha256 = '',
        [AllowEmptyString()][string]$AuthenticodeThumbprint = '',
        [Parameter(Mandatory)][bool]$AllowUnsigned
    )

    if ([string]($Session['version'] ?? '') -ne $Version) {
        return [ordered]@{ Compatible = $false; Reason = "version changed ($($Session['version']) -> $Version)" }
    }
    if ([string]($Session['commit'] ?? '') -ne $Commit) {
        $oldShort = if ($Session['commit']) { ([string]$Session['commit']).Substring(0, [Math]::Min(8, ([string]$Session['commit']).Length)) } else { 'none' }
        $newShort = $Commit.Substring(0, [Math]::Min(8, $Commit.Length))
        return [ordered]@{ Compatible = $false; Reason = "Git commit changed ($oldShort -> $newShort)" }
    }
    if ([string]($Session['publicBase'] ?? '') -ne $PublicBase) {
        return [ordered]@{ Compatible = $false; Reason = 'PublicBase URL changed' }
    }
    if ([string]($Session['updaterPubKeySha256'] ?? '') -ne $UpdaterPubKeySha256) {
        return [ordered]@{ Compatible = $false; Reason = 'updater public key changed' }
    }
    if ([bool]($Session['allowUnsigned'] ?? $false) -ne $AllowUnsigned) {
        return [ordered]@{ Compatible = $false; Reason = 'Authenticode mode (-AllowUnsigned) changed' }
    }
    if ([string]($Session['authenticodeThumbprint'] ?? '') -ne $AuthenticodeThumbprint.ToUpperInvariant()) {
        return [ordered]@{ Compatible = $false; Reason = 'Authenticode certificate thumbprint changed' }
    }
    return [ordered]@{ Compatible = $true; Reason = '' }
}

function Get-ReleaseArtifactRegex {
    param([Parameter(Mandatory)][string]$Version)
    return '^KikuLink-' + [regex]::Escape($Version) + '-(?:win64|arm64)-(?:setup\.exe|setup\.exe\.sig|portable\.zip|symbols\.zip)$'
}

function Get-ReleaseArtifactFiles {
    param(
        [Parameter(Mandatory)][string]$OutDir,
        [Parameter(Mandatory)][string]$Version,
        [switch]$SkipSymbols,
        [switch]$IncludeLatestJson,
        [switch]$IncludeChannelMeta
    )

    if (-not (Test-Path -LiteralPath $OutDir -PathType Container)) {
        return @()
    }
    $artifactRegex = Get-ReleaseArtifactRegex -Version $Version
    return @(Get-ChildItem -LiteralPath $OutDir -File | Where-Object {
        ($_.Name -match $artifactRegex -and -not ($SkipSymbols -and $_.Name -like '*-symbols.zip')) -or
        ($IncludeLatestJson -and $_.Name -eq 'latest.json') -or
        ($IncludeChannelMeta -and $_.Name -eq 'channel-release.json')
    } | Sort-Object Name)
}

function Get-ArchArtifactNames {
    param(
        [Parameter(Mandatory)][string]$Version,
        [Parameter(Mandatory)][ValidateSet('x64', 'arm64')][string]$Arch
    )

    $archName = @{ x64 = 'win64'; arm64 = 'arm64' }[$Arch]
    $platform = @{ x64 = 'windows-x86_64'; arm64 = 'windows-aarch64' }[$Arch]
    return [ordered]@{
        ArchName = $archName
        Platform = $platform
        Setup    = "KikuLink-$Version-$archName-setup.exe"
        Sig      = "KikuLink-$Version-$archName-setup.exe.sig"
        Portable = "KikuLink-$Version-$archName-portable.zip"
        Symbols  = "KikuLink-$Version-$archName-symbols.zip"
    }
}

function Set-ArchBuildCompleted {
    param(
        [Parameter(Mandatory)][System.Collections.IDictionary]$Session,
        [Parameter(Mandatory)][string]$OutDir,
        [Parameter(Mandatory)][string]$Version,
        [Parameter(Mandatory)][ValidateSet('x64', 'arm64')][string]$Arch,
        [Parameter(Mandatory)][bool]$ExpectSigned
    )

    Normalize-ReleaseSession -Session $Session
    $names = Get-ArchArtifactNames -Version $Version -Arch $Arch
    $files = [ordered]@{}
    $candidates = @($names.Setup, $names.Portable, $names.Symbols)
    if ($ExpectSigned) { $candidates += $names.Sig }

    foreach ($name in $candidates) {
        $fullPath = Join-Path $OutDir $name
        if (Test-Path -LiteralPath $fullPath -PathType Leaf) {
            $item = Get-Item -LiteralPath $fullPath
            $files[$name] = [ordered]@{
                size   = [long]$item.Length
                sha256 = Get-FileSha256Hex -Path $item.FullName
            }
        }
    }

    $Session['phases']['build'][$Arch] = [ordered]@{
        status      = 'completed'
        completedAt = (Get-Date).ToUniversalTime().ToString('o')
        files       = $files
    }
}

function Test-ArchBuildVerified {
    param(
        [Parameter(Mandatory)][System.Collections.IDictionary]$Session,
        [Parameter(Mandatory)][string]$OutDir,
        [Parameter(Mandatory)][string]$Version,
        [Parameter(Mandatory)][ValidateSet('x64', 'arm64')][string]$Arch,
        [Parameter(Mandatory)][string]$PublicBase,
        [Parameter(Mandatory)][bool]$ExpectSigned
    )

    Normalize-ReleaseSession -Session $Session
    $builds = $Session['phases']['build']
    if (-not $builds.Contains($Arch) -or -not ($builds[$Arch] -is [System.Collections.IDictionary])) {
        return [ordered]@{ Verified = $false; Reason = 'not yet built in this session' }
    }
    $entry = $builds[$Arch]
    if ([string]($entry['status'] ?? '') -ne 'completed') {
        return [ordered]@{ Verified = $false; Reason = "previous attempt status: $($entry['status'])" }
    }
    if (-not $entry.Contains('files') -or -not ($entry['files'] -is [System.Collections.IDictionary])) {
        return [ordered]@{ Verified = $false; Reason = 'missing recorded build file metadata' }
    }

    $recordedFiles = $entry['files']
    $names = Get-ArchArtifactNames -Version $Version -Arch $Arch
    $required = @($names.Setup, $names.Portable)
    if ($ExpectSigned) { $required += $names.Sig }
    foreach ($req in $required) {
        if (-not $recordedFiles.Contains($req)) {
            return [ordered]@{ Verified = $false; Reason = "recorded metadata missing $req" }
        }
    }

    foreach ($fileEntry in $recordedFiles.GetEnumerator()) {
        $name = [string]$fileEntry.Key
        $meta = $fileEntry.Value
        $path = Join-Path $OutDir $name
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
            return [ordered]@{ Verified = $false; Reason = "artifact missing on disk: $name" }
        }
        $item = Get-Item -LiteralPath $path
        if ([long]$item.Length -ne [long]$meta['size']) {
            return [ordered]@{ Verified = $false; Reason = "artifact size changed: $name" }
        }
        $actualSha = Get-FileSha256Hex -Path $item.FullName
        if ($actualSha -ne ([string]$meta['sha256']).ToLowerInvariant()) {
            return [ordered]@{ Verified = $false; Reason = "artifact hash changed: $name" }
        }
    }

    $channelMetaPath = Join-Path $OutDir 'channel-release.json'
    if (-not (Test-Path -LiteralPath $channelMetaPath -PathType Leaf)) {
        return [ordered]@{ Verified = $false; Reason = 'channel-release.json missing on disk' }
    }
    try {
        $metaJson = Get-Content -Raw -LiteralPath $channelMetaPath | ConvertFrom-Json -AsHashtable
        if ([string]($metaJson['version'] ?? '') -ne $Version -or [string]($metaJson['tag'] ?? '') -ne "v$Version") {
            return [ordered]@{ Verified = $false; Reason = 'channel-release.json version mismatch' }
        }
    } catch {
        return [ordered]@{ Verified = $false; Reason = 'channel-release.json unreadable' }
    }

    if ($ExpectSigned) {
        $manifestPath = Join-Path $OutDir 'latest.json'
        if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
            return [ordered]@{ Verified = $false; Reason = 'latest.json missing on disk' }
        }
        try {
            $manifest = Get-Content -Raw -LiteralPath $manifestPath | ConvertFrom-Json -AsHashtable
            if ([string]($manifest['version'] ?? '') -ne $Version) {
                return [ordered]@{ Verified = $false; Reason = 'latest.json version mismatch' }
            }
            $platforms = $manifest['platforms']
            if (-not ($platforms -is [System.Collections.IDictionary]) -or -not $platforms.Contains($names.Platform)) {
                return [ordered]@{ Verified = $false; Reason = "latest.json missing $($names.Platform)" }
            }
            $platEntry = $platforms[$names.Platform]
            if ([string]::IsNullOrWhiteSpace([string]($platEntry['signature'] ?? ''))) {
                return [ordered]@{ Verified = $false; Reason = "latest.json $($names.Platform) missing signature" }
            }
            $expectedUrl = "$PublicBase/v$Version/$($names.Setup)"
            if ([string]($platEntry['url'] ?? '') -ne $expectedUrl) {
                return [ordered]@{ Verified = $false; Reason = "latest.json $($names.Platform) URL mismatch" }
            }
            $setupMeta = $recordedFiles[$names.Setup]
            $portableMeta = $recordedFiles[$names.Portable]
            if (([string]($platEntry['sha256'] ?? '')).ToLowerInvariant() -ne ([string]$setupMeta['sha256']).ToLowerInvariant()) {
                return [ordered]@{ Verified = $false; Reason = "latest.json $($names.Platform) setup sha256 mismatch" }
            }
            if ($platEntry.Contains('portable') -and ($platEntry['portable'] -is [System.Collections.IDictionary])) {
                $pSha = ([string]($platEntry['portable']['sha256'] ?? '')).ToLowerInvariant()
                if ($pSha -and $pSha -ne ([string]$portableMeta['sha256']).ToLowerInvariant()) {
                    return [ordered]@{ Verified = $false; Reason = "latest.json $($names.Platform) portable sha256 mismatch" }
                }
            }
        } catch {
            return [ordered]@{ Verified = $false; Reason = "latest.json parse error: $($_.Exception.Message)" }
        }
    }

    return [ordered]@{ Verified = $true; Reason = "$($recordedFiles.Count) file(s) & manifest verified on disk" }
}

function Get-PublishBindingKey {
    param(
        [Parameter(Mandatory)][string[]]$FileNames,
        [Parameter(Mandatory)][System.Collections.IDictionary]$ExpectedHashes,
        [Parameter(Mandatory)][System.Collections.IDictionary]$ExpectedSizes,
        [Parameter(Mandatory)][bool]$ShouldPromote,
        [AllowEmptyString()][string]$ManifestUrl = '',
        [AllowEmptyString()][string]$Notes = ''
    )

    $parts = @(
        "promote=$ShouldPromote"
        "url=$ManifestUrl"
        "notesSha=$(Get-StringSha256Hex -Text $Notes)"
    )
    foreach ($name in ($FileNames | Sort-Object)) {
        $parts += "$name=$($ExpectedSizes[$name]):$($ExpectedHashes[$name])"
    }
    return Get-StringSha256Hex -Text ($parts -join "`n")
}

function Format-ReleaseSessionSummary {
    param(
        [Parameter(Mandatory)][System.Collections.IDictionary]$Session,
        [Parameter(Mandatory)][string[]]$Architectures
    )

    Normalize-ReleaseSession -Session $Session
    $buildParts = foreach ($a in $Architectures) {
        $st = if ($Session['phases']['build'].Contains($a)) { [string]$Session['phases']['build'][$a]['status'] } else { 'pending' }
        "build[$a]=$st"
    }
    $uploadedCount = $Session['phases']['upload']['files'].Count
    $promoteState = if ($Session['phases']['promote'].Contains('status')) { [string]$Session['phases']['promote']['status'] } else { 'pending' }
    $pruneState = if ($Session['phases']['prune'].Contains('status')) { [string]$Session['phases']['prune']['status'] } else { 'pending' }
    $verifyState = if ($Session['phases']['verify'].Contains('status')) { [string]$Session['phases']['verify']['status'] } else { 'pending' }
    return "$($buildParts -join ', '), upload=$uploadedCount file(s), promote=$promoteState, prune=$pruneState, verify=$verifyState"
}

function Test-ReleaseSessionCompleted {
    param(
        [Parameter(Mandatory)][System.Collections.IDictionary]$Session,
        [Parameter(Mandatory)][string]$OutDir,
        [Parameter(Mandatory)][string]$Version,
        [Parameter(Mandatory)][string]$PublicBase,
        [Parameter(Mandatory)][string]$FunctionUrl,
        [Parameter(Mandatory)][string[]]$Architectures,
        [Parameter(Mandatory)][bool]$ExpectSigned,
        [Parameter(Mandatory)][bool]$NoPromote,
        [Parameter(Mandatory)][bool]$ForceChannels,
        [Parameter(Mandatory)][bool]$SkipSymbols,
        [Parameter(Mandatory)][int]$KeepVersions,
        [long]$MaxUploadBytes = 50MB
    )

    Normalize-ReleaseSession -Session $Session
    foreach ($arch in $Architectures) {
        $check = Test-ArchBuildVerified -Session $Session -OutDir $OutDir -Version $Version -Arch $arch -PublicBase $PublicBase -ExpectSigned $ExpectSigned
        if (-not $check.Verified) { return $false }
    }

    $manifestPath = Join-Path $OutDir 'latest.json'
    if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) { return $false }
    $manifestSha = Get-FileSha256Hex -Path $manifestPath

    $uploadPhase = $Session['phases']['upload']
    if ([string]($uploadPhase['tag'] ?? '') -ne "v$Version" -or [string]($uploadPhase['functionUrl'] ?? '') -ne $FunctionUrl) {
        return $false
    }
    $recordedUploads = $uploadPhase['files']
    $skippedUploads = $uploadPhase['skipped']
    $expectedUploadFiles = @(Get-ReleaseArtifactFiles -OutDir $OutDir -Version $Version -SkipSymbols:$SkipSymbols -IncludeLatestJson)
    if ($expectedUploadFiles.Count -eq 0) { return $false }
    foreach ($f in $expectedUploadFiles) {
        $actualSha = Get-FileSha256Hex -Path $f.FullName
        if ($recordedUploads.Contains($f.Name)) {
            $rec = $recordedUploads[$f.Name]
            if ([long]($rec['sourceSize'] ?? -1) -ne [long]$f.Length) { return $false }
            if (([string]($rec['sourceSha256'] ?? '')).ToLowerInvariant() -ne $actualSha) { return $false }
            continue
        }
        if ($f.Name -like '*-symbols.zip' -and $skippedUploads.Contains($f.Name)) {
            $skipRec = $skippedUploads[$f.Name]
            if ([long]($skipRec['sourceSize'] ?? -1) -eq [long]$f.Length -and
                ([string]($skipRec['sourceSha256'] ?? '')).ToLowerInvariant() -eq $actualSha -and
                [long]($skipRec['maxUploadBytes'] ?? -1) -ge $MaxUploadBytes) {
                continue
            }
        }
        return $false
    }

    if (-not $NoPromote) {
        $promo = $Session['phases']['promote']
        if ([string]($promo['status'] ?? '') -ne 'completed') { return $false }
        if ([string]($promo['tag'] ?? '') -ne "v$Version" -or [string]($promo['functionUrl'] ?? '') -ne $FunctionUrl) { return $false }
        if ($ForceChannels -and -not [bool]($promo['wasForced'] ?? $false)) { return $false }

        if ($KeepVersions -gt 0) {
            $prune = $Session['phases']['prune']
            if ([string]($prune['status'] ?? '') -ne 'completed') { return $false }
            if ([int]($prune['keepVersions'] ?? 0) -lt $KeepVersions) { return $false }
        }
    }

    $verify = $Session['phases']['verify']
    if ([string]($verify['status'] ?? '') -ne 'completed') { return $false }
    if ([string]($verify['publicBase'] ?? '') -ne $PublicBase) { return $false }
    if ([string]($verify['manifestSha256'] ?? '') -ne $manifestSha) { return $false }
    if ([bool]($verify['noPromote'] ?? $false) -ne $NoPromote) { return $false }
    if (-not $verify.Contains('architectures')) { return $false }
    $verifiedArchs = @($verify['architectures'] | ForEach-Object { [string]$_ })
    foreach ($arch in $Architectures) {
        if ($verifiedArchs -notcontains $arch) { return $false }
    }

    return $true
}
