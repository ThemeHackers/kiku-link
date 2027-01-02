//! What the screens ask of the program around them: its version, opening
//! pages and folders, saving a file, the in-app update, the service add-on;
//! and the connection of ui-host as the store's transport.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{App, AppContext as _, ClipboardItem, Entity, Global, Task};
use ipc::ErrorInfo;
use serde_json::Value;
use tokio::sync::oneshot;
use ui_host::service::{Outcome, Route};
use ui_host::update::Phase;

use crate::app::{self, NoticeKind};
use crate::core::{ConnStatus, Transport};
use crate::offers::Offers;

/// The UI's own version
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The in-app update (ui_host::update::Phase)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdatePhase {
    Unavailable {
        reason: UpdateUnavailable,
    },
    Idle,
    Downloading {
        version: String,
        downloaded: u64,
        total: Option<u64>,
    },
    /// Downloaded and verified; installed as soon as nothing streams
    Waiting {
        version: String,
    },
    Installing {
        version: String,
    },
    Failed {
        code: String,
        detail: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateUnavailable {
    /// Nothing installed to update
    Portable,
    /// Built without the updater key
    Unsigned,
}

/// The service add-on (ui_host::service::Route)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceState {
    NotAdded,
    Running {
        version: String,
    },
    Stopped {
        version: String,
    },
    NeedsUpdate {
        version: String,
    },
    /// Newer than the app: the app needs the update
    AppOlder {
        version: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceAction {
    Install,
    Update,
    Remove,
}

/// How a set-up ended
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceOutcome {
    Done,
    /// The service was removed, but not all of its data
    DataLeft,
    /// The user answered No on Windows' prompt
    Declined,
    /// The set-up tool's exit code
    Failed {
        code: u32,
    },
    NotStarted {
        detail: String,
    },
}

/// How a set-up ended, and the state after it
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceSetupResult {
    pub outcome: ServiceOutcome,
    pub service: ServiceState,
}

/// What changes while the program runs; views observe it (`host::state(cx)`)
pub struct HostState {
    pub update: UpdatePhase,
}

struct Globals {
    state: Entity<HostState>,
    /// None with the demo core: nothing to update, no service to set up
    host: Option<Arc<ui_host::Host>>,
    offers: Offers,
}
impl Global for Globals {}

pub fn init(host: Option<Arc<ui_host::Host>>, cx: &mut App) {
    let update = match &host {
        Some(h) => h.update_phase().into(),
        None => UpdatePhase::Unavailable { reason: UpdateUnavailable::Portable },
    };
    let state = cx.new(|_| HostState { update });
    // The tests see one system's screens wherever they run
    let offers = if cfg!(test) {
        Offers::WINDOWS
    } else {
        Offers { voice: crate::system::has_voice(), ..crate::system::OFFERS }
    };
    cx.set_global(Globals { state, host, offers });
}

/// What this system has of the things a screen can offer
pub fn offers(cx: &App) -> Offers {
    let mut offers = cx.global::<Globals>().offers;
    let snap = app::core(cx).read(cx).snap();
    if offers.desktop_tray {
        offers.tray = snap.is_some_and(|s| s.tray);
    }
    if offers.desktop_keys {
        offers.shortcut_keys = snap.is_some_and(|s| s.desktop_keys.is_some());
    }
    offers
}

/// The screens show only `offers` from now on: the tests as on another
/// system, macOS when the user allowed or denied notifications
#[cfg(any(test, target_os = "macos"))]
pub fn set_offers(offers: Offers, cx: &mut App) {
    cx.global_mut::<Globals>().offers = offers;
}

/// Looks again at what the user can turn on and off in the system's settings
pub fn refresh_offers(_cx: &App) {
    #[cfg(target_os = "macos")]
    crate::notifications::refresh(_cx);
}

pub fn state(cx: &App) -> Entity<HostState> {
    cx.global::<Globals>().state.clone()
}

/// The connection of ui-host (None with the demo core)
pub fn backend(cx: &App) -> Option<Arc<ui_host::Host>> {
    cx.global::<Globals>().host.clone()
}

/// The update's phase changed (the connection's event)
pub fn on_update_phase(phase: Phase, cx: &mut App) {
    state(cx).update(cx, |s, cx| {
        s.update = phase.into();
        cx.notify();
    });
}

impl From<Phase> for UpdatePhase {
    fn from(p: Phase) -> UpdatePhase {
        match p {
            Phase::Unavailable { reason } => UpdatePhase::Unavailable {
                reason: match reason {
                    "unsigned" => UpdateUnavailable::Unsigned,
                    // Also "manual", another system: Offers::update_install says so
                    _ => UpdateUnavailable::Portable,
                },
            },
            Phase::Idle => UpdatePhase::Idle,
            Phase::Downloading { version, downloaded, total } => {
                UpdatePhase::Downloading { version, downloaded, total }
            }
            Phase::Waiting { version } => UpdatePhase::Waiting { version },
            Phase::Installing { version } => UpdatePhase::Installing { version },
            Phase::Failed { code, detail } => UpdatePhase::Failed { code, detail },
        }
    }
}

impl From<Route> for ServiceState {
    fn from(r: Route) -> ServiceState {
        match r {
            Route::NotAdded => ServiceState::NotAdded,
            Route::Running { version } => ServiceState::Running { version },
            Route::Stopped { version } => ServiceState::Stopped { version },
            Route::NeedsUpdate { version } => ServiceState::NeedsUpdate { version },
            Route::AppOlder { version } => ServiceState::AppOlder { version },
        }
    }
}

impl From<ui_host::Status> for ConnStatus {
    fn from(s: ui_host::Status) -> ConnStatus {
        use ui_host::Status;
        match s {
            Status::Connecting => ConnStatus::Connecting,
            Status::Connected { server } => ConnStatus::Connected { server },
            Status::CoreMissing { detail } => ConnStatus::CoreMissing { detail },
            Status::Rejected { reason } => ConnStatus::Rejected { reason },
            Status::ServiceNeedsUpdate { version, app } => ConnStatus::ServiceNeedsUpdate { version, app },
            Status::ServiceNewer { version, app } => ConnStatus::ServiceNewer { version, app },
            Status::ServiceStopped => ConnStatus::ServiceStopped,
            Status::ServiceUntrusted { reason } => ConnStatus::ServiceUntrusted { reason },
        }
    }
}

/// The real core, through the connection of ui-host
pub struct Connection(pub Arc<ui_host::Host>);

impl Transport for Connection {
    fn status(&self) -> ConnStatus {
        self.0.status().into()
    }

    fn call(&self, method: String, params: Option<Value>) -> oneshot::Receiver<Result<Value, ErrorInfo>> {
        // One subscription for the process: both windows share the store
        self.0.request("ui", method, params)
    }
}

/// The windows have the Mica backdrop (Windows 11); also what Quick
/// Settings need
pub fn mica() -> bool {
    crate::system::mica_supported()
}

/// The licence texts shipped with the app (None in a development build)
pub fn licenses_dir() -> Option<String> {
    ui_host::shell::licenses_dir().map(|p| p.display().to_string())
}

fn told(result: Result<(), String>, cx: &mut App) {
    if let Err(e) = result {
        app::notify(e, NoticeKind::Error, cx);
    }
}

/// Runs a shell call on a thread of its own and shows its error as a
/// notice. The shell can run a message loop inside the call
/// (SHOpenFolderAndSelectItems does), which on the window's thread hands
/// the window a message while a click handler still holds the app: a panic
/// that aborts the process (discussion #584).
fn on_shell_thread(call: impl FnOnce() -> Result<(), String> + Send + 'static, cx: &mut App) {
    // A test that presses a button opens no browser and no folder
    if cfg!(test) {
        return;
    }
    let (tx, rx) = oneshot::channel();
    let spawned = std::thread::Builder::new().name("shell-open".into()).spawn(move || {
        let _ = tx.send(call());
    });
    if let Err(e) = spawned {
        app::notify(e.to_string(), NoticeKind::Error, cx);
        return;
    }
    cx.spawn(async move |cx: &mut gpui_kit::AsyncApp| {
        if let Ok(Err(e)) = rx.await {
            cx.update(|cx| app::notify(e, NoticeKind::Error, cx));
        }
    })
    .detach();
}

/// Opens a web page in the user's browser (https only)
pub fn open_url(url: &str, cx: &mut App) {
    let url = url.to_owned();
    on_shell_thread(move || ui_host::shell::open_url(&url), cx);
}

/// Opens a folder in Explorer, creating it first if it is not there yet
pub fn open_folder(path: &str, cx: &mut App) {
    let path = path.to_owned();
    on_shell_thread(move || ui_host::shell::open_folder(Path::new(&path)), cx);
}

/// Shows a file in Explorer, selected
pub fn reveal_path(path: &str, cx: &mut App) {
    let path = path.to_owned();
    on_shell_thread(move || ui_host::shell::reveal_path(Path::new(&path)), cx);
}

/// The system's Save dialog; a test cancels it
fn pick_save_path(name: &str, extension: &'static str, cx: &App) -> Task<Result<Option<PathBuf>, String>> {
    if cfg!(test) {
        return Task::ready(Ok(None));
    }
    crate::system::pick_save_path(name, extension, cx)
}

/// The system's Open dialog; a test cancels it
fn pick_open_path(extension: &'static str, cx: &App) -> Task<Result<Option<PathBuf>, String>> {
    if cfg!(test) {
        return Task::ready(Ok(None));
    }
    crate::system::pick_open_path(extension, cx)
}

/// Saves `text` to a .txt file picked in the Save dialog, `name`
/// suggested -> false when cancelled; the error's text when it failed
pub fn save_text_file(name: &str, text: String, cx: &App) -> Task<Result<bool, String>> {
    if let Err(e) = ui_host::shell::check_save(name, &text) {
        return Task::ready(Err(e));
    }
    let pick = pick_save_path(name, "txt", cx);
    cx.background_spawn(async move {
        let Some(path) = pick.await? else { return Ok(false) };
        ui_host::shell::write_text(&path, &text).map(|()| true)
    })
}

/// Reads a .txt file picked in the Open dialog -> its text, None when
/// cancelled; the error's text when it failed
pub fn open_text_file(cx: &App) -> Task<Result<Option<String>, String>> {
    let pick = pick_open_path("txt", cx);
    cx.background_spawn(async move {
        let Some(path) = pick.await? else { return Ok(None) };
        ui_host::shell::read_text(&path).map(Some)
    })
}

/// Asks where a settings backup goes (the Save dialog, `name` suggested)
/// -> the path, None when cancelled; the error's text when the dialog
/// failed
pub fn pick_backup_save_path(name: &str, cx: &App) -> Task<Result<Option<PathBuf>, String>> {
    pick_save_path(name, "zip", cx)
}

/// Asks for a settings backup to restore (the Open dialog) -> its path,
/// None when cancelled
pub fn pick_backup_open_path(cx: &App) -> Task<Result<Option<PathBuf>, String>> {
    pick_open_path("zip", cx)
}

/// Puts `text` on the clipboard
pub fn copy_text(text: impl Into<String>, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
}

/// The user has to build the release `u`: the app does not install it, and it
/// has no file for this system
pub fn update_from_source(u: &ipc::UpdateInfo, cx: &App) -> bool {
    !offers(cx).update_install && !u.has_build
}

/// The name of the button that opens the page of the release `u`
pub fn release_page_label(u: &ipc::UpdateInfo, cx: &App) -> &'static str {
    if update_from_source(u, cx) { "ui.update.open_releases" } else { "ui.settings.open_download" }
}

/// Downloads the release of `manifest_url` (UpdateInfo.manifest_url) and
/// installs it once nothing streams; the app restarts
pub fn update_install(manifest_url: &str, cx: &mut App) {
    let Some(host) = backend(cx) else { return };
    told(host.update_install(manifest_url.to_owned()), cx);
}

/// The service add-on's state
pub fn service_state(cx: &App) -> Task<ServiceState> {
    #[cfg(test)]
    if cx.has_global::<TestSetup>() {
        return Task::ready(ServiceState::Running { version: String::new() });
    }
    let Some(host) = backend(cx) else { return Task::ready(ServiceState::NotAdded) };
    let rx = host.service_state();
    cx.background_spawn(async move {
        match rx.await {
            Ok(Ok(route)) => route.into(),
            _ => ServiceState::NotAdded,
        }
    })
}

/// The service is there, and its set-up ends as a test says
#[cfg(test)]
pub struct TestSetup(pub std::sync::Mutex<Option<tokio::sync::oneshot::Receiver<ServiceSetupResult>>>);
#[cfg(test)]
impl Global for TestSetup {}

/// Adds, updates or removes the service add-on (Windows asks for an
/// administrator) and waits for it; `remove_data` only with Remove
pub fn service_setup(action: ServiceAction, remove_data: bool, cx: &App) -> Task<ServiceSetupResult> {
    #[cfg(test)]
    if let Some(ended) = cx.try_global::<TestSetup>().and_then(|t| t.0.lock().unwrap().take()) {
        return cx.background_spawn(async move { ended.await.unwrap() });
    }
    let not_started = |detail: String| ServiceSetupResult {
        outcome: ServiceOutcome::NotStarted { detail },
        service: ServiceState::NotAdded,
    };
    let Some(host) = backend(cx) else { return Task::ready(not_started(String::new())) };
    let action = match action {
        ServiceAction::Install => "install",
        ServiceAction::Update => "update",
        ServiceAction::Remove => "remove",
    };
    let rx = host.service_setup(action.to_owned(), remove_data);
    cx.background_spawn(async move {
        match rx.await {
            Ok(Ok(r)) => ServiceSetupResult {
                outcome: match r.outcome {
                    Outcome::Done => ServiceOutcome::Done,
                    Outcome::DataLeft => ServiceOutcome::DataLeft,
                    Outcome::Declined => ServiceOutcome::Declined,
                    Outcome::Failed { code } => ServiceOutcome::Failed { code },
                    Outcome::NotStarted { detail } => ServiceOutcome::NotStarted { detail },
                },
                service: r.service.into(),
            },
            Ok(Err(detail)) => not_started(detail),
            Err(_) => not_started(String::new()),
        }
    })
}
