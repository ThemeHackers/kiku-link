//! What a stack is started from

use std::path::PathBuf;

use bt_api::A2dpSetup;
use bt_config::HidConfig;
use bt_hci::UsbNeeds;
use bt_hci::capture::HciCapture;
use bt_stack::ThreadPriority;
use le_audio::mcp_model::MediaBackend;

use crate::{BondFiles, ChannelChooser, Firmware};

/// LE devices ([`HostConfig::le`])
pub struct LeSetup {
    pub files: BondFiles,
    /// LE Audio's devices are looked for and connected
    pub audio: Option<LeAudio>,
    /// Hearing aids are. With neither, only the LE keys that classic devices
    /// give are kept.
    pub asha: bool,
    /// Classic devices are asked for their LE keys, and LE pairings give
    /// link keys
    pub cross_keys: bool,
}

/// LE Audio's profiles ([`LeSetup::audio`])
#[derive(Default)]
pub struct LeAudio {
    /// The folder of the coordinated sets and the devices' GATT services.
    /// None: kept in memory only.
    pub bond_dir: Option<PathBuf>,
    /// The PC's player, which devices control. None: a simulated one.
    pub media: Option<Box<dyn MediaBackend>>,
    /// Simulated calls: a script, and commands from the console
    pub ccp_sim: Option<String>,
    pub ccp_console: bool,
}

/// What [`crate::StackHost::start`] takes beside the transport. Names no
/// other stack; where each field of `bt_config::HostConfig` goes (the core's
/// stack.rs does it):
///
/// | bt-config | here |
/// |:--|:--|
/// | `local_name`, `link_key_file`, `media_payload_limit`, `capture`, `a2dp` | the same |
/// | `afh` (`AfhSource`) | `channels`: a closure over its `classify` |
/// | `le_audio`, `le_keys`, `asha` | `le` |
/// | `battery`, `voice` | the same |
/// | `hid` | the same; its LE devices need `le` |
/// | `intel_loader`, `mediatek_loader`, `qualcomm_loader`, `atheros_loader`, `realtek_*`, `broadcom_*`, `firmware_dir`, `firmware_adapter`, `on_loader` | `firmware` |
pub struct HostConfig {
    /// The adapter's Bluetooth name, as headphones show it
    pub local_name: String,
    /// The link keys of all adapters; each adapter's own go into a file
    /// beside it. None: kept in memory only.
    pub link_key_file: Option<PathBuf>,
    /// Upper limit of the media payload (clamped)
    pub media_payload_limit: u16,
    pub capture: HciCapture,
    /// The A2DP endpoints, and what is told of a device's
    pub a2dp: A2dpSetup,
    /// Which channels Bluetooth leaves to Wi-Fi. None: the controller
    /// decides alone.
    pub channels: Option<Box<dyn ChannelChooser>>,
    /// The adapter is an RTL8761BU, whatever firmware it runs. What a
    /// packet's report tells of its tries, and when a map of channels comes
    /// into force, was measured on no other chip.
    pub rtl8761bu: bool,
    /// Raises the priority of the stack's thread
    pub thread_priority: Option<ThreadPriority>,
    /// Firmware the adapter needs first
    pub firmware: Option<Firmware>,
    /// None: LE is off
    pub le: Option<LeSetup>,
    /// The headphones are asked for their battery level (HFP)
    pub battery: bool,
    /// The headset microphone's voice link is offered
    pub voice: bool,
    /// Keyboards and mice of this list may connect. None: none may.
    pub hid: Option<HidConfig>,
    /// What a USB transport is told
    pub usb: UsbNeeds,
}

impl HostConfig {
    pub fn new(a2dp: A2dpSetup) -> HostConfig {
        HostConfig {
            local_name: "BlueCaster".into(),
            link_key_file: None,
            media_payload_limit: media_queue::media::MEDIA_PAYLOAD_LIMIT_DEFAULT,
            capture: HciCapture::new(),
            a2dp,
            channels: None,
            rtl8761bu: false,
            thread_priority: None,
            firmware: None,
            le: None,
            battery: false,
            voice: false,
            hid: None,
            usb: UsbNeeds::default(),
        }
    }
}
