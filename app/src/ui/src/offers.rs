//! What this system has of the things a screen can offer. A view asks here
//! (`host::offers(cx)`), not which system it is: a row, a tab or a dialog
//! whose thing is not there stays away. Each system's own list is in its
//! os/*/system.rs.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offers {
    /// The core's tray icon: a window can go there, and comes back from it.
    /// The item in macOS' menu bar is none: there the window goes to the Dock
    pub tray: bool,
    /// The application has a menu bar and stays in the Dock without a window
    /// until the user quits it
    pub menu_bar: bool,
    /// Starting with the system
    pub autostart: bool,
    /// Notifications of the system's: a device connected, a battery low
    pub notifications: bool,
    /// Shortcut keys that work in every application
    pub shortcut_keys: bool,
    /// The headphones' buttons reach the player that plays
    pub media_keys: bool,
    /// The system's volume follows the audio device's and the other way
    /// round: only where audio-devices has code for the device volume
    pub volume_sync: bool,
    /// The system's own volume display, on request
    pub volume_indicator: bool,
    /// An adapter needs a driver of its own (WinUSB), which can be changed;
    /// the driver before it left pairings behind
    pub adapter_drivers: bool,
    /// VB-Audio's virtual cables
    pub cables: bool,
    /// Bluetooth keyboards and mice, sharing with Windows, and the service
    /// add-on they need
    pub peripherals: bool,
    /// Windows' volume mixer and process priorities, and what only a newer
    /// Windows has (a hint that names the version)
    pub windows_tools: bool,
    /// A voice of the system's that says a speaker's channel
    pub voice: bool,
}

impl Offers {
    /// Everything Windows has
    pub const WINDOWS: Offers = Offers {
        tray: true,
        menu_bar: false,
        autostart: true,
        notifications: true,
        shortcut_keys: true,
        media_keys: true,
        volume_sync: true,
        volume_indicator: true,
        adapter_drivers: true,
        cables: true,
        peripherals: true,
        windows_tools: true,
        voice: true,
    };

    /// None of it: the other systems so far
    #[cfg_attr(windows, allow(dead_code))]
    pub const PORTABLE: Offers = Offers {
        tray: false,
        menu_bar: cfg!(target_os = "macos"),
        autostart: false,
        notifications: false,
        shortcut_keys: false,
        media_keys: false,
        volume_sync: cfg!(target_os = "macos"),
        volume_indicator: false,
        adapter_drivers: false,
        cables: false,
        peripherals: false,
        windows_tools: false,
        voice: false,
    };

    /// Developer shows the switch `id`
    pub fn developer_switch(&self, id: &str) -> bool {
        match id {
            "dev-feature-tray-battery" => self.tray,
            "dev-hide-cable-warning" => self.cables,
            "dev-volume-mixer" => self.windows_tools,
            "dev-feature-peripherals" => self.peripherals,
            ui_model::view::developer::OWN_DRIVER_SWITCH
            | "dev-usb-priority-completions"
            | "dev-le-keys-to-windows"
            // Taken from Realtek's Windows driver
            | "dev-feature-realtek-package-patch" => self.adapter_drivers,
            _ => true,
        }
    }
}
