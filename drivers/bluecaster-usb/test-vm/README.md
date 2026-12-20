# Testing BlueCasterUsb in a VMware VM

A test-signed kernel driver needs test-signing mode, and test-signing mode
needs Secure Boot off. These scripts keep both inside a VMware Workstation VM,
so the development PC keeps Secure Boot on. A blue screen only stops the VM,
and a snapshot brings it back in seconds.

Everything after the one-time setup runs from the host with `vm.ps1`: power,
snapshots, signing, deploying, Driver Verifier and crash dumps. The script
never loads a driver on the host. Every driver step runs in the guest over SSH.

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

3. **Pass the test adapter through.** Shut the VM down and add this line to
   its `.vmx` file, with the adapter's IDs from Device Manager:

   ```
   usb.autoConnect.device0 = "0x0bda:0x8771"
   ```

   The adapter then connects to the VM whenever the VM starts. While the VM
   uses the adapter, the host cannot, so keep a second adapter for the host.

4. **Set up the guest.** Drag `out\kit` into the guest and run, as
   administrator:

   ```powershell
   powershell -ExecutionPolicy Bypass -File .\kit\guest-setup.ps1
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

# Bind the adapter (set AppDir in the config so bluecaster-driver.exe is copied too)
.\vm.ps1 run 'C:\bc-test\app\bluecaster-driver.exe list'
.\vm.ps1 run 'C:\bc-test\app\bluecaster-driver.exe assign <instance-id> --method driver'

# Driver Verifier (restarts the guest)
.\vm.ps1 verifier on

# After a blue screen: the guest restarts automatically; fetch and analyze the dump
.\vm.ps1 dump

# Guest broken: back to the clean snapshot
.\vm.ps1 revert
```

| Command | What it does |
|---|---|
| `kit` | Makes the test certificate, the SSH key and `out\kit` |
| `start`, `stop [-Hard]` | Starts the VM and waits for SSH; shuts it down (`-Hard`: power off) |
| `status` | VM running, SSH reachable, driver service, dump waiting, test signing, Verifier |
| `wait` | Waits until the guest answers over SSH |
| `snapshot [name]`, `revert [name]` | Takes a snapshot; restores one and starts the VM |
| `sign` | Signs the package's `.sys` and `.cat` with the test certificate, into `out\pkg` |
| `deploy` | `sign`, copies the package (and `AppFiles`) to `C:\bc-test\app`, runs `pnputil /add-driver` |
| `run <command>` | Runs a PowerShell command in the guest and returns its exit code |
| `verifier on\|off\|query` | Driver Verifier (standard checks, I/O verification included) on `bluecasterusb.sys` |
| `dump` | Fetches `MEMORY.DMP` and minidumps into `out\dumps\<time>`, runs `!analyze -v` with kd |
| `kd` | Live kernel debugging over KDNET |

`dump` and `kd` need `kd.exe` from Debugging Tools for Windows (a Windows SDK
feature). Set `Kd` in the config if it is not in the Windows Kits folder or on
`PATH`.

## Notes

- **Signing.** `sign` re-signs over the WDK test signature with the test
  certificate from `kit`. The catalog stores the hash of the `.sys` file
  without its signature, so re-signing the `.sys` does not break the catalog.
- **Programs with a window.** Programs started over SSH do not appear on the
  guest's desktop. Services and command-line tools work as usual.
- **Clean-up.** To remove the test certificate from the host, delete
  `BlueCaster Test VM (test only)` from `certmgr.msc` > Personal. To remove
  the guest, delete the VM.
