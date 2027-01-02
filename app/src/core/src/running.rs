//! What a core that keeps running consists of, whatever shows it: the tray
//! of its own process (resident.rs), the session agent's (headless.rs), or
//! nothing (portable/headless.rs).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use bt_hci::capture::HciCapture;
use hci_transport::UsbSelector;
use kikulink_core::{Service, ServiceEvent, ServiceOptions};
use tokio::sync::watch;

use crate::state::CoreState;

/// Quiet time after a change to the audio devices before they are read
const AUDIO_ENDPOINTS_SETTLE: Duration = Duration::from_millis(500);

/// How long a core started again after a restore or reset waits for the
/// one before it to exit (it releases the adapter first)
pub(crate) const RESTART_WAIT: Duration = Duration::from_secs(30);

/// The core service on the adapter of the settings in `config_dir`
#[cfg(windows)]
pub(crate) fn service(config_dir: PathBuf, events: Sender<ServiceEvent>) -> Arc<Service> {
    service_on(Default::default(), config_dir, events)
}

/// The same on the adapter `usb` names, if it names one
pub(crate) fn service_on(usb: UsbSelector, config_dir: PathBuf, events: Sender<ServiceEvent>) -> Arc<Service> {
    let capture = HciCapture::new();
    crate::know_saved_names(&capture, &config_dir);
    let options = ServiceOptions { config_dir, hci_tcp: None, capture, afh: None, usb };
    Arc::new(Service::new(options, events))
}

/// Keeps `state` up to date: the audio devices, the service's `events`, the
/// adapters, and the headphones that connect by themselves
pub(crate) fn watch(state: &Arc<CoreState>, events: Receiver<ServiceEvent>) {
    {
        let state = state.clone();
        std::thread::Builder::new()
            .name("audio-endpoints".into())
            .spawn(move || watch_audio_endpoints(&state))
            .expect("spawning the audio endpoint thread");
    }
    {
        let state = state.clone();
        std::thread::Builder::new()
            .name("service-events".into())
            .spawn(move || {
                #[cfg(not(windows))]
                while let Ok(e) = events.recv() {
                    state.on_service_event(e);
                }
                #[cfg(windows)]
                {
                    use std::time::Instant;
                    let interval = Duration::from_secs(5);
                    let mut check = Instant::now() + interval;
                    loop {
                        let transition = match events.recv_timeout(check.saturating_duration_since(Instant::now())) {
                            Ok(e) => {
                                let change = matches!(e, ServiceEvent::State(..));
                                state.on_service_event(e);
                                change
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => false,
                        };
                        if transition || Instant::now() >= check {
                            state.refresh_audio_priority();
                            check = Instant::now() + interval;
                        }
                    }
                }
            })
            .expect("spawning the service event thread");
    }
    #[cfg(windows)]
    {
        let state = state.clone();
        std::thread::Builder::new()
            .name("wireless-watch".into())
            .spawn(move || crate::resident::watch_wireless_environment(&state))
            .expect("spawning the wireless watch thread");
    }
    let initial_settings = state.service.settings();
    state.service.apply_low_latency(initial_settings.le_audio_low_latency);
    #[cfg(windows)]
    crate::processes::apply_process_tuning(state);
    #[cfg(windows)]
    {
        let state = state.clone();
        std::thread::Builder::new()
            .name("automation-watch".into())
            .spawn(move || crate::state::watch_automation(&state))
            .expect("spawning the automation watch thread");
    }
    state.watch_idle_listen();
    state.watch_adapters();
    state.watch_le_returning();
}

/// The system's audio devices: the cables there at start, then every change
/// (a cable installed by its own setup, outside KikuLink), a burst of
/// them (one install adds several devices) taken as one
fn watch_audio_endpoints(state: &Arc<CoreState>) {
    let _ = state.look_at_outputs();
    let (tx, rx) = mpsc::channel::<()>();
    // In this process, or in the session agent (watched again by each new one)
    let _watch = match session_host::endpoints::watch_endpoints(move || {
        let _ = tx.send(());
    }) {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!("audio endpoints: not watched: {e}");
            return;
        }
    };
    while rx.recv().is_ok() {
        while rx.recv_timeout(AUDIO_ENDPOINTS_SETTLE).is_ok() {}
        tracing::debug!("audio endpoints changed");
        state.audio_endpoints_changed();
    }
}

/// The core's state for the IPC's thread, which runs before there is one:
/// reading the adapters takes seconds on a busy PC, and a client that finds
/// no pipe takes the core for missing. A client is welcomed at once; its
/// snapshot and its requests wait for [`Starting::ready`], so none ever sees
/// a state without the adapters.
#[derive(Clone)]
pub(crate) struct Starting(watch::Receiver<Option<Arc<CoreState>>>);

/// The other end of [`Starting`], for the thread that starts the core
pub(crate) struct Start {
    state: watch::Sender<Option<Arc<CoreState>>>,
    since: Instant,
}

impl Starting {
    pub(crate) fn new() -> (Start, Starting) {
        let (state, starting) = watch::channel(None);
        (Start { state, since: Instant::now() }, Starting(starting))
    }

    /// The state once the core has started; None when it ended before that
    pub(crate) async fn ready(&self) -> Option<Arc<CoreState>> {
        let mut state = self.0.clone();
        state.wait_for(Option::is_some).await.ok()?.clone()
    }
}

/// A core that has started
impl From<Arc<CoreState>> for Starting {
    fn from(state: Arc<CoreState>) -> Starting {
        Starting(watch::channel(Some(state)).1)
    }
}

impl Start {
    /// Everything runs: the clients get `state` from here on
    pub(crate) fn done(self, state: &Arc<CoreState>) {
        tracing::info!("IPC: ready for clients, {} ms after the start began", self.since.elapsed().as_millis());
        self.state.send_replace(Some(state.clone()));
    }
}

/// The IPC's thread: `serve` until the process ends, and the sampler once
/// the core has started
pub(crate) fn spawn_ipc<F: Future<Output = ()>>(state: Starting, serve: impl FnOnce(Starting) -> F + Send + 'static) {
    std::thread::Builder::new()
        .name("ipc".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    tracing::error!("IPC runtime: {e}");
                    return;
                }
            };
            rt.block_on(async move {
                let started = state.clone();
                tokio::spawn(async move {
                    if let Some(state) = started.ready().await {
                        crate::sampler::sampler(state).await;
                    }
                });
                serve(state).await;
            });
        })
        .expect("spawning the IPC thread");
}

/// Streaming stops and the adapter is released, before the process exits
pub(crate) fn shut_down(state: &CoreState) {
    tracing::info!("exiting");
    state.stop_watching_adapters();
    state.service.shutdown();
}

/// Settings > Restore or Reset all, after [`shut_down`]: the files change
/// once nothing holds them, then the core starts again
pub(crate) fn apply_settings_change() {
    if let Some(change) = crate::settings_backup::take() {
        crate::settings_backup::apply(&kikulink_core::paths::config_dir(), &change);
        crate::settings_backup::start_again();
    }
}
