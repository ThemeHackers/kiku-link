//! LE Audio streams to connected devices: the role [`LeUnicast`]. The
//! request and the plan are le-audio's.

use std::time::Duration;

use le_audio::plan::StreamPlan;
use le_audio::sdu_queue::SduSet;

use crate::le::LeDeviceId;
use crate::le_stream::{LeStreamRequest, LeStreamStarted, LeStreamStats};

/// LE Audio streams to connected devices ([`crate::LeCentral`]): planned from
/// what the devices offer, set up, and what became of them.
pub trait LeUnicast: Send + Sync {
    /// ISO buffers of the controller: (ISO_Data_Packet_Length,
    /// Total_Num_ISO_Data_Packets). (0, 0): no ISO support,
    /// [`LeUnicast::le_start_stream`] refuses.
    fn le_iso_buffers(&self) -> (u16, u8);

    /// Plans and sets up the unicast stream to `devices` (connected and
    /// ready): the jitter buffer (with the encoded silence set
    /// `silence(&plan)` gives: one silent SDU per CIS), the BAP procedure,
    /// ISO sending. Returns once audio may flow; push the SDU sets into the
    /// returned sink. Err: why ("adapter does not support LE Audio (no ISO
    /// buffers)", no common configuration, a step that failed or timed out).
    fn le_start_stream(
        &self,
        devices: Vec<LeDeviceId>,
        request: LeStreamRequest,
        silence: &dyn Fn(&StreamPlan) -> SduSet,
    ) -> Result<LeStreamStarted, String>;

    /// Disable / release the ASEs, remove the CIG (devices stay connected;
    /// waits up to 8 s)
    fn le_stop_stream(&self);

    /// True once after a device or CIS of the running stream was lost (the
    /// session stops and sets the stream up again)
    fn le_stream_lost(&self) -> bool;

    /// The last [`LeUnicast::le_start_stream`] failed while setting up the
    /// sinks apart from the microphone (`duplex_sinks` of the request, e.g.
    /// the Game context next to a 16 kHz microphone): the same request with
    /// `duplex_refused` is worth another try
    fn le_duplex_failed(&self) -> bool;

    /// The last [`LeUnicast::le_start_stream`] failed while setting up the
    /// vendor Game Mode duplex the planner streams on its own (game_48 next
    /// to game_mic): the same request with `vendor_duplex_refused` is worth
    /// another try. Never set together with [`LeUnicast::le_duplex_failed`].
    fn le_vendor_duplex_failed(&self) -> bool {
        false
    }

    /// The last [`LeUnicast::le_start_stream`] failed with a device's two
    /// channels over two CIS, and a preset fits them into one: the same
    /// request with `one_cis_per_device` is worth another try
    fn le_split_failed(&self) -> bool;

    /// The last [`LeUnicast::le_start_stream`] failed with a 7.5 ms preset
    /// that LC3 LL put first (`short_frames_first`): the same request with
    /// `short_frames_refused` is worth another try
    fn le_short_frames_failed(&self) -> bool;

    /// Devices of the running stream that went away while the others play
    /// on (an earbud put in its case), and one that ended the stream with
    /// its ASE; cleared when a stream starts
    fn le_stream_dropped(&self) -> Vec<LeDeviceId>;

    /// Members of the last stream's coordinated sets left out (not found,
    /// or down): it plays on the others, e.g. one earbud of two
    fn le_set_members_missing(&self) -> u32;

    /// How long the stream set-ups from now on look for the members of a
    /// coordinated set that are not connected: None, the stack's own 10 s;
    /// zero, not at all (the stream goes to the members connected). Until
    /// the stack ends.
    fn le_set_member_wait(&self, wait: Option<Duration>);

    /// The presets the last planned stream's devices allow (their PAC
    /// records): the sinks', the microphone's; empty before any
    fn le_supported_presets(&self) -> (Vec<String>, Vec<String>);

    /// Counters of the running (or last) stream
    fn le_stream_stats(&self) -> LeStreamStats;

    /// Low latency (GMAP): read when a stream is set up. Off by default;
    /// until the stack ends (set it after each start).
    fn le_set_low_latency(&self, on: bool);
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use le_audio::broadcast::{BroadcastConfig, BroadcastLayout};
    use le_audio::sdu_queue::SduQueue;
    use media_queue::LeSduSink;

    use super::*;
    use crate::le_stream::LeStreamStatus;

    /// A host with no stack behind it: a stream starts with 10 ms frames
    /// only, and its device can go away
    #[derive(Default)]
    struct Fake {
        queue: Arc<Mutex<SduQueue>>,
        short_frames: Mutex<bool>,
        lost: Mutex<bool>,
    }

    /// Two CIS, planned as a stereo broadcast is (any plan will do)
    fn plan() -> StreamPlan {
        le_audio::broadcast::plan(&BroadcastConfig {
            name: "Fake".into(),
            code: None,
            preset: le_audio::broadcast::find_preset(le_audio::broadcast::DEFAULT_PRESET).unwrap(),
            rear_preset: None,
            layout: BroadcastLayout::Stereo,
            broadcast_id: 1,
        })
    }

    impl LeUnicast for Fake {
        fn le_iso_buffers(&self) -> (u16, u8) {
            (251, 12)
        }

        fn le_start_stream(
            &self,
            devices: Vec<LeDeviceId>,
            request: LeStreamRequest,
            silence: &dyn Fn(&StreamPlan) -> SduSet,
        ) -> Result<LeStreamStarted, String> {
            let short = request.short_frames_first && !request.short_frames_refused;
            *self.short_frames.lock().unwrap() = short;
            if short {
                return Err("Config QoS failed".into());
            }
            let plan = plan();
            self.queue.lock().unwrap().configure(1, silence(&plan));
            let status = LeStreamStatus { active: true, summary: plan.describe(), plan, devices };
            Ok(LeStreamStarted { status, sink: LeSduSink::new(self.queue.clone()), rx: None })
        }

        fn le_stop_stream(&self) {
            *self.lost.lock().unwrap() = true;
        }

        fn le_stream_lost(&self) -> bool {
            std::mem::take(&mut self.lost.lock().unwrap())
        }

        fn le_duplex_failed(&self) -> bool {
            false
        }

        fn le_split_failed(&self) -> bool {
            false
        }

        fn le_short_frames_failed(&self) -> bool {
            *self.short_frames.lock().unwrap()
        }

        fn le_stream_dropped(&self) -> Vec<LeDeviceId> {
            Vec::new()
        }

        fn le_set_members_missing(&self) -> u32 {
            0
        }

        fn le_set_member_wait(&self, _: Option<Duration>) {}

        fn le_supported_presets(&self) -> (Vec<String>, Vec<String>) {
            (vec![plan().preset.name.to_string()], Vec::new())
        }

        fn le_stream_stats(&self) -> LeStreamStats {
            LeStreamStats { sets_encoded: self.queue.lock().unwrap().len() as u64, ..Default::default() }
        }

        fn le_set_low_latency(&self, _: bool) {}
    }

    #[test]
    fn a_stream_is_tried_again_and_plays_over_a_host_without_a_stack() {
        let host: &dyn LeUnicast = &Fake::default();
        let silence = |plan: &StreamPlan| vec![vec![0; usize::from(plan.max_octets())]; plan.cis.len()];
        let mut request = LeStreamRequest { short_frames_first: true, ..Default::default() };
        assert!(host.le_start_stream(vec![LeDeviceId(0)], request.clone(), &silence).is_err());
        assert!(host.le_short_frames_failed());
        request.short_frames_refused = true;
        let started = host.le_start_stream(vec![LeDeviceId(0)], request, &silence).unwrap();
        started.sink.push(silence(&started.status.plan));
        assert_eq!(host.le_stream_stats().sets_encoded, 1);
        host.le_stop_stream();
        assert!(host.le_stream_lost() && !host.le_stream_lost());
    }
}
