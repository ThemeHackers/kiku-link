//! The broadcast source (Auracast): the role [`Auracast`]. Its
//! configuration and plan are le-audio's.

use le_audio::broadcast::{BroadcastConfig, BroadcastGroup};
use le_audio::plan::StreamPlan;
use le_audio::sdu_queue::SduSet;

use crate::le_stream::LeStreamStarted;

/// Why [`Auracast::le_reconfigure_broadcast`] did not change the
/// broadcast
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeReconfigureError {
    /// Nothing was changed: the broadcast goes on as it was (its BIGs are
    /// being set up again just now, the SDUs do not fit, another layout)
    Refused(String),
    /// The BIGs did not come back: the broadcast is ending
    /// ([`Auracast::le_stop_broadcast`] finishes it)
    Failed(String),
}

/// The broadcast source (Auracast, developer mode): the PC sends to every
/// receiver that listens. Nothing needs to be connected.
pub trait Auracast: Send + Sync {
    /// Starts a broadcast: advertising with the announcements and the BASE, a
    /// BIG with one BIS per channel of `le_audio::broadcast::plan(&config)`,
    /// ISO sending. Returns once audio may flow; push the SDU sets into the
    /// returned sink. `silence` gives the plan's encoded silence set for
    /// underruns. Err: why (no ISO buffers, the adapter cannot advertise or
    /// create the BIG, timeout).
    fn le_start_broadcast(
        &self,
        config: BroadcastConfig,
        silence: &dyn Fn(&StreamPlan) -> SduSet,
    ) -> Result<LeStreamStarted, String>;

    /// The running broadcast at another configuration of the same
    /// broadcasts and BIS (another quality or latency): the advertising and
    /// its periodic train stay, the BASE and the BIGs are replaced (a gap
    /// of about the time the BIGs take to come up). Push the SDU sets into
    /// the returned sink from then on. Err: why. Refused (no broadcast, its
    /// BIGs not sending just now, another layout, the SDUs do not fit):
    /// nothing was changed, the broadcast and its sink go on. Failed (a BIG
    /// that did not come back): the broadcast is ending, le_stop_broadcast
    /// finishes it.
    fn le_reconfigure_broadcast(
        &self,
        config: BroadcastConfig,
        silence: &dyn Fn(&StreamPlan) -> SduSet,
    ) -> Result<LeStreamStarted, LeReconfigureError>;

    /// Ends the broadcast: LE Terminate BIG, advertising off (waits up to
    /// 8 s)
    fn le_stop_broadcast(&self);

    /// The broadcasts of the running broadcast once its BIGs are up (name,
    /// SID, Broadcast_ID, BIS); empty otherwise
    fn le_broadcast_groups(&self) -> Vec<BroadcastGroup>;

    /// The running broadcast's BIGs are up and sending: false before they
    /// are, while they are set up again (slow sending, another
    /// configuration) and while it stops
    fn le_broadcast_streaming(&self) -> bool;

    /// Play (0x01) or Pause (0x02) on the PC's player, as a receiver's Media
    /// Control Point write would
    fn le_player_command(&self, from: [u8; 6], op: u8) -> bool;

    /// A receiver unmuted from the app: shown playing again if its own Pause
    /// was kept to it (it comes back to its BIS on that)
    fn le_resume_receiver(&self, from: [u8; 6]) -> bool;
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use le_audio::sdu_queue::SduQueue;
    use media_queue::LeSduSink;

    use super::*;
    use crate::le_stream::LeStreamStatus;

    /// A host with no stack behind it: a broadcast is on air once started
    #[derive(Default)]
    struct Fake {
        running: Mutex<Option<BroadcastConfig>>,
        queue: Arc<Mutex<SduQueue>>,
    }

    impl Auracast for Fake {
        fn le_start_broadcast(
            &self,
            config: BroadcastConfig,
            silence: &dyn Fn(&StreamPlan) -> SduSet,
        ) -> Result<LeStreamStarted, String> {
            let plan = le_audio::broadcast::plan(&config);
            let set = silence(&plan);
            assert_eq!(set.len(), plan.cis.len());
            self.queue.lock().unwrap().configure(1, set);
            *self.running.lock().unwrap() = Some(config);
            let summary = le_audio::broadcast::describe(&plan);
            let status = LeStreamStatus { active: true, plan, devices: Vec::new(), summary };
            Ok(LeStreamStarted { status, sink: LeSduSink::new(self.queue.clone()), rx: None })
        }

        fn le_reconfigure_broadcast(
            &self,
            config: BroadcastConfig,
            silence: &dyn Fn(&StreamPlan) -> SduSet,
        ) -> Result<LeStreamStarted, LeReconfigureError> {
            if !self.le_broadcast_streaming() {
                return Err(LeReconfigureError::Refused("no broadcast".into()));
            }
            self.le_start_broadcast(config, silence).map_err(LeReconfigureError::Failed)
        }

        fn le_stop_broadcast(&self) {
            *self.running.lock().unwrap() = None;
        }

        fn le_broadcast_groups(&self) -> Vec<BroadcastGroup> {
            self.running.lock().unwrap().as_ref().map(le_audio::broadcast::groups).unwrap_or_default()
        }

        fn le_broadcast_streaming(&self) -> bool {
            self.running.lock().unwrap().is_some()
        }

        fn le_player_command(&self, _: [u8; 6], op: u8) -> bool {
            matches!(op, 0x01 | 0x02)
        }

        fn le_resume_receiver(&self, _: [u8; 6]) -> bool {
            false
        }
    }

    fn config(name: &str) -> BroadcastConfig {
        BroadcastConfig {
            name: name.into(),
            code: None,
            preset: le_audio::broadcast::find_preset(le_audio::broadcast::DEFAULT_PRESET).unwrap(),
            rear_preset: None,
            layout: le_audio::broadcast::BroadcastLayout::Stereo,
            broadcast_id: 0x123456,
        }
    }

    #[test]
    fn a_broadcast_runs_over_a_host_without_a_stack() {
        let fake = Fake::default();
        let host: &dyn Auracast = &fake;
        let silence = |plan: &StreamPlan| vec![vec![0; usize::from(plan.max_octets())]; plan.cis.len()];
        let refused = host.le_reconfigure_broadcast(config("Room"), &silence).map(|_| ());
        assert!(matches!(refused, Err(LeReconfigureError::Refused(_))));
        let started = host.le_start_broadcast(config("Room"), &silence).unwrap();
        started.sink.push(silence(&started.status.plan));
        assert_eq!(fake.queue.lock().unwrap().len(), 1);
        assert_eq!(host.le_broadcast_groups()[0].name, "Room");
        host.le_reconfigure_broadcast(config("Hall"), &silence).unwrap();
        assert_eq!(host.le_broadcast_groups()[0].name, "Hall");
        host.le_stop_broadcast();
        assert!(!host.le_broadcast_streaming() && host.le_broadcast_groups().is_empty());
    }
}
