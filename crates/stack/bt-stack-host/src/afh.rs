//! The channels Bluetooth leaves to Wi-Fi. Which ones is for the caller to
//! choose, who knows the PC's Wi-Fi; this asks on a thread of its own, as
//! the answer may take a while, and hands changes to the controller.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use bt_stack::Stack;
use media_queue::LinkStats;

use crate::state::lock;

/// The Wi-Fi in use changes without a word: asked again this often
const EVERY: Duration = Duration::from_secs(30);
/// Every channel usable: takes back what was set (bit 79 is reserved)
const ALL: [u8; 10] = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F];

/// What the controller is told
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelChoice {
    /// Bit n: Bluetooth channel n may be used
    pub map: [u8; 10],
    pub usable: u32,
    /// The Wi-Fi channels avoided, for the log and the UI
    pub avoided: String,
}

/// Chooses the channels for a policy (`Links::set_afh_policy`)
pub trait ChannelChooser: Send {
    /// None: leave it to the controller
    fn choose(&mut self, policy: &str) -> Option<ChannelChoice>;
}

impl<F: FnMut(&str) -> Option<ChannelChoice> + Send> ChannelChooser for F {
    fn choose(&mut self, policy: &str) -> Option<ChannelChoice> {
        self(policy)
    }
}

struct Wanted {
    policy: String,
    changed: bool,
    end: bool,
}

pub struct Worker {
    wanted: Arc<(Mutex<Wanted>, Condvar)>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Worker {
    pub fn start(mut chooser: Box<dyn ChannelChooser>, stack: Arc<Stack>, stats: Arc<LinkStats>) -> Worker {
        let wanted = Wanted { policy: "auto".into(), changed: true, end: false };
        let wanted = Arc::new((Mutex::new(wanted), Condvar::new()));
        let shared = wanted.clone();
        let run = move || {
            let mut sent: Option<[u8; 10]> = None;
            while let Some(policy) = next(&shared) {
                let choice = chooser.choose(&policy);
                stats.with_radio(|r| {
                    r.afh_usable = choice.as_ref().map(|c| c.usable);
                    r.afh_avoided = choice.as_ref().map(|c| c.avoided.clone()).unwrap_or_default();
                });
                let map = choice.as_ref().map(|c| c.map);
                if map != sent {
                    stack.set_afh_channels(map.unwrap_or(ALL));
                    tracing::info!(
                        "AFH host classification: {}",
                        match &choice {
                            Some(c) => format!("avoid Wi-Fi {} ({} of 79 channels usable)", c.avoided, c.usable),
                            None => "cleared".into(),
                        }
                    );
                    sent = map;
                }
            }
        };
        let thread = std::thread::Builder::new().name("bt-afh".into()).spawn(run);
        if let Err(e) = &thread {
            tracing::warn!("AFH: no thread ({e}), the controller decides alone");
        }
        Worker { wanted, thread: Mutex::new(thread.ok()) }
    }

    pub fn set_policy(&self, policy: &str) {
        let mut w = lock(&self.wanted.0);
        if w.policy != policy {
            tracing::debug!("AFH policy: {:?} -> {policy:?}", w.policy);
            w.policy = policy.into();
            w.changed = true;
            self.wanted.1.notify_all();
        }
    }

    /// Ends the thread, without waiting for a choice under way
    pub fn stop(&self) {
        lock(&self.wanted.0).end = true;
        self.wanted.1.notify_all();
        drop(lock(&self.thread).take());
    }
}

/// The policy to go by, when it changed or time is up. None: the end.
fn next(wanted: &(Mutex<Wanted>, Condvar)) -> Option<String> {
    let idle = |w: &mut Wanted| !w.changed && !w.end;
    let guard = lock(&wanted.0);
    let (mut w, _) = wanted.1.wait_timeout_while(guard, EVERY, idle).unwrap_or_else(|e| e.into_inner());
    w.changed = false;
    (!w.end).then(|| w.policy.clone())
}
