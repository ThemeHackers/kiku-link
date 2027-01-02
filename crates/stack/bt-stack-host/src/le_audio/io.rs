//! What the LE Audio thread asks of the stack. Nothing here waits: answers
//! come back to the thread as [`Input`]s.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use bt_api::LeAddr;
use bt_hci::capture::HciCapture;
use bt_stack::{Advertising, BdAddr, BigParams, CigParams, CisRequest, Connectable, Operation, Stack};
use le_audio::broadcast::BroadcastGroup;
use le_audio::sink_server::sink_address;

use super::Input;
use super::pacing::Pacing;
use crate::bonds::Bonds;

pub(crate) struct Io {
    stack: Arc<Stack>,
    pub bonds: Bonds,
    pub capture: HciCapture,
    inputs: Sender<Input>,
    started: Instant,
    /// When the sender wants to be called next
    iso_due: Cell<Option<Instant>>,
    /// Told of every [`Io::iso_due`]: wakes the thread on time
    ticker: Option<Sender<Instant>>,
    pacing: RefCell<Pacing>,
}

impl Io {
    pub fn new(
        stack: Arc<Stack>,
        bonds: Bonds,
        capture: HciCapture,
        inputs: Sender<Input>,
        ticker: Option<Sender<Instant>>,
    ) -> Io {
        Io {
            stack,
            bonds,
            capture,
            inputs,
            started: Instant::now(),
            iso_due: Cell::new(None),
            ticker,
            pacing: RefCell::default(),
        }
    }

    pub fn time_ms(&self) -> u32 {
        self.started.elapsed().as_millis() as u32
    }

    /// The PC's GATT server is there from now on
    pub fn serve(&self) {
        self.stack.le_serve(true);
    }

    /// Nothing over the stack is wanted any more
    pub fn end(&self) {
        self.stack.le_serve(false);
    }

    // ---- GATT ----

    /// [`Input::Gatt`] with this id tells the end
    pub fn gatt(&self, con: u16, id: u32, operation: Operation) {
        let inputs = self.inputs.clone();
        self.stack.le_gatt_then(con, operation, move |result| {
            let _ = inputs.send(Input::Gatt { con, id, result });
        });
    }

    pub fn send_att(&self, con: u16, pdu: Vec<u8>) {
        self.stack.le_send_att(con, pdu);
    }

    // ---- credit based channels ----

    /// [`bt_stack::LeChannelEvent`] tells of it by `key`
    pub fn open_channel(&self, key: u16, con: u16, psm: u16) {
        self.stack.le_open_channel(key, con, psm);
    }

    pub fn send_on(&self, key: u16, sdu: Vec<u8>) {
        self.stack.le_send_on(key, sdu);
    }

    pub fn close_channel(&self, key: u16) {
        self.stack.le_close_channel(key);
    }

    // ---- streams ----

    pub fn cig_create(&self, params: &CigParams) {
        let params = params.clone();
        self.stack.iso(move |_, iso| iso.create_group(params));
    }

    pub fn cig_remove(&self, cig_id: u8) {
        self.stack.iso(move |_, iso| iso.remove_group(cig_id));
    }

    pub fn cis_create(&self, cis: &[u16], acl: &[u16]) {
        let streams = cis.iter().copied().zip(acl.iter().copied()).collect();
        self.stack.iso(move |now, iso| iso.create_streams(now, streams));
    }

    pub fn disconnect_cis(&self, handle: u16) {
        self.stack.iso(move |now, iso| iso.disconnect(now, handle));
    }

    /// False: Bluetooth has stopped
    pub fn iso_send(&self, handle: u16, sequence: u16, sdu: &[u8]) -> bool {
        self.pacing.borrow_mut().sent(handle);
        self.stack.send_sdu(handle, sequence, sdu.to_vec())
    }

    pub fn iso_timer(&self, ms: Option<u32>) {
        let due = ms.map(|ms| Instant::now() + Duration::from_millis(ms.into()));
        self.iso_due.set(due);
        if let (Some(due), Some(ticker)) = (due, &self.ticker) {
            let _ = ticker.send(due);
        }
    }

    pub fn iso_due(&self) -> Option<Instant> {
        self.iso_due.get()
    }

    /// Whether the sender is to be called now, once
    pub fn take_iso_due(&self) -> bool {
        let is = self.iso_due.get().is_some_and(|d| d <= Instant::now());
        if is {
            self.iso_due.set(None);
        }
        is
    }

    pub fn read_iso_link_quality(&self, handle: u16) {
        self.stack.iso(move |_, iso| iso.read_link_quality(handle));
    }

    /// [`bt_stack::IsoEvent::RemoteCompany`] tells it
    pub fn read_remote_company(&self, acl: u16) {
        self.stack.iso(move |_, iso| iso.read_remote_version(acl));
    }

    /// [`bt_stack::IsoEvent::Rssi`] tells it
    pub fn read_rssi(&self, acl: u16) {
        self.stack.iso(move |_, iso| iso.read_rssi(acl));
    }

    pub fn supports_iso_tx_sync(&self) -> bool {
        self.stack.controller().commands.iso_tx_sync()
    }

    pub fn read_iso_tx_sync(&self, handle: u16) {
        self.stack.iso(move |_, iso| iso.read_tx_sync(handle));
    }

    // ---- the sink tool ----

    /// Lets one device connect to this side, as an LE device and nothing
    /// else
    pub fn sink_advertise(&self, set: u8, interval: (u16, u16), data: Vec<u8>) {
        let own = self.stack.controller().addr.map_or([0; 6], |a| a.0);
        let addr = BdAddr(sink_address(own));
        self.stack.set_le_only(true);
        self.stack.le_accept(Connectable { set, addr, interval, data });
    }

    pub fn sink_advertise_stop(&self, set: u8) {
        self.stack.le_stop_accept(set);
        self.stack.set_le_only(false);
    }

    /// Does not wait for it
    pub fn disconnect(&self, con: u16) {
        self.stack.le_disconnect(con, Duration::ZERO);
    }

    pub fn cis_accept(&self, request: CisRequest) {
        self.stack.iso(move |now, iso| iso.accept(now, request));
    }

    pub fn cis_reject(&self, handle: u16) {
        self.stack.iso(move |_, iso| iso.reject(handle));
    }

    // ---- broadcasts ----

    pub fn set_bis_depth(&self, depth: u8) {
        self.pacing.borrow_mut().set_depth(depth);
    }

    pub fn ask_bis_room(&self, big: u8) {
        self.pacing.borrow_mut().ask(big);
    }

    pub fn pacing(&self) -> std::cell::RefMut<'_, Pacing> {
        self.pacing.borrow_mut()
    }

    pub fn broadcast_advertise(
        &self,
        group: &BroadcastGroup,
        (interval, periodic_interval): ((u16, u16), (u16, u16)),
        data: Vec<u8>,
        periodic_data: Vec<u8>,
    ) {
        let public = self.stack.controller().addr.map_or([0; 6], |a| a.0);
        let (addr, random) = group.advertiser_address(public);
        let a = Advertising {
            set: group.big_handle,
            sid: group.sid,
            addr: random.then_some(BdAddr(addr)),
            interval,
            periodic_interval,
            data,
            periodic_data,
        };
        self.stack.iso(move |_, iso| iso.advertise(a));
    }

    pub fn broadcast_set_pa_data(&self, set: u8, data: Vec<u8>) {
        self.stack.iso(move |_, iso| iso.set_periodic_data(set, &data));
    }

    pub fn broadcast_advertise_stop(&self, set: u8) {
        self.stack.iso(move |_, iso| iso.stop_advertising(set));
    }

    pub fn big_create(&self, params: &BigParams) {
        let params = params.clone();
        self.stack.iso(move |_, iso| iso.create_broadcast(params));
    }

    pub fn big_terminate(&self, big: u8) {
        self.stack.iso(move |_, iso| iso.end_broadcast(big));
    }

    /// The long-term key of a bond, most significant byte first; None: no
    /// bond
    pub fn ltk(&self, identity: &LeAddr) -> Option<[u8; 16]> {
        self.bonds.key_for(identity).map(|b| b.ltk)
    }
}
