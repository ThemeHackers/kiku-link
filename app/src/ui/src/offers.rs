//! What this system has of the things a screen can offer. A view asks here
//! (`host::offers(cx)`), not which system it is: a row, a tab or a dialog
//! whose thing is not there stays away. Each system's own list is in its
//! os/*/system.rs.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offers {
    /// The core's tray icon: a window can go there, and comes back from it.
    /// The item in macOS' menu bar is none: there the window goes to the Dock
    pub tray: bool,
    /// That icon is in the desktop's tray (Linux), so there is one only while
    /// the core says that the desktop has a tray: `host::offers` asks. It opens
    /// no flyout and shows no battery level. Only closing the window goes
    /// there: nothing tells that a window was minimized.
    pub desktop_tray: bool,
    /// The application has a menu bar and stays in the Dock without a window
    /// until the user quits it
    pub menu_bar: bool,
    /// Starting with the system
    pub autostart: bool,
    /// Notifications of the system's: a device connected, a battery low
    pub notifications: bool,
    /// The core looks for newer releases, and the window tells of one
    pub update_check: bool,
    /// The app installs a newer release itself. Without, the user gets it
    /// from the release page, or builds it.
    pub update_install: bool,
    /// Shortcut keys that work in every application
    pub shortcut_keys: bool,
    /// The desktop holds those keys (Linux), so there are some only while the
    /// core says that the desktop has them for applications: `host::offers`
    /// asks
    pub desktop_keys: bool,
    /// The headphones' buttons reach the player that plays
    pub media_keys: bool,
    /// They do so only as a feature of developer mode
    pub media_keys_feature: bool,
    /// The system's volume follows the audio device's and the other way
    /// round: only where audio-devices has code for the device volume
    pub volume_sync: bool,
    /// The system's own volume display, on request
    pub volume_indicator: bool,
    /// An output of its own for calls beside the default output
    pub calls_output: bool,
    /// An adapter needs a driver of its own (WinUSB), which can be changed;
    /// the driver before it left pairings behind
    pub adapter_drivers: bool,
    /// BlueCaster also uses an adapter through the system's driver, so the
    /// computer's built-in one will do. The system's own Bluetooth has to let
    /// go of it meanwhile.
    pub system_adapters: bool,
    /// VB-Audio's virtual cables
    pub cables: bool,
    /// BlueCaster adds a microphone to the system, on which applications
    /// record the headphones': no cable is needed for it
    pub own_microphone: bool,
    /// Bluetooth keyboards and mice, sharing with Windows, and the service
    /// add-on they need
    pub peripherals: bool,
    /// Windows' volume mixer and process priorities, and what only a newer
    /// Windows has (a hint that names the version)
    pub windows_tools: bool,
    /// A voice of the system's that says a speaker's channel. On Linux one may
    /// be installed: `host::init` looks
    pub voice: bool,
}

impl Offers {
    /// Everything Windows has
    pub const WINDOWS: Offers = Offers {
        tray: true,
        desktop_tray: false,
        menu_bar: false,
        autostart: true,
        notifications: true,
        update_check: true,
        update_install: true,
        shortcut_keys: true,
        desktop_keys: false,
        media_keys: true,
        media_keys_feature: false,
        volume_sync: true,
        volume_indicator: true,
        calls_output: true,
        adapter_drivers: true,
        system_adapters: false,
        cables: true,
        own_microphone: false,
        peripherals: true,
        windows_tools: true,
        voice: true,
    };

    /// What the other systems have so far
    #[cfg_attr(windows, allow(dead_code))]
    pub const PORTABLE: Offers = Offers {
        tray: false,
        desktop_tray: cfg!(target_os = "linux"),
        menu_bar: cfg!(target_os = "macos"),
        autostart: cfg!(any(target_os = "macos", target_os = "linux")),
        // macOS turns them on once it knows the permission (os/macos)
        notifications: cfg!(target_os = "linux"),
        update_check: true,
        update_install: false,
        shortcut_keys: cfg!(target_os = "macos"),
        desktop_keys: cfg!(target_os = "linux"),
        media_keys: cfg!(target_os = "linux"),
        media_keys_feature: cfg!(target_os = "macos"),
        volume_sync: cfg!(any(target_os = "macos", target_os = "linux")),
        volume_indicator: false,
        calls_output: false,
        adapter_drivers: false,
        system_adapters: cfg!(target_os = "linux"),
        cables: false,
        own_microphone: cfg!(target_os = "linux"),
        peripherals: false,
        windows_tools: false,
        voice: false,
    };

    /// Developer shows the switch `id`
    pub fn developer_switch(&self, id: &str) -> bool {
        match id {
            "dev-feature-tray-battery" => self.tray && !self.desktop_tray,
            "dev-hide-cable-warning" => self.cables,
            // The own microphone tells of a change by itself
            "dev-auto-mic-tick-poll" => !self.own_microphone,
            "dev-include-alphas" => self.update_check,
            "dev-volume-mixer" | "dev-feature-own-cable" => self.windows_tools,
            "dev-feature-peripherals" => self.peripherals,
            "dev-feature-media-keys" => self.media_keys_feature,
            ui_model::view::developer::OWN_DRIVER_SWITCH
            | "dev-usb-priority-completions"
            | "dev-le-keys-to-windows"
            // Taken from Realtek's Windows driver
            | "dev-feature-realtek-package-patch" => self.adapter_drivers,
            _ => true,
        }
    }
}
