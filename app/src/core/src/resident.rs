//! The resident mode: the core service, the IPC server for the UI, and the
//! tray icon with its own native menu (opens at once, without the UI:
//! profiles to connect, disconnect, open the app, exit). Left click opens
//! the UI's flyout.

use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use session_host::shell::{ToCore, UiPage};
use tao::event::{Event as TaoEvent, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use win_sys::notify::{Balloon, BalloonIcon, ClickAction, TrayNotifier};

use crate::agent_shell::{ShownMenu, build_menu};
use crate::running::{RESTART_WAIT, Starting};
use crate::state::{BalloonRequest, CoreState, TrayView};
use crate::tray_menu::{self as tray, TrayCore};

enum UserEvent {
    Tray(TrayView),
    Menu(String),
    Click,
    QuickSettingsOpened,
    Balloon(BalloonRequest),
    Quit,
}

/// Starts the UI (bluecaster.exe next to us), `arg` saying what it opens; a
/// running UI gets it instead
fn launch_ui(arg: Option<&str>) {
    let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) else { return };
    let ui = dir.join("bluecaster.exe");
    if !ui.exists() {
        tracing::warn!("UI not found: {}", ui.display());
        return;
    }
    let mut cmd = std::process::Command::new(ui);
    cmd.args(arg);
    if let Err(e) = cmd.spawn() {
        tracing::warn!("cannot start the UI: {e}");
    }
}

/// The tray's actions in this process
struct Core(Arc<CoreState>);

impl TrayCore for Core {
    fn state(&self) -> Option<Arc<CoreState>> {
        Some(self.0.clone())
    }

    fn quit(&self) {
        self.0.quit();
    }

    fn launch_ui(&self, page: UiPage) {
        launch_ui(page.arg());
    }

    /// The agent's only
    fn agent_ready(&self) {}
}

/// How often the core looks whether v1 runs
const V1_CHECK: Duration = Duration::from_secs(3);

/// How long the start waits for v1 to exit when asked
const V1_EXIT_WAIT: Duration = Duration::from_secs(10);

/// v2 replaces v1 like a newer version: a running v1 is asked to exit (and
/// waited for, so that the adapter is free), then v1's mutex is held so
/// that a v1 started later quits at once. None if v1 still runs (it did not
/// exit, or runs elevated): [`watch_v1`] then takes the mutex once it exits.
pub(crate) fn replace_v1() -> Option<win_sys::single_instance::SingleInstance> {
    use win_sys::single_instance::{SingleInstance, V1_MUTEX_NAME, ask_v1_to_exit, is_held};
    if is_held(V1_MUTEX_NAME) {
        let asked = ask_v1_to_exit();
        tracing::info!("A2DPWB v1 runs: asked {asked} window(s) to exit");
        let until = Instant::now() + V1_EXIT_WAIT;
        while is_held(V1_MUTEX_NAME) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    match SingleInstance::acquire(V1_MUTEX_NAME) {
        Ok(Some(g)) => Some(g),
        Ok(None) => {
            tracing::warn!("A2DPWB v1 still runs: it may hold the Bluetooth adapter");
            None
        }
        Err(e) => {
            tracing::warn!("v1 mutex: {e}");
            None
        }
    }
}

/// How long the start waits for a 2.0.x core to exit when asked (it stops
/// its stream and releases the adapter first)
const OLD_CORE_EXIT_WAIT: Duration = Duration::from_secs(8);

/// How often the core tries to take the 2.0.x core's mutex while it could
/// not (the old core did not exit when asked)
const OLD_CORE_CHECK: Duration = Duration::from_secs(5);

/// A 2.0.x core (A2DPWB) that runs is asked to exit, like `--quit` does,
/// and waited for; then its mutex is held too, so that a 2.0.x core started
/// later (an old shortcut) quits at once and its UI talks to this core over
/// the old pipe name. None if it still runs: [`hold_old_core_mutex`] takes
/// the mutex once it has exited.
pub(crate) fn replace_old_core() -> Option<win_sys::single_instance::SingleInstance> {
    crate::client::stop_old_core(OLD_CORE_EXIT_WAIT);
    match win_sys::single_instance::SingleInstance::acquire(&ipc::old_core_mutex_name()) {
        Ok(g) => g,
        Err(e) => {
            tracing::warn!("2.0.x core mutex: {e}");
            None
        }
    }
}

/// Takes the 2.0.x core's mutex once it is free and holds it from then on
pub(crate) async fn hold_old_core_mutex() {
    let name = ipc::old_core_mutex_name();
    let mut tick = tokio::time::interval(OLD_CORE_CHECK);
    loop {
        tick.tick().await;
        if let Ok(Some(guard)) = win_sys::single_instance::SingleInstance::acquire(&name) {
            tracing::info!("the 2.0.x core has exited: {name} is held now");
            std::future::pending::<()>().await;
            drop(guard);
        }
    }
}

/// While v1 still runs (it did not exit when asked): the UI asks the user to
/// exit it. Once it has exited, v1's mutex is taken and held from then on.
pub(crate) async fn watch_v1(state: Starting) {
    use win_sys::single_instance::{SingleInstance, V1_MUTEX_NAME};
    let Some(state) = state.ready().await else { return };
    let mut tick = tokio::time::interval(V1_CHECK);
    loop {
        tick.tick().await;
        if let Ok(Some(guard)) = SingleInstance::acquire(V1_MUTEX_NAME) {
            state.set_v1_running(false);
            // Held for as long as the core runs
            std::future::pending::<()>().await;
            drop(guard);
        }
        state.set_v1_running(true);
    }
}

/// Shows a balloon from the core (tray thread)
fn show_balloon(notifier: &TrayNotifier, b: BalloonRequest) {
    let balloon =
        Balloon { title: b.title, text: b.text, icon: BalloonIcon::Info, on_click: b.url.map(ClickAction::OpenUrl) };
    if let Err(e) = notifier.show(balloon) {
        tracing::warn!("tray balloon: {e}");
    }
}

/// The resident core's exit code when the service add-on is installed:
/// the service hosts the core, this one does not start
pub const EXIT_SERVICE_HOSTS: i32 = 6;

/// Whether the service add-on hosts the core, so that this per-user core
/// must not start the Bluetooth stack: any installed service (running or
/// not, even one that needs an update or a repair), never for a test
/// instance (which has pipes and an adapter of its own)
pub(crate) fn service_hosts_core(state: &service_trust::ServiceState, test_instance: bool) -> bool {
    !test_instance && matches!(state, service_trust::ServiceState::Installed { .. })
}

/// Windows does not throttle the core (win_sys::qos): as a service it
/// would otherwise get too little CPU time for its USB traffic, and audio
/// would drop out
pub(crate) fn run_at_full_speed() {
    match win_sys::qos::run_at_full_speed() {
        Ok(()) => tracing::info!("power throttling: off for this process"),
        Err(e) => tracing::warn!("power throttling: could not be turned off: {e}"),
    }
}

/// This user's core mutex. `restarted` (crate::settings_backup::start_again):
/// the core before this one is still exiting, so the mutex is tried again
/// until it has.
fn acquire_instance(restarted: bool) -> Result<Option<win_sys::single_instance::SingleInstance>, String> {
    let started = Instant::now();
    loop {
        let got =
            win_sys::single_instance::SingleInstance::acquire(&ipc::core_mutex_name()).map_err(|e| e.to_string())?;
        if got.is_some() || !restarted || started.elapsed() >= RESTART_WAIT {
            return Ok(got);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The time to release the adapter while Windows ends the session: it calls
/// a program that takes over 5 s hung, and may end it
const SESSION_END_WAIT: Duration = Duration::from_millis(4500);

/// Runs `work`, but goes on after `wait` when it takes longer; whether it was
/// done by then
fn done_within(wait: Duration, work: impl FnOnce() + Send + 'static) -> bool {
    let (done, is_done) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("session-end".into()).spawn(move || {
        work();
        let _ = done.send(());
    });
    spawned.is_ok() && is_done.recv_timeout(wait).is_ok()
}

pub fn run(args: &[String]) -> i32 {
    let background = args.iter().any(|a| a == "--background" || a == "--minimized");
    // The service and a per-user core never share the adapter. The Run
    // value and the UI's start of this core end here; the service's agent
    // shows the tray instead.
    let test_instance = ipc::service_state::test_instance();
    if !test_instance && service_hosts_core(&service_trust::service_state(), test_instance) {
        tracing::info!("the service is installed: this core does not start");
        return EXIT_SERVICE_HOSTS;
    }
    run_at_full_speed();
    let restarted = args.iter().any(|a| a == crate::settings_backup::RESTARTED_ARG);
    let _instance = match acquire_instance(restarted) {
        Ok(Some(g)) => g,
        Ok(None) => {
            // Already running: a start from the shortcut opens the UI
            tracing::info!("the core runs already");
            if !background {
                launch_ui(None);
            }
            return 0;
        }
        Err(e) => {
            tracing::error!("single instance check failed: {e}");
            return 1;
        }
    };
    // Before the service starts, so that a 2.0.x core has released the
    // adapter
    let old_core_guard = replace_old_core();
    let holds_old_core_mutex = old_core_guard.is_some();
    // Before the service starts, so that v1 has released the adapter. A
    // development instance (BLUECASTER_INSTANCE) leaves v1 alone.
    let replaces_v1 = ipc::instance_suffix().is_empty();
    let v1_guard = if replaces_v1 { replace_v1() } else { None };
    let watches_v1 = replaces_v1 && v1_guard.is_none();
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let (tx, rx) = mpsc::channel();
    // Now that the 2.0.x core and v1 have been stopped: moves their folder
    // if the first call (main, before the log) had to leave it. This
    // process holds their mutexes itself now, which the check would take
    // for the old program; while one of them still runs the folder waits
    // for the next start.
    if holds_old_core_mutex && !watches_v1 {
        bluecaster_core::paths::old_apps_stopped();
    }
    // Before the adapters are read: a client finds the core at once
    let (start, starting) = Starting::new();
    {
        let quit = proxy.clone();
        crate::running::spawn_ipc(starting, move |state| async move {
            if watches_v1 {
                tokio::spawn(watch_v1(state.clone()));
            }
            if !holds_old_core_mutex {
                tokio::spawn(hold_old_core_mutex());
            }
            let (name, old_name) = match win_sys::pipe::current_user_sid() {
                Ok(sid) => (ipc::pipe_name(&sid), ipc::old_pipe_name(&sid)),
                Err(e) => {
                    tracing::error!("cannot read the user SID: {e}");
                    return;
                }
            };
            if let Err(e) = crate::server::serve(state, name, old_name).await {
                tracing::error!("IPC server: {e}");
                let _ = quit.send_event(UserEvent::Quit);
            }
        });
    }
    let config_dir = bluecaster_core::paths::config_dir();
    if let Some(note) = bluecaster_core::paths::take_folder_note() {
        tracing::info!("{note}");
    }
    let service = crate::running::service(config_dir, tx);
    // Keyboards and mice (experimental): this executable is the guard that
    // releases held keys if the core dies
    if let Ok(exe) = std::env::current_exe() {
        service.enable_hid_guard(exe);
    }
    let state = {
        let (p1, p2, p3) = (proxy.clone(), proxy.clone(), proxy.clone());
        CoreState::new(
            service.clone(),
            Box::new(move |v| {
                let _ = p1.send_event(UserEvent::Tray(v));
            }),
            Box::new(move || {
                let _ = p2.send_event(UserEvent::Quit);
            }),
            Box::new(move |b| {
                let _ = p3.send_event(UserEvent::Balloon(b));
            }),
        )
    };
    // Classic surround's rear core quits with the core that started it
    crate::classic::watch_parent(&state);
    // A missing Run value, v1's, or one naming a copy of the core that is gone
    if !crate::classic::is_rear_core() {
        state.refresh_autostart(replaces_v1);
    }
    // Settings > Shortcut keys
    state.apply_hotkeys();
    crate::running::watch(&state, rx);
    // The session that ran when the PC shut down (issue #829)
    state.resume_last_session();
    start.done(&state);
    {
        let p = proxy.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let _ = p.send_event(UserEvent::Menu(e.id.0));
        }));
        let p = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                let _ = p.send_event(UserEvent::Click);
            }
        }));
    }
    state.check_update_if_due();
    if !background {
        launch_ui(None);
    }

    let mut tray: Option<TrayIcon> = None;
    // Balloons from the tray icon; on this thread (not Send)
    let mut notifier: Option<TrayNotifier> = None;
    let mut view: Option<TrayView> = None;
    let mut menu = ShownMenu::default();
    let mut image = crate::tray_image::TrayImage::new();
    let mut ended = false;
    // What the user did with the tray, as the agent's tray reports it
    let act = {
        let core = Core(state.clone());
        move |action: ToCore, view: &Option<TrayView>| {
            tray::tray_action(&core, view.as_ref().unwrap_or(&tray::first_view()), action);
        }
    };
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            TaoEvent::NewEvents(StartCause::Init) => {
                let v = view.clone().unwrap_or_else(tray::first_view);
                let model = tray::tray_model(&v);
                menu.changed(&model);
                let size = image.size();
                let icon = crate::tray_image::app_icon(size);
                tracing::info!("tray icon: {size} px");
                let mut b = TrayIconBuilder::new()
                    .with_menu(Box::new(build_menu(&model)))
                    .with_menu_on_left_click(false)
                    .with_tooltip(&v.tooltip);
                if let Some(i) = icon {
                    b = b.with_icon(i);
                }
                // Classic surround's rear core plays unseen: the tray
                // icon is the main core's
                if crate::classic::is_rear_core() {
                    tracing::info!("tray icon: none (classic surround's rear core)");
                } else {
                    match b.build() {
                        Ok(t) => {
                            notifier = Some(TrayNotifier::new(t.window_handle() as isize));
                            image.show(&t, v.battery);
                            tray = Some(t);
                        }
                        Err(e) => tracing::error!("tray icon: {e}"),
                    }
                }
                let p = proxy.clone();
                win_sys::quick_settings::watch_opened(move || {
                    let _ = p.send_event(UserEvent::QuickSettingsOpened);
                });
            }
            TaoEvent::UserEvent(UserEvent::Tray(v)) => {
                if let Some(t) = &tray {
                    let model = tray::tray_model(&v);
                    if menu.changed(&model) {
                        t.set_menu(Some(Box::new(build_menu(&model))));
                    }
                    let _ = t.set_tooltip(Some(&v.tooltip));
                    image.show(t, v.battery);
                }
                view = Some(v);
            }
            TaoEvent::UserEvent(UserEvent::Click) => {
                win_sys::notify::allow_foreground_for_click();
                act(ToCore::Click, &view);
            }
            TaoEvent::UserEvent(UserEvent::QuickSettingsOpened) => act(ToCore::QuickSettingsOpened, &view),
            TaoEvent::UserEvent(UserEvent::Balloon(b)) => match &notifier {
                Some(n) => show_balloon(n, b),
                None => tracing::info!("no tray icon for the balloon \"{}\"", b.title),
            },
            TaoEvent::UserEvent(UserEvent::Menu(id)) => {
                menu.chosen();
                act(ToCore::Menu { id }, &view);
            }
            TaoEvent::UserEvent(UserEvent::Quit) => {
                notifier = None;
                tray = None;
                crate::running::shut_down(&state);
                crate::running::apply_settings_change();
                ended = true;
                *control_flow = ControlFlow::Exit;
            }
            // Without a Quit before it: Windows shuts down or the user signs
            // out (WM_ENDSESSION), and tao ends the process after this. The
            // adapter must be closed first: with fast startup the PC resumes
            // with it as it was left (issue #1162).
            TaoEvent::LoopDestroyed if !ended => {
                ended = true;
                tracing::info!("Windows ends the session");
                let state = state.clone();
                let done = done_within(SESSION_END_WAIT, move || {
                    state.end_with_system();
                    crate::running::shut_down(&state);
                });
                if done {
                    tracing::info!("the adapter was released before the session ended");
                } else {
                    tracing::warn!("the adapter was not released in time");
                }
            }
            _ => {}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_end_waits_for_the_adapter_but_not_forever() {
        let (tx, rx) = mpsc::channel();
        assert!(done_within(Duration::from_secs(20), move || tx.send(()).unwrap()));
        assert!(rx.try_recv().is_ok());
        // Hung: Windows gets its answer all the same
        let (hold, held) = mpsc::channel::<()>();
        assert!(!done_within(Duration::from_millis(50), move || {
            let _ = held.recv();
        }));
        drop(hold);
        // A panic is not a release
        assert!(!done_within(Duration::from_secs(20), || panic!("expected by the test")));
    }

    #[test]
    fn an_installed_service_keeps_the_per_user_core_from_starting() {
        use service_trust::ServiceState;
        let installed =
            |running, trusted_path| ServiceState::Installed { version: "3.0.3".into(), running, trusted_path };
        assert!(!service_hosts_core(&ServiceState::NotInstalled, false));
        assert!(service_hosts_core(&installed(true, true), false));
        // Stopped, or registered with another program: still never two
        // cores on one adapter
        assert!(service_hosts_core(&installed(false, true), false));
        assert!(service_hosts_core(&installed(true, false), false));
        // A test instance has its own adapter and pipes
        assert!(!service_hosts_core(&installed(true, true), true));
    }
}
