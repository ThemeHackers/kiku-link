# Testing BlueCaster's drivers in a VMware VM

A test-signed kernel driver needs test-signing mode, and test-signing mode
needs Secure Boot off. These scripts keep both inside a VMware Workstation VM,
so the development PC keeps Secure Boot on. A blue screen only stops the VM,
and a snapshot brings it back in seconds.

Everything after the one-time setup runs from the host with `vm.ps1`: power,
snapshots, signing, deploying, Driver Verifier and crash dumps. The script
never loads a driver on the host. Every driver step runs in the guest over SSH.

The scripts serve both drivers. This page describes the USB driver, which is
the default. Add `-Driver audio` to a command to work on the
[audio driver](../../bluecaster-audio/README.md#testing-in-the-vm) instead.

> [!NOTE]
> USB passthrough changes timing. Isochronous transfers (SCO voice) and link
> quality can behave differently than on a real PC. Check those on real
> hardware before calling them done.

## One-time setup

1. **Make the guest kit** on the host:

   ```powershell
   cd drivers\bluecaster-usb\test-vm
   .\vm.ps1 kit
   ```

   This makes a self-signed code-signing certificate in `CurrentUser\My`
   (its private key stays on the host), an SSH key in
   `~\.ssh\bluecaster-testvm`, and the folder `out\kit`.

2. **Create the VM** in VMware Workstation: Windows 11, firmware UEFI, and
   **Enable secure boot** cleared (VM Settings > Options > Advanced). Install
   Windows with a local administrator account, then VMware Tools.

   Windows 11 setup needs a TPM. Remove the TPM and VMware's encryption once
   Windows is installed (see [Encrypted VM](#encrypted-vm)).

3. **Pass the test adapter through.** Shut the VM down and add these lines to
   its `.vmx` file, with the adapter's IDs from Device Manager:

   ```
   usb.autoConnect.device0 = "0x0bda:0x8771"
   usb.vbluetooth.startConnected = "FALSE"
   ```

   The adapter then connects to the VM whenever the VM starts. The second
   line turns off VMware's Bluetooth sharing, which would otherwise keep the
   adapter from reaching the guest as a USB device. While the VM uses the
   adapter, the host cannot, so keep a second adapter for the host.

4. **Set up the guest.** Drag `out\kit` to `C:\` in the guest, not to a
   OneDrive folder such as the desktop, where an elevated script can be
   denied access. Then run, as administrator:

   ```powershell
   powershell -ExecutionPolicy Bypass -File C:\kit\guest-setup.ps1
   ```

   The script turns on test-signing mode, trusts the test certificate, sets up
   the OpenSSH server with the host's key, keeps kernel memory dumps and turns
   off sleep. For live kernel debugging, add `-KdnetHostIp <host IP>` and note
   the key the script prints. With VMware NAT, the host IP is the address of
   the host's VMnet8 adapter. Restart the guest.

5. **Fill in the config** on the host: copy `vm.config.example.psd1` to
   `vm.config.psd1` and fill in the `.vmx` path, the guest user and,
   optionally, the guest IP address. Then check and take the clean snapshot:

   ```powershell
   .\vm.ps1 status
   .\vm.ps1 snapshot
   ```

## Test loop

```powershell
# Build (see ../README.md), then sign, copy and stage the package in the guest
.\vm.ps1 deploy

# Bind the adapter (set AppDir in the config so that deploy copies bluecaster-driver.exe too).
# bluecaster-driver.exe has no console, so run it with Start-Process -Wait.
.\vm.ps1 run 'Start-Process -Wait -NoNewWindow C:\bc-test\app\bluecaster-driver.exe list'
.\vm.ps1 run 'Start-Process -Wait -NoNewWindow C:\bc-test\app\bluecaster-driver.exe assign,"<instance-id>",--method,driver,--out,C:\bc-test\assign.json'

# Driver Verifier (restarts the guest)
.\vm.ps1 verifier on

# The bring-up checks (driver_bringup.exe in AppFiles, see below)
.\vm.ps1 run 'C:\bc-test\app\driver_bringup.exe all'

# Back to the adapter's own driver
.\vm.ps1 run 'Start-Process -Wait -NoNewWindow C:\bc-test\app\bluecaster-driver.exe restore,"<instance-id>",--previous,"@C:\bc-test\assign.json"'

# After a blue screen, the guest restarts automatically. Fetch and analyze the dump
.\vm.ps1 dump

# If the guest is broken, go back to the clean snapshot
.\vm.ps1 revert
```

| Command | What it does |
|---|---|
| `kit` | Makes the test certificate, the SSH key and `out\kit` |
| `start`, `stop [-Hard]` | Starts the VM and waits for SSH; shuts it down (`-Hard`: power off) |
| `restart` | Restarts the guest and waits for SSH |
| `status` | VM running, SSH reachable, driver service, dump waiting, test signing, Verifier |
| `wait` | Waits until the guest answers over SSH |
| `snapshot [name]`, `revert [name]` | Shuts the VM down and takes a snapshot; restores one and starts the VM |
| `sign` | Signs the package's `.sys` and `.cat` with the test certificate, into `out\pkg` |
| `deploy` | `sign`, copies the package (and `AppFiles`) to `C:\bc-test\app`, runs `pnputil /add-driver` |
| `install`, `remove` | Audio driver only: `deploy`, then add the first cable, or update the existing ones; remove all cables, their records and the package |
| `run <command>` | Runs a PowerShell command in the guest and returns its exit code |
| `verifier on\|off\|query` | Driver Verifier (standard checks, I/O verification included) on the driver |
| `verifier now` | Turns on the same checks without a restart. The driver has to be loaded. Run the command again after every `deploy` or `install`, because Windows drops the checks when the driver is replaced |
| `dump` | Fetches `MEMORY.DMP` and minidumps into `out\dumps\<time>`, runs `!analyze -v` with kd |
| `kd` | Live kernel debugging over KDNET |

`dump` and `kd` need `kd.exe` from Debugging Tools for Windows (a Windows SDK
feature). Set `Kd` in the config if it is not in the Windows Kits folder or on
`PATH`.

### The package beside a local app build

`..\package-dev.ps1` builds the driver, signs it with `vm.ps1 sign` and puts the
package into a `driver` folder beside `bluecaster-driver.exe` in
`target\release`. A release that ships the driver has the same layout, so you
can test the service set-up with the package in the VM. Copy the programs and
the `driver` folder to the guest. `..\package-dev.ps1 -Remove` deletes the folder
again. The package is only for the test VM. A release build refuses it.

`..\package-dev.ps1 -Driver audio` does the same for the audio driver. The
`driver` folder then lies beside `audio-cable.exe` in
`drivers\bluecaster-audio\target\release`. No program looks for the package
there: run `pnputil /add-driver driver\bluecasteraudio.inf` in the guest, then
`audio-cable.exe add`. `vm.ps1 install -Driver audio` does all of this in one step.

## Encrypted VM

VMware encrypts a VM that has a TPM. `vmrun` then refuses snapshots and
power operations without the VM's password. Remove the TPM and the
encryption once Windows is installed. Windows 11 keeps running without a TPM
after setup. First check that BitLocker is off in the guest
(`Get-BitLockerVolume`).

1. Shut the VM down.
2. VM Settings > Hardware > **Trusted Platform Module** > Remove.
3. VM Settings > Options > Access Control > **Remove Encryption**. VMware asks
   for the VM's password.

If VMware generated the password, Windows Credential Manager stores the
password but does not show it. To read it on the host:

1. Find the entry. Its name is everything after `target=`, up to and
   including `.vmx`:

   ```powershell
   cmdkey /list | Select-String -Pattern 'vmware' -Context 0,3
   ```

2. Read the password. VMware stores it as UTF-8:

   ```powershell
   $target = '<the name from step 1>'
   Add-Type -Namespace Win32 -Name Cred -MemberDefinition @'
   [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
   public struct CREDENTIAL {
       public int Flags; public int Type; public string TargetName; public string Comment;
       public long LastWritten; public int CredentialBlobSize; public IntPtr CredentialBlob;
       public int Persist; public int AttributeCount; public IntPtr Attributes;
       public string TargetAlias; public string UserName;
   }
   [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
   public static extern bool CredRead(string target, int type, int flags, out IntPtr cred);
   [DllImport("advapi32.dll")]
   public static extern void CredFree(IntPtr cred);
   '@
   $p = [IntPtr]::Zero
   if ([Win32.Cred]::CredRead($target, 1, 0, [ref]$p)) {
       $c = [Runtime.InteropServices.Marshal]::PtrToStructure($p, [type][Win32.Cred+CREDENTIAL])
       $bytes = New-Object byte[] $c.CredentialBlobSize
       [Runtime.InteropServices.Marshal]::Copy($c.CredentialBlob, $bytes, 0, $bytes.Length)
       [Text.Encoding]::UTF8.GetString($bytes)
       [Win32.Cred]::CredFree($p)
   } else { "Not found ($([Runtime.InteropServices.Marshal]::GetLastWin32Error()))" }
   ```

   `Not found (1168)` means the name is wrong.

Run this yourself and keep the password out of scripts, logs and issue
comments. `vm.ps1` never takes the password.

## Bring-up checks

`driver_bringup.exe` runs the steps of "First hardware bring-up" in
[../README.md](../README.md) against the bound adapter and prints PASS or FAIL
for each check. Build `driver_bringup.exe` from the repository root:

```powershell
cargo build --release -p win-sys --example driver_bringup
```

Then add `'examples\driver_bringup.exe'` to `AppFiles`, with `AppDir` set to
the repository's `target\release`. Commands in the guest:

| Command | What it checks |
|---|---|
| `all` | Open and descriptors, HCI over interface 0, close with transfers pending, SCO streams on interface 1, `CYCLE_PORT` |
| `basic`, `hci`, `close`, `sco`, `cycle` | One of those steps (after the open checks) |
| `hold <s>` | Keeps transfers pending for `<s>` seconds while you disable or unplug the adapter |
| `sleep <s>` | Puts the guest to sleep with transfers pending. VMware suspends the whole VM when the guest sleeps; run `.\vm.ps1 start` to resume the VM |
| `open-filtered` | Opens the device as a non-elevated process would; the device must refuse the open |

With a protocol 1.1 driver, `hci` also checks reads that carry their
completion time (`PIPE_READ_TIME`).

With a protocol 1.2 driver, `basic`, `hci`, `sco`, `cycle` and `sleep` also
check the driver's counters (`GET_STATS`). `sco` prints how many gaps the
driver counted. The pauses described below should add some. If the count stays at 0
there, the USB stack probably does not report the start frame.

`sco` also reads after pauses of 5 to 300 ms, so that some reads lose every
packet. These reads must succeed. The line shows how many reads lost every
packet and with which USBD statuses. If none did, the check proves nothing.

`driver_link_timing.exe` (`cargo build --release -p hci-transport
--example driver_link_timing`, `examples\driver_link_timing.exe` in
`AppFiles`) opens the adapter through the app's driver link and measures
how late event reads are picked up: `driver_link_timing 1000 priority`.
`normal` and `old` instead of `priority` compare thread priorities.

VMware cannot unplug a USB device that the VM connected on its own
(`vmrun disconnectNamedDevice` refuses). `cycle` stands in for an unplug.

## Notes

- **Signing.** `sign` re-signs over the WDK test signature with the test
  certificate from `kit`. The catalog stores the hash of the `.sys` file
  without its signature, so re-signing the `.sys` does not break the catalog.
- **Programs with a window.** Programs started over SSH do not appear on the
  guest's desktop. Services and command-line tools work as usual.
- **Clean-up.** To remove the test certificate from the host, delete
  `BlueCaster Test VM (test only)` from `certmgr.msc` > Personal. To remove
  the guest, delete the VM.
