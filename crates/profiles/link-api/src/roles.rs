//! The calls on a connected device, by role: [`Rfcomm`], [`L2cap`],
//! [`GattClient`], [`Sdp`] and [`HostInfo`], and all of them together
//! ([`VendorHost`]).
//!
//! The calls wait for the stack with timeouts, as bt-host's do. The sinks
//! and accepts given to a call run on the stack's thread and must not
//! block. The traits are object safe: code above takes `&dyn Role`.

use std::sync::mpsc;
use std::time::Duration;

use crate::l2cap::{L2capAccept, L2capError, L2capOpened, L2capReply, L2capSink};
use crate::le::{LeAddr, LeDeviceId, LeDeviceInfo, LeGattService, LeScanResult};
use crate::rfcomm::{RfcommError, RfcommOpened, RfcommReply, RfcommSink};
use crate::sdp::{SdpRecord, ServicesError};

/// RFCOMM client channels to the device being streamed to
pub trait Rfcomm: Send + Sync {
    /// Opens an RFCOMM channel to the service `uuid` of `addr`, the device
    /// being streamed to, over the link the stack has to it (it never
    /// connects for this: else [`RfcommError::NotConnected`]). Blocks until
    /// the channel is open or refused (bt-host: within 20 s, also while it
    /// waits behind other opens). `sink` receives the channel's data and
    /// its close, on the stack's thread.
    fn rfcomm_open(&self, addr: [u8; 6], uuid: [u8; 16], sink: RfcommSink) -> Result<RfcommOpened, RfcommError>;

    /// [`Rfcomm::rfcomm_open`] of a server channel of `addr`, for a service
    /// its SDP does not list
    fn rfcomm_open_channel(&self, addr: [u8; 6], channel: u8, sink: RfcommSink) -> Result<RfcommOpened, RfcommError>;

    /// Queues `data` on channel `id`, without waiting: the order of the
    /// calls is the order on the air. The reply tells whether it was queued.
    fn rfcomm_send(&self, id: u32, data: Vec<u8>) -> RfcommReply;

    /// Closes channel `id` after what was queued before, without waiting
    /// (no [`crate::RfcommEvent::Closed`] follows)
    fn rfcomm_close(&self, id: u32) -> RfcommReply;
}

/// Classic L2CAP channels in basic mode to the device being streamed to
pub trait L2cap: Send + Sync {
    /// Channels `addr`, the device being streamed to, opens to `psm` are
    /// offered to `accept` until [`L2cap::l2cap_unlisten`] or the end of
    /// the A2DP connection. Returns the listener's id (bt-host: blocks up
    /// to 5 s, then [`L2capError::NoAnswer`]).
    fn l2cap_listen(&self, addr: [u8; 6], psm: u16, accept: L2capAccept) -> Result<u32, L2capError>;

    /// Ends listener `id`, without waiting
    fn l2cap_unlisten(&self, id: u32) -> L2capReply;

    /// Opens a basic-mode L2CAP channel to `psm` of `addr`, the device being
    /// streamed to, over the link the stack has to it (it never connects
    /// for this: else [`L2capError::NotConnected`]). Blocks until it is
    /// open or refused. `sink` receives the channel's packets and its
    /// close, on the stack's thread.
    fn l2cap_open(&self, addr: [u8; 6], psm: u16, sink: L2capSink) -> Result<L2capOpened, L2capError>;

    /// Queues one packet on channel `id`, without waiting: the order of the
    /// calls is the order on the air
    fn l2cap_send(&self, id: u32, data: Vec<u8>) -> L2capReply;

    /// Closes channel `id` after what was queued before, without waiting
    /// (no [`crate::L2capEvent::Closed`] follows)
    fn l2cap_close(&self, id: u32) -> L2capReply;
}

/// The LE scan and the GATT client of LE devices. The calls of a device
/// that is gone or does not answer give empty or false results, or
/// [`crate::LE_NO_ANSWER`].
pub trait GattClient: Send + Sync {
    /// LE devices may be scanned for and connected: the stack runs LE Audio
    /// or hearing aids, and HCI works
    fn gatt_ready(&self) -> bool;

    /// A broadcast of the PC is on air and needs the LE radio: no scan is
    /// started and no link opened beside it for less
    fn le_radio_taken(&self) -> bool;

    /// LE scan for `duration` (blocks that long): all advertisers,
    /// `le_audio` marks LE Audio devices. Empty when LE is not usable.
    fn le_scan(&self, duration: Duration) -> Vec<LeScanResult>;

    /// Starts an LE scan that runs beside a classic one until
    /// [`GattClient::le_scan_stop`]: half the time on air, the rest left to
    /// the inquiry and name requests. False when the LE core is not ready.
    fn le_scan_start(&self) -> bool;

    /// [`GattClient::le_scan_start`] with a quiet scan: a short window
    /// every 200 ms, the rest of the radio time left to a running stream
    fn le_scan_start_quietly(&self) -> bool;

    /// The advertisers of the running [`GattClient::le_scan_start`] so far
    fn le_scan_results(&self) -> Vec<LeScanResult>;

    /// Ends [`GattClient::le_scan_start`]'s scan: what it found
    fn le_scan_stop(&self) -> Vec<LeScanResult>;

    /// The devices the LE core knows
    fn le_devices(&self) -> Vec<LeDeviceInfo>;

    /// Connects to `addr` without pairing or encryption, within `timeout`:
    /// the GATT services are discovered as soon as the link is up. Reads
    /// that need security fail with their ATT error. Err: why, for the log.
    fn le_connect_unsecured(&self, addr: LeAddr, name: &str, timeout: Duration) -> Result<LeDeviceId, String>;

    /// Connects without pairing/encryption using separate ACL link-up and
    /// total timeouts and optional `(interval, latency, supervision_timeout)`
    /// link parameters. Falls back to [`GattClient::le_connect_unsecured`].
    fn le_connect_bare_unsecured_within(
        &self,
        addr: LeAddr,
        name: &str,
        _link_timeout: Duration,
        timeout: Duration,
        _link_params: Option<(u16, u16, u16)>,
    ) -> Result<LeDeviceId, String> {
        self.le_connect_unsecured(addr, name, timeout)
    }

    /// Connects reusing only already-stored keys (never creating a bond) with
    /// separate ACL link-up and total timeouts and optional link parameters.
    fn le_connect_with_keys_within(
        &self,
        _addr: LeAddr,
        _link_timeout: Duration,
        _timeout: Duration,
        _link_params: Option<(u16, u16, u16)>,
    ) -> Result<LeDeviceId, String> {
        Err("keyed LE connect not supported by this stack".into())
    }

    /// The LE link of `device` is up (false also when the LE core does not
    /// answer in time)
    fn le_connected(&self, device: LeDeviceId) -> bool;

    /// Disconnects one device (waits up to 3 s)
    fn le_disconnect(&self, device: LeDeviceId);

    /// The GATT services of a connected device, as found when it connected
    /// (every characteristic, 128-bit UUIDs too); empty when it is not
    /// connected
    fn le_services(&self, device: LeDeviceId) -> Vec<LeGattService>;

    /// Writes a characteristic value of a connected device (Write Request).
    /// Err: the ATT error, or [`crate::LE_NO_ANSWER`].
    fn le_write(&self, device: LeDeviceId, value_handle: u16, value: Vec<u8>) -> Result<(), u8>;

    /// Writes a characteristic value of a connected device without asking
    /// for an answer (Write Command). Err: the stack's status, or
    /// [`crate::LE_NO_ANSWER`] when the device is gone.
    fn le_write_command(&self, device: LeDeviceId, value_handle: u16, value: Vec<u8>) -> Result<(), u8>;

    /// Turns on notifications of a characteristic of a connected device
    /// (one of [`GattClient::le_services`]): each value comes on the
    /// receiver, until the link goes or the receiver is dropped (the
    /// notifications stay on in the device). Err: the ATT error,
    /// [`crate::LE_NO_ANSWER`], or 0x0A when the device has no such
    /// characteristic.
    fn le_watch(&self, device: LeDeviceId, value_handle: u16) -> Result<mpsc::Receiver<Vec<u8>>, u8>;

    /// [`GattClient::le_watch`], with indications for a characteristic that
    /// indicates and does not notify (the IPC GATT passthrough: any
    /// characteristic a vendor service has)
    fn le_watch_any(&self, device: LeDeviceId, value_handle: u16) -> Result<mpsc::Receiver<Vec<u8>>, u8>;

    /// Reads a characteristic value of a connected device (a long one
    /// whole). Err: the ATT error, or [`crate::LE_NO_ANSWER`] when the
    /// device is gone or did not answer.
    fn le_read(&self, device: LeDeviceId, value_handle: u16) -> Result<Vec<u8>, u8>;
}

/// SDP queries
pub trait Sdp: Send + Sync {
    /// The service records `addr` lists in SDP, asked over the link the
    /// stack has to it (it never connects for this). One query at a time
    /// ([`ServicesError::Busy`]); a query the link cut short ends in an
    /// error, never in a shorter list. bt-host answers within 17 s and
    /// keeps the Device ID it found for the link statistics.
    fn device_services(&self, addr: [u8; 6]) -> Result<Vec<SdpRecord>, ServicesError>;
}

/// What the stack runs and has
pub trait HostInfo: Send + Sync {
    /// The controller's own address ("XX:XX:XX:XX:XX:XX"), once it has
    /// answered
    fn local_address(&self) -> Option<String>;

    /// Whether a classic voice (SCO/eSCO) link is currently active.
    fn voice_active(&self) -> bool {
        false
    }
}

/// Everything a maker's control protocol calls: RFCOMM, L2CAP, the GATT client, SDP
/// and the host's state. Implemented for every type that has the roles.
pub trait VendorHost: Rfcomm + L2cap + GattClient + Sdp + HostInfo {}

impl<T: Rfcomm + L2cap + GattClient + Sdp + HostInfo + ?Sized> VendorHost for T {}
