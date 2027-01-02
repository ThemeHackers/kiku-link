<#
.SYNOPSIS
Tests the checks in driver-package.ps1. Changes nothing on the PC and needs no
administrator rights:

    pwsh installer/test-driver-package.ps1

.DESCRIPTION
No signed BlueCasterUsb or BlueCasterAudio package exists yet, so the tests
take a driver that is in Windows' driver store and was signed by the same
Microsoft publisher. They copy it to a temporary folder, then break one thing at a time. A PC without
such a driver runs only the tests that need no signature, and says so
(-RequireSigned: fails instead).
#>
[CmdletBinding()]
param([switch]$RequireSigned)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. (Join-Path $PSScriptRoot 'driver-package.ps1')

$root = Join-Path ([IO.Path]::GetTempPath()) "bc-driver-package-$PID"
$failed = 0

function Test-Case([string]$What, [string]$Expect, [scriptblock]$Do) {
    $got = try { & $Do | Out-Null; '' } catch { "$_" }
    $ok = if ($Expect) { $got -match $Expect } else { -not $got }
    if (-not $ok) { $script:failed++ }
    Write-Host ("{0}  {1}{2}" -f $(if ($ok) { 'ok    ' } else { 'FAILED' }), $What, $(if ($ok) { '' } else { ": '$got'" }))
}

# A minimal PE header: enough for Get-PeArch
function New-Pe([string]$Path, [uint16]$Machine) {
    $b = [byte[]]::new(0x100)
    $b[0] = 0x4D; $b[1] = 0x5A; $b[0x3C] = 0x80; $b[0x80] = 0x50; $b[0x81] = 0x45
    [BitConverter]::GetBytes($Machine).CopyTo($b, 0x84)
    [IO.File]::WriteAllBytes($Path, $b)
}

function New-Unsigned([string]$Tag, [string]$Inf, [uint16]$Machine = 0x8664, [string]$Name = 'bluecasterusb') {
    $d = Join-Path $root $Tag
    New-Item -ItemType Directory -Force $d | Out-Null
    New-Pe (Join-Path $d "$Name.sys") $Machine
    Set-Content (Join-Path $d "$Name.inf") $Inf
    Set-Content (Join-Path $d "$Name.cat") 'not a catalog'
    $d
}

# A driver of the store whose INF, .sys and .cat share one name
function Find-SignedPackage {
    $store = Join-Path $env:SystemRoot 'System32\DriverStore\FileRepository'
    foreach ($d in Get-ChildItem $store -Directory) {
        $sys = @(Get-ChildItem $d.FullName -Filter *.sys -File)
        if ($sys.Count -ne 1) { continue }
        $base = $sys[0].BaseName
        $inf, $cat = 'inf', 'cat' | ForEach-Object { Join-Path $d.FullName "$base.$_" }
        if (-not (Test-Path $inf) -or -not (Test-Path $cat)) { continue }
        $sig = Get-AuthenticodeSignature -LiteralPath $cat
        if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.GetNameInfo('SimpleName', $false) -ne $DriverPublisher) { continue }
        $arch = Get-PeArch $sys[0].FullName
        if ($arch -notin 'x64', 'arm64') { continue }
        # Some INFs of the store keep their models or catalog in other forms
        try { Get-CheckedDriverPackage -Dir $d.FullName -Arch $arch -Name $base | Out-Null } catch { Write-Verbose "$base`: $_"; continue }
        return [pscustomobject]@{ Dir = $d.FullName; Name = $base; Arch = $arch }
    }
}

$good = @'
[Version]
CatalogFile = bluecasterusb.cat
DriverVer = 12/24/2026,1.2.3.4 ; comment
[BlueCaster.NTamd64.10.0...19041]
'@

try {
    $d = New-Unsigned 'plain' $good
    Test-Case 'an unsigned catalog is refused' 'signature of .* is not valid' { Get-CheckedDriverPackage $d x64 }
    Test-Case 'the .sys of another architecture is refused' 'built for x64, not for arm64' { Get-CheckedDriverPackage $d arm64 }
    $d = New-Unsigned 'models' $good 0xAA64
    Test-Case 'an INF without models for the architecture is refused' 'no models for arm64' { Get-CheckedDriverPackage $d arm64 }
    $d = New-Unsigned 'ver' ($good -replace '(?m)^DriverVer.*$', '; DriverVer = 12/24/2026,1.2.3.4')
    Test-Case 'an INF without DriverVer is refused' 'no DriverVer' { Get-CheckedDriverPackage $d x64 }
    $d = New-Unsigned 'cat' ($good -replace 'bluecasterusb\.cat', 'other.cat')
    Test-Case 'an INF with another catalog is refused' 'does not name bluecasterusb\.cat' { Get-CheckedDriverPackage $d x64 }
    foreach ($ext in 'inf', 'sys', 'cat') {
        $d = New-Unsigned "no-$ext" $good
        Remove-Item (Join-Path $d "bluecasterusb.$ext")
        Test-Case "a package without its .$ext is refused" "no .*\.$ext" { Get-CheckedDriverPackage $d x64 }
    }

    # The virtual audio cable: its real INF, filled in as the driver's build
    # does. It passes every check up to the signature
    $inx = Get-Content -Raw (Join-Path $PSScriptRoot '../drivers/bluecaster-audio/bluecasteraudio.inx')
    $inx = $inx -replace '(?m)^DriverVer[ \t]*=[ \t]*(?=\r?$)', 'DriverVer = 12/24/2026,1.2.3.4'
    foreach ($arch in @(@('x64', 'amd64', 0x8664), @('arm64', 'arm64', 0xAA64))) {
        $audio = $inx.Replace('$ARCH$', $arch[1])
        $d = New-Unsigned "audio-$($arch[0])" $audio $arch[2] 'bluecasteraudio'
        Test-Case "the audio cable's INF passes for $($arch[0]), its unsigned catalog is refused" 'signature of .* is not valid' {
            Get-CheckedAudioDriverPackage $d $arch[0]
        }
    }
    Test-Case 'the audio cable''s .sys of another architecture is refused' 'built for arm64, not for x64' { Get-CheckedAudioDriverPackage $d x64 }
    $audio = $inx.Replace('$ARCH$', 'amd64')
    foreach ($other in 'ROOT\BlueCasterAudio2', 'ROOT\OtherAudio') {
        $d = New-Unsigned 'audio-id' ($audio -replace '(?m)ROOT\\BlueCasterAudio(?=\r?$)', $other) 0x8664 'bluecasteraudio'
        Test-Case "an audio cable INF for $other is refused" 'is not for ROOT\\BlueCasterAudio' { Get-CheckedAudioDriverPackage $d x64 }
    }
    $d = New-Unsigned 'usb-as-audio' $good
    Test-Case 'the USB driver''s package is not taken for the audio cable''s' 'no .*bluecasteraudio\.inf' { Get-CheckedAudioDriverPackage $d x64 }

    $signed = Find-SignedPackage
    if (-not $signed) {
        if ($RequireSigned) { $failed++ }
        Write-Warning 'no driver signed by Microsoft''s hardware program in the driver store: the tests with a real signature did not run'
    } else {
        $n, $a = $signed.Name, $signed.Arch
        function Copy-Signed([string]$Tag) {
            $to = Join-Path $root $Tag
            New-Item -ItemType Directory -Force $to | Out-Null
            foreach ($ext in 'inf', 'sys', 'cat') {
                [IO.File]::WriteAllBytes((Join-Path $to "$n.$ext"), [IO.File]::ReadAllBytes((Join-Path $signed.Dir "$n.$ext")))
            }
            $to
        }
        $d = Copy-Signed 'signed'
        Test-Case 'a package signed by Microsoft is accepted' '' { Get-CheckedDriverPackage $d $a -Name $n }
        Test-Case 'but not for another hardware ID' 'is not for ROOT' { Get-CheckedDriverPackage $d $a -Name $n -HardwareId 'ROOT\BlueCasterAudio' }
        $d = Copy-Signed 'inf-changed'
        Add-Content (Join-Path $d "$n.inf") '; changed'
        Test-Case 'an INF changed after signing is refused' '\.inf does not verify' { Get-CheckedDriverPackage $d $a -Name $n }
        $d = Copy-Signed 'sys-changed'
        $sys = Join-Path $d "$n.sys"
        $b = [IO.File]::ReadAllBytes($sys)
        $b[$b.Length / 2] = $b[$b.Length / 2] -bxor 1
        [IO.File]::WriteAllBytes($sys, $b)
        Test-Case 'a .sys changed after signing is refused' '\.sys does not verify' { Get-CheckedDriverPackage $d $a -Name $n }
        # Valid and trusted, but not from the hardware program: Windows' own
        $own = Get-ChildItem (Join-Path $env:SystemRoot 'System32\CatRoot\{F750E6C3-38EE-11D1-85E5-00C04FC295EE}') -Filter *.cat |
            Where-Object {
                $s = Get-AuthenticodeSignature -LiteralPath $_.FullName
                $s.Status -eq 'Valid' -and $s.SignerCertificate.GetNameInfo('SimpleName', $false) -ne $DriverPublisher
            } | Select-Object -First 1
        $d = Copy-Signed 'other-signer'
        [IO.File]::WriteAllBytes((Join-Path $d "$n.cat"), [IO.File]::ReadAllBytes($own.FullName))
        Test-Case 'a catalog from another signer is refused' "is signed by '.*', not by" { Get-CheckedDriverPackage $d $a -Name $n }
    }
} finally {
    if (Test-Path $root) { Remove-Item -Recurse -Force $root }
}
if ($failed) { throw "$failed failed" }
# Else signtool's exit code of the last refused package is this script's
exit 0
