//! The state of the LE Audio thread: the devices with what PACS and ASCS say
//! of them, the GATT client and server, the stream or broadcast, the
//! profile modules and their timers. It is bt-host's LE core without the
//! scan, the links and the pairing, which `le.rs` has here.
//!
//! [`LeCtx`] is what module hooks and GATT / timer callbacks get: the core
//! and [`Io`] for one call. Every entry point runs through [`LeCore::run`],
//! which afterwards starts the queued GATT operations, runs the callbacks of
//! finished ones and sends what the GATT server has to tell.

use std::any::Any;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bt_api::LeAddr;
use bt_api::asha::UUID_SERVICE_ASHA;
use bt_stack::{CigParams, IsoEvent, LeEvent};
use bt_store::le_gatt_cache as gatt_cache;
use bt_store::saver::Saver;
use le_audio::defs::UUID_SERVICE_ASCS;
use le_audio::pacs_ascs::{Ase, PacRecord};
use le_audio::plan::{IsoLimits, PlanDevice, StreamPlan, plan_stream};
use le_audio::presets::PresetTable;
use le_audio::sdu_queue::SduQueue;
use media_queue::LinkStats;

use super::bap::{self, Unicast, UnicastEnv, UnicastTimer};
use super::broadcast::Broadcast;
use super::gatt_client::{GattChar, GattClient, GattService, PROPERTY_INDICATE};
use super::io::Io;
use super::iso_recv::{IsoRx, LeRxStats, RxSdu};
use super::iso_send::{IsoSender, Told};
use super::module::{LeGroupHooks, LeModule, LeModuleSetup};
use super::modules::asha::AshaModule;
use super::modules::bap_sink::{self, SinkLink};
use super::modules::tmap_gmap::TmapGmapModule;
use super::server::{self, Access, AttRead, AttWrite, GattServer, error};
use super::{Input, LeDeviceId, LeDeviceInfo, LeStreamRequest, LeStreamStats, LeStreamStatus, LinkEvent};

/// The handle of no link
pub const CON_HANDLE_INVALID: u16 = 0xFFFF;

/// A device whose link is or was up. The modules read it and keep their
/// own state keyed by `id`.
#[derive(Debug, Clone)]
pub struct LeDevice {
    pub id: LeDeviceId,
    /// Its identity once known, else the address it was connected with
    pub addr: LeAddr,
    /// `addr` is the identity
    pub identity_known: bool,
    /// Address of the current / last link (maybe an RPA)
    pub peer_addr: LeAddr,
    pub name: String,
    /// Connected bare (`LeCentral::le_connect_bare`): the modules leave it
    /// alone, no PACS / ASCS are read
    pub bare: bool,

    // ---- link ----
    /// ACL handle, CON_HANDLE_INVALID when down
    pub acl: u16,
    /// GATT cache + PACS + ASCS read
    pub gatt_ready: bool,
    /// `services` came from the kept list without a Database Hash check
    /// (gatt_cache): dropped from it when the setup fails
    pub services_kept: bool,
    /// The setup is done
    pub ready: bool,
    /// Why it went down / failed (HCI / ATT / SM)
    pub last_error: u8,
    /// The remote controller's company (Read Remote Version on this link);
    /// None until it answers, or if it never does
    pub remote_company: Option<u16>,

    // ---- GATT cache (filled once per connection) ----
    pub services: Vec<GattService>,

    // ---- PACS (sink direction: we are the audio source) ----
    pub sink_pacs: Vec<PacRecord>,
    pub sink_locations: u32,
    /// Source direction (the headset microphone)
    pub source_pacs: Vec<PacRecord>,
    pub source_locations: u32,
    pub available_sink_contexts: u16,
    pub available_source_contexts: u16,
    pub supported_sink_contexts: u16,
    pub supported_source_contexts: u16,
    pub has_pacs: bool,
    pub has_ascs: bool,

    // ---- ASCS ----
    pub ases: Vec<Ase>,
    pub ase_cp_handle: u16,
}

impl LeDevice {
    pub(crate) fn new(id: LeDeviceId, addr: LeAddr) -> LeDevice {
        LeDevice {
            id,
            addr,
            identity_known: false,
            peer_addr: addr,
            name: String::new(),
            bare: false,
            acl: CON_HANDLE_INVALID,
            gatt_ready: false,
            services_kept: false,
            ready: false,
            last_error: 0,
            remote_company: None,
            services: Vec::new(),
            sink_pacs: Vec::new(),
            sink_locations: 0,
            source_pacs: Vec::new(),
            source_locations: 0,
            available_sink_contexts: 0,
            available_source_contexts: 0,
            supported_sink_contexts: 0,
            supported_source_contexts: 0,
            has_pacs: false,
            has_ascs: false,
            ases: Vec::new(),
            ase_cp_handle: 0,
        }
    }

    pub fn connected(&self) -> bool {
        self.acl != CON_HANDLE_INVALID
    }

    /// The first service with this UUID (primary or secondary)
    pub fn find_service(&self, uuid16: u16) -> Option<&GattService> {
        self.services.iter().find(|s| s.uuid16 == uuid16)
    }

    /// All characteristics with this UUID in all services with
    /// `service_uuid16` (0 = any service)
    pub fn find_chars(&self, service_uuid16: u16, char_uuid16: u16) -> Vec<&GattChar> {
        self.services
            .iter()
            .filter(|s| service_uuid16 == 0 || s.uuid16 == service_uuid16)
            .flat_map(|s| s.chars.iter().filter(|c| c.uuid16 == char_uuid16))
            .collect()
    }

    pub fn find_char(&self, service_uuid16: u16, char_uuid16: u16) -> Option<&GattChar> {
        self.find_chars(service_uuid16, char_uuid16).into_iter().next()
    }

    pub fn ase(&self, ase_id: u8) -> Option<&Ase> {
        self.ases.iter().find(|a| a.id == ase_id)
    }

    #[cfg(test)]
    pub fn ase_mut(&mut self, ase_id: u8) -> Option<&mut Ase> {
        self.ases.iter_mut().find(|a| a.id == ase_id)
    }

    pub fn sink_ase_count(&self) -> usize {
        self.ases.iter().filter(|a| a.sink).count()
    }

    pub fn source_ase_count(&self) -> usize {
        self.ases.iter().filter(|a| !a.sink).count()
    }
}

/// A timer of [`LeCtx::run_after`]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LeTimerId(pub u32);

/// A timer / posted callback
pub type LeCallback = Box<dyn FnOnce(&mut LeCtx<'_>)>;

/// Completion of a `StackHost::le_call` operation: true = success
pub type LeDone = Box<dyn FnOnce(bool) + Send>;

/// What the worker API reads without a round trip to the LE Audio thread
#[derive(Default)]
pub(crate) struct LeShared {
    /// LE Read Buffer Size v2: ISO_Data_Packet_Length, Total_Num_ISO_Data_Packets
    pub iso_len: AtomicU32,
    pub iso_count: AtomicU32,
    /// "Low latency (GMAP)"
    pub low_latency: AtomicBool,
    /// Set once when a device or CIS of the running stream was lost
    pub stream_lost: AtomicBool,
    /// The last stream start failed with the sinks apart from the
    /// microphone (LeStreamRequest::duplex_sinks)
    pub duplex_failed: AtomicBool,
    /// The last stream start failed with the vendor Game Mode duplex
    /// (StreamPlan::is_vendor_duplex)
    pub vendor_duplex_failed: AtomicBool,
    /// The last stream start failed with a device's channels over two CIS
    /// while one CIS would do (LeStreamRequest::one_cis_per_device)
    pub split_failed: AtomicBool,
    /// The last stream start failed with a 7.5 ms preset put first for
    /// LC3 LL (LeStreamRequest::short_frames_first)
    pub short_frames_failed: AtomicBool,
    /// Members of the stream's coordinated sets that were not found or
    /// went down: the stream plays on the others (CSIP prepare_group)
    pub set_members_missing: AtomicU32,
    /// How long CSIP prepare_group looks for the members of a set not
    /// connected (None: its own time; zero: not at all)
    pub set_member_wait: Mutex<Option<std::time::Duration>>,
    /// The presets the last planned group's PAC records allow: sinks',
    /// microphone's ([`le_audio::plan::supported_presets`])
    pub supported_presets: Mutex<(Vec<String>, Vec<String>)>,
    /// Devices of the running stream that lost their link or CIS while
    /// the others play on
    pub stream_dropped: Mutex<Vec<LeDeviceId>>,
    /// Counters of the running (or last) stream, published by the sender
    pub stats: Arc<Mutex<LeStreamStats>>,
    /// The modules' worker / any-thread parts (registry order)
    pub hooks: Mutex<Vec<Arc<dyn LeGroupHooks>>>,
}

impl LeShared {
    pub fn iso_buffers(&self) -> (u16, u8) {
        (self.iso_len.load(Ordering::Acquire) as u16, self.iso_count.load(Ordering::Acquire) as u8)
    }

    pub fn hooks(&self) -> Vec<Arc<dyn LeGroupHooks>> {
        self.hooks.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

struct Timer {
    id: u32,
    /// [`Io::time_ms`]
    due: u32,
    cb: LeCallback,
}

/// The setup of a device was cut short
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stopped {
    /// The link went down (HCI reason)
    Down(u8),
    /// It failed on a link that is up
    Why {
        why: String,
        /// See [`LeCtx::setup_stage`]
        stage: Option<String>,
    },
}

/// A secured link, handed over to be set up
pub(crate) struct Attach {
    pub id: LeDeviceId,
    pub con: u16,
    pub addr: LeAddr,
    pub peer: LeAddr,
    pub identity_known: bool,
    pub name: String,
    /// Only its services are listed
    pub bare: bool,
    pub done: SetupDone,
}

/// Told the services of the device, or why there are none
type SetupDone = Sender<Result<Vec<GattService>, Stopped>>;

/// The state of the LE Audio thread
pub struct LeCore {
    pub(crate) shared: Arc<LeShared>,
    media_keys: Arc<AtomicBool>,
    link_stats: Arc<LinkStats>,
    /// Reads the signal next
    signal_timer: Option<LeTimerId>,
    initialized: bool,
    /// The modules in registry order (None while one of its hooks runs)
    modules: Vec<Option<Box<dyn LeModule>>>,
    devices: Vec<LeDevice>,
    /// Setups under way
    setups: Vec<(LeDeviceId, SetupDone)>,
    /// Links that are encrypted
    encrypted: HashSet<u16>,
    pub(crate) gatt: GattClient,
    server: GattServer,
    /// Of the server's attributes
    database_hash: [u8; 16],
    presets: PresetTable,
    /// None while one of its calls runs, and after the end
    unicast: Option<Unicast>,
    unicast_timers: [Option<LeTimerId>; UnicastTimer::ALL],
    /// ISO_Interval of the streams that come up, by handle
    intervals: HashMap<u16, u16>,
    pub(crate) iso: IsoSender,
    pub(crate) queue: Option<SharedSduQueue>,
    pub(crate) status: Option<LeStreamStatus>,
    /// The broadcast (Auracast source) while it runs or stops
    pub(crate) broadcast: Option<Broadcast>,
    timers: Vec<Timer>,
    next_timer: u32,
    /// `<bond_dir>\le_gatt_cache.txt` (bt_store::le_gatt_cache); None: no
    /// bond folder, every connection discovers
    gatt_cache_file: Option<PathBuf>,
    /// Writes it
    saver: Option<Arc<Saver>>,
    /// Sink PAC records per characteristic (con, value handle): a device may
    /// have several
    pub(crate) sink_pacs_by_char: BTreeMap<(u16, u16), Vec<PacRecord>>,
    /// Source PAC records per characteristic, as `sink_pacs_by_char`
    pub(crate) source_pacs_by_char: BTreeMap<(u16, u16), Vec<PacRecord>>,
    /// The microphone: the ring's producer from le_start_stream until the
    /// stream receives, then the receiver
    pub(crate) rx_producer: Option<rtrb::Producer<RxSdu>>,
    pub(crate) rx_stats: Arc<LeRxStats>,
    pub(crate) rx: Option<IsoRx>,
    /// While the PC is an LE Audio speaker
    pub(crate) sink: Option<SinkLink>,
}

/// The core for one hook or callback (LE Audio thread)
pub struct LeCtx<'a> {
    pub(crate) io: &'a Io,
    pub(crate) core: &'a mut LeCore,
}

impl<'a> LeCtx<'a> {
    pub fn time_ms(&self) -> u32 {
        self.io.time_ms()
    }

    pub fn device(&self, id: LeDeviceId) -> Option<&LeDevice> {
        self.core.devices.iter().find(|d| d.id == id)
    }

    pub fn device_mut(&mut self, id: LeDeviceId) -> Option<&mut LeDevice> {
        self.core.devices.iter_mut().find(|d| d.id == id)
    }

    /// The device with this ACL handle (connected)
    pub fn device_by_handle(&self, acl: u16) -> Option<&LeDevice> {
        if acl == CON_HANDLE_INVALID {
            return None;
        }
        self.core.devices.iter().find(|d| d.acl == acl)
    }

    /// All devices the core knows (connected or not)
    pub fn device_ids(&self) -> Vec<LeDeviceId> {
        self.core.devices.iter().map(|d| d.id).collect()
    }

    /// The GATT client queue
    pub fn gatt(&mut self) -> &mut GattClient {
        &mut self.core.gatt
    }

    /// The values of these characteristics on the link `con` stay out of
    /// HCI captures: a key
    pub fn hide_values(&self, con: u16, handles: impl IntoIterator<Item = u16>) {
        self.io.capture.hide_att_values(con, handles);
    }

    /// The PC's GATT server at run time (notify / indicate / CCC state)
    pub fn gatt_server(&mut self) -> &mut GattServer {
        &mut self.core.server
    }

    /// The stream presets of this session (v1 add_stream_preset /
    /// find_stream_preset)
    pub fn presets(&self) -> &PresetTable {
        &self.core.presets
    }

    /// ISO buffers of the controller (LE Read Buffer Size v2):
    /// (ISO_Data_Packet_Length, Total_Num_ISO_Data_Packets), (0, 0) without
    /// ISO support
    pub fn iso_buffers(&self) -> (u16, u8) {
        self.core.shared.iso_buffers()
    }

    /// The running stream, None when idle
    pub fn stream_status(&self) -> Option<LeStreamStatus> {
        self.core.status.clone()
    }

    /// The address of the device on `con`, one the PC connected to or the
    /// sink tool's source: its identity, if it is bonded
    fn addr_on(&self, con: u16) -> Option<LeAddr> {
        let source = || Some(self.core.sink.as_ref()?.source.as_ref()?).filter(|s| s.con == con).map(|s| s.addr);
        self.device_by_handle(con).map(|d| d.addr).or_else(source)
    }

    /// The device on `con` when it is a receiver of the broadcast whose
    /// media commands are ignored ([`bt_api::on_air::receiver_silenced`]): its
    /// address, or the identity its address resolves to
    pub(crate) fn silenced_peer(&self, con: u16) -> Option<[u8; 6]> {
        let addr = self.addr_on(con)?.addr;
        let identity = self.resolved_identity(&addr).map(|a| a.addr);
        [Some(addr), identity].into_iter().flatten().find(bt_api::on_air::receiver_silenced)
    }

    /// The device on `con`: the identity its address resolves to, else
    /// its address
    pub(crate) fn peer_identity(&self, con: u16) -> Option<[u8; 6]> {
        let addr = self.addr_on(con)?.addr;
        Some(self.resolved_identity(&addr).map_or(addr, |a| a.addr))
    }

    /// The "media keys" setting (MCP refuses commands while it is off, as
    /// AVRCP buttons are ignored then)
    pub fn media_keys(&self) -> bool {
        self.core.media_keys.load(Ordering::Acquire)
    }

    /// Another module (or this one, from a GATT / timer callback); None
    /// while its own hook runs or when it is not registered
    pub fn module_mut<T: LeModule>(&mut self) -> Option<&mut T> {
        self.core.modules.iter_mut().flatten().find_map(|m| {
            let any: &mut dyn Any = m.as_mut();
            any.downcast_mut::<T>()
        })
    }

    /// Runs `f` after `ms`; dropped when the session ends
    pub fn run_after(&mut self, ms: u32, f: LeCallback) -> LeTimerId {
        let id = self.core.next_timer;
        self.core.next_timer = self.core.next_timer.wrapping_add(1);
        let due = self.io.time_ms().wrapping_add(ms);
        self.core.timers.push(Timer { id, due, cb: f });
        LeTimerId(id)
    }

    pub fn cancel_timer(&mut self, timer: LeTimerId) {
        self.core.timers.retain(|t| t.id != timer.0);
    }

    // ======================================================================
    // Crate-internal helpers
    // ======================================================================

    /// The device if it is still on the link `con` (for callbacks)
    pub(crate) fn device_on(&self, id: LeDeviceId, con: u16) -> Option<&LeDevice> {
        self.device(id).filter(|d| d.acl == con && con != CON_HANDLE_INVALID)
    }

    pub(crate) fn device_on_mut(&mut self, id: LeDeviceId, con: u16) -> Option<&mut LeDevice> {
        self.device_mut(id).filter(|d| d.acl == con && con != CON_HANDLE_INVALID)
    }

    /// Calls `f` on every module in registry order (each taken out of the
    /// registry while its hook runs)
    pub(crate) fn each_module(&mut self, mut f: impl FnMut(&mut dyn LeModule, &mut LeCtx<'_>)) {
        for i in 0..self.core.modules.len() {
            let Some(mut m) = self.core.modules[i].take() else { continue };
            f(m.as_mut(), self);
            self.core.modules[i] = Some(m);
        }
    }

    /// [`LeCtx::each_module`] for a device's hooks, which one connected bare
    /// has none of
    pub(crate) fn each_module_for(&mut self, dev: LeDeviceId, f: impl FnMut(&mut dyn LeModule, &mut LeCtx<'_>)) {
        if self.device(dev).is_some_and(|d| !d.bare) {
            self.each_module(f);
        }
    }

    fn with_module<R>(&mut self, i: usize, f: impl FnOnce(&mut dyn LeModule, &mut LeCtx<'_>) -> R) -> Option<R> {
        let mut m = self.core.modules.get_mut(i)?.take()?;
        let r = f(m.as_mut(), self);
        self.core.modules[i] = Some(m);
        Some(r)
    }

    /// Calls `f` with the unicast state machine (taken out of the core while
    /// it runs; nothing happens when it is busy already or gone)
    pub(crate) fn with_unicast(&mut self, f: impl FnOnce(&mut Unicast, &mut LeCtx<'_>)) {
        let Some(mut u) = self.core.unicast.take() else { return };
        f(&mut u, self);
        if self.core.unicast.is_none() && self.core.initialized {
            self.core.unicast = Some(u);
        }
    }

    /// After an entry point: starts queued GATT operations, runs finished
    /// callbacks (which may queue more), sends what the server tells
    fn settle(&mut self) {
        loop {
            for (con, id, operation) in self.core.gatt.take_starts() {
                self.io.gatt(con, id, operation);
            }
            for (con, pdu) in self.core.server.take_outbox(self.io.time_ms()) {
                self.io.send_att(con, pdu);
            }
            let ready = self.core.gatt.take_ready();
            if ready.is_empty() {
                break;
            }
            for c in ready {
                c.run(self);
            }
        }
        for con in self.core.server.take_changed() {
            self.keep_client_configs(con);
        }
    }

    /// What a bonded device subscribed to is there again on its next link
    pub(crate) fn keep_client_configs(&self, con: u16) {
        if let Some(addr) = self.addr_on(con) {
            self.io.bonds.store_client_configs(&addr, &self.core.database_hash, &self.core.server.configs(con));
        }
    }

    pub(crate) fn restore_client_configs(&mut self, con: u16, addr: &LeAddr) {
        // What it subscribed to on this link already
        let written = !self.core.server.configs(con).is_empty();
        self.take_client_configs(con, addr);
        if written {
            self.io.bonds.store_client_configs(addr, &self.core.database_hash, &self.core.server.configs(con));
        }
    }

    fn take_client_configs(&mut self, con: u16, addr: &LeAddr) {
        let Some((hash, configs)) = self.io.bonds.client_configs(addr) else { return };
        if hash == self.core.database_hash {
            self.core.server.restore(con, &configs, false);
            return;
        }
        // The device knows an older database
        let (kept, tell) = self.core.server.after_change(&configs);
        self.core.server.restore(con, &kept, tell);
        self.io.bonds.store_client_configs(addr, &self.core.database_hash, &kept);
    }

    pub(crate) fn is_encrypted(&self, con: u16) -> bool {
        self.core.encrypted.contains(&con)
    }

    pub(crate) fn resolved_identity(&self, addr: &[u8; 6]) -> Option<LeAddr> {
        self.io.bonds.resolve(&LeAddr { addr: *addr, addr_type: LeAddr::RANDOM })
    }

    // ======================================================================
    // Setting up a device
    // ======================================================================

    /// A link that is secured (or not to be): lists the services, then the
    /// modules get the device
    pub(crate) fn attach(&mut self, a: Attach) {
        let id = a.id;
        if self.device(id).is_none() {
            self.core.devices.push(LeDevice::new(id, a.addr));
        }
        let Some(d) = self.device_mut(id) else { return };
        d.addr = a.addr;
        d.peer_addr = a.peer;
        d.identity_known = a.identity_known;
        if !a.name.is_empty() {
            d.name = a.name;
        }
        d.bare = a.bare;
        d.acl = a.con;
        d.gatt_ready = false;
        d.ready = false;
        d.services_kept = false;
        d.last_error = 0;
        d.services.clear();
        self.core.setups.retain(|s| s.0 != id);
        self.core.setups.push((id, a.done));
        self.core.gatt.attach(a.con);
        self.io.read_remote_company(a.con);
        self.restore_client_configs(a.con, &a.addr);
        self.each_module_for(id, |m, ctx| m.on_connected(ctx, id));
        self.each_module_for(id, |m, ctx| m.on_encrypted(ctx, id));
        self.find_services(id);
    }

    /// Where the setup of a device is, for the log when it is given up
    pub(crate) fn setup_stage(&self, id: LeDeviceId) -> Option<String> {
        let d = self.device(id).filter(|d| d.connected() && !d.ready)?;
        let step = if d.services.is_empty() {
            "the GATT services (Database Hash or discovery)"
        } else if !d.gatt_ready {
            "the audio services (PACS, ASCS)"
        } else {
            "the profiles"
        };
        Some(match self.core.gatt.waiting_for(d.acl) {
            Some(g) => format!("{step}; GATT {g}"),
            None => format!("{step}; no GATT request queued"),
        })
    }

    fn fail_setup(&mut self, id: LeDeviceId, why: String) {
        if self.device(id).is_some_and(|d| d.services_kept && !d.ready) {
            self.forget_kept_services(id, "the setup with them failed");
        }
        let stage = self.setup_stage(id);
        self.end_setup(id, Err(Stopped::Why { why, stage }));
    }

    fn end_setup(&mut self, id: LeDeviceId, result: Result<(), Stopped>) {
        let Some(i) = self.core.setups.iter().position(|s| s.0 == id) else { return };
        let (_, done) = self.core.setups.swap_remove(i);
        let services = self.device(id).map(|d| d.services.clone()).unwrap_or_default();
        let _ = done.send(result.map(|()| services));
    }

    fn find_services(&mut self, id: LeDeviceId) {
        let Some(con) = self.device(id).map(|d| d.acl) else { return };
        // Kept services, when the device's Database Hash says they are
        // still its services (bt_store::le_gatt_cache)
        let cache_file = self.core.gatt_cache_file.clone();
        // Service Changed alone tells a bonded device of changes made
        // while it was away; one filed under its public address only (SM
        // learned no identity) is bonded when SM has keys for that address
        // (issue #86: EarFun earbuds with keys from Windows were discovered
        // again on every connection, 3.5 s), else its kept services count
        // only with a Database Hash to check them against
        let bonded = self.device(id).is_some_and(|d| d.identity_known || self.io.bonds.key_for(&d.addr).is_some());
        let cached = cache_file.clone().zip(d_identity(self, id)).and_then(|(file, (addr, kind))| {
            let db = gatt_cache::load(&file, &addr)?;
            (db.address_type == kind
                && (db.hash.is_some() || (bonded && gatt_cache::service_changed(&db.services).is_some())))
            .then_some((file, db))
        });
        let hash_handle = cached.as_ref().and_then(|(_, db)| gatt_cache::hash_handle(&db.services));
        match (cached, hash_handle) {
            // No usable Database Hash, but Service Changed tells of changes
            (Some((_, db)), _) if db.hash.is_none() => {
                tracing::info!(
                    "LE Audio: device {}: kept services used (Service Changed, no Database Hash), discovery skipped",
                    id
                );
                if let Some(d) = self.device_on_mut(id, con) {
                    d.services_kept = true;
                }
                // Not stored again: kept as they are until a discovery
                self.services_known(id, con, db.services, None);
            }
            (Some((file, db)), Some(handle)) => {
                tracing::debug!("LE Audio: device {} has kept services, reading its Database Hash", id.0);
                self.core.gatt.read(
                    con,
                    handle,
                    Box::new(move |ctx, status, value| {
                        if ctx.device_on(id, con).is_none() {
                            return;
                        }
                        let same = status == 0 && db.hash.is_some_and(|h| value == h);
                        if same && !lacks_audio(&db.services) {
                            tracing::info!(
                                "LE Audio: device {}: services unchanged (Database Hash), discovery skipped",
                                id
                            );
                            ctx.services_known(id, con, db.services, None);
                        } else {
                            tracing::info!(
                                "LE Audio: device {}: Database Hash {} (0x{status:02x}), discovering the services",
                                id,
                                if status != 0 {
                                    "not read"
                                } else if same {
                                    "unchanged, but the kept services have no audio service"
                                } else {
                                    "changed"
                                }
                            );
                            ctx.discover(id, con, Some(file));
                        }
                    }),
                );
            }
            _ => {
                self.discover(id, con, cache_file);
            }
        }
    }

    /// Drops a device's kept services (the next connection discovers)
    fn forget_kept_services(&mut self, id: LeDeviceId, why: &str) {
        let (Some(file), Some((addr, _))) = (self.core.gatt_cache_file.clone(), d_identity(self, id)) else {
            return;
        };
        if gatt_cache::remove(&file, &addr, self.core.saver.as_ref()) {
            tracing::info!("LE Audio: device {id}: kept services dropped ({why})");
        }
    }

    /// Service Changed indications of the device: on every connection, so
    /// that a bonded device tells of a change on a later one too
    fn watch_service_changed(&mut self, id: LeDeviceId, con: u16, services: &[GattService]) {
        let Some(chr) = gatt_cache::service_changed(services).cloned() else { return };
        if chr.properties & PROPERTY_INDICATE == 0 {
            return;
        }
        self.core.gatt.listen(
            con,
            chr.value_handle,
            Box::new(move |ctx, value| {
                tracing::info!("LE Audio: device {}: Service Changed {value:02X?}", id.0);
                ctx.forget_kept_services(id, "Service Changed");
                // Set up with handles that may be gone: again, with a
                // discovery
                if ctx.device_on(id, con).is_some_and(|d| d.services_kept && !d.ready) {
                    ctx.fail_setup(id, "its services changed, connect again".into());
                }
            }),
        );
        self.core.gatt.subscribe(con, &chr, true, None);
    }

    /// GATT discovery, then the services kept (`file`) and the setup goes on
    fn discover(&mut self, id: LeDeviceId, con: u16, file: Option<PathBuf>) {
        self.core.gatt.discover_all(
            con,
            Box::new(move |ctx, status, services| {
                if ctx.device_on(id, con).is_none() {
                    return;
                }
                if status != 0 {
                    ctx.fail_setup(id, format!("GATT discovery failed (0x{status:02x})"));
                    return;
                }
                for s in &services {
                    tracing::debug!(
                        "LE Audio: service 0x{:04X} {} 0x{:04X}-0x{:04X}{}: {}",
                        s.uuid16,
                        if s.primary { "primary" } else { "secondary" },
                        s.start_handle,
                        s.end_handle,
                        if s.included_by != 0 {
                            format!(" (included by 0x{:04X})", s.included_by)
                        } else {
                            String::new()
                        },
                        s.chars
                            .iter()
                            .map(|c| format!("0x{:04X}@0x{:04X}", c.uuid16, c.value_handle))
                            .collect::<Vec<_>>()
                            .join(" ")
                    );
                }
                ctx.services_known(id, con, services, file);
            }),
        );
    }

    /// The device's services known (discovered, or kept and unchanged):
    /// kept for later connections when `file` is set, at once (issue #86:
    /// a link lost or a stack stopped before the Database Hash came back
    /// lost the list), and again with its Database Hash once that is read,
    /// if it has one; then PACS / ASCS and the modules
    fn services_known(&mut self, id: LeDeviceId, con: u16, services: Vec<GattService>, file: Option<PathBuf>) {
        if let (Some(file), Some((address, address_type))) = (file, d_identity(self, id)) {
            let db = gatt_cache::CachedDb { address, address_type, hash: None, services: services.clone() };
            let kept_without = if gatt_cache::service_changed(&services).is_some() {
                "kept, Service Changed tells of changes"
            } else {
                "discovered on every connection"
            };
            if !gatt_cache::store(&file, db.clone(), self.core.saver.as_ref()) && !services.iter().any(|s| s.primary) {
                tracing::info!("LE Audio: device {}: discovery found no service, the kept ones stay", id.0);
            }
            match gatt_cache::hash_handle(&services) {
                Some(handle) => self.core.gatt.read(
                    con,
                    handle,
                    Box::new(move |ctx, status, value| {
                        let hash = <[u8; 16]>::try_from(value).ok().filter(|_| status == 0);
                        match hash {
                            Some(_) => {
                                tracing::info!("LE Audio: device {}: services kept with their Database Hash", id);
                                let db = gatt_cache::CachedDb { hash, ..db };
                                gatt_cache::store(&file, db, ctx.core.saver.as_ref());
                            }
                            None => tracing::info!(
                                "LE Audio: device {}: no usable Database Hash (0x{status:02x}, {} bytes): {kept_without}",
                                id,
                                value.len()
                            ),
                        }
                    }),
                ),
                None => {
                    tracing::info!("LE Audio: device {}: no Database Hash: {kept_without}", id);
                }
            }
        }
        self.watch_service_changed(id, con, &services);
        let Some(d) = self.device_on_mut(id, con) else { return };
        d.services = services;
        let chars: usize = d.services.iter().map(|s| s.chars.len()).sum();
        tracing::info!(
            "LE Audio: {}: {} services, {chars} characteristics ({})",
            d.addr,
            d.services.len(),
            service_list(&d.services)
        );
        if d.bare {
            d.gatt_ready = true;
            d.ready = true;
            self.end_setup(id, Ok(()));
            return;
        }
        bap::read_device(
            self,
            id,
            Box::new(move |ctx, _| {
                let Some(d) = ctx.device_on_mut(id, con) else { return };
                tracing::debug!(
                    "LE Audio: device {} GATT ready: pacs {}, ascs {}, {} sink PAC(s), {} ASE(s), locations 0x{:08X}",
                    id.0,
                    d.has_pacs,
                    d.has_ascs,
                    d.sink_pacs.len(),
                    d.ases.len(),
                    d.sink_locations
                );
                d.gatt_ready = true;
                ctx.each_module_for(id, |m, ctx| m.on_gatt_ready(ctx, id));
                let Some(d) = ctx.device_on_mut(id, con) else { return };
                d.ready = true;
                ctx.end_setup(id, Ok(()));
            }),
        );
    }

    /// The link `con` is down (HCI reason)
    pub(crate) fn on_disconnected(&mut self, con: u16, reason: u8) {
        self.core.encrypted.remove(&con);
        self.core.server.on_disconnected(con);
        if let Some(id) = self.device_by_handle(con).map(|d| d.id) {
            self.core.gatt.detach(con);
            self.core.sink_pacs_by_char.retain(|(c, _), _| *c != con);
            self.core.source_pacs_by_char.retain(|(c, _), _| *c != con);
            if let Some(d) = self.device_mut(id) {
                d.acl = CON_HANDLE_INVALID;
                d.gatt_ready = false;
                d.ready = false;
                d.last_error = reason;
                for a in d.ases.iter_mut() {
                    a.state = le_audio::defs::AseState::Unknown;
                }
            }
            self.each_module_for(id, |m, ctx| m.on_disconnected(ctx, id, reason));
            self.end_setup(id, Err(Stopped::Down(reason)));
        }
        bap_sink::on_disconnected(self, con);
        self.with_unicast(|u, env| u.on_link_lost(env, con));
    }

    /// The plan for these devices (connected and ready). One that went
    /// away since the group was put together (an earbud put back in its
    /// case) is left out while another one is ready: the stream plays on
    /// the others, as for a set member not found.
    pub(crate) fn plan_for(&self, ids: &[LeDeviceId], request: &LeStreamRequest) -> Result<StreamPlan, String> {
        let ready: Vec<LeDeviceId> =
            ids.iter().copied().filter(|&id| self.device(id).is_some_and(|d| d.ready)).collect();
        if ready.is_empty() {
            return Err("a device of the group is not connected".into());
        }
        if ready.len() < ids.len() {
            let gone = ids.len() - ready.len();
            tracing::warn!(
                "LE Audio: {gone} device(s) of the group went away before the stream: streaming without them"
            );
            self.core.shared.set_members_missing.fetch_add(gone as u32, Ordering::AcqRel);
        }
        let mut devs = Vec::new();
        for &id in &ready {
            let Some(d) = self.device(id) else { continue };
            devs.push(PlanDevice {
                id: d.id.0,
                name: if d.name.is_empty() { d.addr.to_string() } else { d.name.clone() },
                acl: d.acl,
                sink_pacs: d.sink_pacs.clone(),
                sink_locations: d.sink_locations,
                available_sink_contexts: d.available_sink_contexts,
                source_pacs: d.source_pacs.clone(),
                source_locations: d.source_locations,
                available_source_contexts: d.available_source_contexts,
                ases: d.ases.clone(),
            });
        }
        let (packet_length, packet_count) = self.iso_buffers();
        // Game Mode (vendor codec, experimental) only while allowed (a build
        // with its encoder and the Developer setting on, or a replay), and
        // only by name: a device's own preset or --le-preset game_48; never
        // planned on its own
        let mut presets = self.presets().clone();
        if bt_api::tuning::game_mode() {
            for p in le_audio::presets::game_presets() {
                presets.add(p);
            }
            // Its microphone (developer test, game_codec.json)
            if let Some(octets) = bt_api::tuning::game_mic() {
                for p in le_audio::presets::game_mic_presets(octets) {
                    presets.add(p);
                }
            }
        }
        *self.core.shared.supported_presets.lock().unwrap_or_else(|e| e.into_inner()) =
            le_audio::plan::supported_presets(&devs, &presets);
        // Manual LC3 presets of the codec tester's "build any variant" panel:
        // the full QoS by hand, under reserved names a custom force references.
        // Added after the supported list, which is kept with the device and
        // offered in its LC3 choices.
        for c in bt_api::tuning::custom_presets() {
            presets.add(le_audio::presets::custom(
                &c.name,
                c.rate_hz,
                c.frame_us,
                c.octets,
                c.rtn,
                c.max_transport_latency_ms,
                c.presentation_delay_us,
            ));
        }
        let plan = plan_stream(&devs, request, &presets, IsoLimits { packet_length, packet_count });
        tracing::debug!(
            "LE Audio: plan for devices {:?} ({request:?}, ISO {packet_count} x {packet_length}): {plan:?}",
            ids.iter().map(|i| i.0).collect::<Vec<_>>()
        );
        plan
    }

    /// le_start_stream's BAP part: `done(true)` once audio may flow
    pub(crate) fn start_unicast(
        &mut self,
        plan: StreamPlan,
        queue: SharedSduQueue,
        rx: Option<(rtrb::Producer<RxSdu>, Arc<LeRxStats>)>,
        status: LeStreamStatus,
        why: Arc<Mutex<String>>,
        done: LeDone,
    ) {
        let set_why = |why: &Arc<Mutex<String>>, s: &str| *why.lock().unwrap_or_else(|e| e.into_inner()) = s.into();
        let Some(u) = self.core.unicast.as_ref() else {
            // The thread ends
            set_why(&why, "LE Audio stopped");
            done(false);
            return;
        };
        if self.core.broadcast.is_some() {
            set_why(&why, "a broadcast is running");
            done(false);
            return;
        }
        if u.busy() {
            tracing::debug!("LE Audio: stream start refused, unicast busy");
            set_why(&why, "a stream is still being stopped");
            done(false);
            return;
        }
        tracing::debug!("LE Audio: unicast start: {}", plan.describe());
        self.core.queue = Some(queue);
        self.core.status = Some(status);
        self.core.rx = None;
        match rx {
            Some((producer, stats)) => {
                self.core.rx_producer = Some(producer);
                self.core.rx_stats = stats;
            }
            None => self.core.rx_producer = None,
        }
        self.with_unicast(|u, env| {
            u.start(
                env,
                plan,
                Box::new(move |r| match r {
                    Ok(()) => done(true),
                    Err(e) => {
                        set_why(&why, &e);
                        done(false);
                    }
                }),
            )
        });
    }

    /// le_stop_stream's work: stop sending, Disable / Release, remove the
    /// CIG
    pub(crate) fn stop_unicast(&mut self, done: LeDone) {
        tracing::debug!("LE Audio: unicast stop (state machine present {})", self.core.unicast.is_some());
        self.core.iso.stop(self.io);
        self.core.rx = None;
        self.core.rx_producer = None;
        if self.core.unicast.is_none() {
            done(true);
            return;
        }
        self.with_unicast(|u, env| u.stop(env, Box::new(move || done(true))));
    }

    /// For `GattClient::le_devices`
    pub(crate) fn device_infos(&mut self) -> Vec<LeDeviceInfo> {
        let mut list: Vec<LeDeviceInfo> = self
            .core
            .devices
            .iter()
            .map(|d| LeDeviceInfo {
                id: d.id,
                addr: d.addr,
                name: d.name.clone(),
                connected: d.connected(),
                ready: d.ready,
                last_error: d.last_error,
                sink_locations: d.sink_locations,
                sink_ases: d.sink_ase_count(),
                has_ascs: d.has_ascs,
                pacs: describe_pacs(&d.sink_pacs),
                source_locations: d.source_locations,
                source_ases: d.source_ase_count(),
                source_pacs: describe_pacs(&d.source_pacs),
                roles: String::new(),
            })
            .collect();
        if let Some(m) = self.module_mut::<TmapGmapModule>() {
            for d in &mut list {
                d.roles = m.info(d.id).map(|i| i.summary()).unwrap_or_default();
            }
        }
        list
    }

    // ======================================================================
    // GATT server
    // ======================================================================

    /// A device asks the PC's GATT server
    pub(crate) fn on_asked(&mut self, con: u16, pdu: &[u8]) {
        const CONFIRMATION: u8 = 0x1E;
        if pdu.first() == Some(&CONFIRMATION) {
            self.core.server.on_confirmed(con);
            return;
        }
        let (db, mtu) = (self.core.server.database(), self.core.server.mtu(con));
        let encrypted = self.core.encrypted.contains(&con);
        if let Some(reply) = server::answer(&db, pdu, mtu, encrypted, &mut Values { ctx: self, con }) {
            self.io.send_att(con, reply);
        }
    }

    fn att_read(&mut self, con: u16, handle: u16, offset: u16) -> Result<Vec<u8>, u8> {
        if let Some(v) = self.core.server.read_own(con, handle) {
            return Ok(v);
        }
        let Some(owner) = self.core.server.database().owner(handle) else { return Err(error::INVALID_HANDLE) };
        let r = self
            .with_module(owner, |m, ctx| m.on_att_read(ctx, &AttRead { con, handle, offset }))
            .unwrap_or(Err(error::UNLIKELY));
        tracing::debug!(
            "LE Audio: ATT read 0x{handle:04X} offset {offset} on 0x{con:04X} (module {owner}): {:?}",
            r.as_ref().map(|v| v.len())
        );
        r
    }

    fn att_write(&mut self, con: u16, handle: u16, value: &[u8]) -> Result<(), u8> {
        tracing::debug!("LE Audio: ATT write 0x{handle:04X} on 0x{con:04X}, {} byte(s)", value.len());
        let r = match self.core.server.write_own(con, handle, value) {
            Some(r) => r,
            None => match self.core.server.database().owner(handle) {
                Some(owner) => self
                    .with_module(owner, |m, ctx| m.on_att_write(ctx, &AttWrite { con, handle, value }))
                    .unwrap_or(Err(error::UNLIKELY)),
                None => Err(error::INVALID_HANDLE),
            },
        };
        if let Err(e) = r {
            tracing::debug!("LE Audio: ATT write 0x{handle:04X} refused (0x{e:02X})");
        }
        r
    }

    // ======================================================================
    // Streams
    // ======================================================================

    /// The signal of the stream's first device, for Link Quality; again and
    /// again until the stream ends
    fn read_signal(&mut self) {
        if let Some(t) = self.core.signal_timer.take() {
            self.cancel_timer(t);
        }
        let Some(status) = self.core.status.as_ref().filter(|s| s.active) else { return };
        let up = |id: &LeDeviceId| self.core.devices.iter().find(|d| d.id == *id && d.connected()).map(|d| d.acl);
        if let Some(acl) = status.devices.iter().find_map(up) {
            self.io.read_rssi(acl);
        }
        let again = self.run_after(SIGNAL_POLL_MS, Box::new(|ctx| ctx.read_signal()));
        self.core.signal_timer = Some(again);
    }

    /// What the controller tells of streams and broadcasts
    fn on_iso(&mut self, event: IsoEvent) {
        let io = self.io;
        let Some(event) = bap_sink::on_iso(self, event) else { return };
        match event {
            IsoEvent::Group { cig_id, result } => {
                self.with_unicast(|u, env| u.on_cig_created(env, cig_id, result.as_deref().map_err(|e| *e)));
            }
            IsoEvent::GroupRemoved { cig_id, status } => {
                tracing::debug!("LE Audio: CIG {cig_id} taken away: 0x{status:02X}");
                self.with_unicast(|u, env| u.on_cig_removed(env));
            }
            IsoEvent::RemoteCompany { acl, company } => {
                if let Some(d) = self.core.devices.iter_mut().find(|d| d.acl == acl && d.connected()) {
                    d.remote_company = Some(company);
                    let name = bt_chips::chips::company_name(company).unwrap_or("unknown");
                    tracing::info!("LE Audio: device {}: remote controller company 0x{company:04X} ({name})", d.id);
                }
            }
            IsoEvent::Rssi { rssi, .. } => {
                if self.core.status.as_ref().is_some_and(|s| s.active) {
                    self.core.link_stats.with_radio(|r| r.rssi = rssi);
                }
            }
            // The sink tool's alone, which is off
            IsoEvent::Asked(r) => io.cis_reject(r.cis_handle),
            IsoEvent::Established(e) => {
                self.core.intervals.insert(e.cis_handle, e.iso_interval);
                self.core.iso.on_told(io, Told::Established(e));
            }
            IsoEvent::Stream { handle, status } => {
                let interval = self.core.intervals.remove(&handle).unwrap_or(0);
                let result = if status == 0 { Ok(interval) } else { Err(status) };
                self.with_unicast(|u, env| u.on_cis_created(env, handle, result));
            }
            IsoEvent::StreamDown { handle, reason } => {
                tracing::debug!("LE Audio: stream 0x{handle:04X} ended (0x{reason:02X})");
                self.with_unicast(|u, env| u.on_link_lost(env, handle));
            }
            IsoEvent::Broadcast { big_handle, result } => {
                if let Ok(bis) = &result {
                    io.pacing().up(big_handle, bis);
                }
                self.on_big_created(big_handle, result);
            }
            IsoEvent::BroadcastEnded { big_handle } => {
                io.pacing().down(big_handle);
                self.on_big_ended(big_handle);
            }
            IsoEvent::AdvertisingFailed { set, status } => self.on_advertising_failed(set, status),
            IsoEvent::Completed { handle, sdus } => {
                io.pacing().completed(handle, sdus);
                self.core.iso.on_told(io, Told::Completed(handle, sdus));
            }
            IsoEvent::Sdu { handle, sequence, status, data } => {
                if let Some(rx) = self.core.rx.as_mut() {
                    rx.on_sdu(handle, sequence, status, &data);
                }
            }
            IsoEvent::TxSync { handle, result } => self.core.iso.on_told(io, Told::Sync(handle, result)),
            IsoEvent::LinkQuality { handle, result } => {
                self.core.iso.on_told(io, Told::Quality(handle, result));
            }
        }
        self.after_iso();
    }

    /// What the sender found out in a call: rounds that are due, a stop
    /// that goes on, a stream that is slow or stalled
    fn after_iso(&mut self) {
        // At most the rounds the controller holds; the next completed SDU
        // comes back here
        for _ in 0..ROUNDS_AT_ONCE {
            let Some((big, streams)) = self.io.pacing().take_room() else { break };
            for index in 0..streams {
                self.core.iso.on_bis_room(self.io, big, index);
            }
        }
        // A stopping broadcast's last round is out: the stop goes on
        if self.core.iso.take_round_finished() {
            self.on_last_round_sent();
        }
        // The controller takes only some of the rounds: the BIGs are set up
        // again
        if let Some(why) = self.core.iso.take_slow() {
            self.on_slow_broadcast(&why);
        }
        // No SDU completed on any CIS for a while: as a link lost (the
        // stream is set up again)
        if let Some(why) = self.core.iso.take_stall() {
            self.stream_lost(&why);
        }
    }
}

/// Rounds of a broadcast given to the controller in one go
const ROUNDS_AT_ONCE: usize = 16;

/// The signal of the link is read this often while a stream runs
const SIGNAL_POLL_MS: u32 = 2000;

/// The values of the PC's GATT server, for the device on a link
struct Values<'a, 'b> {
    ctx: &'a mut LeCtx<'b>,
    con: u16,
}

impl Access for Values<'_, '_> {
    fn read(&mut self, handle: u16, offset: u16) -> Result<Vec<u8>, u8> {
        self.ctx.att_read(self.con, handle, offset)
    }

    fn write(&mut self, handle: u16, value: &[u8]) -> Result<(), u8> {
        self.ctx.att_write(self.con, handle, value)
    }

    fn prepare(&mut self, handle: u16, offset: u16, part: &[u8]) -> Result<(), u8> {
        let room = self.ctx.core.server.prepare(self.con, handle, offset, part);
        room.then_some(()).ok_or(error::PREPARE_QUEUE_FULL)
    }

    fn execute(&mut self, write: bool) -> Result<(), (u16, u8)> {
        let values = self.ctx.core.server.take_prepared(self.con);
        if !write {
            return Ok(());
        }
        for (handle, value) in values? {
            self.ctx.att_write(self.con, handle, &value).map_err(|e| (handle, e))?;
        }
        Ok(())
    }
}

/// Its address and address type, as the kept services are filed
fn d_identity(ctx: &LeCtx<'_>, id: LeDeviceId) -> Option<(String, u8)> {
    let d = ctx.device(id)?;
    // A public address is the identity itself: a device connected without
    // pairing (an Auracast assistant's receiver) has its services kept too
    (d.identity_known || d.addr.addr_type == 0)
        .then(|| (bt_api::addr_str(&d.addr.addr).to_uppercase(), d.addr.addr_type))
}

/// The LC3 PAC records for LeDeviceInfo, e.g. "LC3 rates 0x00b4 ch 0x03
/// octets 26-155" (records joined by "; ")
fn describe_pacs(pacs: &[PacRecord]) -> String {
    pacs.iter()
        .filter(|r| r.lc3)
        .map(|r| {
            format!(
                "LC3 rates 0x{:04x} ch 0x{:02x} octets {}-{}",
                r.caps.sampling_frequencies, r.caps.channel_counts, r.caps.min_octets, r.caps.max_octets
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

impl UnicastEnv for LeCtx<'_> {
    fn device(&self, id: u32) -> Option<&LeDevice> {
        LeCtx::device(self, LeDeviceId(id))
    }

    fn cp_write(&mut self, device: u32, value: Vec<u8>, what: &'static str) {
        let Some(d) = LeCtx::device(self, LeDeviceId(device)) else { return };
        if d.ase_cp_handle == 0 {
            tracing::error!("LE Audio: device {device} has no ASE control point");
            return;
        }
        let (acl, cp) = (d.acl, d.ase_cp_handle);
        tracing::debug!("LE Audio: device {device}: ASE control point ({what}) 0x{cp:04X} <- {value:02X?}");
        self.core.gatt.write(
            acl,
            cp,
            value,
            Some(Box::new(move |_, status| {
                if status != 0 {
                    tracing::warn!(
                        "LE Audio: device {device}: ASE control point write ({what}) failed (ATT 0x{status:02x})"
                    );
                }
            })),
        );
    }

    fn ccids(&mut self, contexts: u16) -> Vec<u8> {
        let mut ccids = Vec::new();
        for m in self.core.modules.iter().flatten() {
            m.add_ccids(contexts, &mut ccids);
        }
        ccids
    }

    fn cig_create(&mut self, params: &CigParams) {
        tracing::debug!("LE Audio: LE Set CIG Parameters {params:?}");
        self.io.cig_create(params);
    }

    fn low_latency(&self) -> bool {
        self.core.shared.low_latency.load(Ordering::Acquire)
    }

    fn cig_remove(&mut self, cig_id: u8) {
        self.io.cig_remove(cig_id);
    }

    fn cis_create(&mut self, cis_handles: &[u16], acl_handles: &[u16]) {
        tracing::debug!("LE Audio: LE Create CIS (CIS {cis_handles:04X?}, ACL {acl_handles:04X?})");
        self.io.cis_create(cis_handles, acl_handles);
    }

    fn disconnect_cis(&mut self, handle: u16) {
        tracing::debug!("LE Audio: disconnect CIS 0x{handle:04X}");
        self.io.disconnect_cis(handle);
    }

    fn iso_packet_count(&self) -> u8 {
        self.core.shared.iso_buffers().1
    }

    fn start_sending(&mut self, cis_handles: &[u16], queue_share: u8, frame_us: u32, max_latency_ms: u16) {
        let queue = self.core.queue.get_or_insert_with(|| Arc::new(Mutex::new(SduQueue::new()))).clone();
        tracing::debug!(
            "LE Audio: start sending on CIS {cis_handles:04X?}, up to {queue_share} queued per CIS, frame {frame_us} us"
        );
        self.core.iso.start(self.io, cis_handles, queue, frame_us, queue_share, max_latency_ms);
    }

    fn stop_sending(&mut self) {
        tracing::debug!("LE Audio: stop sending");
        self.core.iso.stop(self.io);
    }

    fn start_receiving(&mut self, cis_handles: &[u16]) {
        if self.core.rx.is_some() {
            return;
        }
        let Some(producer) = self.core.rx_producer.take() else {
            tracing::debug!("LE Audio: CIS {cis_handles:04X?} carry a microphone, no receiver asked for");
            return;
        };
        self.core.rx = Some(IsoRx::new(producer, cis_handles, self.core.rx_stats.clone()));
    }

    fn stop_receiving(&mut self) {
        self.core.rx = None;
    }

    fn cis_down(&mut self, handle: u16) {
        tracing::debug!("LE Audio: CIS 0x{handle:04X} down");
        self.core.iso.on_cis_down(self.io, handle);
    }

    fn stream_lost(&mut self, why: &str) {
        if !self.core.shared.stream_lost.swap(true, Ordering::AcqRel) {
            tracing::warn!("LE Audio: stream lost: {why}");
        }
        self.core.iso.stop(self.io);
        self.core.rx = None;
    }

    fn member_lost(&mut self, device: u32, why: &str) {
        tracing::warn!("LE Audio: device {device} left the stream ({why}), the others play on");
        self.device_left(device);
    }

    fn device_left(&mut self, device: u32) {
        let mut dropped = self.core.shared.stream_dropped.lock().unwrap_or_else(|e| e.into_inner());
        if !dropped.contains(&LeDeviceId(device)) {
            dropped.push(LeDeviceId(device));
        }
    }

    fn stream_state(&mut self, plan: &StreamPlan, streaming: bool) {
        tracing::debug!("LE Audio: stream state: streaming {streaming} ({})", plan.describe());
        let status = match self.core.status.as_mut() {
            Some(s) => {
                s.active = streaming;
                s.plan = plan.clone();
                s.summary = plan.describe();
                s.clone()
            }
            None => {
                LeStreamStatus { active: streaming, plan: plan.clone(), devices: Vec::new(), summary: plan.describe() }
            }
        };
        self.each_module(|m, ctx| m.on_stream_state(ctx, &status, streaming));
        if streaming {
            self.read_signal();
        } else {
            self.core.status = None;
            self.core.link_stats.with_radio(|r| r.rssi = None);
        }
    }

    fn arm(&mut self, timer: UnicastTimer, ms: u32) {
        self.disarm(timer);
        tracing::trace!("LE Audio: unicast timer {timer:?} in {ms} ms");
        let slot = timer as usize;
        let id = self.run_after(
            ms,
            Box::new(move |ctx| {
                ctx.core.unicast_timers[slot] = None;
                ctx.with_unicast(|u, env| match timer {
                    UnicastTimer::Step => u.on_timeout(env),
                    UnicastTimer::Refresh => u.on_refresh(env),
                });
            }),
        );
        self.core.unicast_timers[slot] = Some(id);
    }

    fn disarm(&mut self, timer: UnicastTimer) {
        if let Some(id) = self.core.unicast_timers[timer as usize].take() {
            self.cancel_timer(id);
        }
    }

    fn read_ase(&mut self, device: u32, ase_id: u8) {
        let Some(d) = LeCtx::device(self, LeDeviceId(device)) else { return };
        let Some(h) = d.ase(ase_id).map(|a| a.value_handle) else { return };
        let (dev, con) = (d.id, d.acl);
        tracing::debug!("LE Audio: device {device}: reading ASE {ase_id} (0x{h:04X})");
        self.core.gatt.read(
            con,
            h,
            Box::new(move |ctx, status, v| {
                if status == 0 {
                    bap::on_ase_value(ctx, dev, con, h, v);
                } else {
                    tracing::debug!("LE Audio: ASE 0x{h:04X} read failed (ATT 0x{status:02X})");
                }
            }),
        );
    }
}

/// What the thread is started with
pub(crate) struct CoreSetup {
    pub local_name: String,
    pub shared: Arc<LeShared>,
    pub media_keys: Arc<AtomicBool>,
    pub link_stats: Arc<LinkStats>,
    pub modules: LeModuleSetup,
}

impl LeCore {
    pub(crate) fn new(shared: Arc<LeShared>, media_keys: Arc<AtomicBool>, link_stats: Arc<LinkStats>) -> LeCore {
        LeCore {
            iso: IsoSender::new(shared.stats.clone()),
            shared,
            media_keys,
            link_stats,
            signal_timer: None,
            initialized: false,
            modules: Vec::new(),
            devices: Vec::new(),
            setups: Vec::new(),
            encrypted: HashSet::new(),
            gatt: GattClient::default(),
            server: GattServer::default(),
            database_hash: [0; 16],
            presets: PresetTable::new(),
            unicast: Some(Unicast::default()),
            unicast_timers: [None; UnicastTimer::ALL],
            intervals: HashMap::new(),
            queue: None,
            status: None,
            broadcast: None,
            timers: Vec::new(),
            next_timer: 1,
            gatt_cache_file: None,
            saver: None,
            sink_pacs_by_char: BTreeMap::new(),
            source_pacs_by_char: BTreeMap::new(),
            rx_producer: None,
            rx_stats: Arc::default(),
            rx: None,
            sink: None,
        }
    }

    /// The controller is up and the adapter's bonds are open: the modules
    /// and the GATT server with their services
    pub(crate) fn start(io: &Io, setup: CoreSetup) -> LeCore {
        let mut core = LeCore::new(setup.shared, setup.media_keys, setup.link_stats);
        let mut modules = setup.modules;
        core.gatt_cache_file = modules.bond_dir.as_ref().map(|d| d.join(gatt_cache::FILE_NAME));
        core.saver = modules.saver.clone();
        if let Some(file) = &core.gatt_cache_file {
            gatt_cache::prepare(file);
        }
        let (mut hooks, mut names) = (Vec::new(), Vec::new());
        for e in super::modules::create_all(&mut modules) {
            names.push(e.module.name());
            core.modules.push(Some(e.module));
            hooks.extend(e.hooks);
        }
        names.extend(modules.hid.then_some("HOGP"));
        tracing::debug!("{}: modules {}", if modules.audio { "LE Audio" } else { "LE" }, names.join(", "));
        core.initialized = true;
        core.run(io, |ctx| {
            ctx.each_module(|m, ctx| m.on_stack_init(ctx));
            ctx.each_module(|m, ctx| m.on_bonds_loaded(ctx));
        });
        core.server.build_base(&setup.local_name);
        for i in 0..core.modules.len() {
            if let Some(mut m) = core.modules[i].take() {
                m.add_gatt_services(&mut core.server.builder(i));
                core.modules[i] = Some(m);
            }
        }
        io.capture.hide_local_att_values(core.server.private_values.iter().copied());
        core.database_hash = core.server.start();
        *core.shared.hooks.lock().unwrap_or_else(|e| e.into_inner()) = hooks;
        core
    }

    /// Runs `f` with an LeCtx, then settles (GATT queue, callbacks,
    /// notifications)
    pub(crate) fn run<R>(&mut self, io: &Io, f: impl FnOnce(&mut LeCtx<'_>) -> R) -> R {
        let mut ctx = LeCtx { io, core: self };
        let r = f(&mut ctx);
        ctx.settle();
        r
    }

    pub(crate) fn on_input(&mut self, io: &Io, input: Input) {
        match input {
            Input::Iso(event) => self.run(io, |ctx| ctx.on_iso(event)),
            Input::Link(event) => self.on_link(io, event),
            Input::Gatt { con, id, result } => self.run(io, |ctx| ctx.core.gatt.on_done(con, id, result)),
            Input::Job(job) => self.run(io, |ctx| {
                job(ctx);
                ctx.after_iso();
            }),
            Input::Tick | Input::End => {}
        }
    }

    fn on_link(&mut self, io: &Io, event: LinkEvent) {
        match event {
            LinkEvent::Encrypted(con) => {
                self.encrypted.insert(con);
                self.run(io, |ctx| bap_sink::on_encrypted(ctx, con));
            }
            LinkEvent::Accepted(con, peer) => self.run(io, |ctx| bap_sink::on_connected(ctx, con, peer)),
            LinkEvent::Bonded(con, bond) => {
                self.encrypted.insert(con);
                self.run(io, |ctx| bap_sink::on_bonded(ctx, con, &bond));
            }
            LinkEvent::Down(con, reason) => self.run(io, |ctx| ctx.on_disconnected(con, reason)),
            LinkEvent::Value(con, handle, data) => self.run(io, |ctx| ctx.core.gatt.on_value(con, handle, data)),
            LinkEvent::Asked(con, pdu) => self.run(io, |ctx| ctx.on_asked(con, &pdu)),
            LinkEvent::Mtu(con, mtu) => self.server.on_mtu(con, mtu),
            LinkEvent::Channel(e) => self.run(io, |ctx| AshaModule::on_channel(ctx, &e)),
        }
    }

    /// How long until a timer is due
    pub(crate) fn next_timer(&self, io: &Io) -> Option<Duration> {
        let now = io.time_ms();
        let left = self.timers.iter().map(|t| t.due.wrapping_sub(now) as i32).min()?;
        Some(Duration::from_millis(left.max(0) as u64))
    }

    /// Runs what is due
    pub(crate) fn on_time(&mut self, io: &Io) {
        if io.take_iso_due() {
            self.iso.on_timer(io);
            self.run(io, |ctx| ctx.after_iso());
        }
        let now = io.time_ms();
        let is_due = |t: &Timer| now.wrapping_sub(t.due) as i32 >= 0;
        let mut due: Vec<(u32, u32)> = self.timers.iter().filter(|t| is_due(t)).map(|t| (now - t.due, t.id)).collect();
        // Earliest first
        due.sort_by_key(|(late, _)| std::cmp::Reverse(*late));
        for (_, id) in due {
            // One may have cancelled another
            let Some(i) = self.timers.iter().position(|t| t.id == id) else { continue };
            let t = self.timers.remove(i);
            self.run(io, |ctx| {
                (t.cb)(ctx);
                ctx.after_iso();
            });
        }
    }

    /// The thread ends: who waits is told, and nothing is asked of the
    /// stack any more
    pub(crate) fn end(&mut self, io: &Io) {
        self.initialized = false;
        if let Some(sink) = self.sink.take() {
            sink.feed.end();
        }
        for m in self.modules.iter_mut().flatten() {
            m.on_stack_deinit();
        }
        self.iso.stop(io);
        self.rx = None;
        self.rx_producer = None;
        for (_, done) in self.setups.drain(..) {
            let _ = done.send(Err(Stopped::Why { why: "Bluetooth stopped".into(), stage: None }));
        }
        if let Some(b) = self.broadcast.take() {
            b.abandon();
        }
        self.unicast = None;
        self.gatt.detach_all();
        // Callbacks of operations cut short are dropped
        drop(self.gatt.take_ready());
        self.timers.clear();
        io.end();
        tracing::info!("LE Audio: stopped");
    }
}

/// Queues closures for the LE Audio thread from any thread without waiting.
/// A closure still queued when the session ends never runs.
#[derive(Clone)]
pub struct LePoster(Option<Sender<Input>>);

impl LePoster {
    pub(crate) fn new(inputs: Sender<Input>) -> LePoster {
        LePoster(Some(inputs))
    }

    /// A poster whose closures never run (tests of modules)
    #[cfg(test)]
    pub(crate) fn detached() -> LePoster {
        LePoster(None)
    }

    fn tell(&self, input: Input) {
        if let Some(inputs) = &self.0 {
            let _ = inputs.send(input);
        }
    }

    pub fn tell_le(&self, event: &LeEvent) {
        let link = match event {
            LeEvent::Accepted { handle, peer, .. } => {
                LinkEvent::Accepted(*handle, LeAddr { addr: peer.addr.0, addr_type: peer.random.into() })
            }
            LeEvent::Paired { handle, by_device: true, result: Ok(bond) } => {
                LinkEvent::Bonded(*handle, Box::new(bond.clone()))
            }
            LeEvent::Encrypted { handle, result: Ok(()) } | LeEvent::Paired { handle, result: Ok(_), .. } => {
                LinkEvent::Encrypted(*handle)
            }
            LeEvent::Disconnected { handle, reason } => LinkEvent::Down(*handle, *reason),
            LeEvent::Value { handle, value, data } => LinkEvent::Value(*handle, *value, data.clone()),
            LeEvent::Asked { handle, pdu } => LinkEvent::Asked(*handle, pdu.clone()),
            LeEvent::Mtu { handle, mtu } => LinkEvent::Mtu(*handle, *mtu),
            LeEvent::Channel(e) => LinkEvent::Channel(e.clone()),
            _ => return,
        };
        self.tell(Input::Link(link));
    }

    pub fn tell_iso(&self, event: &IsoEvent) {
        self.tell(Input::Iso(event.clone()));
    }

    pub fn post(&self, f: impl FnOnce(&mut LeCtx<'_>) + Send + 'static) {
        self.tell(Input::Job(Box::new(f)));
    }
}

/// The stream's jitter buffer, shared by the encode thread's sink and the
/// ISO sender
pub type SharedSduQueue = Arc<Mutex<SduQueue>>;

/// Kept services without ASCS or ASHA are not trusted on their Database Hash
/// alone: OnePlus Buds Pro 4 (issue #671) were discovered in pairing mode,
/// with 9 services and no LE Audio, and then answered every later connection
/// with the same Database Hash, so every stream to them failed on that kept
/// list. A new discovery costs about a second, and only on devices that look
/// like they cannot stream at all.
fn lacks_audio(services: &[GattService]) -> bool {
    !services.iter().any(|s| s.uuid16 == UUID_SERVICE_ASCS || s.uuid16 == UUID_SERVICE_ASHA)
}

/// The services' UUIDs for the log: 16-bit ones short (0x184E), 128-bit
/// ones in full, secondary ones marked. Which services a device offers tells
/// why LE Audio cannot start on it (no PACS / ASCS, issue #671).
fn service_list(services: &[GattService]) -> String {
    services
        .iter()
        .map(|s| {
            let uuid =
                if s.uuid16 != 0 { format!("0x{:04X}", s.uuid16) } else { gatt_cache::uuid_string(0, &s.uuid128) };
            if s.primary { uuid } else { format!("{uuid} secondary") }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_service_list_names_16_bit_uuids_short_and_128_bit_ones_in_full() {
        let service = |uuid16: u16, uuid128: [u8; 16], primary: bool| GattService {
            uuid16,
            uuid128,
            start_handle: 1,
            end_handle: 2,
            primary,
            included_by: 0,
            chars: Vec::new(),
        };
        let mut vendor = [0u8; 16];
        vendor[0] = 0xDF;
        vendor[15] = 0x7C;
        let services = [service(0x1850, [0; 16], true), service(0, vendor, true), service(0x1843, [0; 16], false)];
        assert_eq!(service_list(&services), "0x1850, df000000-0000-0000-0000-00000000007c, 0x1843 secondary");
        assert_eq!(service_list(&[]), "");
    }

    #[test]
    fn device_lookups() {
        let mut d = LeDevice::new(LeDeviceId(0), LeAddr::default());
        d.services.push(GattService {
            uuid16: 0x1850,
            uuid128: [0; 16],
            start_handle: 1,
            end_handle: 9,
            primary: true,
            included_by: 0,
            chars: vec![
                GattChar { uuid16: 0x2BC9, value_handle: 3, ..GattChar::default() },
                GattChar { uuid16: 0x2BC9, value_handle: 5, ..GattChar::default() },
            ],
        });
        assert_eq!(d.find_chars(0x1850, 0x2BC9).len(), 2);
        assert_eq!(d.find_chars(0, 0x2BC9).len(), 2);
        assert_eq!(d.find_char(0x184E, 0x2BC9), None);
        assert_eq!(d.find_char(0x1850, 0x2BC9).map(|c| c.value_handle), Some(3));
        d.ases.push(Ase { id: 2, sink: true, ..Ase::default() });
        d.ases.push(Ase { id: 3, sink: false, ..Ase::default() });
        assert_eq!(d.sink_ase_count(), 1);
        assert!(d.ase(3).is_some_and(|a| !a.sink));
        assert!(!d.connected());
    }
}
