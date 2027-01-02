<#
.SYNOPSIS
Drives the test VM of BlueCaster's drivers from the host: VM power, snapshots,
signing, deploying, Driver Verifier and crash dumps.

.DESCRIPTION
Nothing here loads a driver on the host. Every driver step runs in the guest over SSH.
-Driver chooses the driver: usb (BlueCasterUsb, the default) or audio (BlueCasterAudio).

  kit                 Make the test certificate, the SSH key and the guest kit (out\kit)
  start | stop        Start the VM / shut it down (stop -Hard: power off)
  restart             Restart the guest and wait for SSH
  status              VM running, SSH reachable, driver service, dump waiting
  wait                Wait until the guest answers over SSH
  snapshot [name]     Take a snapshot (default: Snapshot in the config)
  revert [name]       Go back to a snapshot and start the VM
  sign                Sign the driver package with the test certificate (into out\pkg)
  deploy              sign + copy to the guest + pnputil /add-driver (+ AppFiles)
  install             deploy + add the first cable, or update the driver of all (audio only)
  remove              Remove all cables and the package (audio only)
  run <command>       Run a PowerShell command in the guest
  verifier on|off|query   Driver Verifier on the driver (on/off restart the guest)
  verifier now            The same without a restart, until the driver is replaced
  dump                Fetch the guest's crash dumps into out\dumps and analyze them with kd
  kd                  Live kernel debugging over KDNET (interactive)

.EXAMPLE
.\vm.ps1 deploy
.\vm.ps1 run 'Start-Process -Wait -NoNewWindow C:\bc-test\app\bluecaster-driver.exe list'
.\vm.ps1 run 'C:\bc-test\app\driver_bringup.exe all'
.\vm.ps1 install -Driver audio
#>
[CmdletBinding()]
param(
    [Parameter(Position = 0, Mandatory)]
    [ValidateSet('kit', 'start', 'stop', 'restart', 'status', 'wait', 'snapshot', 'revert', 'sign', 'deploy',
                 'install', 'remove', 'run', 'verifier', 'dump', 'kd')]
    [string]$Action,
    [Parameter(Position = 1, ValueFromRemainingArguments)]
    [string[]]$Rest,
    [ValidateSet('usb', 'audio')]
    [string]$Driver = 'usb',
    [switch]$Hard,
    [int]$TimeoutSec = 300
)

$ErrorActionPreference = 'Stop'
$Here      = $PSScriptRoot
$Out       = Join-Path $Here 'out'
$KeyFile   = Join-Path $HOME '.ssh\bluecaster-testvm'
$CertName  = 'CN=BlueCaster Test VM (test only)'
$GuestRoot = 'C:\bc-test'

# What differs between the drivers. Package, AppDir and AppFiles name the
# config's entries; HardwareId is that of a device the installer creates.
$Drv = @{
    usb = @{
        Dir = Split-Path $Here -Parent; Module = 'bluecasterusb'; Service = 'BlueCasterUsb'
        Package = 'Package'; AppDir = 'AppDir'; AppFiles = 'AppFiles'
        DefaultPackage = 'target\release\bluecasterusb_package'
        GuestDir = 'app'; HardwareId = $null
    }
    audio = @{
        Dir = Join-Path (Split-Path (Split-Path $Here -Parent) -Parent) 'bluecaster-audio'
        Module = 'bluecasteraudio'; Service = 'BlueCasterAudio'
        Package = 'AudioPackage'; AppDir = 'AudioAppDir'; AppFiles = 'AudioAppFiles'
        DefaultPackage = 'target\release\bluecasteraudio_package'
        GuestDir = 'audio'; HardwareId = 'ROOT\BlueCasterAudio'
    }
}[$Driver]
$GuestApp = "$GuestRoot\$($Drv.GuestDir)"

function Write-Step([string]$Text) { Write-Host "==> $Text" -ForegroundColor Cyan }

# --- Config -----------------------------------------------------------------
function Get-Config {
    $path = Join-Path $Here 'vm.config.psd1'
    if (-not (Test-Path $path)) {
        throw "Missing $path. Copy vm.config.example.psd1 to vm.config.psd1 and fill it in."
    }
    $c = Import-PowerShellDataFile $path
    if (-not (Test-Path $c.Vmx)) { throw "VM not found: $($c.Vmx) (Vmx in vm.config.psd1)." }
    if (-not (Test-Path $c.Vmrun)) { throw "vmrun.exe not found: $($c.Vmrun) (Vmrun in vm.config.psd1)." }
    $c
}

function Resolve-FromDriverDir([string]$Path) {
    if ([System.IO.Path]::IsPathRooted($Path)) { $Path } else { Join-Path $Drv.Dir $Path }
}

function Get-PackageDir {
    $path = $Cfg[$Drv.Package]
    Resolve-FromDriverDir $(if ($path) { $path } else { $Drv.DefaultPackage })
}

# --- VMware -----------------------------------------------------------------
function Invoke-Vmrun([string[]]$VmArgs) {
    $out = & $Cfg.Vmrun -T ws @VmArgs 2>&1
    if ($LASTEXITCODE -ne 0) { throw "vmrun $($VmArgs[0]) failed: $out" }
    $out
}

function Test-VmRunning {
    $list = & $Cfg.Vmrun -T ws list
    $full = (Resolve-Path $Cfg.Vmx).Path
    [bool]($list | Where-Object { $_ -and ((Resolve-Path $_ -ErrorAction SilentlyContinue).Path -eq $full) })
}

function Start-Vm {
    if (Test-VmRunning) { return }
    $vmArgs = @('start', $Cfg.Vmx)
    if (-not $Cfg.Gui) { $vmArgs += 'nogui' }
    Invoke-Vmrun $vmArgs | Out-Null
}

# --- SSH --------------------------------------------------------------------
function Get-GuestIp {
    if ($Cfg.GuestIp) { return $Cfg.GuestIp }
    $ip = (& $Cfg.Vmrun -T ws getGuestIPAddress $Cfg.Vmx -wait 2>&1 | Select-Object -Last 1).ToString().Trim()
    if ($ip -notmatch '^\d+\.\d+\.\d+\.\d+$') { throw "VMware Tools gave no guest IP address ($ip). Set GuestIp in vm.config.psd1." }
    $ip
}

function Get-SshArgs {
    if (-not (Test-Path $KeyFile)) { throw "No SSH key yet. Run: .\vm.ps1 kit" }
    New-Item -ItemType Directory -Force -Path $Out | Out-Null
    @('-i', $KeyFile,
      '-o', 'BatchMode=yes',
      '-o', 'ConnectTimeout=5',
      '-o', 'StrictHostKeyChecking=accept-new',
      '-o', "UserKnownHostsFile=$(Join-Path $Out 'known_hosts')")
}

function Get-Target { "$($Cfg.GuestUser)@$(Get-GuestIp)" }

function Get-GuestSshArgs([string]$Script) {
    # Encoded, so quotes survive the trip through the guest's shell.
    # No progress records: over SSH they arrive as CLIXML noise.
    $wrapped = "`$ErrorActionPreference='Stop'; `$ProgressPreference='SilentlyContinue'; & { $Script }; exit `$LASTEXITCODE"
    $enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($wrapped))
    (Get-SshArgs) + @((Get-Target), "powershell -NoProfile -NonInteractive -EncodedCommand $enc")
}

# Runs a PowerShell script in the guest, shows its output, returns its exit code.
function Invoke-Guest([string]$Script, [switch]$Quiet) {
    $sshArgs = Get-GuestSshArgs $Script
    if ($Quiet) { & ssh @sshArgs 2>$null | Out-Null } else { & ssh @sshArgs | Out-Host }
    $LASTEXITCODE
}

# Runs a PowerShell script in the guest and returns its output lines.
function Get-GuestOutput([string]$Script) {
    $lines = & ssh @(Get-GuestSshArgs $Script)
    if ($LASTEXITCODE -ne 0) { throw "Guest command failed ($LASTEXITCODE)." }
    @($lines | Where-Object { $_ })
}

function Test-Guest { (Invoke-Guest 'exit 0' -Quiet) -eq 0 }

function Wait-Guest {
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-Date) -lt $deadline) {
        try { if (Test-Guest) { return } } catch { }
        Start-Sleep -Seconds 3
    }
    throw "The guest did not answer over SSH within $TimeoutSec s."
}

function Restart-Guest {
    Invoke-Guest 'shutdown.exe /r /t 0' -Quiet | Out-Null
    # Wait until it has gone down, so Wait-Guest does not see the old session.
    $deadline = (Get-Date).AddSeconds(120)
    while ((Get-Date) -lt $deadline) {
        $up = $false
        try { $up = Test-Guest } catch { }
        if (-not $up) { break }
        Start-Sleep -Seconds 2
    }
    Wait-Guest
}

# Local paths go to scp relative: scp would read "C:" as a host name.
function Copy-ToGuest([string]$LocalDir, [string]$RemoteParent) {
    $remote = ($RemoteParent -replace '\\', '/')
    $sshArgs = Get-SshArgs
    Push-Location (Split-Path $LocalDir -Parent)
    try { & scp @sshArgs -r -q (Split-Path $LocalDir -Leaf) "$(Get-Target):$remote/" }
    finally { Pop-Location }
    if ($LASTEXITCODE -ne 0) { throw "scp to the guest failed ($LASTEXITCODE)." }
}

function Copy-FromGuest([string]$RemotePath, [string]$LocalDir) {
    $remote = ($RemotePath -replace '\\', '/')
    $sshArgs = Get-SshArgs
    Push-Location $LocalDir
    try { & scp @sshArgs -q "$(Get-Target):$remote" . }
    finally { Pop-Location }
    if ($LASTEXITCODE -ne 0) { throw "scp from the guest failed ($LASTEXITCODE): $RemotePath" }
}

# --- Signing ----------------------------------------------------------------
function Get-TestCert {
    Get-ChildItem Cert:\CurrentUser\My |
        Where-Object { $_.Subject -eq $CertName -and $_.HasPrivateKey -and $_.NotAfter -gt (Get-Date) } |
        Sort-Object NotAfter -Descending | Select-Object -First 1
}

function Get-SignTool {
    $found = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
             Sort-Object { [version]($_.Directory.Parent.Name) } -Descending | Select-Object -First 1
    if (-not $found) { throw 'signtool.exe not found. Install the Windows SDK.' }
    $found.FullName
}

function Invoke-Sign {
    $cert = Get-TestCert
    if (-not $cert) { throw "No test certificate yet. Run: .\vm.ps1 kit" }
    $src = Get-PackageDir
    if (-not (Test-Path (Join-Path $src '*.inf'))) { throw "No driver package in $src. Build the driver first (cargo wdk build --profile release --sign-mode off)." }

    $pkg = Join-Path $Out 'pkg'
    if (Test-Path $pkg) { Remove-Item $pkg -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $pkg | Out-Null
    Copy-Item (Join-Path $src '*') $pkg -Recurse

    # The catalog holds the .sys file's Authenticode hash, which leaves the
    # signature out, so signing the .sys again keeps the catalog valid.
    $signtool = Get-SignTool
    $files = @(Get-ChildItem $pkg -Include '*.sys', '*.cat' -Recurse | Sort-Object { $_.Extension -eq '.cat' })
    if (-not ($files | Where-Object Extension -eq '.cat')) { throw "No .cat in $src. The package needs a catalog (inf2cat)." }
    foreach ($f in $files) {
        # Even with /q, signtool prints "Done Adding Additional Store", which
        # would become part of this function's result.
        $log = & $signtool sign /q /fd SHA256 /sha1 $cert.Thumbprint $f.FullName 2>&1
        if ($LASTEXITCODE -ne 0) { throw "signtool failed on $($f.Name): $log" }
    }
    Write-Host "Signed: $($files.Name -join ', ')"
    $pkg
}

# --- Deploying --------------------------------------------------------------
# Signs the package, copies it with the config's app files, and stages it.
function Invoke-Deploy {
    $pkg = Invoke-Sign
    Wait-Guest

    $stage = Join-Path $Out 'stage'
    if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
    $app = Join-Path $stage $Drv.GuestDir
    New-Item -ItemType Directory -Force -Path $app | Out-Null
    # bluecaster-driver.exe looks for the package in a driver folder beside it.
    Copy-Item $pkg (Join-Path $app 'driver') -Recurse
    if ($Cfg[$Drv.AppDir]) {
        foreach ($f in $Cfg[$Drv.AppFiles]) {
            $p = Join-Path (Resolve-FromDriverDir $Cfg[$Drv.AppDir]) $f
            if (-not (Test-Path $p)) { throw "Missing app file: $p" }
            Copy-Item $p $app
        }
    }

    Write-Step 'Copying to the guest'
    Invoke-Guest "if (Test-Path $GuestApp) { Remove-Item $GuestApp -Recurse -Force }; New-Item -ItemType Directory -Force $GuestRoot | Out-Null" | Out-Null
    Copy-ToGuest $app $GuestRoot

    Write-Step 'pnputil /add-driver'
    $inf = (Get-ChildItem $pkg -Filter '*.inf' | Select-Object -First 1).Name
    $code = Invoke-Guest "pnputil /add-driver $GuestApp\driver\$inf"
    if ($code -ne 0) { throw "pnputil failed in the guest ($code)." }
}

function Assert-CreatedDevice {
    if (-not $Drv.HardwareId) { throw "The $Driver driver runs on real hardware. Use deploy, then bind an adapter." }
}

function Show-Device {
    Invoke-Guest (@'
$d = @(Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains '{HWID}' })
if ($d) { $d | ForEach-Object { "$($_.InstanceId): $($_.Status), problem $($_.Problem)" } } else { 'No {HWID} device.' }
'@ -replace '{HWID}', $Drv.HardwareId) | Out-Null
}

# --- Actions ----------------------------------------------------------------
switch ($Action) {

    'kit' {
        New-Item -ItemType Directory -Force -Path $Out | Out-Null
        $kit = Join-Path $Out 'kit'
        New-Item -ItemType Directory -Force -Path $kit | Out-Null

        Write-Step 'Test certificate'
        $cert = Get-TestCert
        if (-not $cert) {
            $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $CertName `
                -CertStoreLocation Cert:\CurrentUser\My -KeyAlgorithm RSA -KeyLength 3072 `
                -HashAlgorithm SHA256 -NotAfter (Get-Date).AddYears(3)
            Write-Host "Made $($cert.Thumbprint) in CurrentUser\My (private key stays on this PC)."
        } else {
            Write-Host "Using $($cert.Thumbprint)."
        }
        Export-Certificate -Cert $cert -FilePath (Join-Path $kit 'bluecaster-test.cer') | Out-Null

        Write-Step 'SSH key'
        if (-not (Test-Path $KeyFile)) {
            New-Item -ItemType Directory -Force -Path (Split-Path $KeyFile) | Out-Null
            # An empty passphrase: Windows PowerShell 5.1 drops a bare '' argument.
            $empty = if ($PSVersionTable.PSVersion -ge [version]'7.3') { '' } else { '""' }
            & ssh-keygen -q -t ed25519 -N $empty -C 'bluecaster-testvm' -f $KeyFile
            if ($LASTEXITCODE -ne 0) { throw 'ssh-keygen failed.' }
        }
        Copy-Item "$KeyFile.pub" (Join-Path $kit 'host.pub') -Force

        Copy-Item (Join-Path $Here 'guest-setup.ps1') $kit -Force

        Write-Step 'OpenSSH server MSI for the guest'
        if (-not (Get-ChildItem $kit -Filter 'OpenSSH-Win64-*.msi')) {
            [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
            $rel = Invoke-RestMethod 'https://api.github.com/repos/PowerShell/Win32-OpenSSH/releases/latest' `
                -Headers @{ 'User-Agent' = 'bluecaster-test-vm' }
            $asset = $rel.assets | Where-Object { $_.name -like 'OpenSSH-Win64-*.msi' } | Select-Object -First 1
            if (-not $asset) { throw "No OpenSSH-Win64 MSI in Win32-OpenSSH $($rel.tag_name)." }
            $msi = Join-Path $kit $asset.name
            Invoke-WebRequest $asset.browser_download_url -OutFile $msi -UseBasicParsing
            $sig = Get-AuthenticodeSignature $msi
            if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation') {
                Remove-Item $msi
                throw "The downloaded MSI is not signed by Microsoft ($($sig.Status))."
            }
            Write-Host "Added $($asset.name)."
        }
        Write-Host ''
        Write-Host "Kit ready: $kit" -ForegroundColor Green
        Write-Host 'Copy that folder into the guest (drag and drop) and run guest-setup.ps1 there as administrator.'
        return
    }
}

$Cfg = Get-Config

switch ($Action) {

    'start' {
        Start-Vm
        Write-Step 'Waiting for SSH'
        Wait-Guest
        Write-Host 'Guest is up.'
    }

    'stop' {
        if (-not (Test-VmRunning)) { Write-Host 'VM is not running.'; break }
        Invoke-Vmrun @('stop', $Cfg.Vmx, $(if ($Hard) { 'hard' } else { 'soft' })) | Out-Null
        Write-Host 'Stopped.'
    }

    'status' {
        $running = Test-VmRunning
        $ssh = $false
        if ($running) { try { $ssh = Test-Guest } catch { } }
        Write-Host "VM running:    $running"
        Write-Host "SSH reachable: $ssh"
        if ($ssh) {
            Invoke-Guest (@'
$svc = Get-Service {SERVICE} -ErrorAction SilentlyContinue
"Driver service: " + $(if ($svc) { $svc.Status } else { 'not installed' })
"Crash dump:     " + $(if (Test-Path C:\Windows\MEMORY.DMP) { 'waiting (vm.ps1 dump)' } else { 'none' })
"Minidumps:      " + @(Get-ChildItem C:\Windows\Minidump\*.dmp -ErrorAction SilentlyContinue).Count
"Test signing:   " + [bool](bcdedit /enum '{current}' | Select-String 'testsigning\s+Yes')
"Verifier:       " + ((verifier /querysettings | Select-String -SimpleMatch '{MODULE}.sys') -ne $null)
'@ -replace '{SERVICE}', $Drv.Service -replace '{MODULE}', $Drv.Module) | Out-Null
        }
    }

    'wait' { Wait-Guest; Write-Host 'Guest is up.' }

    'restart' { Restart-Guest; Write-Host 'Guest is up.' }

    'snapshot' {
        $name = if ($Rest) { $Rest[0] } else { $Cfg.Snapshot }
        # A running VM's snapshot saves all its memory (minutes for 16 GB) and
        # reverts into that running state. Take it powered off instead.
        if (Test-VmRunning) {
            Write-Step 'Shutting the VM down first'
            Invoke-Vmrun @('stop', $Cfg.Vmx, 'soft') | Out-Null
        }
        Invoke-Vmrun @('snapshot', $Cfg.Vmx, $name) | Out-Null
        Write-Host "Snapshot '$name' taken (VM off; .\vm.ps1 start to continue)."
    }

    'revert' {
        $name = if ($Rest) { $Rest[0] } else { $Cfg.Snapshot }
        Invoke-Vmrun @('revertToSnapshot', $Cfg.Vmx, $name) | Out-Null
        Write-Host "Back at snapshot '$name'."
        Start-Vm
        Wait-Guest
        Write-Host 'Guest is up.'
    }

    'sign' { Invoke-Sign | Out-Null }

    'deploy' {
        Invoke-Deploy
        if ($Drv.HardwareId) { Write-Host 'Deployed. Create the device with: install'; break }
        Write-Host ''
        # bluecaster-driver.exe is a windows-subsystem program: PowerShell does
        # not wait for it unless Start-Process -Wait runs it
        $exe = "Start-Process -Wait -NoNewWindow $GuestApp\bluecaster-driver.exe"
        Write-Host "Deployed to $GuestApp. Bind an adapter with:" -ForegroundColor Green
        Write-Host "  .\vm.ps1 run '$exe list'"
        Write-Host "  .\vm.ps1 run '$exe assign,`"<instance-id>`",--method,driver,--out,$GuestRoot\assign.json'"
    }

    'install' {
        Assert-CreatedDevice
        Invoke-Deploy
        # The same way as for a user: audio-cable creates every cable
        Write-Step 'Cables'
        $code = Invoke-Guest (@'
$tool = '{APP}\audio-cable.exe'
if (-not (Test-Path $tool)) { throw 'audio-cable.exe is missing: add it to AudioAppFiles in vm.config.psd1.' }
if (@(& $tool list) -match '^\d+:') { pnputil /add-driver (Get-ChildItem '{APP}\driver\*.inf')[0].FullName /install } else { & $tool add }
'@ -replace '{APP}', $GuestApp)
        # 259: every cable has this driver already; 3010: done, but the guest has to restart
        if ($code -notin 0, 259, 3010) { throw "Installing the driver failed in the guest ($code)." }
        if ($code -eq 3010) { Write-Host 'The guest needs a restart.' -ForegroundColor Yellow }
        Show-Device
    }

    'remove' {
        Assert-CreatedDevice
        Wait-Guest
        Write-Step "Removing $($Drv.HardwareId) and its package"
        Invoke-Guest (@'
$tool = '{APP}\audio-cable.exe'
if (Test-Path $tool) { & $tool remove-all }
# What the tool left behind; there should be nothing
$ids = @(Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains '{HWID}' } | ForEach-Object InstanceId)
foreach ($id in $ids) { "Left: $id"; pnputil /remove-device $id }
# Windows keeps its records of the devices' children (the private devices),
# which have the module's name as their enumerator
$left = @(Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object InstanceId -like '{MODULE}\*' | ForEach-Object InstanceId)
foreach ($id in $left) { "Left: $id"; pnputil /remove-device $id }
$infs = @(Get-WindowsDriver -Online | Where-Object { (Split-Path $_.OriginalFileName -Leaf) -eq '{MODULE}.inf' } | ForEach-Object Driver)
foreach ($inf in $infs) { pnputil /delete-driver $inf }
'@ -replace '{HWID}', $Drv.HardwareId -replace '{MODULE}', $Drv.Module -replace '{APP}', $GuestApp) | Out-Null
        Show-Device
    }

    'run' {
        if (-not $Rest) { throw 'Usage: .\vm.ps1 run <command>' }
        exit (Invoke-Guest ($Rest -join ' '))
    }

    'verifier' {
        $mode = if ($Rest) { $Rest[0] } else { 'query' }
        switch ($mode) {
            'on' {
                # Standard checks include I/O verification.
                Invoke-Guest "verifier /standard /driver $($Drv.Module).sys" | Out-Null
                Restart-Guest
                Write-Host "Driver Verifier is on for $($Drv.Module).sys."
            }
            'now' {
                # The standard checks by number. The driver has to be loaded.
                # Windows drops the checks when the driver unloads or is replaced.
                $checks = '1 2 4 5 6 8 9 12 18'
                Invoke-Guest "verifier /dif $checks /now /driver $($Drv.Module).sys" | Out-Null
                Invoke-Guest 'verifier /query' | Out-Null
            }
            'off' {
                Invoke-Guest 'verifier /reset' | Out-Null
                Restart-Guest
                Write-Host 'Driver Verifier is off.'
            }
            default { Invoke-Guest 'verifier /querysettings' | Out-Null }
        }
    }

    'dump' {
        Wait-Guest
        $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
        $dir = Join-Path $Out "dumps\$stamp"
        New-Item -ItemType Directory -Force -Path $dir | Out-Null

        $list = Get-GuestOutput 'Get-ChildItem C:\Windows\MEMORY.DMP, C:\Windows\Minidump\*.dmp -ErrorAction SilentlyContinue | ForEach-Object FullName'
        if (-not $list) { Write-Host 'No crash dump in the guest.'; Remove-Item $dir; break }

        Write-Step "Fetching $($list.Count) dump(s)"
        foreach ($remote in $list) {
            Copy-FromGuest $remote $dir
            # Move it aside in the guest, so the next crash is not mixed up with this one.
            Invoke-Guest "Move-Item '$remote' '$GuestRoot\$stamp-$(Split-Path $remote -Leaf)' -Force" -Quiet | Out-Null
        }

        $kd = $Cfg.Kd
        if (-not $kd) {
            $kd = (Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\Debuggers\x64\kd.exe" -ErrorAction SilentlyContinue |
                   Select-Object -First 1).FullName
        }
        if (-not $kd) { $kd = (Get-Command kd.exe -ErrorAction SilentlyContinue).Source }
        if (-not $kd) {
            Write-Host "Dumps in $dir. kd.exe not found: install Debugging Tools for Windows (Windows SDK) or set Kd in vm.config.psd1." -ForegroundColor Yellow
            break
        }

        $pdbDir = Get-PackageDir
        $sym = "$pdbDir;srv*$($Cfg.SymbolCache)*https://msdl.microsoft.com/download/symbols"
        foreach ($d in Get-ChildItem $dir -Filter '*.dmp' | Sort-Object Length) {
            $log = "$($d.FullName).txt"
            Write-Step "Analyzing $($d.Name)"
            & $kd -z $d.FullName -y $sym -logo $log -c ".reload; !analyze -v; lmvm $($Drv.Module); q" | Out-Null
            Write-Host "  $log"
        }
        Write-Host ''
        Write-Host "Dumps and analyses in $dir" -ForegroundColor Green
    }

    'kd' {
        if (-not $Cfg.KdnetKey) { throw 'Set KdnetKey in vm.config.psd1 (guest-setup.ps1 -KdnetHostIp prints it).' }
        $kd = if ($Cfg.Kd) { $Cfg.Kd } else { (Get-Command kd.exe -ErrorAction Stop).Source }
        $pdbDir = Get-PackageDir
        & $kd -k "net:port=$($Cfg.KdnetPort),key=$($Cfg.KdnetKey)" -y "$pdbDir;srv*$($Cfg.SymbolCache)*https://msdl.microsoft.com/download/symbols"
    }
}
