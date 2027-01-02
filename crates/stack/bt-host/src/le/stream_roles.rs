//! bt-api's LE Audio stream roles on [`BtHost`]: broadcasts ([`Auracast`])
//! and streams to devices ([`LeUnicast`]). The other roles are in
//! bt_api_impl.rs.

use std::time::Duration;

use bt_api::{Auracast, LeUnicast};
use le_audio::broadcast::{BroadcastConfig, BroadcastGroup};
use le_audio::plan::StreamPlan;
use le_audio::sdu_queue::SduSet;

use crate::{BtHost, LeDeviceId, LeReconfigureError, LeStreamRequest, LeStreamStarted, LeStreamStats};

impl Auracast for BtHost {
    fn le_start_broadcast(
        &self,
        config: BroadcastConfig,
        silence: &dyn Fn(&StreamPlan) -> SduSet,
    ) -> Result<LeStreamStarted, String> {
        BtHost::le_start_broadcast(self, config, silence)
    }

    fn le_reconfigure_broadcast(
        &self,
        config: BroadcastConfig,
        silence: &dyn Fn(&StreamPlan) -> SduSet,
    ) -> Result<LeStreamStarted, LeReconfigureError> {
        BtHost::le_reconfigure_broadcast(self, config, silence)
    }

    fn le_stop_broadcast(&self) {
        BtHost::le_stop_broadcast(self)
    }

    fn le_broadcast_groups(&self) -> Vec<BroadcastGroup> {
        BtHost::le_broadcast_groups(self)
    }

    fn le_broadcast_streaming(&self) -> bool {
        BtHost::le_broadcast_streaming(self)
    }

    fn le_player_command(&self, from: [u8; 6], op: u8) -> bool {
        BtHost::le_player_command(self, from, op)
    }

    fn le_resume_receiver(&self, from: [u8; 6]) -> bool {
        BtHost::le_resume_receiver(self, from)
    }
}

impl LeUnicast for BtHost {
    fn le_iso_buffers(&self) -> (u16, u8) {
        BtHost::le_iso_buffers(self)
    }

    fn le_start_stream(
        &self,
        devices: Vec<LeDeviceId>,
        request: LeStreamRequest,
        silence: &dyn Fn(&StreamPlan) -> SduSet,
    ) -> Result<LeStreamStarted, String> {
        BtHost::le_start_stream(self, devices, request, silence)
    }

    fn le_stop_stream(&self) {
        BtHost::le_stop_stream(self)
    }

    fn le_stream_lost(&self) -> bool {
        BtHost::le_stream_lost(self)
    }

    fn le_duplex_failed(&self) -> bool {
        BtHost::le_duplex_failed(self)
    }

    fn le_vendor_duplex_failed(&self) -> bool {
        BtHost::le_vendor_duplex_failed(self)
    }

    fn le_split_failed(&self) -> bool {
        BtHost::le_split_failed(self)
    }

    fn le_short_frames_failed(&self) -> bool {
        BtHost::le_short_frames_failed(self)
    }

    fn le_stream_dropped(&self) -> Vec<LeDeviceId> {
        BtHost::le_stream_dropped(self)
    }

    fn le_set_members_missing(&self) -> u32 {
        BtHost::le_set_members_missing(self)
    }

    fn le_set_member_wait(&self, wait: Option<Duration>) {
        BtHost::le_set_member_wait(self, wait)
    }

    fn le_supported_presets(&self) -> (Vec<String>, Vec<String>) {
        BtHost::le_supported_presets(self)
    }

    fn le_stream_stats(&self) -> LeStreamStats {
        BtHost::le_stream_stats(self)
    }

    fn le_set_low_latency(&self, on: bool) {
        BtHost::le_set_low_latency(self, on)
    }
}
