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
    [string]$KitDir = $PSScriptRoot,
    [string]$KdnetHostIp,
    [int]$KdnetPort = 50000,
    [switch]$Force
)

$ErrorActionPreference = 'Stop'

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
Import-Certificate -FilePath $cer -CertStoreLocation Cert:\LocalMachine\Root | Out-Null
Import-Certificate -FilePath $cer -CertStoreLocation Cert:\LocalMachine\TrustedPublisher | Out-Null

# --- OpenSSH server ---------------------------------------------------------
Write-Step 'OpenSSH server'
$cap = Get-WindowsCapability -Online -Name 'OpenSSH.Server*' | Select-Object -First 1
if ($cap.State -ne 'Installed') {
    Add-WindowsCapability -Online -Name $cap.Name | Out-Null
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

if (-not (Get-NetFirewallRule -Name 'OpenSSH-Server-In-TCP' -ErrorAction SilentlyContinue)) {
    New-NetFirewallRule -Name 'OpenSSH-Server-In-TCP' -DisplayName 'OpenSSH Server (sshd)' `
        -Enabled True -Direction Inbound -Protocol TCP -Action Allow -LocalPort 22 | Out-Null
}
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
