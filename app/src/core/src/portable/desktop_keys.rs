//! Settings > Shortcut keys on Linux: the desktop holds them
//! ([`linux_sys::shortcuts`]), if it has shortcut keys for applications.
//!
//! The desktop may ask the user about them, who may take another key there or
//! none. So what is in force is what the desktop says, whenever it says it: a
//! thread of its own waits for that and tells the window (Event::DesktopKeys,
//! Event::HotkeysFailed). Without such a desktop the window offers no shortcut
//! keys, and nothing else changes.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, Weak};

use ipc::HotkeyAction;
use linux_sys::shortcuts::{Shortcut, Shortcuts, Told, normalize};
use session_host::shell::UiPage;

use crate::state::CoreState;

/// The name of the package's desktop file, by which the desktop knows the
/// program
const APPLICATION: &str = "io.github.seiyafunaokajp.bluecaster";

type Keys = BTreeMap<String, String>;

enum News {
    /// Settings.hotkeys changed
    Saved(Keys),
    /// From the desktop
    Told(Told),
    /// The core ends
    End,
}

/// The thread's, while there is one
static NEWS: Mutex<Option<Sender<News>>> = Mutex::new(None);

fn news() -> std::sync::MutexGuard<'static, Option<Sender<News>>> {
    NEWS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Gives the keys back when the core ends
pub(crate) struct Running;

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(news) = news().take() {
            let _ = news.send(News::End);
        }
    }
}

pub(crate) fn start(state: &Arc<CoreState>) -> Running {
    let (tell, told) = mpsc::channel();
    *news() = Some(tell.clone());
    let state = Arc::downgrade(state);
    if let Err(e) = std::thread::Builder::new().name("shortcut-keys".into()).spawn(move || run(&state, tell, &told)) {
        tracing::warn!("shortcut keys: cannot start the thread: {e}");
    }
    Running
}

/// The keys saved, from now on
pub(crate) fn set(keys: Keys) {
    if let Some(news) = &*news() {
        let _ = news.send(News::Saved(keys));
    }
}

fn run(state: &Weak<CoreState>, tell: Sender<News>, news: &Receiver<News>) {
    // A program that starts with the computer, not with the desktop, must not
    // start the desktop's services
    let in_a_desktop = ["WAYLAND_DISPLAY", "DISPLAY"].iter().any(|name| std::env::var_os(name).is_some());
    let desktop = Shortcuts::new(APPLICATION, in_a_desktop, move |told| {
        let _ = tell.send(News::Told(told));
    });
    if let Err(why) = &desktop {
        tracing::info!("shortcut keys: none: {why}");
    }
    let desktop = desktop.ok();
    let (mut saved, mut told) = (Keys::new(), Told::Unavailable);
    while let Ok(first) = news.recv() {
        // All there is by now, before the window hears of it: the answer to
        // the keys before these says nothing about them
        let mut next = Some(first);
        while let Some(what) = next {
            match what {
                News::End => return,
                News::Saved(keys) => {
                    if let (Some(desktop), Some(state)) = (&desktop, state.upgrade()) {
                        let name = |a: HotkeyAction| state.tr(a.label_key(), a.as_str());
                        desktop.set(wanted(&keys).0.into_iter().map(|(a, key)| shortcut(a, key, name(a))).collect());
                    }
                    saved = keys;
                }
                News::Told(Told::Pressed(id, token)) => press(state, &id, token.as_deref()),
                News::Told(now) => {
                    log(&now);
                    told = now;
                }
            }
            next = news.try_recv().ok();
        }
        let Some(state) = state.upgrade() else { return };
        let (held, failed) = in_force(&saved, &told);
        state.desktop_keys(held);
        state.hotkeys_failed(failed);
    }
}

fn log(told: &Told) {
    match told {
        Told::Unavailable => tracing::info!("shortcut keys: the desktop has none for applications"),
        Told::Bound(keys) => tracing::info!("shortcut keys: the desktop holds {}", keys.len()),
        Told::Available | Told::Pressed(..) => {}
    }
}

fn press(state: &Weak<CoreState>, id: &str, token: Option<&str>) {
    let (Some(state), Some(action)) = (state.upgrade(), HotkeyAction::from_name(id)) else { return };
    if action == HotkeyAction::OpenWindow {
        // Without the token it may stay behind the others on Wayland
        session_host::shell::start_ui_with(UiPage::Main, token);
    } else {
        state.hotkey_pressed(action);
    }
}

fn shortcut(action: HotkeyAction, key: String, description: String) -> Shortcut {
    Shortcut { id: action.as_str().to_owned(), description, key }
}

/// Whether the action does something here. A key for one of the others can
/// only come from settings saved on Windows.
fn works_here(action: HotkeyAction) -> bool {
    !(action.is_adapter() || matches!(action, HotkeyAction::MuteOutput | HotkeyAction::OpenFlyout))
}

/// The key each action should have, written one way, and the actions whose key
/// is none here or is the one of an action before
fn wanted(saved: &Keys) -> (Vec<(HotkeyAction, String)>, Vec<HotkeyAction>) {
    let (mut keys, mut failed) = (Vec::<(HotkeyAction, String)>::new(), Vec::new());
    for action in HotkeyAction::ALL.into_iter().filter(|a| works_here(*a)) {
        let Some(key) = saved.get(action.as_str()).filter(|k| !k.is_empty()) else { continue };
        match normalize(key) {
            Some(key) if keys.iter().all(|(_, k)| *k != key) => keys.push((action, key)),
            _ => failed.push(action),
        }
    }
    (keys, failed)
}

/// What the window hears: the keys that the desktop holds (None: it has none
/// for applications), and the actions whose key is not in force. While the
/// desktop has not answered, no key counts as failed.
fn in_force(saved: &Keys, told: &Told) -> (Option<Keys>, Vec<String>) {
    let (wanted, mut failed) = wanted(saved);
    let held = match told {
        Told::Available | Told::Pressed(..) => Some(Keys::new()),
        Told::Bound(keys) => {
            failed.extend(wanted.iter().map(|(a, _)| *a).filter(|a| !keys.contains_key(a.as_str())));
            Some(keys.iter().map(|(id, key)| (id.clone(), key.clone())).collect())
        }
        Told::Unavailable => {
            failed.extend(wanted.iter().map(|(a, _)| *a));
            None
        }
    };
    failed.sort();
    (held, failed.into_iter().map(|a| a.as_str().to_owned()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(pairs: &[(&str, &str)]) -> Keys {
        pairs.iter().map(|(a, k)| ((*a).to_owned(), (*k).to_owned())).collect()
    }

    #[test]
    fn only_keys_that_can_work_are_asked_for() {
        let saved = keys(&[
            ("noise_cancellation", "Alt+Win+N"),
            ("resync", "ctrl+alt+r"),
            ("noise_transparency", "win+alt+n"),
            ("mic_mute", ""),
            ("from_a_newer_version", "ctrl+alt+x"),
            // From a Mac, and for what Windows alone has
            ("next_device", "cmd+n"),
            ("adapter_connect", "ctrl+alt+a"),
        ]);
        let (want, failed) = wanted(&saved);
        assert_eq!(
            want,
            [
                (HotkeyAction::Resync, "ctrl+alt+r".to_owned()),
                (HotkeyAction::NoiseCancellation, "alt+win+n".to_owned())
            ]
        );
        assert_eq!(failed, [HotkeyAction::NextDevice, HotkeyAction::NoiseTransparency]);
    }

    #[test]
    fn what_the_desktop_says_is_in_force() {
        let saved = keys(&[("resync", "ctrl+alt+r"), ("next_device", "ctrl+alt+n")]);
        let all = vec!["next_device".to_owned(), "resync".to_owned()];
        assert_eq!(in_force(&saved, &Told::Unavailable), (None, all.clone()));
        // The user may be looking at the desktop's question
        assert_eq!(in_force(&saved, &Told::Available), (Some(Keys::new()), Vec::new()));
        let took = Told::Bound([("resync".to_owned(), "Meta+R".to_owned())].into());
        assert_eq!(in_force(&saved, &took), (Some(keys(&[("resync", "Meta+R")])), all[..1].to_vec()));
        assert_eq!(in_force(&saved, &Told::Bound([].into())), (Some(Keys::new()), all));
    }
}
