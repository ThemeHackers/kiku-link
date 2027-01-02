//! What Windows is and what runs on it, for the diagnostics. Everything here
//! only reads.

/// Windows, its registry, its security settings and the programs running
pub trait System: Send + Sync {
    fn windows_version(&self) -> WindowsVersion;
    /// Another system's name, version and build in one text, for the log and
    /// the diagnostics ("macOS 15.1, build 24B83"; on Linux the distribution
    /// and the kernel). None on Windows, which has
    /// [`System::windows_version`], and where it is not read.
    fn os_version(&self) -> Option<String> {
        None
    }
    /// The PC's own processor architecture (IMAGE_FILE_MACHINE_*: 0x8664
    /// x64, 0xAA64 ARM64), also when this program runs emulated on it; None
    /// if Windows would not say
    fn native_machine(&self) -> Option<u16>;
    /// The key exists in the 64-bit or the 32-bit view of the registry
    fn reg_key_exists(&self, hive: Hive, key: &str) -> bool;
    /// Whether a text value is there (never its content)
    fn reg_string(&self, hive: Hive, key: &str, name: &str) -> RegValue<()>;
    /// The program names ("kikulink.exe") of the running processes; empty
    /// if Windows would not list them
    fn running_programs(&self) -> Vec<String>;
    /// The products registered with Windows Security (antivirus, firewall,
    /// antispyware). Err on Windows editions without it (Server) or when it
    /// does not answer.
    fn security_products(&self) -> Result<Vec<SecurityProduct>, String>;
    /// Microsoft Defender's controlled folder access: 0 off, 1 on, 2 audit
    /// only (and more for its block modes)
    fn controlled_folder_access(&self) -> RegValue<u32>;
    /// Core isolation's memory integrity (HVCI) is on
    fn memory_integrity(&self) -> RegValue<u32>;
    /// Whether `path` is a symlink/junction/reparse point (Windows); defaults
    /// to `false` on platforms without this hook.
    fn is_reparse_point(&self, _path: &std::path::Path) -> std::io::Result<bool> {
        Ok(false)
    }
}

/// Which registry hive a value is read from
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hive {
    /// HKEY_LOCAL_MACHINE
    Machine,
    /// HKEY_CURRENT_USER (the account the process runs as)
    User,
}

/// A registry value as it could be read
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegValue<T> {
    Value(T),
    /// The key or the value does not exist
    Missing,
    /// Windows refused to read it (access denied, or another error code)
    Unreadable(u32),
}

impl<T: Copy> RegValue<T> {
    pub fn value(self) -> Option<T> {
        match self {
            RegValue::Value(v) => Some(v),
            _ => None,
        }
    }
}

/// What Windows says about itself (HKLM\SOFTWARE\Microsoft\Windows
/// NT\CurrentVersion); a field Windows does not set is None
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowsVersion {
    /// "Professional", "Core" (Home), "Enterprise", ...
    pub edition: Option<String>,
    /// "24H2"
    pub display_version: Option<String>,
    /// 26100
    pub build: Option<u32>,
    /// The update revision: 26100.<ubr>
    pub ubr: Option<u32>,
    /// "Client" or "Server"
    pub installation_type: Option<String>,
}

/// What a security product does (Windows Security's categories)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProductKind {
    Antivirus,
    Firewall,
    Antispyware,
}

/// A product's state as Windows Security reports it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProductState {
    On,
    Off,
    Snoozed,
    Expired,
    Unknown,
}

/// A security product registered with Windows Security
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecurityProduct {
    pub kind: ProductKind,
    /// "Microsoft Defender Antivirus", "ESET Security"
    pub name: String,
    pub state: ProductState,
}
