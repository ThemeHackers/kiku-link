<#
.SYNOPSIS
Builds the release files of KikuLink for one architecture: the installer
(Inno Setup, installer/KikuLink.iss), the portable zip and the updater
manifest.

.DESCRIPTION
Run on the release machine from any folder (PowerShell 7):

    pwsh installer/build-release.ps1 -Arch x64
    pwsh installer/build-release.ps1 -Arch arm64   # adds to latest.json

-SkipBuild packages an existing target/<triple>/release tree, for example one
cross-compiled with `cargo xwin build`, instead of running `cargo build` again.

Writes to target/dist (or -OutDir):

    KikuLink-<version>-win64-setup.exe        (arm64: -arm64-setup.exe)
    KikuLink-<version>-win64-setup.exe.sig    updater signature
    KikuLink-<version>-win64-portable.7z
    KikuLink-<version>-win64-symbols.7z       .pdb files, to read crash dumps
    latest.json                             updater manifest of this release

Updater signing (see installer/README.md): TAURI_SIGNING_PRIVATE_KEY (the
private key file's path or content; or TAURI_SIGNING_PRIVATE_KEY_PATH) and
TAURI_SIGNING_PRIVATE_KEY_PASSWORD sign the installer with tools/sign-update
(the Tauri CLI's format, so keys made by `tauri signer generate` keep
working); KIKULINK_UPDATER_PUBKEY (the .pub file's path or content) is built
into kikulink.exe so that it accepts only updates signed with that key.
Without them the build still works, but its in-app update stays off (the
update check only shows the release page, as the portable version). Neither
key is part of the repository.

Code signing (Authenticode, see installer/README.md):
KIKULINK_SIGN_THUMBPRINT (the SHA-1 thumbprint of a code signing
certificate in the current user's certificate store) and
KIKULINK_SIGN_TIMESTAMP_URL (an RFC 3161 time-stamp server) sign every
program in the package with that one certificate. The script then checks
each signature. A signed set-up tool of the service add-on copies only files
signed with the tool's own certificate; an unsigned build skips that check.
signtool.exe comes from the Windows SDK (or $env:SIGNTOOL).

KikuLink driver (-DriverPackageDir, off by default): the folder of a
KikuLinkUsb package that Microsoft already signed for this architecture
(kikulinkusb.inf, .sys and .cat). The Package step checks the package
(installer/driver-package.ps1) and puts it into the driver folder beside
kikulink-driver.exe, in the installer and the portable zip. Without it the
release has no driver folder.

Virtual audio cable (-AudioDriverPackageDir, off by default): the folder of a
signed KikuLinkAudio package. The Package step only checks the package: the
cable is a feature of developer mode, no installer can install its driver yet,
and the release stays without it.

Steps (-Step, default All):

    Programs   build the programs and lay out the package folder (stage-<arch>
               under -OutDir), the licence documents and the symbols zip
    Package    sign the programs (KIKULINK_SIGN_THUMBPRINT) or check the
               signatures they already carry, then the portable zip and the
               installer, from the package folder of the Programs step
    Updater    the updater signature (.sig) of the installer in -OutDir and
               latest.json, on the release machine
    All        the three in turn

A Programs step on its own builds KIKULINK_UPDATER_PUBKEY into the window
without the private key: the Updater step then signs the installer and checks
the signature with the same public key.


Needs: Rust (with the target), the submodules under extern/, cargo-about
(cargo install cargo-about), and Inno Setup 7.1.0 (winget install
JRSoftware.InnoSetup.7 --version 7.1.0; ISCC.exe is found in its default
folders, on PATH or in $env:ISCC). No Node.js, pnpm or WebView2: the window
(kikulink.exe, package kikulink-ui) is a Rust program like the others.
#>
[CmdletBinding()]
param(
    [ValidateSet('x64', 'arm64')]
    [string]$Arch = 'x64',
    [string]$OutDir,
    # Package an existing target/<triple>/release tree (for a cross-compiled
    # build, e.g. `cargo xwin build`) instead of running `cargo build` again
    [switch]$SkipBuild,
    # Release notes file (defaults to installer/release-notes/v<version>.md if present)
    [string]$NotesFile,
    # GitHub repository (owner/name) recorded in licenses/README.txt and release page links
    [string]$Repo = 'ThemeHackers/kiku-link',
    # Public HTTPS base URL of the Cloudflare R2 release Worker hosting releases (no trailing slash)
    [string]$UpdateBaseUrl = $(if ($env:KIKULINK_UPDATE_BASE_URL) { $env:KIKULINK_UPDATE_BASE_URL } else { 'https://kikulink-releases.themehackers.workers.dev' }),
    [ValidateSet('All', 'Programs', 'Package', 'Updater')]
    [string]$Step = 'All',
    # Optional KikuLinkUsb driver package signed by Microsoft, for -Arch
    [string]$DriverPackageDir,
    # A KikuLinkAudio package signed by Microsoft, for -Arch: checked only
    [string]$AudioDriverPackageDir
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

. (Join-Path $PSScriptRoot 'driver-package.ps1')
$driverPackage = $null
if ($DriverPackageDir) {
    $driverPackage = Get-CheckedDriverPackage -Dir ([IO.Path]::GetFullPath($DriverPackageDir, $PWD.Path)) -Arch $Arch
    Write-Host "KikuLink driver $($driverPackage.Version) of $($driverPackage.Date), signed by Microsoft"
}

# PowerShell variable names are case-insensitive: the local $repo below would
# otherwise overwrite the -Repo parameter (a local path would end up in the
# release's repository URLs). Keep the repository name before the shadowing.
$RepoName = $Repo
$repo = Split-Path $PSScriptRoot -Parent
# The licence texts of what the window embeds besides Rust crates (the Fluent
# UI System Icons)
$uiLicenses = Join-Path $repo 'app/src/ui/LICENSES'
if (-not $OutDir) { $OutDir = Join-Path $repo 'target/dist' }
$OutDir = [IO.Path]::GetFullPath($OutDir)
. (Join-Path $PSScriptRoot 'release-session.ps1')

$triple = @{ x64 = 'x86_64-pc-windows-msvc'; arm64 = 'aarch64-pc-windows-msvc' }[$Arch]
$platform = @{ x64 = 'windows-x86_64'; arm64 = 'windows-aarch64' }[$Arch]
$archName = @{ x64 = 'win64'; arm64 = 'arm64' }[$Arch]
$repoUrl = "https://github.com/$RepoName"
$downloadBase = $UpdateBaseUrl.Trim().TrimEnd('/')

function Invoke-Checked([string]$what, [scriptblock]$cmd) {
    & $cmd
    if ($LASTEXITCODE -ne 0) { throw "$what failed (exit code $LASTEXITCODE)" }
}

function Write-Stage([string]$text) {
    Write-Host ''
    Write-Host "==> $text" -ForegroundColor Cyan
}

# Prefer Windows System32 bsdtar over Git Bash GNU tar (GNU tar cannot write .7z).
function Find-Bsdtar {
    $candidates = @()
    if ($env:KIKULINK_TAR) { $candidates += $env:KIKULINK_TAR }
    $candidates += (Join-Path $env:SystemRoot 'System32\tar.exe')
    $candidates += @(Get-Command tar -All -ErrorAction SilentlyContinue | ForEach-Object { $_.Source })
    foreach ($candidate in $candidates) {
        if (-not $candidate -or -not (Test-Path -LiteralPath $candidate -PathType Leaf)) { continue }
        $ver = (& $candidate --version 2>&1 | Out-String)
        if ($LASTEXITCODE -eq 0 -and $ver -match 'bsdtar') { return $candidate }
    }
    throw 'no bsdtar found (Windows ships one as %SystemRoot%\System32\tar.exe): cannot create .7z archives. Set $env:KIKULINK_TAR to bsdtar.'
}

function New-7zArchive {
    param(
        [Parameter(Mandatory)][string]$BaseDir,
        [Parameter(Mandatory)][string[]]$Items,
        [Parameter(Mandatory)][string]$Destination
    )

    $tar = Find-Bsdtar
    if (Test-Path -LiteralPath $Destination) {
        Remove-Item -LiteralPath $Destination -Force
    }
    & $tar -a -cf $Destination -C $BaseDir @Items
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $Destination -PathType Leaf)) {
        throw "tar failed to create $Destination (exit code $LASTEXITCODE)"
    }
    $null = & $tar -tf $Destination
    if ($LASTEXITCODE -ne 0) {
        throw "tar failed to verify $Destination"
    }
}

# --- Version: the workspace's (every program takes version.workspace) ---
$cargoToml = Get-Content -Raw (Join-Path $repo 'Cargo.toml')
if ($cargoToml -notmatch '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
    throw 'no [workspace.package] version in Cargo.toml'
}
$version = $Matches[1]
Write-Host "KikuLink $version | $Arch ($triple)" -ForegroundColor Cyan

$doPrograms = $Step -in 'All', 'Programs'
$doPackage = $Step -in 'All', 'Package'
$doUpdater = $Step -in 'All', 'Updater'

. (Join-Path $PSScriptRoot 'driver-package.ps1')
# Before the long build: a package that a release cannot use stops it here
$driverPackage = $null
if ($DriverPackageDir) {
    if (-not $doPackage) { throw "-DriverPackageDir belongs to the Package step, not to $Step" }
    $driverPackage = Get-CheckedDriverPackage -Dir ([IO.Path]::GetFullPath($DriverPackageDir, $PWD.Path)) -Arch $Arch
    Write-Host "KikuLink driver $($driverPackage.Version) of $($driverPackage.Date), signed by Microsoft"
}
if ($AudioDriverPackageDir) {
    if (-not $doPackage) { throw "-AudioDriverPackageDir belongs to the Package step, not to $Step" }
    $audioPackage = Get-CheckedAudioDriverPackage -Dir ([IO.Path]::GetFullPath($AudioDriverPackageDir, $PWD.Path)) -Arch $Arch
    Write-Host "Audio cable driver $($audioPackage.Version) of $($audioPackage.Date), signed by Microsoft: checked, not part of the release"
}

# --- Updater keys (from the environment, never from the repository) ---
$signing = [bool]($env:TAURI_SIGNING_PRIVATE_KEY -or $env:TAURI_SIGNING_PRIVATE_KEY_PATH)
$pubkey = $env:KIKULINK_UPDATER_PUBKEY
if ($pubkey -and (Test-Path -LiteralPath $pubkey -PathType Leaf)) {
    $pubkey = (Get-Content -Raw -LiteralPath $pubkey).Trim()
}
if ($signing -and -not $pubkey) {
    throw 'TAURI_SIGNING_PRIVATE_KEY is set but KIKULINK_UPDATER_PUBKEY is not: the app could not check what it installs'
}
if (-not $signing) {
    Write-Warning 'TAURI_SIGNING_PRIVATE_KEY is not set: no updater signature, and the in-app update of this build stays off'
    # Only this variable: the build below also removes it from the
    # environment (ui-host's build.rs reads it from there)
    $pubkey = ''
}

# --- Code signing (Authenticode): one certificate for every program ---
$codeSignThumb = ($env:KIKULINK_SIGN_THUMBPRINT ?? '') -replace '\s', ''
$timestampUrl = $env:KIKULINK_SIGN_TIMESTAMP_URL
$signtool = $null
if ($codeSignThumb) {
    # Without a time stamp the signatures stop being valid when the
    # certificate expires, and the set-up tool then refuses the files
    if (-not $timestampUrl) {
        throw 'KIKULINK_SIGN_THUMBPRINT is set but KIKULINK_SIGN_TIMESTAMP_URL is not: the signatures need a time stamp'
    }
    $cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object { $_.Thumbprint -eq $codeSignThumb } | Select-Object -First 1
    if (-not $cert -or -not $cert.HasPrivateKey) {
        throw "no certificate with a private key and thumbprint $codeSignThumb in Cert:\CurrentUser\My"
    }
    $signtool = Find-SignTool
    if (-not $signtool) {
        throw 'signtool.exe not found: install the Windows SDK''s signing tools (or set $env:SIGNTOOL)'
    }
} else {
    Write-Warning 'KIKULINK_SIGN_THUMBPRINT is not set: the programs stay unsigned, and the service add-on''s set-up tool cannot check the files it copies'
}

# --- ARM64: ring (rustls) builds its assembly with clang ---
if ($Arch -eq 'arm64' -and -not (Get-Command clang -ErrorAction SilentlyContinue)) {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
    $clang = @(
        if (Test-Path -LiteralPath $vswhere) {
            & $vswhere -latest -prerelease -products * -find 'VC\Tools\Llvm\ARM64\bin\clang.exe'
            & $vswhere -latest -prerelease -products * -find 'VC\Tools\Llvm\x64\bin\clang.exe'
        }
        (Join-Path $env:ProgramFiles 'LLVM\bin\clang.exe')
    ) | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
    if (-not $clang) {
        throw 'ARM64 needs clang: add the Visual Studio component "C++ Clang Compiler for Windows" (or put LLVM on PATH)'
    }
    $env:PATH = "$(Split-Path $clang -Parent);$env:PATH"
}

# --- Folders ---
$stage = Join-Path $OutDir "stage-$Arch"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
$docDir = Join-Path $stage 'doc'
# The package's licenses\ folder (the About page opens it): README.txt,
# kikulink\ (KikuLink's own licence) and third-party\ (everything else)
$licDir = Join-Path $docDir 'licenses'
foreach ($sub in 'kikulink', 'third-party') {
    New-Item -ItemType Directory -Force (Join-Path $licDir $sub) | Out-Null
}

# --- Inno Setup's compiler ---
$iscc = @(
    $env:ISCC
    (Get-Command ISCC.exe -ErrorAction SilentlyContinue)?.Source
    foreach ($base in $env:LOCALAPPDATA, ${env:ProgramFiles(x86)}, $env:ProgramFiles) {
        if ($base) { Join-Path $base 'Programs/Inno Setup 7/ISCC.exe'; Join-Path $base 'Inno Setup 7/ISCC.exe' }
    }
) | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
if (-not $iscc) {
    throw 'Inno Setup''s ISCC.exe not found: winget install JRSoftware.InnoSetup.7 --version 7.1.0 (or set $env:ISCC)'
}

# --- The programs: the core, the driver helper and the window ---
# The window takes the updater's public key from KIKULINK_UPDATER_PUBKEY at
# build time (crates/app/ui-host/build.rs), and any key there turns its
# in-app update on. So the variable is set only for a signed build. An
# unsigned build removes it from the environment: a key left over in the
# shell would otherwise make an unsigned build install updates. Both cases
# rebuild the window when the key changes (build.rs: rerun-if-env-changed).
# The binaries land wherever cargo puts them: CARGO_TARGET_DIR may point
# outside the repo (this machine builds into G:\TEMP), so ask cargo
# metadata instead of assuming <repo>/target (as build.ps1 does)
$meta = cargo metadata --format-version 1 --no-deps --manifest-path (Join-Path $repo 'Cargo.toml') | ConvertFrom-Json
$release = Join-Path (Join-Path $meta.target_directory $triple) 'release'
Write-Stage 'Build programs'
if ($SkipBuild) {
    foreach ($exe in 'kikulink.exe', 'kikulink-core.exe', 'kikulink-driver.exe', 'kikulink-island.exe') {
        if (-not (Test-Path -LiteralPath (Join-Path $release $exe) -PathType Leaf)) {
            throw "-SkipBuild: $exe not found in $release"
        }
    }
    Write-Host "Using the existing $triple binaries in $release (-SkipBuild)"
} else {
    $savedPubkey = $env:KIKULINK_UPDATER_PUBKEY
    $savedUpdateBase = $env:KIKULINK_UPDATE_BASE_URL
    $env:KIKULINK_UPDATER_PUBKEY = if ($signing) { $pubkey } else { $null }
    $env:KIKULINK_UPDATE_BASE_URL = $downloadBase
    $previousProgress = $env:CARGO_TERM_PROGRESS_WHEN
    $env:CARGO_TERM_PROGRESS_WHEN = 'never'
    try {
        Invoke-Checked 'cargo build' {
            cargo build --release --locked --manifest-path (Join-Path $repo 'Cargo.toml') --target $triple `
                -p kikulink-core-exe -p kikulink-driver -p kikulink-ui -p kikulink-island
        }
    } finally {
        if ($null -eq $previousProgress) {
            Remove-Item Env:CARGO_TERM_PROGRESS_WHEN -ErrorAction SilentlyContinue
        } else {
            $env:CARGO_TERM_PROGRESS_WHEN = $previousProgress
        }
        $env:KIKULINK_UPDATER_PUBKEY = $savedPubkey
        $env:KIKULINK_UPDATE_BASE_URL = $savedUpdateBase
    }
}

# --- Licence documents (licenses\ next to the programs, also in the zip) ---
Write-Stage 'Collect license files'
$ext = Join-Path $repo 'extern'
$aptxLicense = Get-Content -Raw (Join-Path $ext 'libopenaptx/COPYING')
if ($aptxLicense -notmatch 'GNU LESSER GENERAL PUBLIC LICENSE\s+Version 2\.1') {
    throw 'extern/libopenaptx/COPYING is not LGPL-2.1: libopenaptx must be pinned to 0.2.0 (THIRD_PARTY_LICENSES.md)'
}
# Paths in licenses\
$docs = [ordered]@{
    'kikulink/LICENSE'                      = Join-Path $repo 'LICENSE'
    'kikulink/LICENSE-APACHE'               = Join-Path $repo 'LICENSE-APACHE'
    'kikulink/LICENSE-MIT'                  = Join-Path $repo 'LICENSE-MIT'
    'third-party/THIRD_PARTY_LICENSES.md'     = Join-Path $repo 'THIRD_PARTY_LICENSES.md'
    'third-party/BTstack-LICENSE.txt'         = Join-Path $ext 'btstack/LICENSE'
    'third-party/libldac-LICENSE.txt'         = Join-Path $ext 'libldac/LICENSE'
    'third-party/libldac-NOTICE.txt'          = Join-Path $ext 'libldac/NOTICE'
    'third-party/libldacdec-LICENSE.txt'      = Join-Path $ext 'libldacdec/LICENSE'
    # The Bluedroid SBC encoder in BTstack (ported to Rust) and the LHDC V5
    # decoder are Apache-2.0 without a licence file of their own; libldac's
    # LICENSE is the full text
    'third-party/Apache-2.0.txt'              = Join-Path $ext 'libldac/LICENSE'
    'third-party/fdk-aac-NOTICE.txt'          = Join-Path $ext 'fdk-aac/NOTICE'
    'third-party/libopenaptx-LGPL-2.1.txt'    = Join-Path $ext 'libopenaptx/COPYING'
    'third-party/lhdcv5-enc-LICENSE.txt'      = Join-Path $ext 'lhdcv5-enc/LICENSE'
    'third-party/opus-COPYING.txt'            = Join-Path $ext 'opus/COPYING'
    'third-party/ssc-enc-LICENSE.txt'         = Join-Path $ext 'ssc-enc/LICENSE'
    'third-party/aptx-adaptive-LICENSE.txt'   = Join-Path $repo 'crates/codecs/aptx-adaptive/LICENSE'
    # LE Audio (experimental): LC3 encoder and LE Secure Connections' P-256
    'third-party/liblc3-LICENSE.txt'          = Join-Path $ext 'btstack/3rd-party/lc3-google/LICENSE'
    'third-party/micro-ecc-LICENSE.txt'       = Join-Path $ext 'btstack/3rd-party/micro-ecc/LICENSE.txt'
    # The window's icons: Fluent UI System Icons (MIT, app/src/ui/src/ui/icons.rs)
    'third-party/fluentui-system-icons.txt'   = Join-Path $uiLicenses 'fluentui-system-icons.txt'
}
# The GPUI component library embeds Lucide icons (ISC). Its crate is
# Apache-2.0, so rust-crates.txt does not carry the icons' licence: it comes
# from the crate's own LICENSE-LUCIDE, in the version Cargo.lock pins.
$metadata = cargo metadata --format-version 1 --locked --manifest-path (Join-Path $repo 'Cargo.toml') --filter-platform $triple |
    ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed (exit code $LASTEXITCODE)" }
$iconCrates = @($metadata.packages | Where-Object name -eq 'gpui-kit-assets')
if ($iconCrates.Count -ne 1) {
    throw "expected one gpui-kit-assets in Cargo.lock, found $($iconCrates.Count): check the icons' licence by hand"
}
$docs['third-party/lucide-LICENSE.txt'] = Join-Path (Split-Path $iconCrates[0].manifest_path -Parent) 'LICENSE-LUCIDE'
foreach ($entry in $docs.GetEnumerator()) {
    if (-not (Test-Path -LiteralPath $entry.Value -PathType Leaf)) {
        throw "required file not found: $($entry.Value) (git submodule update --init --recursive)"
    }
    Copy-Item -LiteralPath $entry.Value (Join-Path $licDir $entry.Key)
}
Invoke-Checked 'cargo about' {
    cargo about generate --workspace --locked --fail --manifest-path (Join-Path $repo 'Cargo.toml') `
        -c (Join-Path $repo 'about.toml') --target $triple `
        -o (Join-Path $licDir 'third-party/rust-crates.txt') (Join-Path $PSScriptRoot 'about.hbs')
}

# licenses\README.txt: what is where, and where the corresponding source is
# (LGPL-2.1 libopenaptx)
$commit = (git -C $repo rev-parse HEAD).Trim()
$dirty = git -C $repo status --porcelain --untracked-files=no -- app Cargo.toml Cargo.lock extern THIRD_PARTY_LICENSES.md
$submodules = (git -C $repo submodule status) -join "`n"
$dirtyNote = if ($dirty) {
    "`nNOTE: this package was built from a working tree with uncommitted`nlocal modifications on top of the commit above.`n"
} else { '' }
@"
KikuLink $version ($Arch)

Licences
--------
KikuLink is licensed under the Apache License 2.0 or the MIT License, at
your option. This folder holds:

    kikulink\     KikuLink's own licence: LICENSE, LICENSE-APACHE,
                    LICENSE-MIT
    third-party\    the components KikuLink contains: their overview,
                    THIRD_PARTY_LICENSES.md, the licence text of each one,
                    and rust-crates.txt, the licences of the Rust crates

Source code
-----------
Repository: $repoUrl
Commit:     $commit
$dirtyNote
Pinned submodules (git submodule status: commit, path, description):
$submodules

The complete corresponding source code of these programs and of every
library statically linked into them - including the LGPL-2.1-or-later
libopenaptx and the Fraunhofer FDK AAC codec - is available free of charge
at the repository URL and commit above.
It contains everything needed to rebuild and relink the programs (e.g. with
a modified version of libopenaptx):

    git clone --recursive $repoUrl.git
    git checkout $commit
    git submodule update --init --recursive
    pwsh installer/build-release.ps1

See kikulink\LICENSE and third-party\THIRD_PARTY_LICENSES.md for the
terms of each component; third-party\rust-crates.txt lists the Rust crates.
"@ | Set-Content -Encoding utf8NoBOM (Join-Path $licDir 'README.txt')

# --- The package: the portable 7z's folder, which the installer installs ---
Write-Stage 'Package portable archive'
$pkgName = "KikuLink-$version"
$pkgDir = Join-Path $stage $pkgName
New-Item -ItemType Directory -Force $pkgDir | Out-Null
foreach ($name in 'kikulink', 'kikulink-core', 'kikulink-driver', 'kikulink-island') {
    Copy-Item (Join-Path $release "$name.exe") $pkgDir
}
# Sign the programs before the zip and the installer pick them up. The
# service add-on's set-up tool (kikulink-core.exe --service-setup) copies
# only files signed with the tool's own certificate, and the agent checks
# the window it starts the same way. All four programs therefore need the
# same certificate, or the add-on refuses the release.
if ($signtool) {
    $programs = Get-ChildItem -LiteralPath $pkgDir -Filter '*.exe' | ForEach-Object FullName
    Invoke-Checked 'signtool sign' {
        & $signtool sign /sha1 $codeSignThumb /fd SHA256 /tr $timestampUrl /td SHA256 /q @programs
    }
    foreach ($program in $programs) {
        $sig = Get-AuthenticodeSignature -LiteralPath $program
        if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Thumbprint -ne $codeSignThumb -or -not $sig.TimeStamperCertificate) {
            throw "$program is not signed by $codeSignThumb with a time stamp ($($sig.Status))"
        }
    }
    Write-Host "Signed: $(($programs | ForEach-Object { Split-Path $_ -Leaf }) -join ', ')"
}
Copy-Item -Recurse (Join-Path $docDir '*') $pkgDir
# --- KikuLink driver: beside kikulink-driver.exe, which looks for
# driver\kikulinkusb.inf there. Without -DriverPackageDir there is no package ---
$driverDir = Join-Path $pkgDir 'driver'
$driverCrates = Join-Path $pkgDir 'licenses/third-party/driver-rust-crates.txt'
foreach ($old in $driverDir, $driverCrates) {
    if (Test-Path -LiteralPath $old) { Remove-Item -Recurse -Force -LiteralPath $old }
}
if ($driverPackage) {
    New-Item -ItemType Directory $driverDir | Out-Null
    Copy-Item -LiteralPath $driverPackage.Files $driverDir
    $driverToml = Join-Path $repo 'drivers/kikulink-usb/Cargo.toml'
    $driverLock = Join-Path $repo 'drivers/kikulink-usb/Cargo.lock'
    $savedLock = [IO.File]::ReadAllBytes($driverLock)
    try {
        Invoke-Checked 'cargo update' { cargo update --quiet --manifest-path $driverToml driver-proto driver-logic }
        Invoke-Checked 'cargo about (driver)' {
            cargo about generate --locked --fail --manifest-path $driverToml `
                -c (Join-Path $repo 'about.toml') --target $triple `
                -o $driverCrates (Join-Path $PSScriptRoot 'about-driver.hbs')
        }
    } finally {
        [IO.File]::WriteAllBytes($driverLock, $savedLock)
    }
}
New-Item -ItemType Directory -Force $OutDir | Out-Null
$portable = Join-Path $OutDir "$pkgName-$archName-portable.7z"
New-7zArchive -BaseDir $stage -Items @($pkgName) -Destination $portable

# --- The installer ---
Write-Stage 'Compile installer'
$setupName = "KikuLink-$version-$archName-setup.exe"
$setup = Join-Path $OutDir $setupName
# VERSIONINFO takes numbers only: 2.0.2-beta.5 -> 2.0.2
$versionNumeric = $version -replace '[-+].*$', ''
Invoke-Checked 'ISCC' {
    & $iscc /Q "/DAppVersion=$version" "/DAppVersionNumeric=$versionNumeric" "/DArch=$Arch" `
        "/DPkgDir=$pkgDir" "/DOutputDir=$OutDir" `
        "/DOutputBaseFilename=$([IO.Path]::GetFileNameWithoutExtension($setupName))" `
        (Join-Path $PSScriptRoot 'KikuLink.iss')
}

# --- Updater signature of the installer (tools/sign-update, the Tauri CLI's
# format). The version is part of what is signed: the app requires it
# (ui-host update.rs), and so did the Tauri window (requireSignedVersion).
# The tool reads the key and its password from the TAURI_SIGNING_*
# variables itself. It is built for this machine, not for $triple. ---
if ($signing) {
    Write-Stage 'Sign and verify installer'
    $signTool = @('run', '--quiet', '--locked', '--manifest-path', (Join-Path $repo 'Cargo.toml'), '-p', 'sign-update', '--')
    Remove-Item -LiteralPath "$setup.sig" -ErrorAction SilentlyContinue
    Invoke-Checked 'sign-update sign' { cargo @signTool sign --app-version $version $setup }
    if (-not (Test-Path -LiteralPath "$setup.sig")) { throw "no $setup.sig" }
    # The check the app runs before it installs an update, with the key built
    # into this kikulink.exe: a private key that does not match it would
    # otherwise only show when the update fails on users' PCs
    Invoke-Checked 'sign-update verify' { cargo @signTool verify --app-version $version --pubkey $pubkey $setup }
}

# --- Symbols: the crash reports' minidumps (logs\crash) open with them ---
Write-Stage 'Package debug symbols'
$pdbs = 'kikulink', 'kikulink_core', 'kikulink_driver', 'kikulink_island' | ForEach-Object { Join-Path $release "$_.pdb" } |
    Where-Object { Test-Path $_ }
$symbols = Join-Path $OutDir "$pkgName-$archName-symbols.7z"
if (Test-Path $symbols) { Remove-Item -Force $symbols }
if ($pdbs) {
    $pdbNames = @($pdbs | ForEach-Object { [IO.Path]::GetFileName($_) })
    New-7zArchive -BaseDir $release -Items $pdbNames -Destination $symbols
}

# --- Updater manifest (one per release; arm64 is added to x64's) ---
Write-Stage 'Write update manifest'
$defaultNotesFile = Join-Path $PSScriptRoot "release-notes/v$version.md"
$resolvedNotesFile = if ($NotesFile) { $NotesFile } elseif (Test-Path -LiteralPath $defaultNotesFile) { $defaultNotesFile } else { $null }
$rawNotes = if ($resolvedNotesFile) { Get-Content -Raw -LiteralPath $resolvedNotesFile } else { '' }
$inAppNotes = ''
if ($rawNotes -match '(?s)<!--\s*in-app\s*-->(.*?)(?:<!--\s*/in-app\s*-->|$)') {
    $inAppNotes = ($Matches[1] -replace "`r`n", "`n").Trim()
}

if ($signing) {
    $manifestPath = Join-Path $OutDir 'latest.json'
    $manifest = $null
    if (Test-Path $manifestPath) {
        $manifest = Get-Content -Raw $manifestPath | ConvertFrom-Json -AsHashtable
        if ($manifest.version -ne $version) { $manifest = $null }
    }
    if (-not $manifest) {
        $manifest = [ordered]@{
            version   = $version
            notes     = $inAppNotes
            pub_date  = (Get-Date).ToUniversalTime().ToString("yyyy-MM-dd'T'HH:mm:ss'Z'")
            platforms = [ordered]@{}
        }
    }
    # Per-artifact hashes/sizes so the website (kikulink.html) can show the
    # current values without a manual edit; the Tauri updater ignores the extras.
    $setupHash = (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash
    $portableName = [IO.Path]::GetFileName($portable)
    $portableHash = (Get-FileHash -LiteralPath $portable -Algorithm SHA256).Hash
    $manifest.platforms[$platform] = [ordered]@{
        signature = (Get-Content -Raw "$setup.sig").Trim()
        url       = "$downloadBase/v$version/$setupName"
        sha256    = $setupHash
        size      = (Get-Item -LiteralPath $setup).Length
        portable  = [ordered]@{ url = "$downloadBase/v$version/$portableName"; sha256 = $portableHash; size = (Get-Item -LiteralPath $portable).Length }
        sig       = [ordered]@{ url = "$downloadBase/v$version/$setupName.sig"; size = (Get-Item -LiteralPath "$setup.sig").Length }
    }
    $manifest | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8NoBOM $manifestPath
}

# --- Channel metadata JSON for Cloudflare R2 (`channels/{stable|beta|alpha}.json`) ---
$channelMeta = [ordered]@{
    version      = $version
    tag          = "v$version"
    url          = "$downloadBase/v$version/latest.json"
    manifest_url = "$downloadBase/v$version/latest.json"
    prerelease   = ($version -like '*-*')
    notes        = $inAppNotes
}
$channelMetaPath = Join-Path $OutDir 'channel-release.json'
$channelMeta | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8NoBOM $channelMetaPath

Write-Stage 'Release artifacts'
$releaseFiles = @(Get-ReleaseArtifactFiles -OutDir $OutDir -Version $version -IncludeLatestJson -IncludeChannelMeta)
$totalMb = ($releaseFiles | Measure-Object -Property Length -Sum).Sum / 1MB
foreach ($file in $releaseFiles) {
    Write-Host ("  {0,-55} {1,8:N1} MB" -f $file.Name, ($file.Length / 1MB))
}
Write-Host ("Created {0} file(s), {1:N1} MB total -> {2}" -f $releaseFiles.Count, $totalMb, $OutDir) -ForegroundColor Green
