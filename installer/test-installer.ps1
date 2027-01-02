<#
.SYNOPSIS
Installs, updates and uninstalls BlueCaster without a question, and checks
what is there after each step. For a computer that is thrown away afterwards:
the release workflow's (.github/workflows/release.yml).

    pwsh installer/test-installer.ps1 -Setup <setup.exe> -Portable <portable.zip>

.DESCRIPTION
-Part App (the default): a new installation, the in-app update over it while
the core runs (/UPDATE, with the same arguments as the app), and the
uninstaller while the window and the core run.

-Part Service: the keyboard and mouse service, added by the installed
program, its removal with the adapters it recorded (made-up records: no driver
changes), and the uninstaller, which must remove it. Needs administrator
rights.

The script stops before it changes anything when it finds BlueCaster, its
settings or A2DP Windows Bridge.

Not tested: the uninstaller's page and what it offers (giving adapters back
to Windows, deleting the user data, removing VB-Audio's cables), the change
from A2DP Windows Bridge, and the BlueCaster driver. A silent run shows no
page, and the rest needs an adapter, a signed driver or an old version.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string]$Setup,
    # The same build's portable zip: the installed files must be its files
    [Parameter(Mandatory)]
    [string]$Portable,
    [ValidateSet('App', 'Service')]
    [string]$Part = 'App',
    # Setup's logs
    [string]$LogDir = (Join-Path ([IO.Path]::GetTempPath()) 'bluecaster-installer-test')
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$app = Join-Path $env:LOCALAPPDATA 'BlueCaster'
$data = Join-Path $env:APPDATA 'BlueCaster'
$kept = Join-Path $data 'installer-test.txt'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{C7A109ED-F618-4214-8186-E4472C3BDD10}_is1'
$languageKey = 'HKCU:\Software\BlueCaster'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$startMenu = Join-Path ([Environment]::GetFolderPath('Programs')) 'BlueCaster'
$desktopIcon = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'BlueCaster.lnk'
$serviceFolder = Join-Path $env:ProgramFiles 'BlueCaster Service'
$programs = 'bluecaster', 'bluecaster-core', 'bluecaster-driver'

$failed = 0
function Test-That([string]$What, [bool]$Ok, [string]$Found = '') {
    if (-not $Ok) { $script:failed++ }
    Write-Host ("{0}  {1}{2}" -f $(if ($Ok) { 'ok    ' } else { 'FAILED' }), $What, $(if ($Ok -or -not $Found) { '' } else { ": $Found" }))
}

function Wait-Until([int]$Seconds, [scriptblock]$Condition) {
    $end = (Get-Date).AddSeconds($Seconds)
    while (-not (& $Condition)) {
        if ((Get-Date) -ge $end) { return $false }
        Start-Sleep -Milliseconds 500
    }
    $true
}

function Get-Value([string]$Key, [string]$Name) {
    $item = Get-Item -LiteralPath $Key -ErrorAction Ignore
    if ($item) { $item.GetValue($Name) }
}

function Get-Running([string]$Name) {
    @(Get-Process $Name -ErrorAction Ignore | Where-Object Path -EQ (Join-Path $app "$Name.exe"))
}

# What an uninstalled BlueCaster must not leave. The settings stay
function Get-Leftover {
    foreach ($path in $app, $startMenu, $desktopIcon, $serviceFolder, $uninstallKey, $languageKey) {
        if (Test-Path -LiteralPath $path) { $path }
    }
    if ($null -ne (Get-Value $runKey 'BlueCaster')) { 'the Run value' }
    if (Get-Service BlueCaster -ErrorAction Ignore) { 'the service' }
    foreach ($process in Get-Process $programs -ErrorAction Ignore) { "$($process.Name).exe is running" }
}

# Runs a program to its end: its exit code
function Invoke-Program([string]$Exe, [string]$Arguments, [int]$Seconds = 180) {
    Write-Host "> $(Split-Path $Exe -Leaf) $Arguments"
    $process = Start-Process -FilePath $Exe -ArgumentList $Arguments -PassThru
    # Without its handle, the exit code is lost
    $null = $process.Handle
    if (-not $process.WaitForExit($Seconds * 1000)) {
        $process.Kill($true)
        throw "$(Split-Path $Exe -Leaf) did not end within $Seconds seconds: does it ask something?"
    }
    $process.ExitCode
}

function Install-App([string]$Arguments, [string]$Log) {
    $code = Invoke-Program $Setup "$Arguments /LOG=`"$(Join-Path $LogDir $Log)`""
    Test-That 'Setup succeeds' ($code -eq 0) "exit code $code"
}

function Uninstall-App {
    $exe = (Get-Value $uninstallKey 'UninstallString').Trim('"')
    $code = Invoke-Program $exe "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LOG=`"$(Join-Path $LogDir 'uninstall.log')`""
    Test-That 'the uninstaller succeeds' ($code -eq 0) "exit code $code"
    # It finishes in a copy of itself
    $null = Wait-Until 60 { -not (Get-Leftover) }
    $left = @(Get-Leftover)
    Test-That 'nothing is left' ($left.Count -eq 0) ($left -join ', ')
}

# Every file of the package, unchanged, and the uninstaller
function Test-Files {
    $list = {
        param($folder)
        Get-ChildItem -LiteralPath $folder -Recurse -File -Force | Where-Object Name -NotLike 'unins*' | ForEach-Object {
            "$([IO.Path]::GetRelativePath($folder, $_.FullName)) $((Get-FileHash -LiteralPath $_.FullName).Hash)"
        }
    }
    $difference = @(Compare-Object @(& $list $package) @(& $list $app))
    $shown = $difference | ForEach-Object { "$($_.SideIndicator) $($_.InputObject -replace ' \w+$')" }
    Test-That 'the installed files are those of the portable zip' ($difference.Count -eq 0) ($shown -join ', ')
    Test-That 'the uninstaller is there' (Test-Path -LiteralPath (Join-Path $app 'unins000.exe'))
    # A feature of developer mode: no release brings its driver
    $audio = @(Get-ChildItem -LiteralPath $app -Recurse -File -Filter 'bluecasteraudio.*')
    Test-That 'the audio cable''s driver is not part of it' ($audio.Count -eq 0) (@($audio | ForEach-Object Name) -join ', ')
}

function Test-Registration {
    $found = Get-Value $uninstallKey 'DisplayVersion'
    Test-That "Windows lists version $version" ($found -eq $version) "$found"
    # The service add-on finds the window through it
    $found = Get-Value $uninstallKey 'InstallLocation'
    Test-That 'Windows lists the folder' ($found -eq "$app\") "$found"
    $found = Get-Value $languageKey 'SetupLanguage'
    Test-That 'the language is kept for the app' ($found -eq 'de') "$found"
    $target = if (Test-Path -LiteralPath $desktopIcon) {
        (New-Object -ComObject WScript.Shell).CreateShortcut($desktopIcon).TargetPath
    }
    Test-That 'the desktop icon starts the window' ($target -eq (Join-Path $app 'bluecaster.exe')) "$target"
    $count = @(Get-ChildItem $startMenu -Filter *.lnk -ErrorAction Ignore).Count
    Test-That 'the Start menu has the window and the uninstaller' ($count -eq 2) "$count shortcuts"
}

function Test-App {
    Write-Host "`n--- A new installation"
    # German: an update must not go back to the language of Windows
    Install-App '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LANG=de' 'install.log'
    Test-Files
    Test-Registration
    foreach ($name in $programs) {
        $found = (Get-Item (Join-Path $app "$name.exe")).VersionInfo.ProductVersion
        Test-That "$name.exe is version $version" ($found -eq $version) "$found"
    }
    Test-That 'it does not start with Windows' ($null -eq (Get-Value $runKey 'BlueCaster'))
    Test-That 'there is no service' (-not (Get-Service BlueCaster -ErrorAction Ignore))
    Test-That 'nothing was started' (-not (Get-Process $programs -ErrorAction Ignore))

    Write-Host "`n--- The in-app update, while the core runs"
    New-Item -ItemType Directory -Force $data | Out-Null
    Set-Content $kept 'The user''s data'
    # The core asks GitHub for a newer release otherwise
    Set-Content (Join-Path $data 'settings.json') '{"check_updates_on_startup": false}'
    Start-Process (Join-Path $app 'bluecaster-core.exe') '--background'
    $up = Wait-Until 60 {
        $mutex = $null
        [Threading.Mutex]::TryOpenExisting('Local\BlueCaster_Core', [ref]$mutex)
        # Kept open, Setup would take it for a running core
        if ($mutex) { $mutex.Dispose() }
    }
    Test-That 'the installed core starts' $up
    # The mutex comes first, then the pipe that Setup asks it over
    Start-Sleep -Seconds 5
    $before = @(Get-Running 'bluecaster-core' | ForEach-Object Id)
    Test-That 'the core stays' ($before.Count -ge 1)
    # An older version: another file, one missing, and the program elsewhere
    Set-Content (Join-Path $app 'licenses\README.txt') 'An older version'
    Remove-Item (Join-Path $app 'bluecaster-driver.exe')
    # A new account has no Run key yet
    if (-not (Test-Path $runKey)) { New-Item $runKey -Force | Out-Null }
    New-ItemProperty $runKey 'BlueCaster' -Value '"C:\Moved\bluecaster-core.exe" --background' -Force | Out-Null

    # As crates/app/ui-host/src/update.rs starts it
    Install-App '/UPDATE /SILENT /NORESTART' 'update.log'
    $log = Get-Content -Raw (Join-Path $LogDir 'update.log')
    Test-That 'Setup asked the core to exit' ($log -match 'bluecaster-core\.exe --quit: exit code 0')
    $still = @(Get-Running 'bluecaster-core' | Where-Object Id -In $before)
    Test-That 'the old core has ended' ($still.Count -eq 0)
    Test-Files
    Test-Registration
    $found = Get-Value $runKey 'BlueCaster'
    Test-That 'it starts with Windows from its folder' ($found -eq "`"$app\bluecaster-core.exe`" --background") "$found"
    Test-That 'the user''s data is still there' (Test-Path -LiteralPath $kept)
    Test-That 'Setup started the window' (Wait-Until 30 { Get-Running 'bluecaster' })
    Test-That 'the window started the core' (Wait-Until 60 { Get-Running 'bluecaster-core' })
    $says = {
        param($text)
        Get-ChildItem (Join-Path $data 'logs') -Recurse -Filter ui.log -ErrorAction Ignore | Select-String -SimpleMatch $text
    }
    Test-That 'the window opened' (Wait-Until 60 { & $says '[main] shown' })
    Test-That 'the window reached the core' (Wait-Until 60 { & $says 'core connected (' })

    Write-Host "`n--- The uninstaller, while the window and the core run"
    Uninstall-App
    # Nobody was asked whether it may go
    Test-That 'the user''s data is still there' (Test-Path -LiteralPath $kept)
    Copy-Item (Join-Path $data 'logs') (Join-Path $LogDir 'app-logs') -Recurse -ErrorAction Ignore
    Remove-Item -Recurse -Force $data
}

function Add-Service {
    $code = Invoke-Program (Join-Path $app 'bluecaster-core.exe') '--service-setup install'
    Test-That 'the service is added' ($code -eq 0) "exit code $code"
    # It may also start and end again
    Start-Sleep -Seconds 10
}

# As the uninstaller removes the service when the adapters go back to Windows.
# One adapter was on WinUSB before BlueCaster (nothing to undo, its record
# goes), the other one is not plugged in (its record stays)
function Test-RecordedAdapters {
    Write-Host "`n--- The service's removal with recorded adapters"
    $records = Join-Path $env:ProgramData 'BlueCaster\adapters\driver'
    New-Item -ItemType Directory -Force $records | Out-Null
    $before = Join-Path $records 'before.json'
    $absent = Join-Path $records 'absent.json'
    Set-Content $before '{"instance_id": "USB\\VID_FFFF&PID_FFFE\\TEST", "already_winusb": true}'
    Set-Content $absent '{"instance_id": "USB\\VID_FFFF&PID_FFFF\\TEST"}'
    # As the service's own files are: it trusts no single user's
    icacls (Join-Path $env:ProgramData 'BlueCaster\adapters') /setowner '*S-1-5-32-544' /T | Out-Null
    $code = Invoke-Program (Join-Path $app 'bluecaster-core.exe') '--service-setup remove --restore-adapters --remove-data'
    Test-That 'it reports an adapter that did not go back' ($code -eq 26) "exit code $code"
    Test-That 'the driver helper read the service''s records' (-not (Test-Path -LiteralPath $before))
    Test-That 'the absent adapter keeps its record, though the data goes' (Test-Path -LiteralPath $absent)
    $left = @(Get-ChildItem -LiteralPath (Join-Path $env:ProgramData 'BlueCaster') -Recurse -File -ErrorAction Ignore)
    Test-That 'nothing else of the data is left' ($left.Count -eq 1) (@($left | ForEach-Object Name) -join ', ')
    Test-That 'the service is gone all the same' (-not (Get-Service BlueCaster -ErrorAction Ignore))
    Test-That 'so is its folder' (-not (Test-Path -LiteralPath $serviceFolder))
    Remove-Item -LiteralPath $absent -ErrorAction Ignore
}

function Test-Service {
    $me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
    if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'The service needs administrator rights'
    }
    Write-Host "`n--- The service"
    Install-App '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LANG=de' 'install.log'
    # Any user can make the data folder before the service is there
    $serviceData = Join-Path $env:ProgramData 'BlueCaster'
    $aside = "$serviceData.untrusted-1"
    New-Item -ItemType Directory $serviceData | Out-Null
    Set-Content (Join-Path $serviceData 'planted.txt') 'x'
    icacls $serviceData /grant '*S-1-5-32-545:(OI)(CI)M' | Out-Null
    Add-Service
    Test-That 'a data folder that users can change is not used' (-not (Test-Path -LiteralPath (Join-Path $serviceData 'planted.txt')))
    Test-That 'it was moved aside' (Test-Path -LiteralPath (Join-Path $aside 'planted.txt'))
    # Told in Windows' log, and in the window through this note
    $events = @(Get-WinEvent -LogName Application -FilterXPath "*[System/Provider[@Name='BlueCaster']]" -ErrorAction Ignore)
    Test-That 'Windows'' log names the place' (@($events | Where-Object { (@($_.Properties | ForEach-Object Value) -join ' ') -like "*$aside*" }).Count -gt 0)
    Test-That 'the window can name it too' (Test-Path -LiteralPath (Join-Path $serviceData 'data_set_aside.json'))
    Test-That 'users cannot open the new one' (-not ((icacls $serviceData) -match 'S-1-5-32-545|\\Users:'))
    $service = Get-Service BlueCaster -ErrorAction Ignore
    Test-That 'the service runs' ($service -and $service.Status -eq 'Running') "$(if ($service) { $service.Status })"
    $command = (Get-CimInstance Win32_Service -Filter "Name='BlueCaster'")?.PathName
    Test-That 'it runs from its own folder' ("$command" -like "*$serviceFolder\bluecaster-core.exe*") "$command"

    Test-RecordedAdapters
    Test-That 'the data moved aside went with the data' (-not (Test-Path -LiteralPath $aside))
    Add-Service

    Write-Host "`n--- The uninstaller, while the service runs"
    Uninstall-App
}

$Setup = (Resolve-Path -LiteralPath $Setup).Path
$Portable = (Resolve-Path -LiteralPath $Portable).Path
$cargo = Get-Content -Raw (Join-Path $PSScriptRoot '../Cargo.toml')
if ($cargo -notmatch '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
    throw 'no [workspace.package] version in Cargo.toml'
}
$version = $Matches[1]

$there = @(
    Get-Leftover
    foreach ($path in $data, (Join-Path $env:APPDATA 'A2DPWB'), (Join-Path $env:LOCALAPPDATA 'A2DP Windows Bridge')) {
        if (Test-Path -LiteralPath $path) { $path }
    }
)
if ($there) {
    throw "BlueCaster is or was on this computer ($($there -join ', ')). This test is for a computer that is thrown away afterwards."
}

$LogDir = [IO.Path]::GetFullPath($LogDir, $PWD.Path)
New-Item -ItemType Directory -Force $LogDir | Out-Null
$unpacked = Join-Path ([IO.Path]::GetTempPath()) "bluecaster-package-$PID"
Expand-Archive -LiteralPath $Portable -DestinationPath $unpacked
$package = Join-Path $unpacked "BlueCaster-$version"
try {
    if ($Part -eq 'App') { Test-App } else { Test-Service }
} finally {
    Remove-Item -Recurse -Force $unpacked
}
if ($failed) { throw "$failed checks failed. Setup's logs: $LogDir" }
Write-Host "`nAll checks passed"
