#Requires -RunAsAdministrator
<#
.SYNOPSIS
Prepares a VMware test VM for BlueCasterUsb. Run once, inside the guest, as administrator.

.DESCRIPTION
Run this from the guest kit folder that `vm.ps1 kit` makes on the host. It:

- refuses to run outside a VMware virtual machine (unless -Force)
- turns on test-signing mode (needs Secure Boot off in the VM's settings)
- trusts the test certificate in the kit (Root and TrustedPublisher)
- installs the OpenSSH server, makes PowerShell its shell and adds the host's key
- keeps a kernel memory dump on a crash, and restarts automatically after one
- turns off sleep and hibernation
- with -KdnetHostIp: sets up KDNET network kernel debugging to the host

Restart the guest afterwards; test signing takes effect after the restart.

.PARAMETER KitDir
Folder with bluecaster-test.cer and host.pub. Defaults to this script's folder.

.PARAMETER KdnetHostIp
The host's IP address as the guest sees it (VMware NAT: the VMnet8 adapter's address).

.PARAMETER KdnetPort
KDNET port on the host. Default 50000.

.PARAMETER Force
Run even when the PC does not look like a VMware virtual machine.
#>
[CmdletBinding()]
param(
    [string]$KitDir,
    [string]$KdnetHostIp,
    [int]$KdnetPort = 50000,
    [switch]$Force
)

$ErrorActionPreference = 'Stop'

# Windows PowerShell 5.1 leaves $PSScriptRoot empty in parameter defaults
# when the script runs with -File, so resolve the folder here.
if (-not $KitDir) {
    $KitDir = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
}

function Write-Step([string]$Text) { Write-Host "==> $Text" -ForegroundColor Cyan }

# --- Only in a VM -----------------------------------------------------------
$cs = Get-CimInstance Win32_ComputerSystem
if (-not $Force -and "$($cs.Manufacturer) $($cs.Model)" -notmatch 'VMware') {
    throw "This PC does not look like a VMware virtual machine ($($cs.Manufacturer) $($cs.Model)). " +
          "This script lowers the PC's security. Run it only in the test VM, or pass -Force if this is a test PC."
}

$cer = Join-Path $KitDir 'bluecaster-test.cer'
$pub = Join-Path $KitDir 'host.pub'
foreach ($f in $cer, $pub) {
    if (-not (Test-Path $f)) { throw "Missing $f. Copy the whole kit folder from the host (vm.ps1 kit)." }
}

# Work on local copies: an elevated process can be refused files in a
# synced folder such as OneDrive (E_ACCESSDENIED).
$local = 'C:\bc-test\kit'
New-Item -ItemType Directory -Force -Path $local | Out-Null
try {
    Copy-Item $cer, $pub $local -Force
} catch {
    throw "Cannot read the kit in $KitDir ($($_.Exception.Message)). Copy the kit folder to C:\ (outside OneDrive) and run the script from there."
}
$cer = Join-Path $local 'bluecaster-test.cer'
$pub = Join-Path $local 'host.pub'

# --- Test signing -----------------------------------------------------------
Write-Step 'Test-signing mode'
$secureBoot = $false
try { $secureBoot = Confirm-SecureBootUEFI } catch { $secureBoot = $false }
if ($secureBoot) {
    throw 'Secure Boot is on in this VM. Turn the VM off, clear "Enable secure boot" ' +
          '(VM Settings > Options > Advanced), start it again and run this script again.'
}
& bcdedit.exe /set testsigning on | Out-Host
if ($LASTEXITCODE -ne 0) { throw "bcdedit /set testsigning on failed ($LASTEXITCODE)." }

# --- Test certificate -------------------------------------------------------
Write-Step 'Trust the test certificate'
foreach ($store in 'Root', 'TrustedPublisher') {
    $out = & certutil.exe -f -addstore $store $cer
    if ($LASTEXITCODE -ne 0) { throw "certutil -addstore $store failed ($LASTEXITCODE): $($out -join ' ')" }
}

# --- OpenSSH server ---------------------------------------------------------
Write-Step 'OpenSSH server'
# Microsoft's Win32-OpenSSH MSI from GitHub. The Optional features route
# (Add-WindowsCapability) goes through Windows Update and is often slow or
# fails while Windows adds language features after setup.
if (-not (Get-Service sshd -ErrorAction SilentlyContinue)) {
    $arch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'Arm64' } else { 'Win64' }
    # vm.ps1 kit puts the MSI into the kit; download it only when it is missing.
    $kitMsi = Get-ChildItem $KitDir -Filter "OpenSSH-$arch-*.msi" -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($kitMsi) {
        $msi = Join-Path 'C:\bc-test' $kitMsi.Name
        Copy-Item $kitMsi.FullName $msi -Force
        Write-Host "Using $($kitMsi.Name) from the kit"
    } else {
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        $rel = Invoke-RestMethod 'https://api.github.com/repos/PowerShell/Win32-OpenSSH/releases/latest' `
            -Headers @{ 'User-Agent' = 'bluecaster-test-vm' }
        $asset = $rel.assets | Where-Object { $_.name -like "OpenSSH-$arch-*.msi" } | Select-Object -First 1
        if (-not $asset) { throw "No OpenSSH-$arch MSI in Win32-OpenSSH $($rel.tag_name)." }
        $msi = Join-Path 'C:\bc-test' $asset.name
        Write-Host "Downloading $($asset.name) ($([math]::Round($asset.size / 1MB, 1)) MB)"
        Invoke-WebRequest $asset.browser_download_url -OutFile $msi -UseBasicParsing
    }

    $sig = Get-AuthenticodeSignature $msi
    if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation') {
        throw "The downloaded MSI is not signed by Microsoft ($($sig.Status)). Not installing it."
    }
    Write-Host 'Installing'
    $p = Start-Process msiexec.exe -ArgumentList '/i', "`"$msi`"", '/qn', '/norestart' -Wait -PassThru
    if ($p.ExitCode -notin 0, 3010) { throw "OpenSSH MSI install failed ($($p.ExitCode))." }
}
Set-Service sshd -StartupType Automatic
Start-Service sshd

New-Item -Path 'HKLM:\SOFTWARE\OpenSSH' -Force | Out-Null
$pwsh = (Get-Command pwsh.exe -ErrorAction SilentlyContinue).Source
if (-not $pwsh) { $pwsh = "$env:WINDIR\System32\WindowsPowerShell\v1.0\powershell.exe" }
Set-ItemProperty 'HKLM:\SOFTWARE\OpenSSH' -Name DefaultShell -Value $pwsh

# Administrators read their keys from this one file, which only
# Administrators and SYSTEM may read.
$keys = "$env:ProgramData\ssh\administrators_authorized_keys"
$key = (Get-Content $pub -Raw).Trim()
if (-not (Test-Path $keys) -or -not (Select-String -Path $keys -SimpleMatch $key -Quiet)) {
    Add-Content -Path $keys -Value $key -Encoding ascii
}
& icacls.exe $keys /inheritance:r /grant 'Administrators:F' /grant 'SYSTEM:F' | Out-Null

# Our own rule for every network profile: the rules OpenSSH installs may
# cover only private networks, and a new VM network is often public.
Remove-NetFirewallRule -Name 'BlueCaster-TestVM-SSH' -ErrorAction SilentlyContinue
New-NetFirewallRule -Name 'BlueCaster-TestVM-SSH' -DisplayName 'SSH for the BlueCaster test VM' `
    -Enabled True -Direction Inbound -Protocol TCP -Action Allow -LocalPort 22 -Profile Any | Out-Null
Restart-Service sshd

# --- Crash dumps ------------------------------------------------------------
Write-Step 'Crash dumps'
$cc = 'HKLM:\SYSTEM\CurrentControlSet\Control\CrashControl'
Set-ItemProperty $cc -Name CrashDumpEnabled -Value 2      # kernel memory dump
Set-ItemProperty $cc -Name AutoReboot -Value 1
Set-ItemProperty $cc -Name Overwrite -Value 1
Set-ItemProperty $cc -Name AlwaysKeepMemoryDump -Value 1  # keep it even when the disk is low
New-Item -ItemType Directory -Force -Path 'C:\bc-test' | Out-Null

# --- Power ------------------------------------------------------------------
Write-Step 'No sleep, no hibernation'
& powercfg.exe /hibernate off | Out-Null
& powercfg.exe /change standby-timeout-ac 0 | Out-Null
& powercfg.exe /change monitor-timeout-ac 0 | Out-Null

# --- KDNET (optional) -------------------------------------------------------
if ($KdnetHostIp) {
    Write-Step "KDNET to ${KdnetHostIp}:$KdnetPort"
    $out = & bcdedit.exe /dbgsettings net hostip:$KdnetHostIp port:$KdnetPort
    if ($LASTEXITCODE -ne 0) { throw "bcdedit /dbgsettings failed: $out" }
    & bcdedit.exe /debug on | Out-Null
    Write-Host $out
    Write-Host 'Put this key into vm.config.psd1 (KdnetKey) on the host.' -ForegroundColor Yellow
}

# --- Done -------------------------------------------------------------------
$ip = (Get-NetIPAddress -AddressFamily IPv4 |
       Where-Object { $_.IPAddress -notlike '127.*' -and $_.IPAddress -notlike '169.254.*' } |
       Select-Object -First 1).IPAddress
Write-Host ''
Write-Host "Done. Guest IP address: $ip  User: $env:USERNAME" -ForegroundColor Green
Write-Host 'Put both into vm.config.psd1 on the host, restart this VM, then take the snapshot (vm.ps1 snapshot).'
