//! A Bluetooth host for the tests, without a stack: link-api's traits over a
//! scripted device. RFCOMM channels open to any service and carry what the
//! device answers to each send; everything else finds nothing.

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
        }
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

    fn le_connected(&self, _: LeDeviceId) -> bool {
        false
    }

    fn le_disconnect(&self, _: LeDeviceId) {}

    fn le_services(&self, _: LeDeviceId) -> Vec<LeGattService> {
        Vec::new()
    }

    fn le_write(&self, _: LeDeviceId, _: u16, _: Vec<u8>) -> Result<(), u8> {
        Err(link_api::LE_NO_ANSWER)
    }

    fn le_write_command(&self, _: LeDeviceId, _: u16, _: Vec<u8>) -> Result<(), u8> {
        Err(link_api::LE_NO_ANSWER)
    }

    fn le_watch(&self, _: LeDeviceId, _: u16) -> Result<mpsc::Receiver<Vec<u8>>, u8> {
        Err(link_api::LE_NO_ANSWER)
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
