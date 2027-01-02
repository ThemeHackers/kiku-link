//! Settings > Shortcut keys on macOS: the keys belong to the window's
//! process, which has the run loop they come through and stays until the user
//! quits it. A press asks the core for the action (hotkey.press). What the
//! keys are is in mac_keys.rs.
//!
//! Not run on a Mac yet.

use std::collections::BTreeMap;

use gpui_kit::{App, AsyncApp, Global, Keystroke};
use ipc::{HotkeyAction, Method, Snapshot};
use mac_sys::hotkey::{COMMAND, CONTROL, HotKey, HotKeys, OPTION, SHIFT, characters};
use tokio::sync::mpsc;

use crate::app;
use crate::mac_keys::{self, Typed};
pub use crate::mac_keys::{label, normalize};
use crate::windows;

fn typed(command: bool) -> Vec<Typed> {
    characters(command).into_iter().map(|k| (k.code, k.plain, k.shifted)).collect()
}

/// The shortcut a key press records, as saved
pub fn spec_of(k: &Keystroke) -> Option<String> {
    mac_keys::spec_of(k, &typed(k.modifiers.platform))
}

struct Registered {
    keys: HotKeys,
    /// Settings.hotkeys as last applied
    saved: BTreeMap<String, String>,
    /// action -> (its key, the registration)
    held: BTreeMap<HotkeyAction, (String, HotKey)>,
    failed: Vec<String>,
}

impl Global for Registered {}

/// The actions whose key is not in force. The core registers none here, so
/// its list (`Snapshot::hotkeys_failed`) has nothing to say.
pub fn failed(snap: &Snapshot, cx: &App) -> Vec<String> {
    match cx.try_global::<Registered>() {
        Some(r) => r.failed.clone(),
        None => snap.settings.hotkeys.keys().cloned().collect(),
    }
}

/// Registers the keys of the core's settings from now on
pub fn install(cx: &mut App) {
    // A press comes from Carbon, whatever the application does then
    let (press, mut pressed) = mpsc::unbounded_channel();
    let keys = match HotKeys::new(move |id| {
        let _ = press.send(id);
    }) {
        Ok(keys) => keys,
        Err(e) => return tracing::warn!("shortcut keys: {e}"),
    };
    cx.set_global(Registered { keys, saved: BTreeMap::new(), held: BTreeMap::new(), failed: Vec::new() });
    apply(cx);
    cx.observe(&app::core(cx), |_, cx| apply(cx)).detach();
    // The letters may be on other keys now
    cx.on_keyboard_layout_change(|cx| {
        let r = cx.global_mut::<Registered>();
        r.held.clear();
        r.saved.clear();
        apply(cx);
    })
    .detach();
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(id) = pressed.recv().await {
            let Some(&action) = HotkeyAction::ALL.get(id as usize) else { continue };
            cx.update(|cx| match action {
                // This process has the window. A key for Windows' tray window
                // can only come from a backup made there.
                HotkeyAction::OpenWindow | HotkeyAction::OpenFlyout => windows::show_main(None, true, cx),
                _ => app::send(Method::HotkeyPress { action }, cx),
            });
        }
    })
    .detach();
}

fn apply(cx: &mut App) {
    let core = app::core(cx);
    let Some(saved) = core.read(cx).snap().map(|s| &s.settings.hotkeys) else { return };
    if *saved == cx.global::<Registered>().saved {
        return;
    }
    let saved = saved.clone();
    let (wanted, mut failed) = mac_keys::wanted(&saved);
    let r = cx.global_mut::<Registered>();
    // Changed or removed keys go first: another action may take one of them
    r.held.retain(|action, (spec, _)| wanted.iter().any(|(a, s)| a == action && s == spec));
    for (id, action) in (0..).zip(HotkeyAction::ALL) {
        let Some((_, spec)) = wanted.iter().find(|(a, _)| *a == action) else { continue };
        if r.held.contains_key(&action) {
            continue;
        }
        let Some((code, held)) = mac_keys::registration(spec, typed) else {
            tracing::warn!("shortcut key for {}: {spec}: no such key on this keyboard", action.as_str());
            failed.push(action);
            continue;
        };
        let modifiers = [(held.control, CONTROL), (held.option, OPTION), (held.shift, SHIFT), (held.command, COMMAND)];
        let modifiers = modifiers.iter().filter(|(on, _)| *on).fold(0, |all, (_, m)| all | m);
        match r.keys.register(id, code.into(), modifiers) {
            Ok(key) => {
                tracing::info!("shortcut key for {}: {spec}", action.as_str());
                r.held.insert(action, (spec.clone(), key));
            }
            Err(e) => {
                tracing::warn!("shortcut key for {}: {spec}: {e}", action.as_str());
                failed.push(action);
            }
        }
    }
    r.failed = failed.into_iter().map(|a| a.as_str().to_owned()).collect();
    r.saved = saved;
}
