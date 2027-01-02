<#
.SYNOPSIS
Checks a signed driver package: BlueCasterUsb's before a release takes it
(build-release.ps1 -DriverPackageDir), and that of the virtual audio cable,
BlueCasterAudio, which no release takes yet (-AudioDriverPackageDir).
Dot-source it.

.DESCRIPTION
Windows loads a kernel driver only when Microsoft signed its catalog
(docs/driver-method-dev.md, "Once driver signing is available"). Everything
is checked on this machine, without installing or loading anything:

- the three files are there
- the .sys is built for the installer's architecture
- the INF names this catalog, has a DriverVer and a model section for the
  architecture
- the audio cable's INF is for the cables' hardware ID, so that Windows can
  update the cables that exist in place. Removing and adding them instead
  would give them new stable IDs, and profiles would lose their devices
- the catalog's signature is valid, time-stamped and made by Microsoft's
  hardware program (attestation signing or WHQL), not by a test certificate or
  by the certificate that signed the submission
- signtool's kernel-mode policy accepts the .sys and the .inf against this
  catalog, so neither file changed after signing

Not checked: whether the signing certificate was revoked, and whether the
driver works. test-driver-package.ps1 tests these checks.
#>

# The signer of everything the Hardware Dev Center returns. The name alone
# proves nothing: signtool's /kp also requires a chain to a Microsoft root.
$DriverPublisher = 'Microsoft Windows Hardware Compatibility Publisher'

# signtool.exe from $env:SIGNTOOL, PATH or the newest Windows SDK; $null if none
function Find-SignTool {
    @(
        $env:SIGNTOOL
        (Get-Command signtool.exe -ErrorAction SilentlyContinue)?.Source
        Get-ChildItem (Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10/bin/*/x64/signtool.exe') -ErrorAction SilentlyContinue |
            Sort-Object { $v = $null; if ([version]::TryParse($_.Directory.Parent.Name, [ref]$v)) { $v } else { [version]'0.0' } } -Descending |
            ForEach-Object FullName
    ) | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
}

# The machine field of a PE file's COFF header ('x64', 'arm64' or the number)
function Get-PeArch([string]$Path) {
    $b = [IO.File]::ReadAllBytes($Path)
    $pe = if ($b.Length -ge 0x40 -and $b[0] -eq 0x4D -and $b[1] -eq 0x5A) { [BitConverter]::ToInt32($b, 0x3C) } else { -1 }
    if ($pe -lt 0 -or $pe + 6 -gt $b.Length -or [BitConverter]::ToUInt32($b, $pe) -ne 0x4550) {
        throw "$Path is not a Windows program file"
    }
    $machine = [BitConverter]::ToUInt16($b, $pe + 4)
    switch ($machine) {
        0x8664 { 'x64' }
        0xAA64 { 'arm64' }
        default { '0x{0:X4}' -f $machine }
    }
}

<#
Throws at the first check that fails. Returns the three files and the
driver's date and version. -Name is the package's file name (the tests also
check other drivers); -HardwareId, if given, must be one of the INF's models.
#>
function Get-CheckedDriverPackage {
    param(
        [Parameter(Mandatory)][string]$Dir,
        [Parameter(Mandatory)][ValidateSet('x64', 'arm64')][string]$Arch,
        [string]$Name = 'bluecasterusb',
        [string]$HardwareId
    )
    $inf, $sys, $cat = 'inf', 'sys', 'cat' | ForEach-Object { Join-Path $Dir "$Name.$_" }
    foreach ($f in $inf, $sys, $cat) {
        if (-not (Test-Path -LiteralPath $f -PathType Leaf)) { throw "driver package: no $f" }
    }

    $sysArch = Get-PeArch $sys
    if ($sysArch -ne $Arch) { throw "driver package: $sys is built for $sysArch, not for $Arch" }

    # Comments out: they may name other values
    $lines = @(Get-Content -LiteralPath $inf | ForEach-Object { ($_ -replace ';.*$', '').Trim() } | Where-Object { $_ })
    $text = $lines -join "`n"
    if ($text -notmatch '(?im)^DriverVer\s*=\s*(\d{1,2}/\d{1,2}/\d{4})\s*,\s*(\d+(?:\.\d+){1,3})$') {
        throw "driver package: no DriverVer with a date and a version in $inf"
    }
    $date, $version = $Matches[1], $Matches[2]
    if ($text -notmatch "(?im)^CatalogFile(\.\w+)?\s*=\s*$([regex]::Escape("$Name.cat"))$") {
        throw "driver package: $inf does not name $Name.cat as its catalog"
    }
    $decoration = @{ x64 = 'NTamd64'; arm64 = 'NTarm64' }[$Arch]
    if ($text -notmatch "(?im)^\[[^\]]+\.$decoration(\.[^\]]*)?\]") {
        throw "driver package: $inf has no models for $Arch ($decoration)"
    }
    if ($HardwareId -and $text -notmatch "(?im)^[^\[=\n]+=[^,\n]+,(.*,)?\s*$([regex]::Escape($HardwareId))\s*(,.*)?$") {
        throw "driver package: $inf is not for $HardwareId"
    }

    $sig = Get-AuthenticodeSignature -LiteralPath $cat
    if ($sig.Status -ne 'Valid') { throw "driver package: the signature of $cat is not valid ($($sig.Status))" }
    $signer = $sig.SignerCertificate.GetNameInfo('SimpleName', $false)
    if ($signer -ne $DriverPublisher) {
        throw "driver package: $cat is signed by '$signer', not by '$DriverPublisher': use the package that the Hardware Dev Center returned"
    }
    if (-not $sig.TimeStamperCertificate) { throw "driver package: the signature of $cat has no time stamp" }

    $signtool = Find-SignTool
    if (-not $signtool) { throw 'driver package: signtool.exe not found: install the Windows SDK''s signing tools (or set $env:SIGNTOOL)' }
    foreach ($f in $sys, $inf) {
        $log = & $signtool verify /kp /c $cat $f 2>&1
        if ($LASTEXITCODE -ne 0) { throw "driver package: $f does not verify against $cat (signtool: $(($log | Where-Object { "$_".Trim() }) -join ' '))" }
    }

    [pscustomobject]@{ Files = @($inf, $sys, $cat); Date = $date; Version = $version }
}

# The virtual audio cable's package. The hardware ID is audio_driver_proto's
# HARDWARE_ID, which every cable on a PC has
function Get-CheckedAudioDriverPackage {
    param(
        [Parameter(Mandatory)][string]$Dir,
        [Parameter(Mandatory)][ValidateSet('x64', 'arm64')][string]$Arch
    )
    Get-CheckedDriverPackage -Dir $Dir -Arch $Arch -Name 'bluecasteraudio' -HardwareId 'ROOT\BlueCasterAudio'
}
