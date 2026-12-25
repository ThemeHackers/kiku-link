# Copy to vm.config.psd1 (not committed) and fill in.
@{
    # VMware Workstation's command-line tool.
    Vmrun        = 'C:\Program Files\VMware\VMware Workstation\vmrun.exe'
    # The test VM's .vmx file.
    Vmx          = 'D:\VMs\KikuLink-Test\KikuLink-Test.vmx'
    # Show the VM's window when vm.ps1 starts it.
    Gui          = $true
    # Snapshot that `vm.ps1 revert` goes back to.
    Snapshot     = 'clean'

    # Administrator account in the guest (the key from `vm.ps1 kit` signs in as it).
    GuestUser    = 'tester'
    # Guest IP address. Empty: ask VMware Tools each time.
    GuestIp      = ''

    # Driver package, relative to drivers\kikulink-usb (or absolute).
    # The release build: a debug build has stack frames over 4 KB.
    Package      = 'target\release\kikulinkusb_package'
    # App build to copy beside the package (kikulink-driver.exe binds the
    # adapter; driver_bringup.exe runs the bring-up checks), for example
    # 'C:\src\KikuLink\target\release'. Empty: copy only the driver package.
    AppDir       = ''
    AppFiles     = @('kikulink-driver.exe', 'examples\driver_bringup.exe')

    # The audio driver (vm.ps1 -Driver audio), relative to
    # drivers\bluecaster-audio (or absolute): its package, its test tool and the cable tool.
    AudioPackage  = 'target\release\bluecasteraudio_package'
    AudioAppDir   = 'target\release'
    AudioAppFiles = @('audio-check.exe', 'audio-cable.exe')

    # kd.exe for crash dumps. Empty: look in the Windows Kits and on PATH.
    Kd           = ''
    SymbolCache  = 'C:\symbols'

    # KDNET (optional): port and key that guest-setup.ps1 printed.
    KdnetPort    = 50000
    KdnetKey     = ''
}
