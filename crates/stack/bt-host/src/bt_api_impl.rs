//! bt-api's role traits on [`BtHost`]: each call is the inherent method of
//! the same name.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use bt_api::hid::{Hid, HidCounters, InputSink};
use bt_api::{
    A2dpSource, Adapter, Asha, AshaLink, Avrcp, BusyStart, DiscoveredDevice, Discovery, GattClient, HostInfo, L2cap,
    LeCentral, LeSinkSetup, LeSinkShared, LeSinkTool, Links, NearbyLe, OutputLink, OutputStream, Outputs, Pairing,
    Rfcomm, Sdp, SinkSetup, SinkShared, SinkTool, Voice,
};

use crate::{
    BtHost, Canceller, ConfigureError, ConnectFailure, CtkdOutcome, HearingAidAdvert, HostError, HostEvent,
    ImportedLeBond, L2capAccept, L2capError, L2capOpened, L2capReply, L2capSink, LeAddr, LeBondAdded, LeDeviceId,
    LeDeviceInfo, LeGattService, LeKeys, LeLinkParams, LeScanResult, LinkStats, MediaSink, PairingBackup,
    ReconnectError, Reconnected, RemoteSeps, RfcommError, RfcommOpened, RfcommReply, RfcommSink, SdpRecord,
    ServicesError, SetConfiguration, VoiceRx, VoiceTx, VolumeWatch,
};

impl Rfcomm for BtHost {
    fn rfcomm_open(&self, addr: [u8; 6], uuid: [u8; 16], sink: RfcommSink) -> Result<RfcommOpened, RfcommError> {
        BtHost::rfcomm_open(self, addr, uuid, sink)
    }

    fn rfcomm_open_channel(&self, addr: [u8; 6], channel: u8, sink: RfcommSink) -> Result<RfcommOpened, RfcommError> {
        BtHost::rfcomm_open_channel(self, addr, channel, sink)
    }

    fn rfcomm_send(&self, id: u32, data: Vec<u8>) -> RfcommReply {
        BtHost::rfcomm_send(self, id, data)
    }

    fn rfcomm_close(&self, id: u32) -> RfcommReply {
        BtHost::rfcomm_close(self, id)
    }
}

impl L2cap for BtHost {
    fn l2cap_listen(&self, addr: [u8; 6], psm: u16, accept: L2capAccept) -> Result<u32, L2capError> {
        BtHost::l2cap_listen(self, addr, psm, accept)
    }

    fn l2cap_unlisten(&self, id: u32) -> L2capReply {
        BtHost::l2cap_unlisten(self, id)
    }

    fn l2cap_open(&self, addr: [u8; 6], psm: u16, sink: L2capSink) -> Result<L2capOpened, L2capError> {
        BtHost::l2cap_open(self, addr, psm, sink)
    }

    fn l2cap_send(&self, id: u32, data: Vec<u8>) -> L2capReply {
        BtHost::l2cap_send(self, id, data)
    }

    fn l2cap_close(&self, id: u32) -> L2capReply {
        BtHost::l2cap_close(self, id)
    }
}

impl GattClient for BtHost {
    fn gatt_ready(&self) -> bool {
        BtHost::le_ready(self) || BtHost::asha_ready(self)
    }

    fn le_radio_taken(&self) -> bool {
        BtHost::le_broadcast_streaming(self)
    }

    fn le_scan(&self, duration: Duration) -> Vec<LeScanResult> {
        BtHost::le_scan(self, duration)
    }

    fn le_scan_start(&self) -> bool {
        BtHost::le_scan_start(self)
    }

    fn le_scan_start_quietly(&self) -> bool {
        BtHost::le_scan_start_quietly(self)
    }

    fn le_scan_results(&self) -> Vec<LeScanResult> {
        BtHost::le_scan_results(self)
    }

    fn le_scan_stop(&self) -> Vec<LeScanResult> {
        BtHost::le_scan_stop(self)
    }

    fn le_devices(&self) -> Vec<LeDeviceInfo> {
        BtHost::le_devices(self)
    }

    fn le_connect_unsecured(&self, addr: LeAddr, name: &str, timeout: Duration) -> Result<LeDeviceId, String> {
        BtHost::le_connect_unsecured(self, addr, name, timeout)
    }

    fn le_connect_bare_unsecured_within(
        &self,
        addr: LeAddr,
        name: &str,
        link_timeout: Duration,
        timeout: Duration,
        link_params: Option<(u16, u16, u16)>,
    ) -> Result<LeDeviceId, String> {
        let lp = link_params.map(|(interval, latency, supervision_timeout)| LeLinkParams {
            interval,
            latency,
            supervision_timeout,
        });
        BtHost::le_connect_bare_unsecured_within(self, addr, name, link_timeout, timeout, lp)
    }

    fn le_connect_with_keys_within(
        &self,
        addr: LeAddr,
        link_timeout: Duration,
        timeout: Duration,
        link_params: Option<(u16, u16, u16)>,
    ) -> Result<LeDeviceId, String> {
        let lp = link_params.map(|(interval, latency, supervision_timeout)| LeLinkParams {
            interval,
            latency,
            supervision_timeout,
        });
        BtHost::le_connect_with_keys_within(self, addr, link_timeout, timeout, lp)
    }

    fn le_connected(&self, device: LeDeviceId) -> bool {
        BtHost::le_connected(self, device)
    }

    fn le_disconnect(&self, device: LeDeviceId) {
        BtHost::le_disconnect(self, device)
    }

    fn le_services(&self, device: LeDeviceId) -> Vec<LeGattService> {
        BtHost::le_services(self, device)
    }

    fn le_write(&self, device: LeDeviceId, value_handle: u16, value: Vec<u8>) -> Result<(), u8> {
        BtHost::le_write(self, device, value_handle, value)
    }

    fn le_write_command(&self, device: LeDeviceId, value_handle: u16, value: Vec<u8>) -> Result<(), u8> {
        BtHost::le_write_command(self, device, value_handle, value)
    }

    fn le_watch(&self, device: LeDeviceId, value_handle: u16) -> Result<mpsc::Receiver<Vec<u8>>, u8> {
        BtHost::le_watch(self, device, value_handle)
    }

    fn le_watch_any(&self, device: LeDeviceId, value_handle: u16) -> Result<mpsc::Receiver<Vec<u8>>, u8> {
        BtHost::le_watch_any(self, device, value_handle)
    }

    fn le_read(&self, device: LeDeviceId, value_handle: u16) -> Result<Vec<u8>, u8> {
        BtHost::le_read(self, device, value_handle)
    }
}

impl Sdp for BtHost {
    fn device_services(&self, addr: [u8; 6]) -> Result<Vec<SdpRecord>, ServicesError> {
        BtHost::device_services(self, addr)
    }
}

impl HostInfo for BtHost {
    fn local_address(&self) -> Option<String> {
        BtHost::local_address(self)
    }

    fn voice_active(&self) -> bool {
        BtHost::voice_active(self)
    }
}

impl Voice for BtHost {
    fn voice_start(&self, tx: Box<dyn VoiceTx>, rx: Box<dyn VoiceRx>, as_call: bool) -> Result<(), HostError> {
        BtHost::voice_start(self, tx, rx, as_call)
    }

    fn voice_codec(&self, max: Option<u8>) {
        BtHost::voice_codec(self, max)
    }

    fn voice_enabled(&self) -> bool {
        BtHost::voice_enabled(self)
    }

    fn voice_check(&self) -> Result<(), HostError> {
        BtHost::voice_check(self)
    }

    fn voice_attach(&self, tx: Box<dyn VoiceTx>, rx: Box<dyn VoiceRx>) -> Result<(), HostError> {
        BtHost::voice_attach(self, tx, rx)
    }

    fn voice_stop(&self) -> Result<(), HostError> {
        BtHost::voice_stop(self)
    }

    fn set_mic_gain(&self, gain: u8) {
        BtHost::set_mic_gain(self, gain);
    }
}

impl SinkTool for BtHost {
    fn sink_enable(&self, setup: SinkSetup) -> Option<Arc<SinkShared>> {
        BtHost::sink_enable(self, setup)
    }

    fn sink_disable(&self) {
        BtHost::sink_disable(self)
    }
}

impl LeSinkTool for BtHost {
    fn le_sink_enable(&self, setup: LeSinkSetup) -> Option<Arc<LeSinkShared>> {
        BtHost::le_sink_enable(self, setup)
    }

    fn le_sink_disable(&self) {
        BtHost::le_sink_disable(self)
    }
}

impl Hid for BtHost {
    fn hid_enabled(&self) -> bool {
        BtHost::hid_enabled(self)
    }

    fn hid_sink(&self) -> Option<Arc<dyn InputSink>> {
        BtHost::hid_sink(self)
    }

    fn hid_counters(&self) -> &Arc<HidCounters> {
        BtHost::hid_counters(self)
    }

    fn hid_set_devices(&self, devices: Vec<[u8; 6]>, le_devices: Vec<LeAddr>) {
        BtHost::hid_set_devices(self, devices, le_devices)
    }

    fn hid_le_ready(&self) -> bool {
        BtHost::hid_le_ready(self)
    }

    fn hid_le_unavailable(&self) -> bool {
        BtHost::hid_le_unavailable(self)
    }

    fn hid_le_connect(&self, addr: LeAddr) -> Result<(), u8> {
        BtHost::hid_le_connect(self, addr)
    }

    fn hid_connect(&self, addr: [u8; 6]) -> Result<(), u8> {
        BtHost::hid_connect(self, addr)
    }

    fn hid_virtual_keyboard(&self, addr: Option<[u8; 6]>) {
        BtHost::hid_virtual_keyboard(self, addr)
    }

    fn hid_pairing_begin(&self, addr: [u8; 6], le: bool) -> u32 {
        BtHost::hid_pairing_begin(self, addr, le)
    }

    fn hid_pairing_end(&self, addr: [u8; 6], generation: Option<u32>) {
        BtHost::hid_pairing_end(self, addr, generation)
    }

    fn hid_connected(&self) -> Vec<[u8; 6]> {
        BtHost::hid_connected(self)
    }

    fn hid_profiler(&self) -> bt_api::HidProfilerSnapshot {
        BtHost::hid_profiler(self)
    }

    fn hid_profiler_reset(&self) {
        BtHost::hid_profiler_reset(self);
    }

    fn hid_le_interval_ms(&self) -> Option<f32> {
        BtHost::hid_le_interval_ms(self)
    }

    fn hid_request_le_interval(&self, addr: Option<[u8; 6]>, interval: u16) -> Result<usize, u8> {
        BtHost::hid_request_le_interval(self, addr, interval)
    }
}

impl Pairing for BtHost {
    fn forget_link_key(&self, addr: [u8; 6]) -> bool {
        BtHost::forget_link_key(self, addr)
    }

    fn take_pairing(&self, addr: [u8; 6], classic: bool, le: bool) -> Option<PairingBackup> {
        BtHost::take_pairing(self, addr, classic, le)
    }

    fn restore_pairing(&self, backup: &PairingBackup) -> Option<usize> {
        BtHost::restore_pairing(self, backup)
    }

    fn forget_le_bond(&self, addr: [u8; 6]) -> bool {
        BtHost::forget_le_bond(self, addr)
    }

    fn forget_link_key_only(&self, addr: [u8; 6]) -> bool {
        BtHost::forget_link_key_only(self, addr)
    }

    fn store_link_key(&self, addr: [u8; 6], key: [u8; 16], key_type: i32) -> bool {
        BtHost::store_link_key(self, addr, key, key_type)
    }

    fn le_keys(&self, addr: [u8; 6]) -> Option<Result<LeKeys, CtkdOutcome>> {
        BtHost::le_keys(self, addr)
    }

    fn add_le_bond(&self, classic: [u8; 6], bond: ImportedLeBond) -> Option<LeBondAdded> {
        BtHost::add_le_bond(self, classic, bond)
    }
}

impl Discovery for BtHost {
    fn scan(&self, seconds: u32) -> Vec<DiscoveredDevice> {
        BtHost::scan(self, seconds)
    }

    fn scan_with(&self, seconds: u32, on_found: &mut dyn FnMut(&[DiscoveredDevice])) -> Vec<DiscoveredDevice> {
        BtHost::scan_with(self, seconds, on_found)
    }

    fn stop_scan(&self) {
        BtHost::stop_scan(self)
    }

    fn scan_stopped(&self) -> bool {
        BtHost::scan_stopped(self)
    }

    fn le_survey(&self, seconds: u32) -> Option<Vec<NearbyLe>> {
        BtHost::le_survey(self, seconds)
    }

    fn remote_name(&self, addr: [u8; 6]) -> Option<String> {
        BtHost::remote_name(self, addr)
    }
}

impl LeCentral for BtHost {
    fn le_ready(&self) -> bool {
        BtHost::le_ready(self)
    }

    fn le_find(&self, addr: [u8; 6], timeout: Duration) -> Option<LeScanResult> {
        BtHost::le_find(self, addr, timeout)
    }

    fn le_find_any(&self, addrs: &[[u8; 6]], timeout: Duration) -> Option<(usize, LeScanResult)> {
        BtHost::le_find_any(self, addrs, timeout)
    }

    fn le_find_any_avoiding(
        &self,
        addrs: &[[u8; 6]],
        avoid: &[[u8; 6]],
        timeout: Duration,
    ) -> Option<(usize, LeScanResult)> {
        BtHost::le_find_any_avoiding(self, addrs, avoid, timeout)
    }

    fn le_find_any_quietly(&self, addrs: &[[u8; 6]], timeout: Duration) -> Option<(usize, LeScanResult)> {
        BtHost::le_find_any_quietly(self, addrs, timeout)
    }

    fn le_watch_returning(
        &self,
        addrs: &[[u8; 6]],
        timeout: Duration,
        stop: &dyn Fn() -> bool,
    ) -> Option<(usize, LeScanResult)> {
        BtHost::le_watch_returning(self, addrs, timeout, stop)
    }

    fn le_connect(&self, addr: LeAddr, name: &str, timeout: Duration) -> Result<LeDeviceId, String> {
        BtHost::le_connect(self, addr, name, timeout)
    }

    fn le_connect_within(
        &self,
        addr: LeAddr,
        name: &str,
        link: Duration,
        timeout: Duration,
    ) -> Result<LeDeviceId, String> {
        BtHost::le_connect_within(self, addr, name, link, timeout)
    }

    fn le_connect_bare(&self, addr: LeAddr, name: &str, timeout: Duration) -> Result<LeDeviceId, String> {
        BtHost::le_connect_bare(self, addr, name, timeout)
    }

    fn le_connect_with_keys(&self, addr: LeAddr, timeout: Duration) -> Result<LeDeviceId, String> {
        BtHost::le_connect_with_keys(self, addr, timeout)
    }

    fn le_disconnect_all(&self) {
        BtHost::le_disconnect_all(self)
    }

    fn le_cancelled(&self) -> bool {
        BtHost::le_cancelled(self)
    }

    fn le_set_link_interval(&self, device: LeDeviceId, interval: u16, timeout: u16) -> Result<(), u8> {
        BtHost::le_set_link_interval(self, device, interval, timeout)
    }

    fn le_down_reason(&self, device: LeDeviceId) -> Option<u8> {
        BtHost::le_down_reason(self, device)
    }

    fn le_link_interval(&self, device: LeDeviceId) -> Option<u16> {
        BtHost::le_link_interval(self, device)
    }

    fn le_known_sets(&self) -> Vec<(u32, Vec<[u8; 6]>)> {
        BtHost::le_known_sets(self)
    }

    fn le_remote_volume(&self) -> Option<u8> {
        BtHost::le_remote_volume(self)
    }

    fn le_request_volume(&self, level: u8) -> bool {
        BtHost::le_request_volume(self, level)
    }
}

impl Asha for BtHost {
    fn asha_ready(&self) -> bool {
        BtHost::asha_ready(self)
    }

    fn le_find_hearing_aid(
        &self,
        addr: [u8; 6],
        advert: Option<HearingAidAdvert>,
        timeout: Duration,
    ) -> Option<LeScanResult> {
        BtHost::le_find_hearing_aid(self, addr, advert, timeout)
    }

    fn le_connect_hearing_aid(
        &self,
        addr: LeAddr,
        name: &str,
        within: Duration,
        timeout: Duration,
        link: LeLinkParams,
    ) -> Result<LeDeviceId, (String, u8)> {
        BtHost::le_connect_hearing_aid(self, addr, name, within, timeout, link)
    }

    fn asha_prepare_link(&self, device: LeDeviceId) -> bool {
        BtHost::asha_prepare_link(self, device)
    }

    fn asha_link_interval(&self, device: LeDeviceId) -> Option<u16> {
        BtHost::asha_link_interval(self, device)
    }

    fn asha_volume_targets(&self, targets: Vec<(LeDeviceId, u16)>, volume: i8) {
        BtHost::asha_volume_targets(self, targets, volume)
    }

    fn asha_mute(&self, muted: bool) {
        BtHost::asha_mute(self, muted)
    }

    fn asha_open(&self, device: LeDeviceId, psm: u16, timeout: Duration) -> Result<Arc<dyn AshaLink>, String> {
        BtHost::asha_open(self, device, psm, timeout)
    }

    fn asha_close(&self, link: &dyn AshaLink) {
        BtHost::asha_close(self, link)
    }
}

impl A2dpSource for BtHost {
    fn connect(&self, addr: [u8; 6]) -> Result<RemoteSeps, ConnectFailure> {
        BtHost::connect(self, addr)
    }

    fn page_device(&self, addr: [u8; 6], cancelled: &dyn Fn() -> bool) -> Result<RemoteSeps, ConnectFailure> {
        BtHost::page_device(self, addr, cancelled)
    }

    fn connect_retrying(
        &self,
        addr: [u8; 6],
        cancelled: &dyn Fn() -> bool,
        on_retry: &mut dyn FnMut(u32, u32),
    ) -> Result<RemoteSeps, ConnectFailure> {
        BtHost::connect_retrying(self, addr, cancelled, on_retry)
    }

    fn last_connect_failure(&self) -> Option<ConnectFailure> {
        BtHost::last_connect_failure(self)
    }

    fn configure(&self, config: &SetConfiguration) -> Result<u16, ConfigureError> {
        BtHost::configure(self, config)
    }

    fn set_busy_start(&self, busy: Option<BusyStart>) {
        BtHost::set_busy_start(self, busy)
    }

    fn start_stream(&self) -> bool {
        BtHost::start_stream(self)
    }

    fn restart_stream(&self) -> bool {
        BtHost::restart_stream(self)
    }

    fn suspend_idle_stream(&self) -> bool {
        BtHost::suspend_idle_stream(self)
    }

    fn stop_stream(&self) {
        BtHost::stop_stream(self)
    }

    fn disconnect(&self) {
        BtHost::disconnect(self)
    }

    fn is_connected(&self) -> bool {
        BtHost::is_connected(self)
    }

    fn is_streaming(&self) -> bool {
        BtHost::is_streaming(self)
    }

    fn check_disconnected(&self) -> bool {
        BtHost::check_disconnected(self)
    }

    fn remote_caps(&self) -> RemoteSeps {
        BtHost::remote_caps(self)
    }

    fn reconnect(
        &self,
        rebuild: &dyn Fn(&RemoteSeps) -> Option<SetConfiguration>,
    ) -> Result<Reconnected, ReconnectError> {
        BtHost::reconnect(self, rebuild)
    }

    fn configure_and_start(
        &self,
        remote: RemoteSeps,
        before: &SetConfiguration,
        rebuild: &dyn Fn(&RemoteSeps) -> Option<SetConfiguration>,
    ) -> Result<Reconnected, ReconnectError> {
        BtHost::configure_and_start(self, remote, before, rebuild)
    }

    fn set_media_payload_limit(&self, limit: u16) {
        BtHost::set_media_payload_limit(self, limit)
    }

    fn take_media_sink(&self) -> Option<MediaSink> {
        BtHost::take_media_sink(self)
    }

    fn return_media_sink(&self, sink: MediaSink) {
        BtHost::return_media_sink(self, sink)
    }
}

impl Avrcp for BtHost {
    fn remote_volume(&self) -> Option<u8> {
        BtHost::remote_volume(self)
    }

    fn volume_watch(&self) -> VolumeWatch {
        BtHost::volume_watch(self)
    }

    fn request_volume(&self, volume: u8) {
        BtHost::request_volume(self, volume)
    }

    fn set_restore_volume(&self, volume: Option<u8>) {
        BtHost::set_restore_volume(self, volume)
    }

    fn set_media_keys(&self, enabled: bool) {
        BtHost::set_media_keys(self, enabled)
    }
}

impl Outputs for BtHost {
    fn output_connect(&self, addr: [u8; 6], control: bool) -> Result<OutputStream, ConnectFailure> {
        BtHost::output_connect(self, addr, control)
    }

    fn output_configure(&self, slot: usize, config: &SetConfiguration) -> Result<u16, ConfigureError> {
        BtHost::output_configure(self, slot, config)
    }

    fn output_start(&self, slot: usize) -> bool {
        BtHost::output_start(self, slot)
    }

    fn output_set_volume(&self, slot: usize, volume: u8) {
        BtHost::output_set_volume(self, slot, volume)
    }

    fn output_link(&self, slot: usize) -> OutputLink {
        BtHost::output_link(self, slot)
    }

    fn output_close(&self, slot: usize) {
        BtHost::output_close(self, slot)
    }
}

impl Links for BtHost {
    fn link_age(&self, addr: [u8; 6]) -> Option<Duration> {
        BtHost::link_age(self, addr)
    }

    fn device_came_back(&self, addr: [u8; 6]) -> bool {
        BtHost::device_came_back(self, addr)
    }

    fn link_came_up(&self) -> Option<[u8; 6]> {
        BtHost::link_came_up(self)
    }

    fn take_link_from_device(&self, addr: [u8; 6]) -> bool {
        BtHost::take_link_from_device(self, addr)
    }

    fn lost_to_the_device(&self) -> bool {
        BtHost::lost_to_the_device(self)
    }

    fn drop_acl_link(&self, timeout: Duration) {
        BtHost::drop_acl_link(self, timeout)
    }

    fn release_classic_link(&self, addr: [u8; 6]) -> bool {
        BtHost::release_classic_link(self, addr)
    }

    fn set_afh_policy(&self, policy: &str) {
        BtHost::set_afh_policy(self, policy)
    }

    fn has_link_key(&self, addr: [u8; 6]) -> bool {
        BtHost::has_link_key(self, addr)
    }

    fn has_other_link_came_up(&self, addr: [u8; 6]) -> bool {
        BtHost::has_other_link_came_up(self, addr)
    }

    fn refresh_afh(&self) {
        BtHost::refresh_afh(self);
    }
}

impl Adapter for BtHost {
    fn stats(&self) -> &Arc<LinkStats> {
        BtHost::stats(self)
    }

    fn take_events(&self) -> Option<mpsc::Receiver<HostEvent>> {
        BtHost::take_events(self)
    }

    fn canceller(&self) -> Canceller {
        BtHost::canceller(self)
    }

    fn cancel_pending_waits(&self) {
        BtHost::cancel_pending_waits(self)
    }

    fn stalled(&self) -> bool {
        BtHost::stalled(self)
    }

    fn controller_responds(&self, timeout: Duration) -> bool {
        BtHost::controller_responds(self, timeout)
    }

    fn realtek_rom_firmware(&self) -> bool {
        BtHost::realtek_rom_firmware(self)
    }

    fn hci_version(&self) -> Option<u8> {
        BtHost::hci_version(self)
    }

    fn controller_company(&self) -> Option<u16> {
        BtHost::controller_company(self)
    }

    fn le_audio_capable(&self) -> bool {
        BtHost::le_audio_capable(self)
    }

    fn shutdown(&self) {
        BtHost::shutdown(self)
    }

    fn shutdown_lost(&self) {
        BtHost::shutdown_lost(self)
    }
}
