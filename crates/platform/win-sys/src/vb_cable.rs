//! Read-only discovery of VB-Audio virtual cable uninstallers (VB-CABLE and
//! Hi-Fi Cable), shared between the core's Settings/About flows and clean
//! uninstallation.

use std::path::PathBuf;

/// Setup program inside VB-Audio's pack / folder (64-bit Windows)
pub const SETUP_EXE: &str = "VBCABLE_Setup_x64.exe";

/// VB-Audio's uninstall entries, as the KikuLink uninstaller reads them
/// (`installer/KikuLink.iss`: `RemoveCables`). VB-CABLE registers itself in
/// the 64-bit view; the Hi-Fi Cable comes on its own (`HIFI_KEY`) or with
/// ASIO Bridge (32-bit view: `ASIO_BRIDGE_KEY`, or in `VB\CABLEHiFi`).
pub const VB_CABLE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\VB:VBCABLE {87459874-1236-4469}";
pub const HIFI_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\VB:VBHIFI {87459874-1236-4469}";
pub const ASIO_BRIDGE_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\VB:ASIOBridge {17359A74-1236-5467}";

/// Summary of VB-Audio virtual cables whose uninstaller exists on this PC
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InstalledCables {
    pub vb_cable: bool,
    pub hifi_cable: bool,
}

impl InstalledCables {
    pub fn any(self) -> bool {
        self.vb_cable || self.hifi_cable
    }
}

/// The program of an UninstallString: the quoted path, else the string up
/// to ".exe"
pub fn program_of_uninstall(command: &str) -> Option<PathBuf> {
    let s = command.trim();
    if s.is_empty() {
        return None;
    }
    let path = match s.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(rest).to_string(),
        None => match s.to_ascii_lowercase().find(".exe") {
            Some(i) => s[..i + 4].to_string(),
            None => s.to_string(),
        },
    };
    let path = PathBuf::from(path);
    path.is_file().then_some(path)
}

fn uninstall_entry(key: &str, view_32: bool) -> Option<PathBuf> {
    program_of_uninstall(&crate::autostart::hklm_string(key, "UninstallString", view_32)?)
}

/// Returns VB-CABLE's uninstaller executable when registered and present.
pub fn vb_cable_remover() -> Option<PathBuf> {
    uninstall_entry(VB_CABLE_KEY, false)
}

/// True if the Hi-Fi Cable's kernel driver file is present in System32\drivers.
pub fn hifi_driver_installed() -> bool {
    let dir = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| r"C:\Windows".into());
    std::fs::read_dir(dir.join(r"System32\drivers")).is_ok_and(|list| {
        list.flatten().any(|f| {
            let n = f.file_name().to_string_lossy().to_lowercase();
            n.starts_with("vbaudio_hfvaio") && n.ends_with(".sys")
        })
    })
}

/// Returns the Hi-Fi Cable (or ASIO Bridge) uninstaller executable when the
/// driver is installed and a valid setup program exists.
pub fn hifi_remover() -> Option<PathBuf> {
    if !hifi_driver_installed() {
        return None;
    }
    if let Some(bridge) = uninstall_entry(ASIO_BRIDGE_KEY, true) {
        return Some(bridge);
    }
    if let Some(p) = uninstall_entry(HIFI_KEY, false) {
        return Some(p);
    }
    let pf = std::env::var_os("ProgramW6432")
        .or_else(|| std::env::var_os("ProgramFiles"))
        .map(PathBuf::from)
        .unwrap_or_else(|| r"C:\Program Files".into());
    let copy = pf.join(r"VB\CABLEHiFi").join(SETUP_EXE);
    copy.is_file().then_some(copy)
}

/// Checks whether VB-CABLE and/or Hi-Fi Cable can be uninstalled on this PC.
pub fn installed_cables() -> InstalledCables {
    InstalledCables { vb_cable: vb_cable_remover().is_some(), hifi_cable: hifi_remover().is_some() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_uninstall_string_for_existing_exe() {
        let exe = std::env::current_exe().unwrap();
        let quoted = format!(r#""{}" /S"#, exe.display());
        assert_eq!(program_of_uninstall(&quoted).as_deref(), Some(exe.as_path()));
        let unquoted = format!(r"{} -u", exe.display());
        assert_eq!(program_of_uninstall(&unquoted).as_deref(), Some(exe.as_path()));
        assert_eq!(program_of_uninstall(""), None);
        assert_eq!(program_of_uninstall(r#""C:\nonexistent-kikulink-test\x.exe" -u"#), None);
    }
}
