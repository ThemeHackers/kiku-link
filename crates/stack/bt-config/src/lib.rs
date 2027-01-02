//! What the core starts a Bluetooth stack with: plain data and pure
//! functions, the same for every stack. bt-host (BTstack) takes
//! [`HostConfig`] as it is; the core makes the Rust stack's own
//! configuration (bt-stack-host) out of it.
//!
//! What a running stack does is bt-api's.

#![forbid(unsafe_code)]

pub mod afh;
pub mod air;
mod loader_failure;
pub mod media_flush;

pub use loader_failure::loader_failure;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bt_api::{A2dpSetup, LeAddr};
use bt_chips::{bringup, broadcom};
use bt_hci::capture::HciCapture;
use hid_types::{InputBridge, InputSink, StartVirtualKeyboard};
use le_audio::mcp_model::MediaBackend;

/// A query for a device's SDP services is answered within this time (a late
/// result is dropped)
pub const SDP_SERVICES_DEADLINE: Duration = Duration::from_secs(15);

/// Fills the AFH host channel classification from the PC's Wi-Fi (core
/// implements it through os-api); called every 30 s or when the policy
/// changes: by BTstack on its run loop thread, by the Rust stack on a thread
/// of its own
pub trait AfhSource: Send {
    /// None: nothing to avoid (policy "off", no Wi-Fi). `controller` holds
    /// the current link's recent AFH maps (for "blend-*").
    fn classify(&mut self, policy: &str, controller: &afh::ControllerHistory) -> Option<AfhClassification>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AfhClassification {
    /// HCI Set AFH Host Channel Classification map (79 bits, 1 = unknown)
    pub map: [u8; 10],
    pub usable: u32,
    /// Wi-Fi channels avoided, "6, 11"
    pub avoided: String,
}

pub struct HostConfig {
    /// The link key file, link_keys.txt (None: in memory only)
    pub link_key_file: Option<PathBuf>,
    /// Folder of the firmware files (None: the executable's folder)
    pub firmware_dir: Option<PathBuf>,
    /// Realtek USB product ID of the chip for the firmware download (0: not
    /// Realtek)
    pub realtek_pid: u16,
    /// Realtek firmware / config file stems (no extension), e.g.
    /// ("rtl8761bu_fw", "rtl8761bu_config")
    pub realtek_files: Option<(String, String)>,
    /// A Realtek firmware file loaded instead of the folder's (Realtek's
    /// Windows driver's: issue #427; custom_fw.bin)
    pub realtek_firmware_file: Option<PathBuf>,
    /// A Realtek config file loaded instead of the folder's one of the
    /// chip (custom_config.bin)
    pub realtek_config_file: Option<PathBuf>,
    /// Run the Intel bootloader firmware download first
    pub intel_loader: bool,
    /// Run the MediaTek MT79xx firmware download first
    pub mediatek_loader: bool,
    /// Run the Qualcomm rampatch and NVM download first
    pub qualcomm_loader: bool,
    /// Run the Qualcomm Atheros AR30xx patch and system configuration
    /// download first
    pub atheros_loader: bool,
    /// Run the download of a Realtek chip whose firmware comes from
    /// Realtek's Windows driver first (bt_chips::realtek_btnic):
    /// its VID:PID
    pub realtek_driver_chip: Option<(u16, u16)>,
    /// VID:PID of a present Realtek adapter of another chip, whether or not
    /// a table names the chip (`realtek_pid`): a loader that asks the chip
    /// itself runs for it (bt_chips::realtek_common)
    pub realtek_adapter: Option<(u16, u16)>,
    /// VID:PID of present Broadcom adapters (PatchRAM file names)
    pub broadcom_ids: Vec<(u16, u16)>,
    /// Where the Broadcom loader remembers a failed patch per adapter
    /// (bt_chips::broadcom); None: not kept
    pub broadcom_marks: Option<Arc<dyn broadcom::PatchMarks>>,
    /// Upper limit of the media payload (clamped)
    pub media_payload_limit: u16,
    pub capture: HciCapture,
    pub afh: Option<Box<dyn AfhSource>>,
    /// LE Audio (developer mode); None: no LE Audio
    pub le_audio: Option<LeConfig>,
    /// GATT-only LE core (e.g. read-only iSUPER monitor or vendor GATT control)
    /// when LE Audio, HID and ASHA are all off
    pub le_gatt: bool,
    /// The LE keys of classic devices, kept without LE Audio too (issue
    /// #86, as Windows and Linux keep them): SM and the bonds file alone,
    /// nothing else of LE. Not used with `le_audio`, which sets up its own.
    /// Both None: LE stays off and hidden.
    pub le_keys: Option<LeKeysConfig>,
    /// HID host (experimental, developer mode; issue #413): keyboards and
    /// mice on the list may connect, and their input goes to Windows. None:
    /// the stack has no HID at all.
    pub hid: Option<HidConfig>,
    /// Hearing aids (ASHA, developer mode; discussion #584): the LE core
    /// with the ASHA module, also without LE Audio. Off: no ASHA at all.
    pub asha: bool,
    /// Headphone battery level: an HFP audio gateway that only makes the
    /// service level connection, where the headphones report it (and the LE
    /// Battery Service). Off: no HFP at all.
    pub battery: bool,
    /// Headset microphone (developer mode): the HFP audio gateway offers
    /// codec negotiation (LC3-SWB, mSBC, CVSD) and eSCO S4, and
    /// `bt_api::Voice::voice_start` opens the audio connection. Off: the
    /// battery-only audio gateway.
    pub voice: bool,
    /// Told where a chip loader (Intel's download) is while the adapter
    /// starts, for the Adapters screen
    pub on_loader: Option<bringup::LoaderHook>,
    /// The adapter's Bluetooth name, as headphones show it ([`local_name`])
    pub local_name: String,
    /// USB VID:PID of the adapter a firmware loader runs for: its driver
    /// packages' files come first (bt_chips::firmware_pick); None: the name
    /// search only
    pub firmware_adapter: Option<(u16, u16)>,
    /// The A2DP endpoints and what is told of a device's (the codecs live
    /// above the stack, which sees their raw codec information only)
    pub a2dp: A2dpSetup,
}

/// See [`HostConfig::le_keys`]
#[derive(Debug, Clone)]
pub struct LeKeysConfig {
    /// The LE bonds, le_audio_bonds.tlv (LE Audio's file: the same bonds)
    pub bonds_file: PathBuf,
    /// LE keys taken from Windows that wait for a stack
    /// (bt_store::le_import), added once the bonds file is open
    pub imported_bonds_file: Option<PathBuf>,
}

/// Turns LE Audio on ([`HostConfig::le_audio`]): SM (LE Secure Connections,
/// Just Works, bonding), the GATT client, the PC's GATT server and the
/// profile modules are set up with the stack. Nothing is advertised.
#[derive(Default)]
pub struct LeConfig {
    /// The LE bonds and GATT server CCC values, le_audio_bonds.tlv (None: a
    /// file in the temp folder)
    pub bonds_file: Option<PathBuf>,
    /// LE keys taken from Windows that wait for LE (bt_store::le_import),
    /// added once the bonds file is open
    pub imported_bonds_file: Option<PathBuf>,
    /// Folder of le_audio_csip.txt (CSIP sets); None: in memory only
    pub bond_dir: Option<PathBuf>,
    /// MCP: the Windows side of the media control server (core, win-sys).
    /// None: dry run (`--mcp-dry-run`, implied by `--hci-tcp`): a simulated
    /// player, commands only logged
    pub media: Option<Box<dyn MediaBackend>>,
    /// CCP: `--ccp-sim "<t>:<cmd>;..."` script
    pub ccp_sim: Option<String>,
    /// CCP: `--ccp-console`, simulation commands from stdin (CLI)
    pub ccp_console: bool,
}

/// See [`HostConfig::hid`]
#[derive(Debug, Clone, Default)]
pub struct HidConfig {
    /// The classic keyboards and mice the user added: only these may connect
    pub devices: Vec<[u8; 6]>,
    /// The LE ones (HID over GATT), with their address type: only these are
    /// connected to, in the background whenever they advertise
    pub le_devices: Vec<LeAddr>,
    /// Input is decoded and counted, not passed to Windows (the emulator
    /// test, which must not type into the machine it runs on)
    pub dry_run: bool,
    /// Where each device's report descriptor is kept
    /// (bt_store::hid_files::descriptor_file), so that input decodes from
    /// the first report of the next connection; None: not kept
    pub descriptor_dir: Option<PathBuf>,
    /// Test hook: the keyboard lights sent to every keyboard (a mask of
    /// `hid_input::leds`) instead of Windows' Num, Caps and Scroll Lock
    /// state. Used in dry run only; in dry run without it no lights are
    /// sent.
    pub leds: Option<u8>,
    /// Where the input goes: the core gives this process's own sink or the
    /// input helper's. None: `hid_types::DryRunSink`, which only counts. A
    /// sink given here is used in dry run too: only one that never passes
    /// input to Windows may be given with `dry_run`.
    pub sink: Option<Arc<dyn InputSink>>,
    /// Starts the virtual USB keyboard (developer mode,
    /// `bt_api::Hid::hid_virtual_keyboard`); None: there is none
    pub virtual_keyboard: Option<StartVirtualKeyboard>,
    /// The devices shown to Windows as USB devices of their own, such as
    /// game controllers (developer mode); None: every device goes to the sink
    pub bridge: Option<Arc<dyn InputBridge>>,
}

/// The name without a computer name
pub const APP_LOCAL_NAME: &str = "KikuLink";
/// HCI Write Local Name: at most 248 bytes of UTF-8
const LOCAL_NAME_MAX: usize = 248;

/// The adapter's Bluetooth name: the computer's, as Windows' own Bluetooth
/// shows it, with the app's beside it so the two can be told apart
/// (issue #86): "Taro-PC (KikuLink)"; no computer name: "KikuLink"
pub fn local_name(computer: &str) -> String {
    let computer = computer.trim();
    if computer.is_empty() {
        return APP_LOCAL_NAME.into();
    }
    let suffix = format!(" ({APP_LOCAL_NAME})");
    let mut end = computer.len().min(LOCAL_NAME_MAX - suffix.len());
    while !computer.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{suffix}", computer[..end].trim_end())
}

impl HostConfig {
    pub fn new(a2dp: A2dpSetup) -> HostConfig {
        HostConfig {
            link_key_file: None,
            firmware_dir: None,
            realtek_pid: 0,
            realtek_files: None,
            realtek_firmware_file: None,
            realtek_config_file: None,
            intel_loader: false,
            mediatek_loader: false,
            qualcomm_loader: false,
            atheros_loader: false,
            realtek_driver_chip: None,
            realtek_adapter: None,
            broadcom_ids: Vec::new(),
            broadcom_marks: None,
            media_payload_limit: media_queue::media::MEDIA_PAYLOAD_LIMIT_DEFAULT,
            capture: HciCapture::new(),
            afh: None,
            le_audio: None,
            le_gatt: false,
            le_keys: None,
            hid: None,
            asha: false,
            battery: false,
            voice: false,
            on_loader: None,
            local_name: APP_LOCAL_NAME.into(),
            firmware_adapter: None,
            a2dp,
        }
    }
}

#[cfg(test)]
mod local_name_tests {
    use super::local_name;

    #[test]
    fn the_computer_name_with_the_app_beside_it() {
        assert_eq!(local_name("Taro-PC"), "Taro-PC (KikuLink)");
        assert_eq!(local_name("  "), "KikuLink");
        assert_eq!(local_name("太郎のPC"), "太郎のPC (KikuLink)");
    }

    #[test]
    fn at_most_248_bytes_cut_on_a_character() {
        let long = "あ".repeat(100); // 300 bytes
        let name = local_name(&long);
        assert!(name.len() <= 248, "{}", name.len());
        assert!(name.ends_with(" (KikuLink)"));
        assert!(name.starts_with("あああ"));
    }
}
