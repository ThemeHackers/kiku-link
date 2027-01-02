//! BAP unicast sink (the PC as an LE Audio speaker, developer mode): the
//! PACS and ASCS server a phone or another LE Audio source configures.
//!
//! While the sink tool is on, the module advertises as a connectable LE
//! Audio sink and accepts the CIS the source asks for. The server's values
//! and what a source does with them are in `le_audio::sink_server`, the same
//! for both stacks; the source's ISO SDUs go to the decoder through the LE
//! core (`LeCore::sink`).

use btstack_sys::consts::*;
use btstack_sys::events;
use le_audio::defs::{
    UUID_CHR_ASE_CONTROL_POINT, UUID_CHR_AVAILABLE_AUDIO_CONTEXTS, UUID_CHR_SINK_ASE, UUID_CHR_SINK_AUDIO_LOCATIONS,
    UUID_CHR_SINK_PAC, UUID_CHR_SUPPORTED_AUDIO_CONTEXTS, UUID_SERVICE_ASCS, UUID_SERVICE_PACS,
};
use le_audio::sink_server::{SINK_NAME, SinkAct, SinkServer, sink_adv_data, sink_scan_response};

use super::super::LeDeviceId;
use super::super::core::LeCtx;
use super::super::gatt_server::{
    ATT_PROPERTY_NOTIFY, ATT_PROPERTY_READ, ATT_PROPERTY_WRITE, ATT_PROPERTY_WRITE_WITHOUT_RESPONSE,
    ATT_SECURITY_ENCRYPTED, AttRead, AttUuid, AttWrite, GattServerBuilder,
};
use super::super::module::{ATT_ERROR_WRITE_NOT_PERMITTED, LeModule, LeModuleEntry, LeModuleSetup};

/// Tries to disconnect a CIS while HCI has no room for the command, and the
/// time between them
const DISCONNECT_TRIES: u8 = 50;
const DISCONNECT_RETRY_MS: u32 = 20;

/// Disconnects a CIS of the sink, again a little later while the command
/// cannot be sent: a Releasing ASE waits for the CIS to go down
fn disconnect_cis(ctx: &mut LeCtx<'_>, cis: u16, tries: u8) {
    let status = ctx.stack().cmd_disconnect(cis, ERROR_CODE_REMOTE_USER_TERMINATED_CONNECTION);
    tracing::debug!("LE Audio sink: disconnect CIS 0x{cis:04X} -> 0x{status:02X}");
    if status == ERROR_CODE_SUCCESS {
        return;
    }
    if tries == 0 {
        tracing::warn!("LE Audio sink: CIS 0x{cis:04X} could not be disconnected (0x{status:02X})");
        return;
    }
    ctx.run_after(
        DISCONNECT_RETRY_MS,
        Box::new(move |ctx| {
            // Down meanwhile (the source closed it, or the link was lost)
            if ctx.core.sink_has_cis(cis) {
                disconnect_cis(ctx, cis, tries - 1);
            }
        }),
    );
}

/// The sink tool's module state
#[derive(Default)]
pub struct BapSinkModule {
    server: SinkServer,
    /// The sink's connected ACL handle (the central)
    link: Option<u16>,
    /// The remote device id (for the core's device list)
    dev: Option<LeDeviceId>,
}

/// Does what the server gave back, in its order
fn act(ctx: &mut LeCtx<'_>, acts: Vec<SinkAct>) {
    for a in acts {
        match (a, ctx.core.sink.as_ref()) {
            (SinkAct::Notify { con, handle, value }, _) => {
                ctx.gatt_server().notify(con, handle, &value);
            }
            (SinkAct::CloseCis(cis), _) => {
                // Its SDUs go nowhere from now on; on_cis_down still hears
                // of it
                ctx.core.sink_close_cis(cis);
                // Out of the ATT callback: BTstack may have no command
                // credit left while an ATT write is answered
                ctx.run_after(0, Box::new(move |ctx| disconnect_cis(ctx, cis, DISCONNECT_TRIES)));
            }
            (SinkAct::Config { generation, config }, Some(link)) => link.feed.configured(generation, config),
            (SinkAct::Streaming(on), Some(link)) => link.feed.streaming(on),
            (SinkAct::Stopped, Some(link)) => link.feed.stopped(),
            // Turned off meanwhile
            (_, None) => {}
        }
    }
}

fn start_sink_advertising(ctx: &mut LeCtx<'_>) {
    let status = ctx.stack().sink_advertise_start(&sink_adv_data(), &sink_scan_response());
    if status == ERROR_CODE_SUCCESS {
        tracing::info!("LE Audio sink: advertising as \"{SINK_NAME}\"");
    } else {
        tracing::warn!("LE Audio sink: advertising could not start (0x{status:02X})");
    }
    if let Some(link) = &ctx.core.sink {
        link.feed.visible(status == ERROR_CODE_SUCCESS);
    }
}

impl LeModule for BapSinkModule {
    fn name(&self) -> &'static str {
        "BAP sink"
    }

    fn add_gatt_services(&mut self, server: &mut GattServerBuilder<'_>) {
        // An encrypted link only
        fn add(server: &mut GattServerBuilder<'_>, uuid: u16, properties: u16) -> u16 {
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

    fn on_sink_enable(&mut self, ctx: &mut LeCtx<'_>) {
        self.server.enable();
        start_sink_advertising(ctx);
    }

    fn on_sink_disable(&mut self, ctx: &mut LeCtx<'_>) {
        if self.server.is_enabled() {
            ctx.stack().sink_advertise_stop();
        }
        act(ctx, self.server.disable());
        if let Some(acl) = self.link.take() {
            ctx.stack().disconnect(acl);
        }
        self.dev = None;
    }

    fn on_stack_deinit(&mut self) {
        self.server.disable();
        self.link = None;
        self.dev = None;
    }

    fn on_sink_connected(&mut self, ctx: &mut LeCtx<'_>, dev: LeDeviceId) {
        self.server.on_connected();
        self.dev = Some(dev);
        self.link = ctx.device(dev).map(|d| d.acl);
        tracing::info!("LE Audio sink: source connected (device {})", dev.0);
    }

    fn on_sink_disconnected(&mut self, ctx: &mut LeCtx<'_>, dev: LeDeviceId) {
        if self.dev != Some(dev) {
            return;
        }
        let (cis, acts) = self.server.on_disconnected();
        for cis in cis {
            ctx.core.sink_detach_cis(cis);
        }
        self.link = None;
        self.dev = None;
        act(ctx, acts);
        tracing::info!("LE Audio sink: source disconnected");
        // Extended advertising does not restart by itself after a connection
        if self.server.is_enabled() {
            start_sink_advertising(ctx);
        }
    }

    fn on_sink_device_changed(&mut self, _ctx: &mut LeCtx<'_>, from: LeDeviceId, to: LeDeviceId) {
        if self.dev == Some(from) {
            self.dev = Some(to);
        }
    }

    fn on_cis_request(&mut self, ctx: &mut LeCtx<'_>, packet: &[u8]) {
        let Some(req) = events::le_cis_request(packet) else { return };
        let secure = ctx.device_by_handle(req.acl_handle).is_some_and(|d| d.sink && d.encrypted);
        let cis = req.cis_handle;
        if !self.server.on_cis_request(req.acl_handle, secure, cis, req.cig_id, req.cis_id) {
            ctx.stack().cis_reject(cis);
            return;
        }
        let status = ctx.stack().cis_accept(cis);
        if status != ERROR_CODE_SUCCESS {
            tracing::warn!("LE Audio sink: CIS accept 0x{cis:04X} failed (0x{status:02X})");
            self.server.on_cis_failed(cis);
            ctx.stack().cis_reject(cis);
        }
    }

    fn on_cis_created(&mut self, ctx: &mut LeCtx<'_>, packet: &[u8]) {
        let Some(ev) = events::cis_created(packet) else { return };
        let sink_link = ctx.device_by_handle(ev.acl_handle).is_some_and(|d| d.sink);
        if !self.server.is_enabled() || !sink_link {
            return;
        }
        let cis = ev.cis_handle;
        if ev.status != ERROR_CODE_SUCCESS {
            tracing::warn!("LE Audio sink: CIS 0x{cis:04X} was not established (0x{:02X})", ev.status);
            self.server.on_cis_failed(cis);
            return;
        }
        let (stream, acts) = self.server.on_cis_up(cis, ev.cig_id, ev.cis_id);
        if let Some(stream) = stream {
            ctx.core.sink_attach_cis(cis, stream);
        }
        act(ctx, acts);
    }

    fn on_cis_down(&mut self, ctx: &mut LeCtx<'_>, cis: u16) {
        act(ctx, self.server.on_cis_down(cis));
    }

    fn on_att_read(&mut self, _ctx: &mut LeCtx<'_>, read: &AttRead) -> Result<Vec<u8>, u8> {
        self.server.read(read.handle)
    }

    fn on_att_write(&mut self, ctx: &mut LeCtx<'_>, write: &AttWrite<'_>) -> Result<(), u8> {
        let Some(device) = ctx.device_by_handle(write.con).filter(|d| d.sink) else {
            return Err(ATT_ERROR_WRITE_NOT_PERMITTED);
        };
        if !device.encrypted {
            return Err(ATT_ERROR_INSUFFICIENT_ENCRYPTION);
        }
        let acts = self.server.write(write.con, write.handle, write.value)?;
        act(ctx, acts);
        Ok(())
    }
}

pub fn create(_setup: &mut LeModuleSetup) -> LeModuleEntry {
    LeModuleEntry { module: Box::<BapSinkModule>::default(), hooks: None }
}
