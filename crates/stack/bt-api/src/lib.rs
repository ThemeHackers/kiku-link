//! What code above the Bluetooth stack programs against, whichever stack
//! runs: its calls by role, one trait each, and their data types. The core
//! keeps its stack as `Arc<dyn Host>` ([`Host`]: all roles together).
//!
//! - [`a2dp`]: A2DP stream endpoints as raw codec information: the
//!   local endpoints to register, the device's, the SET_CONFIGURATION,
//!   [`CapsObserver`], told of the capability discovery, and the stream's
//!   role [`A2dpSource`]
//! - [`adapter`]: the running stack and its adapter, role [`Adapter`]
//! - [`asha`]: hearing aids, role [`Asha`]
//! - [`avrcp`]: the headphones' volume and buttons, role [`Avrcp`]
//! - [`broadcast`]: the broadcast source, role [`Auracast`]
//! - [`central`]: LE Audio devices found, connected and paired, role
//!   [`LeCentral`]
//! - [`discovery`]: inquiry, a plain LE scan and names, role [`Discovery`]
//! - [`events`]: what happens without a call ([`HostEvent`])
//! - [`hid`]: keyboards and mice, role [`Hid`]
//! - [`host`]: several roles together: [`HearingAidHost`] and [`Host`]
//! - [`le_stream`]: what LE Audio streams and broadcasts share
//! - [`link`]: classic links with devices, role [`Links`]
//! - [`media_tuning`]: developer mode's switches of the A2DP media path
//! - [`on_air`]: the state of the process's broadcast, for its receivers
//! - [`outputs`]: more headphones beside the stream's, role [`Outputs`]
//! - [`pairing`]: link keys and LE bonds, role [`Pairing`]
//! - [`rfcomm`]: RFCOMM client channels and service UUIDs
//! - [`l2cap`]: classic L2CAP channels on a PSM
//! - [`le`]: LE addresses, scan results, GATT services, LE keys
//! - [`le_sink`]: the LE Audio unicast sink tool, role [`LeSinkTool`]
//! - [`sdp`]: SDP records and the Device ID
//! - [`sink`]: the A2DP sink tool, role [`SinkTool`]
//! - [`tuning`]: switches of the LE Audio streams
//! - [`unicast`]: LE Audio streams, role [`LeUnicast`]
//! - [`voice`]: the headset microphone's voice link (HFP), role [`Voice`]
//!
//! bt-host (BTstack today) implements the traits for its `BtHost`, uses
//! these types in its own calls and re-exports them at their old paths. How
//! a stack is configured and started is its own. The goal is an own stack in place of
//! BTstack: whatever programs against this crate keeps working then. So
//! nothing specific to one stack may be added here: no BTstack types,
//! constants or callbacks, no dependency on btstack-sys or bt-host, and no
//! unsafe code. Nor anything of a codec: codecs travel as their raw codec
//! information, and the codec crates above read and build it. A status a
//! stack gives back is a plain number: an ATT error or an HCI status, which
//! mean the same on every stack, or the stack's own, which is for the log
//! only. What a caller must tell apart is a named variant.

#![forbid(unsafe_code)]

pub mod a2dp;
pub mod adapter;
pub mod asha;
pub mod avrcp;
pub mod broadcast;
pub mod central;
pub mod discovery;
pub mod events;
pub mod hid;
pub mod host;
pub mod le_sink;
pub mod le_stream;
pub mod link;
pub mod media_tuning;
pub mod on_air;
pub mod outputs;
pub mod pairing;
pub mod sink;
pub mod store;
pub mod tuning;
pub mod unicast;
pub mod voice;

// What a profile takes to talk to a connected device (crate link-api), at
// its old paths
pub use link_api::{addr_str, l2cap, le, parse_addr, rfcomm, sdp};

pub use a2dp::{
    A2dpSetup, A2dpSource, BusyStart, CapsObserver, ConfigureError, ConnectFailure, EndpointDef, NoObserver, RawSep,
    ReconnectError, Reconnected, RemoteSeps, SepHint, SetConfiguration,
};
pub use adapter::{Adapter, Canceller, FirmwareFailure, InitFailure};
pub use asha::{Asha, AshaLink};
pub use avrcp::{Avrcp, VolumeWatch};
pub use broadcast::{Auracast, LeReconfigureError};
pub use central::{
    LE_CONNECT_BUSY, LE_CONNECT_TIMED_OUT, LE_LINK_DOWN, LE_NO_LINK, LE_PAIRING_NOT_ASKED, LE_PAIRING_REFUSED,
    LE_SECURING_CUT, LeCentral, LeLinkParams,
};
pub use discovery::{DiscoveredDevice, Discovery, NearbyLe};
pub use events::{Button, HostEvent, MediaKey};
pub use hid::{Hid, HidEvent, HidProfilerSnapshot, Passkey};
pub use host::{GattClient, HearingAidHost, Host, HostInfo, L2cap, Rfcomm, Sdp, VendorHost};
pub use l2cap::{L2capAccept, L2capCloseReason, L2capError, L2capEvent, L2capOpened, L2capReply, L2capSink};
pub use le::{
    HearingAidAdvert, LE_NO_ANSWER, LeAddr, LeAdvertType, LeDeviceId, LeDeviceInfo, LeGattChar, LeGattService, LeKeys,
    LeScanResult,
};
pub use le_sink::{
    LeSinkConfig, LeSinkEvent, LeSinkFeed, LeSinkSetup, LeSinkShared, LeSinkState, LeSinkStream, LeSinkTool,
};
pub use le_stream::{LeStreamRequest, LeStreamStarted, LeStreamStats, LeStreamStatus};
pub use link::Links;
pub use outputs::{MAX_OUTPUTS, OutputLink, OutputStream, Outputs};
pub use pairing::{CtkdOutcome, ImportedLeBond, LeBondAdded, Pairing, PairingBackup};
pub use rfcomm::{
    Refusal, RefusalReason, RfcommCloseReason, RfcommError, RfcommEvent, RfcommOpened, RfcommReply, RfcommSink,
    parse_uuid, uuid_str,
};
pub use sdp::{DeviceId, ID_SOURCE_BLUETOOTH, ID_SOURCE_USB, SdpRecord, ServicesError, device_id};
pub use sink::{SinkConfig, SinkPacket, SinkRadio, SinkSetup, SinkShared, SinkState, SinkTool};
pub use unicast::LeUnicast;
pub use voice::{HeadsetMic, HostError, NO_SCO_PATH, Voice, VoiceEvent, VoiceRx, VoiceTx};
