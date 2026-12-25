//! What a profile takes to talk to a connected device: channels and queries
//! as roles, one trait each, and their data types. The stack below fills
//! them in (bt-host implements the traits for its `BtHost`), and bt-api
//! re-exports everything here as a part of its own API.
//!
//! - [`roles`]: [`Rfcomm`], [`L2cap`], [`GattClient`], [`Sdp`] and
//!   [`HostInfo`], and [`VendorHost`], all of them together
//! - [`rfcomm`]: RFCOMM client channels and service UUIDs
//! - [`l2cap`]: classic L2CAP channels on a PSM
//! - [`le`]: LE addresses, scan results, GATT services, LE keys
//! - [`sdp`]: SDP records and the Device ID
//! - [`addr`]: a device's address as text
//!
//! The profiles sit above the stack, so what they call is declared here, not
//! in bt-api. Never add here: a dependency on a crate of the stack or
//! transport layer, a type or constant of one stack, a role that no profile
//! calls (that goes into bt-api), anything of one maker's protocol, or
//! unsafe code.

#![forbid(unsafe_code)]

pub mod addr;
pub mod l2cap;
pub mod le;
pub mod rfcomm;
pub mod roles;
pub mod sdp;

pub use addr::{addr_str, parse_addr};
pub use l2cap::{L2capAccept, L2capCloseReason, L2capError, L2capEvent, L2capOpened, L2capReply, L2capSink};
pub use le::{
    HearingAidAdvert, LE_NO_ANSWER, LeAddr, LeAdvertType, LeDeviceId, LeDeviceInfo, LeGattChar, LeGattService, LeKeys,
    LeScanResult,
};
pub use rfcomm::{
    Refusal, RefusalReason, RfcommCloseReason, RfcommError, RfcommEvent, RfcommOpened, RfcommReply, RfcommSink,
    parse_uuid, uuid_str,
};
pub use roles::{GattClient, HostInfo, L2cap, Rfcomm, Sdp, VendorHost};
pub use sdp::{DeviceId, ID_SOURCE_BLUETOOTH, ID_SOURCE_USB, SdpRecord, ServicesError, device_id};
