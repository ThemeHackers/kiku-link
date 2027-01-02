//! A Bluetooth host for the tests, without a stack: link-api's traits over a
//! scripted device. RFCOMM channels open to any service and carry what the
//! device answers to each send; so does the one LE device, when a test gives
//! its services ([`FakeHost::le`]). Everything else finds nothing.

use std::sync::mpsc;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use link_api::{
    GattClient, HostInfo, L2cap, L2capAccept, L2capError, L2capOpened, L2capReply, L2capSink, LeAddr, LeDeviceId,
    LeDeviceInfo, LeGattService, LeScanResult, Rfcomm, RfcommError, RfcommEvent, RfcommOpened, RfcommReply, RfcommSink,
    Sdp, SdpRecord, ServicesError,
};

/// What the device sends back to the bytes sent to it
type Device = Box<dyn FnMut(Vec<u8>) -> Vec<Vec<u8>> + Send>;

/// The one LE device of [`FakeHost::le`]
pub(crate) const LE_DEVICE: LeDeviceId = LeDeviceId(1);

/// The id of the one channel the fake opens at a time
pub(crate) const CHANNEL: u32 = 1;

pub(crate) struct FakeHost {
    device: Mutex<Device>,
    /// The open channel's sink
    sink: Mutex<Option<RfcommSink>>,
    /// Every open: the address and the service UUID
    pub(crate) opened: Mutex<Vec<([u8; 6], [u8; 16])>>,
    /// Every close by its client: the channel's id
    pub(crate) closed: Mutex<Vec<u32>>,
    /// The services of LE device 1
    services: Vec<LeGattService>,
    /// The subscription to its notifications; None again when its link goes
    notify: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A reply the stack has given already
fn done<E: Send + 'static>(r: Result<(), E>) -> mpsc::Receiver<Result<(), E>> {
    let (tx, rx) = mpsc::channel();
    tx.send(r).unwrap();
    rx
}

impl FakeHost {
    pub(crate) fn new(device: impl FnMut(Vec<u8>) -> Vec<Vec<u8>> + Send + 'static) -> FakeHost {
        FakeHost {
            device: Mutex::new(Box::new(device)),
            sink: Mutex::new(None),
            opened: Mutex::new(Vec::new()),
            closed: Mutex::new(Vec::new()),
            services: Vec::new(),
            notify: Mutex::new(None),
        }
    }

    /// With an LE device, [`LE_DEVICE`], that has `services`. An empty
    /// answer of `device` ends its link.
    pub(crate) fn le(
        services: Vec<LeGattService>,
        device: impl FnMut(Vec<u8>) -> Vec<Vec<u8>> + Send + 'static,
    ) -> FakeHost {
        FakeHost { services, ..FakeHost::new(device) }
    }
}

impl Rfcomm for FakeHost {
    fn rfcomm_open(&self, addr: [u8; 6], uuid: [u8; 16], sink: RfcommSink) -> Result<RfcommOpened, RfcommError> {
        let mut open = lock(&self.sink);
        if open.is_some() {
            return Err(RfcommError::Busy);
        }
        *open = Some(sink);
        lock(&self.opened).push((addr, uuid));
        Ok(RfcommOpened { id: CHANNEL, mtu: 1000 })
    }

    fn rfcomm_open_channel(&self, _: [u8; 6], _: u8, _: RfcommSink) -> Result<RfcommOpened, RfcommError> {
        Err(RfcommError::ServiceNotFound)
    }

    fn rfcomm_send(&self, id: u32, data: Vec<u8>) -> RfcommReply {
        let mut sink = lock(&self.sink);
        let Some(sink) = sink.as_mut().filter(|_| id == CHANNEL) else {
            return RfcommReply::new(done(Err(RfcommError::NoChannel)), Duration::from_secs(1));
        };
        for answer in (lock(&self.device))(data) {
            sink(id, RfcommEvent::Data(answer));
        }
        RfcommReply::new(done(Ok(())), Duration::from_secs(1))
    }

    fn rfcomm_close(&self, id: u32) -> RfcommReply {
        let r = if id == CHANNEL && lock(&self.sink).take().is_some() {
            lock(&self.closed).push(id);
            Ok(())
        } else {
            Err(RfcommError::NoChannel)
        };
        RfcommReply::new(done(r), Duration::from_secs(1))
    }
}

impl L2cap for FakeHost {
    fn l2cap_listen(&self, _: [u8; 6], _: u16, _: L2capAccept) -> Result<u32, L2capError> {
        Err(L2capError::NotConnected)
    }

    fn l2cap_unlisten(&self, _: u32) -> L2capReply {
        L2capReply::new(done(Err(L2capError::NoChannel)), Duration::from_secs(1))
    }

    fn l2cap_open(&self, _: [u8; 6], _: u16, _: L2capSink) -> Result<L2capOpened, L2capError> {
        Err(L2capError::NotConnected)
    }

    fn l2cap_send(&self, _: u32, _: Vec<u8>) -> L2capReply {
        L2capReply::new(done(Err(L2capError::NoChannel)), Duration::from_secs(1))
    }

    fn l2cap_close(&self, _: u32) -> L2capReply {
        L2capReply::new(done(Err(L2capError::NoChannel)), Duration::from_secs(1))
    }
}

impl GattClient for FakeHost {
    fn gatt_ready(&self) -> bool {
        false
    }

    fn le_radio_taken(&self) -> bool {
        false
    }

    fn le_scan(&self, _: Duration) -> Vec<LeScanResult> {
        Vec::new()
    }

    fn le_scan_start(&self) -> bool {
        false
    }

    fn le_scan_start_quietly(&self) -> bool {
        false
    }

    fn le_scan_results(&self) -> Vec<LeScanResult> {
        Vec::new()
    }

    fn le_scan_stop(&self) -> Vec<LeScanResult> {
        Vec::new()
    }

    fn le_devices(&self) -> Vec<LeDeviceInfo> {
        Vec::new()
    }

    fn le_connect_unsecured(&self, _: LeAddr, _: &str, _: Duration) -> Result<LeDeviceId, String> {
        Err("no LE in the fake host".into())
    }

    fn le_connected(&self, d: LeDeviceId) -> bool {
        d == LE_DEVICE && lock(&self.notify).is_some()
    }

    fn le_disconnect(&self, _: LeDeviceId) {}

    fn le_services(&self, d: LeDeviceId) -> Vec<LeGattService> {
        if d == LE_DEVICE { self.services.clone() } else { Vec::new() }
    }

    fn le_write(&self, _: LeDeviceId, _: u16, _: Vec<u8>) -> Result<(), u8> {
        Err(link_api::LE_NO_ANSWER)
    }

    fn le_write_command(&self, _: LeDeviceId, _: u16, data: Vec<u8>) -> Result<(), u8> {
        let mut notify = lock(&self.notify);
        let Some(tx) = notify.as_ref() else { return Err(link_api::LE_NO_ANSWER) };
        for answer in (lock(&self.device))(data) {
            if answer.is_empty() {
                *notify = None;
                break;
            }
            let _ = tx.send(answer);
        }
        Ok(())
    }

    fn le_watch(&self, d: LeDeviceId, _: u16) -> Result<mpsc::Receiver<Vec<u8>>, u8> {
        if d != LE_DEVICE || self.services.is_empty() {
            return Err(link_api::LE_NO_ANSWER);
        }
        let (tx, rx) = mpsc::channel();
        *lock(&self.notify) = Some(tx);
        Ok(rx)
    }

    fn le_watch_any(&self, _: LeDeviceId, _: u16) -> Result<mpsc::Receiver<Vec<u8>>, u8> {
        Err(link_api::LE_NO_ANSWER)
    }

    fn le_read(&self, _: LeDeviceId, _: u16) -> Result<Vec<u8>, u8> {
        Err(link_api::LE_NO_ANSWER)
    }
}

impl Sdp for FakeHost {
    fn device_services(&self, _: [u8; 6]) -> Result<Vec<SdpRecord>, ServicesError> {
        Err(ServicesError::NotConnected)
    }
}

impl HostInfo for FakeHost {
    fn local_address(&self) -> Option<String> {
        None
    }
}

/// The lowest bud's battery, as the core shows it as the device's
pub(crate) fn buds_level(b: &crate::status::BudsStatus) -> Option<u8> {
    [b.left, b.right].iter().flatten().map(|b| b.percent).min()
}
