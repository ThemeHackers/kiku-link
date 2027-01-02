//! What the screens ask of the program around them: its version, opening
//! pages and folders, saving a file, the in-app update, the service add-on;
//! and the connection of ui-host as the store's transport.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{App, AppContext as _, ClipboardItem, Entity, Global, Task};
use ipc::ErrorInfo;
use serde_json::Value;
use tokio::sync::oneshot;
pub use ui_host::lm_studio::{
    ChatReply as LmStudioReply, ChatRequest as LmStudioRequest, ChatStream as LmStudioStream,
    ChatStreamCancel as LmStudioStreamCancel, ChatStreamEvent as LmStudioStreamEvent,
    DEFAULT_BASE_URL as LM_STUDIO_DEFAULT_URL, LLAMA_CPP_BASE_URL, LmStudioError, OLLAMA_BASE_URL,
};
use ui_host::service::{Outcome, Route};
use ui_host::uninstall::{UninstallOutcome as HostUninstallOutcome, UninstallPlan as HostUninstallPlan};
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
    Start,
    Stop,
    Restart,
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

/// Opens a .txt file picked in the Open dialog -> Ok(None) when cancelled
pub fn open_text_file(cx: &App) -> Task<Result<Option<String>, String>> {
    let pick = pick_open_path("txt", cx);
    cx.background_spawn(async move {
        let Some(path) = pick.await? else { return Ok(None) };
        ui_host::shell::read_text(&path).map(Some)
    })
}

#[cfg(test)]
type ModelsMock = Box<dyn Fn(&str, &str) -> Result<Vec<String>, LmStudioError> + Send + Sync>;
#[cfg(test)]
type ChatMock = Box<dyn Fn(&LmStudioRequest) -> Result<LmStudioReply, LmStudioError> + Send + Sync>;
#[cfg(test)]
type AutoEqIndexMock = Box<dyn Fn(bool) -> Result<String, String> + Send + Sync>;
#[cfg(test)]
type AutoEqProfileMock = Box<dyn Fn(&str, &str) -> Result<String, String> + Send + Sync>;

#[cfg(test)]
static LM_STUDIO_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[cfg(test)]
static MODELS_MOCK: std::sync::Mutex<Option<ModelsMock>> = std::sync::Mutex::new(None);
#[cfg(test)]
static CHAT_MOCK: std::sync::Mutex<Option<ChatMock>> = std::sync::Mutex::new(None);
#[cfg(test)]
static AUTOEQ_INDEX_MOCK: std::sync::Mutex<Option<AutoEqIndexMock>> = std::sync::Mutex::new(None);
#[cfg(test)]
static AUTOEQ_PROFILE_MOCK: std::sync::Mutex<Option<AutoEqProfileMock>> = std::sync::Mutex::new(None);

/// RAII test guard that serializes and clears LM Studio mocks across parallel GPUI tests.
#[cfg(test)]
pub struct LmStudioMockGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for LmStudioMockGuard {
    fn drop(&mut self) {
        *MODELS_MOCK.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *CHAT_MOCK.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *AUTOEQ_INDEX_MOCK.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *AUTOEQ_PROFILE_MOCK.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Test hook: replaces live OpenAI-compatible HTTP calls inside GPUI tests until the guard drops.
#[cfg(test)]
pub fn mock_lm_studio(models: Option<ModelsMock>, chat: Option<ChatMock>) -> LmStudioMockGuard {
    let lock = LM_STUDIO_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    *MODELS_MOCK.lock().unwrap_or_else(|e| e.into_inner()) = models;
    *CHAT_MOCK.lock().unwrap_or_else(|e| e.into_inner()) = chat;
    LmStudioMockGuard { _lock: lock }
}

/// Test hook: replaces live AutoEq index & profile HTTP calls inside GPUI tests until the guard drops.
#[cfg(test)]
pub fn mock_autoeq(index: Option<AutoEqIndexMock>, profile: Option<AutoEqProfileMock>) -> LmStudioMockGuard {
    let lock = LM_STUDIO_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    *AUTOEQ_INDEX_MOCK.lock().unwrap_or_else(|e| e.into_inner()) = index;
    *AUTOEQ_PROFILE_MOCK.lock().unwrap_or_else(|e| e.into_inner()) = profile;
    LmStudioMockGuard { _lock: lock }
}

/// Fetches models loaded in an OpenAI-compatible AI server (`GET /v1/models`).
pub fn lm_studio_models(base_url: String, api_key: String, cx: &App) -> Task<Result<Vec<String>, LmStudioError>> {
    #[cfg(test)]
    if let Some(mock) = MODELS_MOCK.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return Task::ready(mock(&base_url, &api_key));
    }
    let rx = ui_host::lm_studio::list_models(base_url, api_key);
    cx.background_spawn(async move {
        rx.await.unwrap_or_else(|_| Err(LmStudioError::Unreachable("request cancelled".into())))
    })
}

/// Sends a chat completion request (`POST /v1/chat/completions`).
pub fn lm_studio_chat(req: LmStudioRequest, cx: &App) -> Task<Result<LmStudioReply, LmStudioError>> {
    #[cfg(test)]
    if let Some(mock) = CHAT_MOCK.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return Task::ready(mock(&req));
    }
    let rx = ui_host::lm_studio::chat(req);
    cx.background_spawn(async move {
        rx.await.unwrap_or_else(|_| Err(LmStudioError::Unreachable("request cancelled".into())))
    })
}

/// Sends a streaming chat completion request (`POST /v1/chat/completions`, `stream: true`).
pub fn lm_studio_chat_stream(req: LmStudioRequest) -> LmStudioStream {
    #[cfg(test)]
    if let Some(mock) = CHAT_MOCK.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return ui_host::lm_studio::mock_stream(mock(&req));
    }
    ui_host::lm_studio::chat_stream(req)
}

/// Fetches (or loads cached) AutoEq `results/INDEX.md` catalog markdown.
pub fn autoeq_index(force_refresh: bool, cx: &App) -> Task<Result<String, String>> {
    #[cfg(test)]
    if let Some(mock) = AUTOEQ_INDEX_MOCK.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return Task::ready(mock(force_refresh));
    }
    let rx = ui_host::autoeq::fetch_index(force_refresh);
    cx.background_spawn(async move { rx.await.unwrap_or_else(|_| Err("request cancelled".into())) })
}

/// Fetches (or loads cached) an AutoEq `ParametricEQ.txt` file.
pub fn autoeq_profile(rel_path: String, url: String, cx: &App) -> Task<Result<String, String>> {
    #[cfg(test)]
    if let Some(mock) = AUTOEQ_PROFILE_MOCK.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return Task::ready(mock(&rel_path, &url));
    }
    let rx = ui_host::autoeq::fetch_profile(rel_path, url);
    cx.background_spawn(async move { rx.await.unwrap_or_else(|_| Err("request cancelled".into())) })
}

/// Stops the UI process cleanly and schedules an immediate clean relaunch
/// without touching the core process or Bluetooth stream.
pub fn restart_ui(cx: &mut App) {
    ui_host::recovery::schedule_user_relaunch(Vec::new());
    cx.quit();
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
        ServiceAction::Start => "start",
        ServiceAction::Stop => "stop",
        ServiceAction::Restart => "restart",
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

/// What clean uninstallation would remove on this PC.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UninstallPlan {
    pub installed: bool,
    pub service_installed: bool,
    pub drivers_to_restore: bool,
    pub has_cables: bool,
}

impl UninstallPlan {
    pub fn needs_elevation(self, remove_cables: bool) -> bool {
        self.service_installed || self.drivers_to_restore || (remove_cables && self.has_cables)
    }
}

impl From<HostUninstallPlan> for UninstallPlan {
    fn from(p: HostUninstallPlan) -> Self {
        UninstallPlan {
            installed: p.installed,
            service_installed: p.service_installed,
            drivers_to_restore: p.drivers_to_restore,
            has_cables: p.has_cables,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UninstallOutcome {
    Done { portable: bool },
    Declined,
    Failed { code: u32 },
    NotStarted { detail: String },
}

#[cfg(test)]
type UninstallPlanMock = Box<dyn Fn() -> UninstallPlan + Send + Sync>;
#[cfg(test)]
type CleanUninstallMock = Box<dyn Fn(bool) -> UninstallOutcome + Send + Sync>;

#[cfg(test)]
static UNINSTALL_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[cfg(test)]
static UNINSTALL_PLAN_MOCK: std::sync::Mutex<Option<UninstallPlanMock>> = std::sync::Mutex::new(None);
#[cfg(test)]
static CLEAN_UNINSTALL_MOCK: std::sync::Mutex<Option<CleanUninstallMock>> = std::sync::Mutex::new(None);

#[cfg(test)]
pub struct UninstallMockGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for UninstallMockGuard {
    fn drop(&mut self) {
        *UNINSTALL_PLAN_MOCK.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *CLEAN_UNINSTALL_MOCK.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[cfg(test)]
pub fn mock_uninstall(plan: Option<UninstallPlanMock>, run: Option<CleanUninstallMock>) -> UninstallMockGuard {
    let lock = UNINSTALL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    *UNINSTALL_PLAN_MOCK.lock().unwrap_or_else(|e| e.into_inner()) = plan;
    *CLEAN_UNINSTALL_MOCK.lock().unwrap_or_else(|e| e.into_inner()) = run;
    UninstallMockGuard { _lock: lock }
}

pub fn uninstall_plan(cx: &App) -> Task<UninstallPlan> {
    #[cfg(test)]
    if let Some(mock) = UNINSTALL_PLAN_MOCK.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return Task::ready(mock());
    }
    let Some(host) = backend(cx) else { return Task::ready(UninstallPlan::default()) };
    let rx = host.uninstall_plan();
    cx.background_spawn(async move { rx.await.map(Into::into).unwrap_or_default() })
}

pub fn clean_uninstall(remove_cables: bool, cx: &App) -> Task<UninstallOutcome> {
    #[cfg(test)]
    if let Some(mock) = CLEAN_UNINSTALL_MOCK.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return Task::ready(mock(remove_cables));
    }
    let Some(host) = backend(cx) else {
        return Task::ready(UninstallOutcome::NotStarted { detail: String::new() });
    };
    let rx = host.clean_uninstall(remove_cables);
    cx.background_spawn(async move {
        match rx.await {
            Ok(HostUninstallOutcome::Done { portable }) => UninstallOutcome::Done { portable },
            Ok(HostUninstallOutcome::Declined) => UninstallOutcome::Declined,
            Ok(HostUninstallOutcome::Failed { code }) => UninstallOutcome::Failed { code },
            Ok(HostUninstallOutcome::NotStarted { detail }) => UninstallOutcome::NotStarted { detail },
            Err(_) => UninstallOutcome::NotStarted { detail: String::new() },
        }
    })
}
