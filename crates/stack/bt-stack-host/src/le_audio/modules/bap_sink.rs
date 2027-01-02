//! The sink tool (developer mode): the PC as an LE Audio speaker, the BAP
//! unicast sink a phone or another source plays to.
//!
//! While it is on, the PC advertises, takes one device that connects, and
//! the streams that device asks for. The server's values and what a source
//! does with them are in `le_audio::sink_server`, the same for both stacks.
//! The SDUs go to the decoder through [`LeSinkFeed`].
//!
//! Unlike all other links, the PC is the peripheral of this one: the device
//! pairs and encrypts, and it is not in the core's list of devices.

use std::sync::Arc;

use bt_api::{LeSinkFeed, LeSinkSetup, LeSinkShared};
use bt_stack::{Bond, CisRequest, IsoEvent, status};
use le_audio::defs::{
    UUID_CHR_ASE_CONTROL_POINT, UUID_CHR_AVAILABLE_AUDIO_CONTEXTS, UUID_CHR_SINK_ASE, UUID_CHR_SINK_AUDIO_LOCATIONS,
    UUID_CHR_SINK_PAC, UUID_CHR_SUPPORTED_AUDIO_CONTEXTS, UUID_SERVICE_ASCS, UUID_SERVICE_PACS,
};
use le_audio::sink_server::{SINK_APPEARANCE, SINK_NAME, SinkAct, SinkServer, sink_adv_data, sink_scan_response};

use super::super::LeAddr;
use super::super::core::LeCtx;
use super::super::module::{ATT_ERROR_WRITE_NOT_PERMITTED, LeModule, LeModuleEntry, LeModuleSetup};
use super::super::server::{
    APPEARANCE_COMPUTER, ATT_PROPERTY_NOTIFY, ATT_PROPERTY_READ, ATT_PROPERTY_WRITE,
    ATT_PROPERTY_WRITE_WITHOUT_RESPONSE, ATT_SECURITY_ENCRYPTED, AttRead, AttUuid, AttWrite, Builder,
};

/// Its advertising set; the broadcasts count theirs from 0
const SET: u8 = 0x10;
/// 100 to 150 ms, in 0.625 ms
const INTERVAL: (u16, u16) = (0xA0, 0xF0);

/// A stream of the source, from its request on
struct Cis {
    request: CisRequest,
    /// Which one its SDUs are, while they are wanted
    stream: Option<u8>,
}

/// The device that is connected
pub(crate) struct Source {
    pub con: u16,
    /// Its identity once that is known
    pub addr: LeAddr,
    cis: Vec<Cis>,
}

/// The tool while it is on
pub(crate) struct SinkLink {
    pub feed: LeSinkFeed,
    pub source: Option<Source>,
}

impl SinkLink {
    fn cis(&mut self, handle: u16) -> Option<&mut Cis> {
        self.source.as_mut()?.cis.iter_mut().find(|c| c.request.cis_handle == handle)
    }

    fn drop_cis(&mut self, handle: u16) {
        if let Some(s) = &mut self.source {
            s.cis.retain(|c| c.request.cis_handle != handle);
        }
    }
}

#[derive(Default)]
pub struct BapSinkModule {
    server: SinkServer,
}

/// Has the server do something, and does what comes of it. Not from the
/// module's own hooks.
fn with_server<R: Default>(ctx: &mut LeCtx<'_>, f: impl FnOnce(&mut SinkServer) -> (R, Vec<SinkAct>)) -> R {
    let Some(module) = ctx.module_mut::<BapSinkModule>() else { return R::default() };
    let (r, acts) = f(&mut module.server);
    act(ctx, acts);
    r
}

fn act(ctx: &mut LeCtx<'_>, acts: Vec<SinkAct>) {
    for a in acts {
        let Some(link) = ctx.core.sink.as_mut() else { return };
        match a {
            SinkAct::Notify { con, handle, value } => {
                ctx.gatt_server().notify(con, handle, &value);
            }
            SinkAct::Config { generation, config } => link.feed.configured(generation, config),
            SinkAct::Stopped => link.feed.stopped(),
            SinkAct::Streaming(on) => link.feed.streaming(on),
            SinkAct::CloseCis(handle) => {
                if let Some(cis) = link.cis(handle) {
                    cis.stream = None;
                }
                ctx.io.disconnect_cis(handle);
            }
        }
    }
}

fn advertise(ctx: &LeCtx<'_>) {
    // One packet type has both
    let data = [sink_adv_data(), sink_scan_response()].concat();
    ctx.io.sink_advertise(SET, INTERVAL, data);
    if let Some(link) = &ctx.core.sink {
        link.feed.visible(true);
    }
    tracing::info!("LE Audio sink: advertising as \"{SINK_NAME}\"");
}

/// None: there is no such module
pub(crate) fn enable(ctx: &mut LeCtx<'_>, setup: LeSinkSetup) -> Option<Arc<LeSinkShared>> {
    disable(ctx);
    ctx.module_mut::<BapSinkModule>()?.server.enable();
    ctx.gatt_server().set_appearance(SINK_APPEARANCE);
    let feed = LeSinkFeed::new(setup);
    let shared = feed.shared();
    ctx.core.sink = Some(SinkLink { feed, source: None });
    advertise(ctx);
    Some(shared)
}

/// The source's link and streams end too
pub(crate) fn disable(ctx: &mut LeCtx<'_>) {
    if ctx.core.sink.is_none() {
        return;
    }
    with_server(ctx, |s| ((), s.disable()));
    ctx.gatt_server().set_appearance(APPEARANCE_COMPUTER);
    ctx.io.sink_advertise_stop(SET);
    let Some(link) = ctx.core.sink.take() else { return };
    if let Some(source) = link.source {
        ctx.io.disconnect(source.con);
    }
    link.feed.end();
    tracing::info!("LE Audio sink: off");
}

// ---- the link ----

pub(crate) fn on_connected(ctx: &mut LeCtx<'_>, con: u16, peer: LeAddr) {
    let addr = ctx.resolved_identity(&peer.addr).unwrap_or(peer);
    let Some(link) = ctx.core.sink.as_mut().filter(|l| l.source.is_none()) else {
        // Turned off meanwhile
        return ctx.io.disconnect(con);
    };
    link.source = Some(Source { con, addr, cis: Vec::new() });
    link.feed.connected(addr.addr);
    tracing::info!("LE Audio sink: source connected (handle 0x{con:04X})");
    with_server(ctx, |s| (s.on_connected(), Vec::new()));
    // The device pairs or encrypts by itself, as it wants the services
}

/// The source of the link `con`
fn source<'a>(ctx: &'a mut LeCtx<'_>, con: u16) -> Option<&'a mut Source> {
    ctx.core.sink.as_mut()?.source.as_mut().filter(|s| s.con == con)
}

/// With the key of its bond: what it subscribed to is there again
pub(crate) fn on_encrypted(ctx: &mut LeCtx<'_>, con: u16) {
    if let Some(addr) = source(ctx, con).map(|s| s.addr) {
        ctx.restore_client_configs(con, &addr);
    }
}

/// It paired
pub(crate) fn on_bonded(ctx: &mut LeCtx<'_>, con: u16, bond: &Bond) {
    let Some(addr) = source(ctx, con).map(|s| s.addr) else { return };
    let Some((identity, bonds)) = ctx.io.bonds.store_le_pairing(addr, bond) else {
        tracing::warn!("LE Audio sink: the source paired without a key to keep");
        return;
    };
    tracing::info!("LE Audio sink: the source paired ({bonds} LE bond(s) now)");
    if let Some(s) = source(ctx, con) {
        s.addr = identity;
    }
    if let Some(link) = &ctx.core.sink {
        link.feed.identified(identity.addr);
    }
    // Those it wrote before there was a bond to keep them with
    ctx.keep_client_configs(con);
}

pub(crate) fn on_disconnected(ctx: &mut LeCtx<'_>, con: u16) {
    if source(ctx, con).is_none() {
        return;
    }
    with_server(ctx, |s| ((), s.on_disconnected().1));
    if let Some(link) = ctx.core.sink.as_mut() {
        link.source = None;
        link.feed.disconnected();
    }
    tracing::info!("LE Audio sink: source disconnected");
    // The advertising ended as it connected
    advertise(ctx);
}

// ---- its streams ----

/// Takes what is the tool's own of what the controller tells
pub(crate) fn on_iso(ctx: &mut LeCtx<'_>, event: IsoEvent) -> Option<IsoEvent> {
    let Some(link) = ctx.core.sink.as_mut() else { return Some(event) };
    match event {
        IsoEvent::Asked(request) => on_asked(ctx, request),
        IsoEvent::AdvertisingFailed { set: SET, status } => {
            tracing::warn!("LE Audio sink: advertising could not start (0x{status:02X})");
            link.feed.visible(false);
        }
        IsoEvent::Sdu { handle, sequence, status, data } => match link.cis(handle).map(|c| c.stream) {
            Some(Some(stream)) => link.feed.sdu(stream, sequence, status, data),
            // On its way down
            Some(None) => {}
            None => return Some(IsoEvent::Sdu { handle, sequence, status, data }),
        },
        IsoEvent::Established(e) if link.cis(e.cis_handle).is_some() => {}
        IsoEvent::Stream { handle, status } => {
            let Some(CisRequest { cig_id, cis_id, .. }) = link.cis(handle).map(|c| c.request) else {
                return Some(event);
            };
            if status != status::SUCCESS {
                tracing::warn!("LE Audio sink: CIS 0x{handle:04X} was not established (0x{status:02X})");
                link.drop_cis(handle);
                with_server(ctx, |s| (s.on_cis_failed(handle), Vec::new()));
                return None;
            }
            let stream = with_server(ctx, |s| s.on_cis_up(handle, cig_id, cis_id));
            if let Some(cis) = ctx.core.sink.as_mut().and_then(|l| l.cis(handle)) {
                cis.stream = stream;
            }
        }
        IsoEvent::StreamDown { handle, .. } if link.cis(handle).is_some() => {
            link.drop_cis(handle);
            with_server(ctx, |s| ((), s.on_cis_down(handle)));
        }
        event => return Some(event),
    }
    None
}

fn on_asked(ctx: &mut LeCtx<'_>, r: CisRequest) {
    let secure = source(ctx, r.acl_handle).is_some() && ctx.is_encrypted(r.acl_handle);
    let taken =
        with_server(ctx, |s| (s.on_cis_request(r.acl_handle, secure, r.cis_handle, r.cig_id, r.cis_id), Vec::new()));
    if !taken {
        return ctx.io.cis_reject(r.cis_handle);
    }
    if let Some(s) = source(ctx, r.acl_handle) {
        s.cis.retain(|c| c.request.cis_handle != r.cis_handle);
        s.cis.push(Cis { request: r, stream: None });
    }
    ctx.io.cis_accept(r);
}

impl LeModule for BapSinkModule {
    fn name(&self) -> &'static str {
        "BAP sink"
    }

    fn add_gatt_services(&mut self, server: &mut Builder<'_>) {
        // An encrypted link only
        fn add(server: &mut Builder<'_>, uuid: u16, properties: u16) -> u16 {
            let secure = ATT_SECURITY_ENCRYPTED;
            server.add_characteristic(AttUuid::Uuid16(uuid), properties, secure, secure)
        }
        const TOLD: u16 = ATT_PROPERTY_READ | ATT_PROPERTY_NOTIFY;
        let h = &mut self.server.handles;
        server.begin_service(AttUuid::Uuid16(UUID_SERVICE_PACS), true);
        h.sink_pac = add(server, UUID_CHR_SINK_PAC, TOLD);
        h.locations = add(server, UUID_CHR_SINK_AUDIO_LOCATIONS, TOLD);
        h.available_contexts = add(server, UUID_CHR_AVAILABLE_AUDIO_CONTEXTS, TOLD);
        h.supported_contexts = add(server, UUID_CHR_SUPPORTED_AUDIO_CONTEXTS, ATT_PROPERTY_READ);
        server.end_service();
        server.begin_service(AttUuid::Uuid16(UUID_SERVICE_ASCS), true);
        for ase in &mut h.ases {
            *ase = add(server, UUID_CHR_SINK_ASE, TOLD);
        }
        let written = ATT_PROPERTY_WRITE | ATT_PROPERTY_WRITE_WITHOUT_RESPONSE | ATT_PROPERTY_NOTIFY;
        h.control_point = add(server, UUID_CHR_ASE_CONTROL_POINT, written);
        server.end_service();
    }

    fn on_stack_deinit(&mut self) {
        self.server.disable();
    }

    fn on_att_read(&mut self, _ctx: &mut LeCtx<'_>, read: &AttRead) -> Result<Vec<u8>, u8> {
        self.server.read(read.handle)
    }

    fn on_att_write(&mut self, ctx: &mut LeCtx<'_>, write: &AttWrite<'_>) -> Result<(), u8> {
        // A device the PC connected to is no source. (The server asks for
        // an encrypted link before)
        if source(ctx, write.con).is_none() {
            return Err(ATT_ERROR_WRITE_NOT_PERMITTED);
        }
        let acts = self.server.write(write.con, write.handle, write.value)?;
        act(ctx, acts);
        Ok(())
    }
}

pub fn create(_setup: &mut LeModuleSetup) -> LeModuleEntry {
    LeModuleEntry { module: Box::<BapSinkModule>::default(), hooks: None }
}
