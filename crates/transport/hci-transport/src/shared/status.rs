//! What the shared radio tells the core: plain data, the same on every OS
//! (the radio itself is Windows only).

use std::sync::Arc;

/// The USB IDs of the virtual controller Windows is given over USB/IP: not
/// an adapter of BlueCaster's own
pub const VIRTUAL_CONTROLLER_USB_ID: (u16, u16) = (0x1209, 0xBC03);

/// Where the shared radio is
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SharedRadioState {
    /// The adapter opens
    Starting,
    /// The adapter runs; Windows has not attached the virtual controller
    /// (yet)
    Waiting,
    /// Windows uses the virtual controller: the peripheral can connect
    Attached,
    /// The peripheral is connected to Windows
    Connected,
    /// Sharing ended: the stack stopped, or it failed (`error`; this host's
    /// audio goes on)
    Stopped,
}

impl SharedRadioState {
    /// As the IPC names it
    pub fn key(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Waiting => "waiting",
            Self::Attached => "attached",
            Self::Connected => "connected",
            Self::Stopped => "stopped",
        }
    }
}

/// A selected peripheral, as the broker last saw it
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SharedPeerLink {
    /// "XX:XX:XX:XX:XX:XX"
    pub address: String,
    /// Connected to Windows
    pub connected: bool,
    /// dBm: of the link when connected, else of its last advertisement
    pub rssi: Option<i32>,
    /// The link's connection interval (1.25 ms units), peripheral latency
    /// (connection events) and supervision timeout (10 ms units)
    pub interval: Option<u32>,
    pub latency: Option<u32>,
    pub timeout: Option<u32>,
    /// ACL from Windows to the peripheral, and back (since the adapter
    /// opened)
    pub tx_packets: u64,
    pub rx_packets: u64,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    /// How long it has been connected
    pub seconds: u64,
    /// Seconds since it advertised last; None: not seen
    pub seen: Option<u64>,
}

/// How long packets took through the broker in the last second
/// (microseconds): from the sender (BTstack, Windows) to the adapter
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Transit {
    pub median_us: u32,
    pub p99_us: u32,
    pub packets: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedRadioStatus {
    pub state: SharedRadioState,
    /// Why sharing failed, kept until it starts again
    pub error: Option<String>,
    /// The selected peripherals (empty until the adapter opens)
    pub peers: Vec<SharedPeerLink>,
    /// Classic audio's packets (this host to the adapter) and Windows' (to
    /// its peripherals); None: none in the last second
    pub audio_transit: Option<Transit>,
    pub guest_transit: Option<Transit>,
}

impl SharedRadioStatus {
    pub(super) fn new(state: SharedRadioState, error: Option<String>) -> Self {
        Self { state, error, peers: Vec::new(), audio_transit: None, guest_transit: None }
    }
}

/// Called when the shared radio's state changes (on the thread that saw it)
pub type SharedRadioHook = Arc<dyn Fn(&SharedRadioStatus) + Send + Sync>;

/// This host's own devices, by address ("XX:XX:XX:XX:XX:XX")
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostDevices {
    /// The saved audio devices: never Windows'
    pub audio: Vec<String>,
    /// Those with a link key: their own connections are this host's
    pub paired: Vec<String>,
}

/// Whose device an address is: what the core has saved. Asked and told
/// outside the radio's lock, as it reads and writes files. Addresses only,
/// and never in a log.
pub trait DeviceBook: Send + Sync {
    fn host(&self) -> HostDevices;
    /// The classic devices Windows paired with through the shared radio
    fn windows(&self) -> Vec<String>;
    fn save_windows(&self, addresses: &[String]);
}
