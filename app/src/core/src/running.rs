//! What a core that keeps running consists of, whatever shows it: the tray
//! of its own process (resident.rs), the session agent's (headless.rs), or
//! nothing (portable/headless.rs).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use bt_hci::capture::HciCapture;
use hci_transport::UsbSelector;
use kikulink_core::{Service, ServiceEvent, ServiceOptions};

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
                while let Ok(e) = events.recv() {
                    state.on_service_event(e);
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
    if let Ok(devices) = session_host::devices::render_devices() {
        state.watch_cables(&devices);
    }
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

/// The IPC's thread: the sampler, and `serve` with the state until the
/// process ends
pub(crate) fn spawn_ipc<F: Future<Output = ()>>(
    state: Arc<CoreState>,
    serve: impl FnOnce(Arc<CoreState>) -> F + Send + 'static,
) {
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
                tokio::spawn(crate::sampler::sampler(state.clone()));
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
