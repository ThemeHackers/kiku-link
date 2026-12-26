#requires -Version 5.1
<#
    Checks that the fork's public identity is still KikuLink.

    KikuLink is built from dev-main, which regularly merges upstream-main
    (the BlueCaster source). An upstream merge can bring BlueCaster names,
    paths and identifiers back by accident. This check fails when that
    happens in the places that decide what the installer, the settings
    folder, the service and the single-instance window are called.

    It also fails when the old name is left anywhere in the app's Rust
    sources, TypeScript bindings, doc comments or translation files, apart
    from the legacy identifiers and the licence credit listed below.

    It is run by tools/check.ps1 and by build.ps1 -Test.

    Usage:
      pwsh tools/check_identity.ps1
#>
[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
$failures = New-Object 'System.Collections.Generic.List[string]'
$checks = 0
$cache = @{}

function Get-RepoText {
    param([Parameter(Mandatory)][string]$RelativePath)

    if ($cache.ContainsKey($RelativePath)) {
        return $cache[$RelativePath]
    }
    $path = Join-Path $repo $RelativePath
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        [void]$failures.Add("missing file: $RelativePath")
        $cache[$RelativePath] = $null
        return $null
    }
    $text = [System.IO.File]::ReadAllText($path)
    $cache[$RelativePath] = $text
    return $text
}

function Assert-Pattern {
    param(
        [Parameter(Mandatory)][string]$RelativePath,
        [Parameter(Mandatory)][string]$Pattern,
        [Parameter(Mandatory)][string]$Description
    )

    $script:checks++
    $text = Get-RepoText $RelativePath
    if ($null -eq $text) {
        return
    }
    if (-not [regex]::IsMatch($text, $Pattern, [System.Text.RegularExpressions.RegexOptions]::Multiline)) {
        [void]$failures.Add("${RelativePath}: expected $Description")
    }
}

function Assert-NoPattern {
    param(
        [Parameter(Mandatory)][string]$RelativePath,
        [Parameter(Mandatory)][string]$Pattern,
        [Parameter(Mandatory)][string]$Description
    )

    $script:checks++
    $text = Get-RepoText $RelativePath
    if ($null -eq $text) {
        return
    }
    if ([regex]::IsMatch($text, $Pattern, [System.Text.RegularExpressions.RegexOptions]::Multiline)) {
        [void]$failures.Add("${RelativePath}: found $Description")
    }
}

function Assert-NoBlueCasterConstant {
    param([Parameter(Mandatory)][string]$RelativePath)

    $script:checks++
    $text = Get-RepoText $RelativePath
    if ($null -eq $text) {
        return
    }
    $lineNumber = 0
    foreach ($line in ($text -split "`r?`n")) {
        $lineNumber++
        if ($line -match '\bpub\s+const\b' -and $line -match 'BlueCaster|bluecaster') {
            [void]$failures.Add("${RelativePath}:${lineNumber}: active constant uses the BlueCaster identity: $($line.Trim())")
        }
    }
}

# Walks the app's sources for the old name, in code and in doc comments: an
# upstream merge has brought it back in a capture note, a temp-file prefix and
# the decoder's name in the docs, none of which the checks above look at.
function Assert-NoBlueCasterName {
    param(
        [Parameter(Mandatory)][string[]]$Roots,
        [string[]]$Include = @('*.rs', '*.ts'),
        [string[]]$AllowedPaths = @(),
        [string[]]$AllowedPrefixes = @(),
        [string]$AllowLinePattern = ''
    )

    $script:checks++
    foreach ($root in $Roots) {
        $fullRoot = Join-Path $repo $root
        if (-not (Test-Path -LiteralPath $fullRoot -PathType Container)) {
            [void]$failures.Add("missing folder: $root")
            continue
        }
        foreach ($file in Get-ChildItem -LiteralPath $fullRoot -Recurse -File -Include $Include) {
            $relative = $file.FullName.Substring($repo.Length + 1).Replace('\', '/')
            if ($AllowedPaths -contains $relative -or ($AllowedPrefixes | Where-Object { $relative.StartsWith($_) })) {
                continue
            }
            $lineNumber = 0
            foreach ($line in [System.IO.File]::ReadAllLines($file.FullName)) {
                $lineNumber++
                if ($line -match '(?i)bluecaster') {
                    if ($AllowLinePattern -and ($line -match $AllowLinePattern)) {
                        continue
                    }
                    [void]$failures.Add("${relative}:${lineNumber}: the BlueCaster name appears here: $($line.Trim())")
                }
            }
        }
    }
}

# The installer decides the program folder, the Apps entry, the shortcuts,
# the Run value and the settings folder's language key.
$installer = 'installer/KikuLink.iss'
Assert-Pattern $installer '^#define\s+AppName\s+"KikuLink"\s*$' 'AppName "KikuLink"'
Assert-Pattern $installer '^#define\s+AppExe\s+"kikulink\.exe"\s*$' 'AppExe "kikulink.exe"'
Assert-Pattern $installer '^#define\s+CoreExe\s+"kikulink-core\.exe"\s*$' 'CoreExe "kikulink-core.exe"'
Assert-Pattern $installer '^#define\s+DriverExe\s+"kikulink-driver\.exe"\s*$' 'DriverExe "kikulink-driver.exe"'
Assert-Pattern $installer '^#define\s+AppUserModelId\s+"io\.github\.themehackers\.kikulink"\s*$' 'AppUserModelId "io.github.themehackers.kikulink"'
Assert-Pattern $installer '^#define\s+OldAppIdentifier\s+"io\.github\.seiyafunaokajp\.bluecaster"\s*$' 'the old WebView2 identifier, kept for cleanup'
Assert-Pattern $installer '^#define\s+AppGuid\s+"C7A109ED-F618-4214-8186-E4472C3BDD10"\s*$' 'the 3.0.x AppId (must never change)'
Assert-Pattern $installer '^AppId=\{\{\{#AppGuid\}\}\s*$' 'AppId={{{#AppGuid}}'
Assert-Pattern $installer '^\s*#define\s+OutputBaseFilename\s+"KikuLink-' 'release files named KikuLink-...'
Assert-Pattern $installer '^#define\s+RepoUrl\s+"https://github\.com/ThemeHackers/kiku-link"\s*$' 'RepoUrl of the fork'
Assert-Pattern $installer '^DefaultDirName=\{code:DefaultDir\}\s*$' 'DefaultDirName={code:DefaultDir}'
Assert-Pattern $installer '^DefaultGroupName=\{#[A-Za-z]+\}\s*$' 'DefaultGroupName from an AppName define'
Assert-Pattern $installer "Result := ExpandConstant\('\{localappdata\}\\{#AppName\}'\);" 'DefaultDir returns {localappdata}\{#AppName}'
Assert-Pattern $installer "^\s*LanguageKey\s*=\s*'Software\\KikuLink';\s*$" "LanguageKey = 'Software\KikuLink'"
Assert-Pattern $installer "^\s*OldLanguageKey\s*=\s*'Software\\A2DPWB';\s*$" "OldLanguageKey = 'Software\A2DPWB'"
Assert-Pattern $installer 'Local\\KikuLink_Core' 'the KikuLink core mutex'
Assert-NoPattern $installer '^#define\s+AppName\s+"BlueCaster"\s*$' 'AppName "BlueCaster"'
Assert-NoPattern $installer '^#define\s+AppExe\s+"bluecaster\.exe"\s*$' 'AppExe "bluecaster.exe"'
Assert-NoPattern $installer '^\s*DefaultDirName\s*=.*BlueCaster' 'DefaultDirName pointing at BlueCaster'
Assert-NoPattern $installer '^\s*AppMutexes\s*=.*BlueCaster' 'a BlueCaster mutex in AppMutexes'

$oldInstaller = Join-Path $repo 'installer/BlueCaster.iss'
$checks++
if (Test-Path -LiteralPath $oldInstaller) {
    [void]$failures.Add('installer/BlueCaster.iss exists: the fork installer must stay installer/KikuLink.iss')
}

Assert-Pattern 'installer/build-release.ps1' 'installer/KikuLink\.iss' 'installer/KikuLink.iss'
Assert-NoPattern 'installer/build-release.ps1' 'BlueCaster\.iss' 'a reference to BlueCaster.iss'
Assert-Pattern 'installer/about.hbs' 'KikuLink \(kikulink\.exe, kikulink-core\.exe, kikulink-driver\.exe, kikulink-island\.exe\)' 'the KikuLink license overview'
Assert-Pattern $installer '^#define\s+IslandExe\s+"kikulink-island\.exe"\s*$' 'IslandExe "kikulink-island.exe"'

# The app icon: one source artwork generates app.ico (embedded by every
# program) and app-icon.png (About, the setup), via tools/update-icon.ps1
# or app/resources/make_icon.py. Both must exist and the .ico must carry
# the standard size set, or a rebrand silently ships the old mark somewhere.
$checks++
if (-not (Test-Path -LiteralPath (Join-Path $repo 'app/resources/icon-source.png'))) {
    [void]$failures.Add('app/resources/icon-source.png is missing (the icon source artwork)')
}
$checks++
$icoPath = Join-Path $repo 'app/resources/app.ico'
if (-not (Test-Path -LiteralPath $icoPath)) {
    [void]$failures.Add('app/resources/app.ico is missing (regenerate it with tools/update-icon.ps1)')
} else {
    $ico = [IO.File]::ReadAllBytes($icoPath)
    $count = if ($ico.Length -ge 6) { [BitConverter]::ToUInt16($ico, 4) } else { 0 }
    $have = @()
    for ($i = 0; $i -lt $count; $i++) {
        $dim = [int]$ico[6 + $i * 16]
        $have += $(if ($dim -eq 0) { 256 } else { $dim })
    }
    foreach ($need in @(16, 32, 256)) {
        $checks++
        if ($have -notcontains $need) {
            [void]$failures.Add("app.ico is missing the ${need}px entry (has: $($have -join ', '))")
        }
    }
}
$checks++
if (-not (Test-Path -LiteralPath (Join-Path $repo 'app/src/ui/resources/app-icon.png'))) {
    [void]$failures.Add('app/src/ui/resources/app-icon.png is missing (the About/setup icon)')
}

# The app writes these names to %APPDATA%, the service manager, HKCU and
# the window's single-instance mutex.
Assert-Pattern 'crates/app/core/src/paths.rs' '^pub const FOLDER_NAME: &str = "KikuLink";\s*$' 'FOLDER_NAME = "KikuLink"'
Assert-Pattern 'crates/app/core/src/paths.rs' '^pub const OLD_FOLDER_NAME: &str = "A2DPWB";\s*$' 'OLD_FOLDER_NAME = "A2DPWB"'
Assert-Pattern 'crates/app/core/src/paths.rs' '^pub const OLD_CONFIG_DIR_VAR: &str = "A2DPWB_CONFIG_DIR";\s*$' 'OLD_CONFIG_DIR_VAR = "A2DPWB_CONFIG_DIR"'
Assert-Pattern 'crates/platform/ipc/src/access.rs' '^pub const SERVICE_NAME: &str = "KikuLink";\s*$' 'SERVICE_NAME = "KikuLink"'
Assert-Pattern 'crates/platform/win-sys/src/autostart.rs' '^pub const VALUE_NAME: &str = "KikuLink";\s*$' 'the Run value name "KikuLink"'
Assert-Pattern 'crates/platform/win-sys/src/locale.rs' 'pub const REGISTRY_KEY: &str\s*=\s*r"Software\\KikuLink";' "REGISTRY_KEY = Software\KikuLink"
Assert-Pattern 'crates/platform/win-sys/src/locale.rs' 'pub use os_api::old_names::OLD_REGISTRY_KEY;' "OLD_REGISTRY_KEY re-exported from os_api::old_names"
Assert-Pattern 'crates/platform/os-api/src/old_names.rs' 'pub const OLD_REGISTRY_KEY: &str\s*=\s*r"Software\\A2DPWB";' "OLD_REGISTRY_KEY = Software\A2DPWB"
Assert-Pattern 'crates/platform/win-sys/src/service_files.rs' '^pub const SERVICE_FOLDER_NAME: &str = "KikuLink Service";\s*$' 'SERVICE_FOLDER_NAME = "KikuLink Service"'
Assert-Pattern 'crates/platform/win-sys/src/service_files.rs' '^pub const CORE_EXE: &str = "kikulink-core\.exe";\s*$' 'the service core name'
Assert-Pattern 'crates/platform/win-sys/src/service_files.rs' '^pub const DRIVER_EXE: &str = "kikulink-driver\.exe";\s*$' 'the service driver name'
Assert-Pattern 'crates/platform/win-sys/src/service_files.rs' '^pub const UI_EXE: &str = "kikulink\.exe";\s*$' 'the window program name'
Assert-Pattern 'crates/platform/win-sys/src/service_files.rs' '^pub const ISLAND_EXE: &str = "kikulink-island\.exe";\s*$' 'the island program name'
Assert-Pattern 'crates/app/ui-host/src/single_instance.rs' '^pub const IDENTIFIER: &str = "io\.github\.themehackers\.kikulink";\s*$' 'the window identifier'
Assert-Pattern 'crates/app/ui-host/src/update.rs' '^const APP_NAME: &str = "KikuLink";\s*$' 'the updater product name'
Assert-Pattern 'crates/app/ui-host/src/update.rs' 'concat!\("kikulink-ui/"' 'the updater user agent'
Assert-Pattern 'crates/app/ui-host/src/windows/webview_data.rs' '^pub const LEGACY_IDENTIFIER: &str = "io\.github\.seiyafunaokajp\.bluecaster";\s*$' 'the old WebView2 identifier, kept for cleanup'

# No active constant in these files may use the old name. Comments and the
# old A2DPWB compatibility names are allowed; the legacy WebView2 cleanup is
# the one deliberate "bluecaster" constant (checked above).
$activeIdentityFiles = @(
    'crates/app/core/src/paths.rs',
    'crates/app/core/src/compat.rs',
    'crates/platform/ipc/src/access.rs',
    'crates/platform/win-sys/src/autostart.rs',
    'crates/platform/win-sys/src/locale.rs',
    'crates/platform/win-sys/src/service_files.rs',
    'crates/app/ui-host/src/single_instance.rs',
    'crates/app/ui-host/src/update.rs'
)
foreach ($file in $activeIdentityFiles) {
    Assert-NoBlueCasterConstant $file
}

# Nothing in the app's sources may carry the old name, in code or in a doc
# comment. Three places keep it on purpose: the WebView2 identifier the 3.0.x
# window left behind (asserted above), the copyright line the licence needs,
# and the link to the original project the About page shows.
$legacyBlueCasterPaths = @(
    'crates/app/ui-host/src/windows/webview_data.rs',
    'app/resources/version_rc.rs',
    'crates/app/ui-model/src/links.rs'
)
Assert-NoBlueCasterName -Roots @('app/src', 'app/resources', 'crates/app') -AllowedPaths $legacyBlueCasterPaths
Assert-NoPattern 'installer/about-driver.hbs' '(?i)bluecaster' 'the BlueCaster name in installer/about-driver.hbs'
Assert-NoPattern 'installer/test-driver-package.ps1' '(?i)bluecaster' 'the BlueCaster name in installer/test-driver-package.ps1'
Assert-Pattern 'crates/app/core/src/stack_child.rs' '"KIKULINK_INSTANCE"' 'stack_child.rs passes KIKULINK_INSTANCE to child processes'
Assert-NoPattern 'crates/app/core/src/stack_child.rs' 'BLUECASTER_INSTANCE' 'stale BLUECASTER_INSTANCE in stack_child.rs'
Assert-NoPattern 'crates/app/ui-host/src/logging.rs' '\bbluecaster=' 'stale bluecaster= tracing directive in ui-host logging.rs'
Assert-Pattern 'tools/check_layers.py' '"kikulink-core-exe"' 'kikulink-core-exe in tools/check_layers.py'
Assert-Pattern 'tools/check_layers.py' '"kikulink-ui"' 'kikulink-ui in tools/check_layers.py'
Assert-Pattern 'tools/check_layers.py' '"kikulink-driver"' 'kikulink-driver in tools/check_layers.py'
Assert-Pattern 'tools/check_layers.py' '"kikulink-hci-open"' 'kikulink-hci-open in tools/check_layers.py'
Assert-Pattern 'tools/check_layers.py' '"kikulink-emu"' 'kikulink-emu in tools/check_layers.py'
Assert-NoBlueCasterName -Roots @('crates') -Include @('*.rs', '*.toml') -AllowedPaths $legacyBlueCasterPaths -AllowLinePattern 'SeiyaFunaokaJP/BlueCaster|BlueCaster by Seiya Funaoka'
Assert-NoBlueCasterName -Roots @('tools') -Include @('*.rs', '*.toml', '*.py', '*.sh', '*.md', '*.json') -AllowedPaths @('tools/check_identity.ps1') -AllowLinePattern 'SeiyaFunaokaJP/BlueCaster|BlueCaster by Seiya Funaoka'
Assert-NoBlueCasterName -Roots @('packaging/linux') -Include @('*.rules', '*.sh', '*.md')
Assert-NoPattern 'app/src/hci-open/Cargo.toml' '(?i)bluecaster' 'the BlueCaster name in app/src/hci-open/Cargo.toml'
Assert-Pattern 'app/src/hci-open/Cargo.toml' '^name = "kikulink-hci-open"' 'package name kikulink-hci-open'
Assert-NoPattern '.github/workflows/driver.yml' '(?i)bluecaster' 'the BlueCaster name in .github/workflows/driver.yml'

foreach ($pair in @(
    @('tools/bluecaster-emu', 'tools/kikulink-emu'),
    @('tools/bluecaster-emu-host', 'tools/kikulink-emu-host'),
    @('tools/bluecaster-emu-peer', 'tools/kikulink-emu-peer'),
    @('tools/bluecaster-emu-test', 'tools/kikulink-emu-test'),
    @('tools/bluecaster-emu-headset', 'tools/kikulink-emu-headset'),
    @('tools/bluecaster-emu-hearing-aid', 'tools/kikulink-emu-hearing-aid'),
    @('tools/bluecaster-emu-le-headset', 'tools/kikulink-emu-le-headset'),
    @('tools/kikulink-emu-test/src/bin/bluecaster-emu-scenario.rs', 'tools/kikulink-emu-test/src/bin/kikulink-emu-scenario.rs'),
    @('packaging/linux/60-bluecaster.rules', 'packaging/linux/60-kikulink.rules'),
    @('drivers/bluecaster-audio', 'drivers/kikulink-audio'),
    @('drivers/kikulink-audio/bluecasteraudio.inx', 'drivers/kikulink-audio/kikulinkaudio.inx')
)) {
    $checks++
    if (Test-Path -LiteralPath (Join-Path $repo $pair[0])) {
        [void]$failures.Add("$($pair[0]) exists: must stay $($pair[1])")
    }
    $checks++
    if (-not (Test-Path -LiteralPath (Join-Path $repo $pair[1]))) {
        [void]$failures.Add("$($pair[1]) is missing")
    }
}

# The strings the window shows are where the name leaked last time (the Help
# page's fork notice), so every translation file gets the same sweep.
Assert-NoBlueCasterName -Roots @('app/lang') -Include @('*.json')

# GitHub issue templates must also stay branded as KikuLink after upstream merges.
Assert-NoBlueCasterName -Roots @('.github/ISSUE_TEMPLATE') -Include @('*.yml', '*.yaml', '*.md')

# Upstream's own USB driver feature: the app's driver contract, the helper and
# the kernel driver package in drivers/ must keep the KikuLink names so the
# binder finds the package and the INF installs the service the app expects.
Assert-Pattern 'crates/transport/driver-proto/src/lib.rs' '^pub const SERVICE_NAME: &str = "KikuLinkUsb";' 'SERVICE_NAME = "KikuLinkUsb"'
Assert-Pattern 'crates/transport/driver-proto/src/lib.rs' '^pub const INF_NAME: &str = "kikulinkusb\.inf";' 'INF_NAME = "kikulinkusb.inf"'
Assert-Pattern 'drivers/kikulink-usb/Cargo.toml' '^name = "kikulink-usb"' 'the driver crate kikulink-usb'
Assert-Pattern 'drivers/kikulink-usb/kikulinkusb.inx' 'AddService = KikuLinkUsb, 0x00000002, KikuLinkUsb_Service' 'the INF AddService KikuLinkUsb'
Assert-Pattern 'drivers/kikulink-usb/kikulinkusb.inx' 'kikulinkusb\.sys' 'the INF copies kikulinkusb.sys'
Assert-Pattern 'drivers/kikulink-usb/kikulinkusb.inx' 'USB\\KIKULINK_USB_PASSTHROUGH' 'the placeholder hardware ID KIKULINK_USB_PASSTHROUGH'
Assert-NoPattern 'crates/transport/driver-proto/Cargo.toml' '(?i)bluecaster' 'the BlueCaster name in the driver-proto description'
Assert-NoPattern 'crates/transport/hci-transport/Cargo.toml' '(?i)bluecaster' 'the BlueCaster name in the hci-transport description'
Assert-Pattern 'crates/transport/driver-info/src/version.rs' 'USB\\KIKULINK_USB_PASSTHROUGH' 'driver-info OWN_DRIVER_HARDWARE_ID uses KIKULINK_USB_PASSTHROUGH'
Assert-NoPattern 'crates/transport/driver-info/src/version.rs' '(?i)bluecaster' 'the BlueCaster name in driver-info/src/version.rs'
$checks++
if (Test-Path -LiteralPath (Join-Path $repo 'drivers/bluecaster-usb')) {
    [void]$failures.Add('drivers/bluecaster-usb exists: the driver package must stay drivers/kikulink-usb')
}
Assert-NoBlueCasterName -Roots @('drivers/kikulink-usb', 'drivers/kikulink-audio') -Include @('*.rs', '*.toml', '*.md', '*.inx', '*.ps1', '*.psd1', '*.h')
Assert-Pattern 'crates/audio/audio-driver-proto/src/lib.rs' '^pub const SERVICE_NAME: &str = "KikuLinkAudio";' 'audio SERVICE_NAME = "KikuLinkAudio"'
Assert-Pattern 'crates/audio/audio-driver-proto/src/lib.rs' '^pub const HARDWARE_ID: &str = r"ROOT\\KikuLinkAudio";' 'audio HARDWARE_ID = ROOT\KikuLinkAudio'
Assert-Pattern 'crates/audio/audio-driver-proto/src/cable.rs' '^pub const INSTANCE_PREFIX: &str = r"ROOT\\KIKULINKAUDIO\\";' 'audio INSTANCE_PREFIX = ROOT\KIKULINKAUDIO\'
Assert-Pattern 'drivers/kikulink-audio/Cargo.toml' '^name = "kikulinkaudio"' 'the virtual audio driver crate kikulinkaudio'
Assert-Pattern 'drivers/kikulink-audio/kikulinkaudio.inx' 'KikuLinkAudio' 'the virtual audio INF uses KikuLinkAudio'

# KikuLink fork boundaries that an upstream merge must not silently undo.
Assert-Pattern 'app/src/core/src/settings_backup.rs' '"lm_studio_api_key"' 'settings backup strips lm_studio_api_key before export'
Assert-Pattern 'installer/build-release.ps1' "'kikulink_island'" 'release symbols package includes kikulink_island.pdb'
Assert-Pattern 'app/src/ui/src/screens/status.rs' 'UpdatePhase::Unavailable' 'update banner handles Portable/Unsigned releases without calling update_install'
Assert-Pattern 'app/src/ui/src/screens/status.rs' 'host::open_url\(LINKS\.releases' 'update banner opens KikuLink releases page when in-app install is unavailable'
Assert-Pattern 'crates/app/core/src/stream.rs' 'is_isuper_protected' 'QCY codec switch respects iSUPER read-only monitor protection'
Assert-Pattern 'app/src/ui/src/screens/settings.rs' 'conflicts_with_island' 'Shortcuts settings detect conflicts with island_hotkey'
Assert-Pattern 'app/src/ui/src/screens/settings.rs' 'island_conflict_action' 'Island hotkey setting detects conflicts with Shortcuts'

if ($failures.Count -gt 0) {
    Write-Host ''
    Write-Host 'KikuLink identity check failed:' -ForegroundColor Red
    foreach ($failure in $failures) {
        Write-Host "  - $failure" -ForegroundColor Red
    }
    Write-Host ''
    Write-Host 'An upstream merge probably brought BlueCaster names back. Restore the fork identity before committing.' -ForegroundColor Yellow
    exit 1
}

Write-Host ("KikuLink identity is intact ({0} checks)." -f $checks) -ForegroundColor Green
exit 0
