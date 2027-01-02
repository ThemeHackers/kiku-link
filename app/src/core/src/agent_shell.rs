//! The session agent's tray for a headless core (session_host's `shell`
//! group): the icon, its menu and balloons, on a thread of its own with a
//! tao event loop, made the first time a core sends a tray and kept for
//! the process's life (Windows' Quick Settings watch needs that thread
//! too). Each connection's tray ([`AgentTray`]) shows the core's model;
//! dropped with its connection, the icon goes. What the user does goes to
//! the connected core.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};

use session_host::handlers::shell::{ActionSink, TrayBackend, TrayFactory};
use session_host::shell::{BalloonModel, ToCore, TrayItem, TrayModel, UiPage};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::platform::windows::EventLoopBuilderExtWindows;
use tray_icon::menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use win_sys::notify::{Balloon, BalloonIcon, ClickAction, TrayNotifier};

/// A notification's level as the toast's icon shows it
pub(crate) fn balloon_icon(level: session_host::shell::BalloonLevel) -> BalloonIcon {
    match level {
        session_host::shell::BalloonLevel::Info => BalloonIcon::Info,
        session_host::shell::BalloonLevel::Warning => BalloonIcon::Warning,
        session_host::shell::BalloonLevel::Error => BalloonIcon::Error,
    }
}

enum ShellEvent {
    /// The tray of connection `n`
    Show(u64, TrayModel),
    /// Connection `n` ended
    Remove(u64),
    Balloon(BalloonModel),
    Menu(String),
    Click,
    QuickSettingsOpened,
}

/// The connection whose core gets the user's actions
static CURRENT: Mutex<Option<(u64, ActionSink)>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(1);

fn current() -> std::sync::MutexGuard<'static, Option<(u64, ActionSink)>> {
    CURRENT.lock().unwrap_or_else(|e| e.into_inner())
}

fn send_action(action: ToCore) {
    let sink = current().as_ref().map(|(_, s)| s.clone());
    if let Some(s) = sink {
        s.send(action);
    }
}

/// The tray thread's loop; None if it could not be made
fn shell_loop() -> Option<EventLoopProxy<ShellEvent>> {
    static PROXY: OnceLock<Option<Mutex<EventLoopProxy<ShellEvent>>>> = OnceLock::new();
    PROXY
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel();
            let spawned = std::thread::Builder::new().name("agent-tray".into()).spawn(move || {
                let mut event_loop = EventLoopBuilder::<ShellEvent>::with_user_event().with_any_thread(true).build();
                let _ = tx.send(event_loop.create_proxy());
                run(&mut event_loop);
            });
            if let Err(e) = spawned {
                tracing::error!("shell: no tray thread: {e}");
                return None;
            }
            rx.recv().ok().map(Mutex::new)
        })
        .as_ref()
        .map(|p| p.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

/// The native menu of `model`, for this tray and the resident core's
pub(crate) fn build_menu(model: &TrayModel) -> Menu {
    let menu = Menu::new();
    for item in &model.items {
        let _ = menu.append(native(item).as_ref());
    }
    menu
}

/// What the icon's menu was last made from. The core tells its state with
/// every change, the bit rate's in the tooltip too, and a new menu takes the
/// place of one the user may have open: made only when its items changed.
#[derive(Default)]
pub(crate) struct ShownMenu(Option<Vec<TrayItem>>);

impl ShownMenu {
    /// Whether `model` needs a new menu, which the caller then makes
    pub(crate) fn changed(&mut self, model: &TrayModel) -> bool {
        if self.0.as_ref() == Some(&model.items) {
            return false;
        }
        self.0 = Some(model.items.clone());
        true
    }

    /// The user chose an item: the menu has turned its check mark over by
    /// itself, whatever the core does then. The next model makes a new one.
    pub(crate) fn chosen(&mut self) {
        self.0 = None;
    }
}

fn native(item: &TrayItem) -> Box<dyn IsMenuItem> {
    match item {
        TrayItem::Item { id, label, enabled } => Box::new(MenuItem::with_id(id.as_str(), label, *enabled, None)),
        TrayItem::Check { id, label, enabled, checked } => {
            Box::new(CheckMenuItem::with_id(id.as_str(), label, *enabled, *checked, None))
        }
        TrayItem::Submenu { label, items } => {
            let submenu = Submenu::new(label, true);
            for i in items {
                let _ = submenu.append(native(i).as_ref());
            }
            Box::new(submenu)
        }
        TrayItem::Separator => Box::new(PredefinedMenuItem::separator()),
    }
}

/// A balloon's click opens web pages only
fn click_action(url: Option<String>) -> Option<ClickAction> {
    url.filter(|u| u.starts_with("https://") || u.starts_with("http://")).map(ClickAction::OpenUrl)
}

fn run(event_loop: &mut tao::event_loop::EventLoop<ShellEvent>) {
    let proxy = event_loop.create_proxy();
    let mut tray: Option<TrayIcon> = None;
    // Balloons from the tray icon; on this thread (not Send)
    let mut notifier: Option<TrayNotifier> = None;
    let mut shown: Option<u64> = None;
    let mut menu = ShownMenu::default();
    let mut image = crate::tray_image::TrayImage::new();
    event_loop.run_return(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                let p = proxy.clone();
                MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
                    let _ = p.send_event(ShellEvent::Menu(e.id.0));
                }));
                let p = proxy.clone();
                TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left, button_state: MouseButtonState::Up, ..
                    } = e
                    {
                        let _ = p.send_event(ShellEvent::Click);
                    }
                }));
                let p = proxy.clone();
                win_sys::quick_settings::watch_opened(move || {
                    let _ = p.send_event(ShellEvent::QuickSettingsOpened);
                });
            }
            // No items: the core wants no icon (the user's Exit)
            Event::UserEvent(ShellEvent::Show(n, model)) if model.items.is_empty() => {
                if tray.take().is_some() {
                    tracing::info!("shell: tray icon removed");
                }
                notifier = None;
                shown = Some(n);
            }
            Event::UserEvent(ShellEvent::Show(n, model)) => {
                let new_menu = menu.changed(&model);
                if let Some(t) = &tray {
                    if new_menu {
                        t.set_menu(Some(Box::new(build_menu(&model))));
                    }
                    let _ = t.set_tooltip(Some(&model.tooltip));
                    image.show(t, model.battery);
                } else {
                    let size = image.size();
                    let mut b = TrayIconBuilder::new()
                        .with_menu(Box::new(build_menu(&model)))
                        .with_menu_on_left_click(false)
                        .with_tooltip(&model.tooltip);
                    if let Some(i) = crate::tray_image::app_icon(size) {
                        b = b.with_icon(i);
                    }
                    match b.build() {
                        Ok(t) => {
                            notifier = Some(TrayNotifier::new(t.window_handle() as isize));
                            image.reset();
                            image.show(&t, model.battery);
                            tray = Some(t);
                            tracing::info!("shell: tray icon shown ({size} px)");
                        }
                        Err(e) => tracing::error!("shell: tray icon: {e}"),
                    }
                }
                shown = Some(n);
            }
            Event::UserEvent(ShellEvent::Remove(n)) => {
                if shown == Some(n) {
                    notifier = None;
                    tray = None;
                    shown = None;
                }
            }
            Event::UserEvent(ShellEvent::Balloon(b)) => match &notifier {
                Some(n) => {
                    let balloon = Balloon {
                        title: b.title,
                        text: b.text,
                        icon: balloon_icon(b.level),
                        on_click: click_action(b.url),
                    };
                    if let Err(e) = n.show(balloon) {
                        tracing::warn!("shell: balloon: {e}");
                    }
                }
                None => tracing::info!("shell: no tray icon for a balloon"),
            },
            Event::UserEvent(ShellEvent::Menu(id)) => {
                menu.chosen();
                send_action(ToCore::Menu { id });
            }
            Event::UserEvent(ShellEvent::Click) => {
                // The UI the core has started takes the foreground (#140)
                win_sys::notify::allow_foreground_for_click();
                send_action(ToCore::Click);
            }
            Event::UserEvent(ShellEvent::QuickSettingsOpened) if tray.is_some() => {
                send_action(ToCore::QuickSettingsOpened);
            }
            _ => {}
        }
    });
}

/// One connection's tray
struct AgentTray {
    n: u64,
    proxy: Option<EventLoopProxy<ShellEvent>>,
}

impl AgentTray {
    fn new(sink: ActionSink) -> AgentTray {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        *current() = Some((n, sink));
        AgentTray { n, proxy: shell_loop() }
    }

    fn send(&self, e: ShellEvent) {
        if let Some(p) = &self.proxy {
            let _ = p.send_event(e);
        }
    }
}

impl TrayBackend for AgentTray {
    fn show(&mut self, model: &TrayModel) {
        self.send(ShellEvent::Show(self.n, model.clone()));
    }

    fn balloon(&mut self, balloon: &BalloonModel) {
        self.send(ShellEvent::Balloon(balloon.clone()));
    }

    fn launch_ui(&mut self, page: UiPage) {
        session_host::shell::start_ui(page);
    }
}

impl Drop for AgentTray {
    fn drop(&mut self) {
        {
            let mut c = current();
            if c.as_ref().is_some_and(|(n, _)| *n == self.n) {
                *c = None;
            }
        }
        self.send(ShellEvent::Remove(self.n));
    }
}

/// The agent's tray maker ([`session_host::handlers::shell::set_tray_backend`])
pub fn factory() -> TrayFactory {
    Box::new(|sink| Box::new(AgentTray::new(sink)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::TrayView;
    use crate::tray_menu::tray_model;

    #[test]
    fn a_new_menu_is_made_only_for_other_items() {
        let mut menu = ShownMenu::default();
        let mut view = TrayView {
            streaming: true,
            tooltip: "KikuLink - Connected (Buds)\nLDAC 990 kbps".into(),
            profiles: vec!["p1".into()],
            labels: vec!["Buds".into()],
            active_profile: Some("p1".into()),
            volume: Some(127),
            ..crate::tray_menu::first_view()
        };
        assert!(menu.changed(&tray_model(&view)), "the first one");
        // The bit rate and the battery are in the tooltip and the icon
        view.tooltip = "KikuLink - Connected (Buds)\nLDAC 660 kbps".into();
        view.battery = Some(80);
        assert!(!menu.changed(&tray_model(&view)));
        // A step of the volume within the level that has the check mark
        view.volume = Some(126);
        assert!(!menu.changed(&tray_model(&view)));
        view.volume = Some(76);
        assert!(menu.changed(&tray_model(&view)));
        // The menu turned a check mark over: the same items make a new one
        menu.chosen();
        assert!(menu.changed(&tray_model(&view)));
        assert!(!menu.changed(&tray_model(&view)));
        view.streaming = false;
        assert!(menu.changed(&tray_model(&view)));
    }

    #[test]
    fn balloons_open_web_pages_only() {
        assert!(click_action(Some("https://github.com/x".into())).is_some());
        assert!(click_action(Some("file:///C:/x.exe".into())).is_none());
        assert!(click_action(Some(r"C:\x.exe".into())).is_none());
        assert!(click_action(None).is_none());
    }
}
