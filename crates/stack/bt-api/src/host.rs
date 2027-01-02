//! Several of the stack's roles together: [`HearingAidHost`], and [`Host`],
//! all of them (what the core keeps). The roles of a connected device
//! ([`Rfcomm`], [`L2cap`], [`GattClient`], [`Sdp`], [`HostInfo`] and
//! [`VendorHost`]) are link-api's, the others in a module each.
//!
//! The calls wait for the stack with timeouts, as bt-host's do. The sinks
//! and accepts given to a call run on the stack's thread and must not
//! block. The traits are object safe: code above the stack takes
//! `&dyn Role` or `Arc<dyn Host>`; bt-host's `BtHost`
//! implements them.

pub use link_api::roles::{GattClient, HostInfo, L2cap, Rfcomm, Sdp, VendorHost};

use crate::a2dp::A2dpSource;
use crate::adapter::Adapter;
use crate::asha::Asha;
use crate::avrcp::Avrcp;
use crate::broadcast::Auracast;
use crate::central::LeCentral;
use crate::discovery::Discovery;
use crate::hid::Hid;
use crate::le_sink::LeSinkTool;
use crate::link::Links;
use crate::outputs::Outputs;
use crate::pairing::Pairing;
use crate::sink::SinkTool;
use crate::unicast::LeUnicast;
use crate::voice::Voice;

/// Everything the core calls on a running stack: all roles together. The
/// core keeps its stack as `Arc<dyn Host>`; only the start names the stack.
/// Implemented for every type that has the roles. Code that needs one role
/// takes that role's trait.
pub trait Host:
    VendorHost
    + Adapter
    + Discovery
    + Links
    + Pairing
    + A2dpSource
    + Avrcp
    + Outputs
    + Voice
    + HearingAidHost
    + LeUnicast
    + LeSinkTool
    + Auracast
    + Hid
    + SinkTool
{
}

impl<T> Host for T where
    T: VendorHost
        + Adapter
        + Discovery
        + Links
        + Pairing
        + A2dpSource
        + Avrcp
        + Outputs
        + Voice
        + HearingAidHost
        + LeUnicast
        + LeSinkTool
        + Auracast
        + Hid
        + SinkTool
        + ?Sized
{
}

/// What a hearing aid session calls: the hearing aids' own role, the LE
/// central and the GATT client. Implemented for every type that has them.
pub trait HearingAidHost: Asha + LeCentral + GattClient {}

impl<T: Asha + LeCentral + GattClient + ?Sized> HearingAidHost for T {}
