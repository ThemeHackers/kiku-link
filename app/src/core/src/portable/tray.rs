//! The core's tray icon on Linux ([`linux_sys::tray`]), with the menu of the
//! other trays (tray_menu.rs). A click opens the window: there is no flyout.
//!
//! A click brings the desktop's token for it, which the window needs to come to
//! the front on Wayland: the window's process gets it as every program does
//! that a desktop starts, in XDG_ACTIVATION_TOKEN.
//!
//! A thread of its own shows it, so the core never waits for the desktop.
//! Whether the desktop shows the icon goes to the window (Event::Tray),
//! whose settings about the tray depend on it. A desktop without a tray, or
//! no desktop at all, changes nothing else.

use std::cell::Cell;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use linux_sys::tray::{Action, Entry, Icon, Tray, View};
use session_host::shell::{ToCore, TrayItem, TrayModel, UiPage};

use crate::state::{CoreState, TrayView};
use crate::tray_menu::{TrayCore, first_view, tray_action, tray_model};

/// The app icon at the sizes a panel takes, scaled up to 200 %
/// (app/resources/make_icon.py)
const IMAGES: [&[u8]; 4] = [
    include_bytes!("../../../../../packaging/linux/icons/hicolor/16x16/apps/io.github.seiyafunaokajp.bluecaster.png"),
    include_bytes!("../../../../../packaging/linux/icons/hicolor/24x24/apps/io.github.seiyafunaokajp.bluecaster.png"),
    include_bytes!("../../../../../packaging/linux/icons/hicolor/32x32/apps/io.github.seiyafunaokajp.bluecaster.png"),
    include_bytes!("../../../../../packaging/linux/icons/hicolor/48x48/apps/io.github.seiyafunaokajp.bluecaster.png"),
];

/// How long a start at sign-in waits for the desktop's tray, which can come
/// up after the programs that start with it
const TRAY_WAIT: Duration = Duration::from_secs(20);

enum Told {
    /// By the core: its state changed
    View(TrayView),
    /// By the user, with the desktop's token for the window
    Act(Action, Option<String>),
    /// By the desktop: the icon shows, or not any more
    Visible(bool),
    /// By the core: it ends
    End,
}

/// The tray before and while the core runs: what it is told waits until
/// [`TrayThread::start`]
pub(crate) struct TrayThread {
    tell: Sender<Told>,
    told: Receiver<Told>,
}

/// Takes the icon away when the core ends
pub(crate) struct Running(Sender<Told>);

impl TrayThread {
    pub(crate) fn new() -> TrayThread {
        let (tell, told) = mpsc::channel();
        TrayThread { tell, told }
    }

    /// Shows the core's state, from [`TrayThread::start`] on
    pub(crate) fn show(&self) -> impl Fn(TrayView) + Send + Sync + 'static {
        let tell = self.tell.clone();
        move |view| {
            let _ = tell.send(Told::View(view));
        }
    }

    /// `or_window`: opens the window if the desktop shows no icon, for a core
    /// that was started to show only that
    pub(crate) fn start(self, state: &Arc<CoreState>, or_window: bool) -> Running {
        let running = Running(self.tell.clone());
        let core = Core { state: Arc::downgrade(state), token: Cell::new(None) };
        let run = move || self.run(&core, or_window.then(|| Instant::now() + TRAY_WAIT));
        if let Err(e) = std::thread::Builder::new().name("tray".into()).spawn(run) {
            tracing::warn!("tray icon: cannot start the thread: {e}");
        }
        running
    }

    /// Until `window_at` the icon has to show, or the window opens
    fn run(self, core: &Core, mut window_at: Option<Instant>) {
        // Without the window's program the menu has nothing to open
        let window = session_host::shell::has_ui();
        let mut view = first_view();
        let (act, see) = (self.tell.clone(), self.tell);
        let tray = Tray::new(
            "BlueCaster",
            icons(),
            shown(&tray_model(&view), window),
            move |a, token| {
                let _ = act.send(Told::Act(a, token));
            },
            move |v| {
                let _ = see.send(Told::Visible(v));
            },
        );
        let tray = match tray {
            Ok(tray) => tray,
            Err(why) => {
                tracing::info!("tray icon: none: {why}");
                if window_at.is_some() {
                    open_window();
                }
                return;
            }
        };
        loop {
            let told = match next(&self.told, window_at) {
                Ok(told) => told,
                Err(RecvTimeoutError::Timeout) => {
                    window_at = None;
                    open_window();
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            match told {
                Told::View(v) => {
                    tray.set(shown(&tray_model(&v), window));
                    view = v;
                }
                Told::Act(action, token) => {
                    core.token.set(token);
                    let action = match action {
                        Action::Click => ToCore::Click,
                        Action::Chosen(id) => ToCore::Menu { id },
                    };
                    tray_action(core, &view, action);
                    core.token.set(None);
                }
                Told::Visible(v) => {
                    if v {
                        window_at = None;
                    }
                    tracing::info!("tray icon: {}", if v { "shown" } else { "the desktop shows none now" });
                    core.with(|s| s.publish(ipc::Event::Tray(v)));
                }
                Told::End => break,
            }
        }
    }
}

/// The next of `told`; a timeout at `until`
fn next<T>(told: &Receiver<T>, until: Option<Instant>) -> Result<T, RecvTimeoutError> {
    match until {
        Some(at) => told.recv_timeout(at.saturating_duration_since(Instant::now())),
        None => told.recv().map_err(|_| RecvTimeoutError::Disconnected),
    }
}

/// The desktop showed no icon: without the window nothing would tell that
/// BlueCaster runs. One the user opened meanwhile is left alone.
fn open_window() {
    if crate::server::clients().iter().any(|c| c.starts_with("bluecaster-ui/")) {
        return;
    }
    tracing::info!("the desktop has no tray: the window opens instead");
    session_host::shell::launch_ui(UiPage::Main);
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.send(Told::End);
    }
}

/// The model as the desktop's tray takes it. `window`: there is a window to
/// open.
fn shown(model: &TrayModel, window: bool) -> View {
    let (title, text) = model.tooltip.split_once('\n').unwrap_or((&model.tooltip, ""));
    let mut menu = Vec::new();
    add_entries(&model.flat_items(), &mut menu);
    if !window {
        // With the line below it
        let open = menu.iter().position(|e| matches!(e, Entry::Item { id, .. } if id == "open"));
        if let Some(at) = open {
            menu.drain(at..(at + 2).min(menu.len()));
        }
    }
    View { title: title.to_owned(), text: text.to_owned(), menu }
}

/// The desktop's menu has one level: `items` are [`TrayModel::flat_items`]
fn add_entries(items: &[TrayItem], menu: &mut Vec<Entry>) {
    for item in items {
        menu.push(match item {
            TrayItem::Separator => Entry::Separator,
            TrayItem::Item { id, label, enabled } => {
                Entry::Item { id: id.clone(), label: label.clone(), enabled: *enabled, checked: None }
            }
            TrayItem::Check { id, label, enabled, checked } => {
                Entry::Item { id: id.clone(), label: label.clone(), enabled: *enabled, checked: Some(*checked) }
            }
            // TrayModel::flat_items left none
            TrayItem::Submenu { .. } => continue,
        });
    }
}

fn icons() -> Vec<Icon> {
    let icons: Vec<Icon> = IMAGES.iter().filter_map(|png| icon(png)).collect();
    if icons.len() < IMAGES.len() {
        tracing::warn!("tray icon: {} of {} images read", icons.len(), IMAGES.len());
    }
    icons
}

/// An RGBA image of the package as the tray takes it; None for any other
fn icon(image: &[u8]) -> Option<Icon> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(image)).read_info().ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut rgba).ok()?;
    if (info.color_type, info.bit_depth) != (png::ColorType::Rgba, png::BitDepth::Eight) {
        return None;
    }
    rgba.truncate(info.buffer_size());
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.rotate_right(1);
    }
    Some(Icon { width: info.width.try_into().ok()?, height: info.height.try_into().ok()?, argb: rgba })
}

struct Core {
    state: Weak<CoreState>,
    /// That of the action being done
    token: Cell<Option<String>>,
}

impl Core {
    fn with(&self, f: impl FnOnce(&Arc<CoreState>)) {
        if let Some(s) = self.state.upgrade() {
            f(&s);
        }
    }
}

impl TrayCore for Core {
    fn state(&self) -> Option<Arc<CoreState>> {
        self.state.upgrade()
    }

    fn quit(&self) {
        self.with(|s| s.quit());
    }

    fn launch_ui(&self, page: UiPage) {
        session_host::shell::start_ui_with(page, self.token.take().as_deref());
    }

    fn click_opens_flyout(&self) -> bool {
        false
    }

    fn flyout_with_quick_settings(&self) -> bool {
        false
    }

    /// There is no agent
    fn agent_ready(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(view: &View) -> Vec<&str> {
        let mut ids = Vec::new();
        for e in &view.menu {
            ids.push(if let Entry::Item { id, .. } = e { id.as_str() } else { "-" });
        }
        ids
    }

    #[test]
    fn the_menu_is_the_other_trays() {
        let v = TrayView {
            streaming: true,
            tooltip: "BlueCaster - Connected (Buds)\nLDAC\nBattery 80%".into(),
            profiles: vec!["p1".into(), "p2".into()],
            labels: vec!["Buds".into(), "WH".into()],
            active_profile: Some("p1".into()),
            ..first_view()
        };
        let view = shown(&tray_model(&v), true);
        assert_eq!((view.title.as_str(), view.text.as_str()), ("BlueCaster - Connected (Buds)", "LDAC\nBattery 80%"));
        assert_eq!(ids(&view), ["open", "-", "profile:0", "profile:1", "-", "disconnect", "-", "exit"]);
        let device = |id: &str, label: &str, checked| Entry::Item {
            id: id.into(),
            label: label.into(),
            enabled: true,
            checked: Some(checked),
        };
        assert_eq!(view.menu[2..4], [device("profile:0", "Buds", true), device("profile:1", "WH", false)]);
        let quit = Entry::Item { id: "exit".into(), label: "Quit BlueCaster".into(), enabled: true, checked: None };
        assert_eq!(view.menu.last(), Some(&quit));
    }

    /// The package has the core alone
    #[test]
    fn nothing_opens_a_window_that_is_not_there() {
        assert_eq!(ids(&shown(&tray_model(&first_view()), false)), ["disconnect", "-", "exit"]);
    }

    #[test]
    fn the_wait_for_the_tray_ends() {
        let (tell, told) = mpsc::channel();
        let now = Instant::now();
        assert_eq!(next(&told, Some(now + Duration::from_millis(30))), Err(RecvTimeoutError::Timeout));
        assert!(now.elapsed() >= Duration::from_millis(30));
        // What was told first counts, also after the time
        tell.send(1).unwrap();
        assert_eq!(next(&told, Some(now)), Ok(1));
        tell.send(2).unwrap();
        assert_eq!(next(&told, None), Ok(2));
        drop(tell);
        assert_eq!(next(&told, None), Err(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn the_images_are_read() {
        let icons = icons();
        assert_eq!(
            icons.iter().map(|i| (i.width, i.height)).collect::<Vec<_>>(),
            [(16, 16), (24, 24), (32, 32), (48, 48)]
        );
        for i in icons {
            assert_eq!(i.argb.len(), (i.width * i.height * 4) as usize);
            // The corner is outside the tile, the middle inside it
            assert_eq!(i.argb[0], 0, "clear");
            assert_eq!(i.argb[i.argb.len() / 2 + 2 * i.width as usize], 255, "opaque");
        }
        assert_eq!(icon(b"no image"), None);
    }
}
