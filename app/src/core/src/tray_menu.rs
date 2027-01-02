//! The tray's menu and what its items do, for every tray: the resident
//! core's own (resident.rs), the session agent's on Windows (headless.rs,
//! shown by agent_shell.rs), the desktop's on Linux (portable/tray.rs) and
//! the window's menu bar item on macOS, which gets the menu with the state
//! (Snapshot::tray_menu) and sends back what the user chose (tray.choose).
//!
//! [`tray_model`] makes the menu from the core's view of the state, and
//! [`tray_action`] does what the user chose.

use std::sync::Arc;

use session_host::shell::{ToCore, TrayItem, TrayModel, UiPage};

use crate::adapter_switch::Owner;
use crate::state::{CoreState, TrayView};

/// Devices listed in the menu itself (as v1); the others are in a submenu
const TRAY_PROFILES: usize = 10;

/// The volume submenu's levels in percent, and how far they are apart
const VOLUME_LEVELS: [u32; 6] = [100, 80, 60, 40, 20, 0];
const VOLUME_LEVELS_STEP: u32 = 20;

/// The tray before the core's first view
#[cfg(any(windows, target_os = "linux", test))]
pub(crate) fn first_view() -> TrayView {
    TrayView { tooltip: "BlueCaster".into(), language: "en".into(), ..TrayView::default() }
}

fn tr(lang: &str, key: &str, default: &str) -> String {
    bluecaster_core::messages::translate(lang, key, default)
}

/// The tray menu's noise control (AirPods, #595): a heading that cannot be
/// chosen, then each listening mode
struct NoiseMenu {
    pub title: String,
    pub modes: Vec<NoiseItem>,
}

/// A listening mode in the tray menu: "noise:<i>" of `TrayView::noise_modes`,
/// checked when in force
struct NoiseItem {
    pub id: String,
    pub label: String,
    pub checked: bool,
}

/// None when the earbuds offer no listening modes
fn noise_menu(view: &TrayView) -> Option<NoiseMenu> {
    if view.noise_modes.is_empty() {
        return None;
    }
    let lang = view.language.as_str();
    let modes = view.noise_modes.iter().enumerate().map(|(i, &m)| {
        let (key, default) = match m {
            ipc::NoiseMode::Off => ("ui.home.noise_off", "Off"),
            ipc::NoiseMode::NoiseCancellation => ("ui.home.noise_cancellation", "Noise cancellation"),
            ipc::NoiseMode::Transparency => ("ui.home.noise_transparency", "Transparency"),
            ipc::NoiseMode::Adaptive => ("ui.home.noise_adaptive", "Adaptive"),
        };
        NoiseItem { id: format!("noise:{i}"), label: tr(lang, key, default), checked: view.noise == Some(m) }
    });
    Some(NoiseMenu { title: tr(lang, "ui.home.noise_control", "Noise control"), modes: modes.collect() })
}

/// The listening mode a "noise:<i>" menu item stands for
fn noise_mode_of(view: &TrayView, id: &str) -> Option<ipc::NoiseMode> {
    let i = id.strip_prefix("noise:")?.parse::<usize>().ok()?;
    view.noise_modes.get(i).copied()
}

/// The tray's menu: open, the devices, the earbuds' noise control, what the
/// stream offers, the adapter's hand-over, exit
pub(crate) fn tray_model(view: &TrayView) -> TrayModel {
    let lang = view.language.as_str();
    let item = |id: &str, label: String, enabled: bool| TrayItem::Item { id: id.into(), label, enabled };
    let mut items = vec![item("open", tr(lang, "tray.open", "Open BlueCaster"), true), TrayItem::Separator];
    // Each by its device (issue #86: profile names are not shown)
    let mut devices: Vec<TrayItem> = view
        .profiles
        .iter()
        .zip(&view.labels)
        .enumerate()
        .map(|(i, (name, label))| {
            let checked = view.streaming && view.active_profile.as_deref() == Some(name.as_str());
            TrayItem::Check { id: format!("profile:{i}"), label: label.clone(), enabled: true, checked }
        })
        .collect();
    let more = devices.split_off(devices.len().min(TRAY_PROFILES));
    if !devices.is_empty() {
        items.append(&mut devices);
        if !more.is_empty() {
            items.push(TrayItem::Submenu { label: tr(lang, "tray.more_devices", "More devices"), items: more });
        }
        items.push(TrayItem::Separator);
    }
    if let Some(noise) = noise_menu(view) {
        items.push(item("noise", noise.title, false));
        for m in noise.modes {
            items.push(TrayItem::Check { id: m.id, label: m.label, enabled: true, checked: m.checked });
        }
        items.push(TrayItem::Separator);
    }
    if let Some(volume) = view.volume {
        // The level nearest to the headphones' own
        let now = (u32::from(volume) * 100 + 63) / 127;
        let near = |level: u32| now.abs_diff(level) <= VOLUME_LEVELS_STEP / 2;
        let levels = VOLUME_LEVELS.iter().map(|&level| TrayItem::Check {
            id: format!("volume:{level}"),
            label: format!("{level}%"),
            enabled: true,
            checked: near(level),
        });
        items.push(TrayItem::Submenu { label: tr(lang, "volume.label", "Volume"), items: levels.collect() });
    }
    if let Some((shown, with_on)) = view.headset {
        use ipc::HeadsetMicMode::{Auto, Off, On};
        let modes = [(Off, "Off"), (Auto, "Auto"), (On, "On")].into_iter().filter(|(m, _)| *m != On || with_on);
        let modes = modes.map(|(m, default)| TrayItem::Check {
            id: format!("headset:{}", m.as_str()),
            label: tr(lang, &format!("ui.headset_mic_{}", m.as_str()), default),
            enabled: true,
            checked: m == shown,
        });
        let label = tr(lang, "ui.dev.measure_mic", "Headset microphone");
        items.push(TrayItem::Submenu { label, items: modes.collect() });
    }
    if let Some(checked) = view.eq {
        items.push(TrayItem::Check {
            id: "eq".into(),
            label: tr(lang, "eq.title", "Equalizer"),
            enabled: true,
            checked,
        });
    }
    if let Some(checked) = view.mute_output {
        let label = tr(lang, "capture.mute_output", "Mute Windows default output while connected");
        items.push(TrayItem::Check { id: "mute_output".into(), label, enabled: true, checked });
    }
    if view.resync {
        items.push(item("resync", tr(lang, "ui.settings.resync_key", "Reset audio delay"), true));
    }
    items.push(item("disconnect", tr(lang, "tray.disconnect", "Disconnect"), view.streaming));
    items.push(TrayItem::Separator);
    if let Some(to) = view.adapter {
        let (id, label) = match to {
            Owner::Windows => {
                ("adapter:windows", tr(lang, "ui.adapter.restore_title", "Return the adapter to Windows"))
            }
            Owner::BlueCaster => {
                ("adapter:connect", tr(lang, "tray.adapter_connect", "Switch the adapter to BlueCaster and connect"))
            }
        };
        items.push(item(id, label, !view.adapter_busy));
        items.push(TrayItem::Separator);
    }
    // As the other programs of the system call it
    let exit =
        if cfg!(windows) { tr(lang, "tray.exit", "Exit") } else { tr(lang, "ui.settings.quit", "Quit BlueCaster") };
    items.push(item("exit", exit, true));
    TrayModel { tooltip: view.tooltip.clone(), items, battery: view.battery }
}

/// What the tray's actions do in the core. Each tray says what differs;
/// the rest is the core's own.
pub(crate) trait TrayCore {
    /// None: the core ends
    fn state(&self) -> Option<Arc<CoreState>>;
    fn quit(&self);
    fn launch_ui(&self, page: UiPage);
    /// A new agent: the tray as it is now, the Run values looked at
    fn agent_ready(&self);

    fn start_profile(&self, name: &str) {
        if let Some(s) = self.state() {
            // A manual start: one broadcast at a time, as from the window
            s.end_classic_for_manual_start_blocking(name);
            s.connect_unseen(name, "tray");
        }
    }

    fn stop(&self) {
        if let Some(s) = self.state() {
            s.stop();
        }
    }

    /// The streaming earbuds' listening mode (AirPods)
    fn set_noise_control(&self, mode: ipc::NoiseMode) {
        if let Some(s) = self.state()
            && !s.service.set_noise_control(mode)
        {
            tracing::info!("tray: the earbuds take no {mode:?} now");
        }
    }

    /// The headset mode of the device in use, as the window's mode buttons
    fn set_headset_mic(&self, mode: ipc::HeadsetMicMode) {
        if let Some(s) = self.state() {
            s.set_headset_mic(Some(mode), "tray");
        }
    }

    /// The headphone volume (0..127)
    fn set_volume(&self, volume: u8) {
        if let Some(s) = self.state() {
            s.set_volume(volume, "tray");
        }
    }

    /// The equalizers of the device in use on or off, as Home's button
    fn turn_eq(&self, on: bool) {
        if let Some(s) = self.state() {
            s.turn_eq(Some(on), "tray");
        }
    }

    /// Windows' default output muted while connected or not
    fn mute_output(&self, muted: bool) {
        if let Some(s) = self.state() {
            s.mute_output(Some(muted), "tray");
        }
    }

    fn resync(&self) {
        if let Some(s) = self.state() {
            s.resync("tray");
        }
    }

    /// The adapter to Windows or to BlueCaster; returns at once
    fn switch_adapter(&self, to: Owner) {
        if let Some(s) = self.state() {
            s.switch_adapter(to, "tray");
        }
    }

    /// A click on the icon opens the flyout, not the main window
    fn click_opens_flyout(&self) -> bool {
        self.state().is_some_and(|s| s.tray_click_opens_flyout())
    }

    /// The flyout opens above Quick Settings
    fn flyout_with_quick_settings(&self) -> bool {
        self.state().is_some_and(|s| s.flyout_with_quick_settings())
    }
}

/// The core for a menu that a client shows (macOS): it has no icon to click
/// and opens its window itself
pub(crate) struct ClientMenu(pub Arc<CoreState>);

impl TrayCore for ClientMenu {
    fn state(&self) -> Option<Arc<CoreState>> {
        Some(self.0.clone())
    }

    fn quit(&self) {
        self.0.quit();
    }

    fn launch_ui(&self, _: UiPage) {
        tracing::debug!("tray: the window opens itself");
    }

    fn agent_ready(&self) {}
}

/// Does what the user did with the tray (`view`: the tray's last view, whose
/// devices the menu lists)
pub(crate) fn tray_action(core: &dyn TrayCore, view: &TrayView, action: ToCore) {
    match action {
        ToCore::Ready => core.agent_ready(),
        ToCore::Click => core.launch_ui(if core.click_opens_flyout() { UiPage::Flyout } else { UiPage::Main }),
        ToCore::QuickSettingsOpened => {
            if core.flyout_with_quick_settings() {
                core.launch_ui(UiPage::QuickSettings);
            }
        }
        ToCore::Menu { id } => match id.as_str() {
            "open" => core.launch_ui(UiPage::Main),
            "headset:off" => core.set_headset_mic(ipc::HeadsetMicMode::Off),
            "headset:auto" => core.set_headset_mic(ipc::HeadsetMicMode::Auto),
            "headset:on" => core.set_headset_mic(ipc::HeadsetMicMode::On),
            // As the menu showed it: a second click before the menu follows
            // asks for the same again
            "eq" => match view.eq {
                Some(on) => core.turn_eq(!on),
                None => tracing::debug!("tray: the equalizer of an older menu"),
            },
            "mute_output" => match view.mute_output {
                Some(muted) => core.mute_output(!muted),
                None => tracing::debug!("tray: the output mute of an older menu"),
            },
            "resync" => core.resync(),
            "disconnect" => core.stop(),
            "adapter:windows" => core.switch_adapter(Owner::Windows),
            "adapter:connect" => core.switch_adapter(Owner::BlueCaster),
            "exit" => core.quit(),
            other if other.starts_with("volume:") => {
                match other["volume:".len()..].parse::<u32>().ok().filter(|p| *p <= 100) {
                    Some(percent) => core.set_volume(((percent * 127 + 50) / 100) as u8),
                    None => tracing::debug!("tray: unknown volume"),
                }
            }
            other if other.starts_with("noise:") => match noise_mode_of(view, other) {
                Some(mode) => core.set_noise_control(mode),
                None => tracing::debug!("tray: listening mode of an older menu"),
            },
            other => match other.strip_prefix("profile:").and_then(|i| i.parse::<usize>().ok()) {
                Some(i) => match view.profiles.get(i) {
                    Some(name) => core.start_profile(name),
                    None => tracing::debug!("tray: profile {i} of an older menu"),
                },
                None => tracing::debug!("tray: unknown menu item"),
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn view(streaming: bool) -> TrayView {
        TrayView {
            streaming,
            tooltip: "BlueCaster\nSony WH".into(),
            profiles: vec!["p1".into(), "p2".into()],
            labels: vec!["Sony WH".into(), "Buds".into()],
            active_profile: Some("p2".into()),
            ..first_view()
        }
    }

    /// AirPods: their listening modes between the profiles and Disconnect,
    /// under a heading, the one in force checked; a click asks for one
    #[test]
    fn noise_control_in_the_menu() {
        use ipc::NoiseMode::*;
        let v = TrayView {
            noise_modes: vec![Off, NoiseCancellation, Transparency],
            noise: Some(Transparency),
            ..view(true)
        };
        let m = tray_model(&v);
        assert_eq!(
            m.item_ids().collect::<Vec<_>>(),
            ["open", "profile:0", "profile:1", "noise", "noise:0", "noise:1", "noise:2", "disconnect", "exit"]
        );
        assert!(m.items.contains(&TrayItem::Item {
            id: "noise".into(),
            label: "Noise control".into(),
            enabled: false
        }));
        let checked: Vec<&str> = m
            .items
            .iter()
            .filter_map(|i| match i {
                TrayItem::Check { id, checked: true, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(checked, ["profile:1", "noise:2"]);
        assert!(m.items.contains(&TrayItem::Check {
            id: "noise:1".into(),
            label: "Noise cancellation".into(),
            enabled: true,
            checked: false
        }));
        let fake = Fake::default();
        for id in ["noise:1", "noise:9", "noise:x", "noise"] {
            tray_action(&fake, &v, ToCore::Menu { id: id.into() });
        }
        assert_eq!(*fake.did.borrow(), ["noise NoiseCancellation"]);
    }

    #[test]
    fn the_menu_lists_what_there_is() {
        let m = tray_model(&view(true));
        assert_eq!(m.tooltip, "BlueCaster\nSony WH");
        assert_eq!(m.item_ids().collect::<Vec<_>>(), ["open", "profile:0", "profile:1", "disconnect", "exit"]);
        let checked: Vec<bool> = m
            .items
            .iter()
            .filter_map(|i| if let TrayItem::Check { checked, .. } = i { Some(*checked) } else { None })
            .collect();
        assert_eq!(checked, [false, true]);
        assert!(m.items.contains(&TrayItem::Item {
            id: "disconnect".into(),
            label: "Disconnect".into(),
            enabled: true
        }));
        // Not streaming: nothing checked, nothing to disconnect
        let idle = tray_model(&view(false));
        assert!(idle.items.iter().all(|i| !matches!(i, TrayItem::Check { checked: true, .. })));
        assert!(idle.items.contains(&TrayItem::Item {
            id: "disconnect".into(),
            label: "Disconnect".into(),
            enabled: false
        }));
        // No profiles: one separator fewer
        let first = tray_model(&first_view());
        assert_eq!(first.item_ids().collect::<Vec<_>>(), ["open", "disconnect", "exit"]);
        assert_eq!(first.items.len(), 5);
    }

    /// The devices after the first ten are one level down, and connect too
    #[test]
    fn more_than_ten_devices_go_into_a_submenu() {
        let many = |n: usize| TrayView {
            profiles: (0..n).map(|i| format!("p{i}")).collect(),
            labels: (0..n).map(|i| format!("d{i}")).collect(),
            active_profile: Some("p11".into()),
            ..view(true)
        };
        let submenu = |v: &TrayView| {
            tray_model(v).items.into_iter().find_map(|i| match i {
                TrayItem::Submenu { label, items } => Some((label, items)),
                _ => None,
            })
        };
        assert_eq!(submenu(&many(10)), None);
        let v = many(12);
        let (label, items) = submenu(&v).unwrap();
        assert_eq!(label, "More devices");
        let check = |i: usize, checked| TrayItem::Check {
            id: format!("profile:{i}"),
            label: format!("d{i}"),
            enabled: true,
            checked,
        };
        assert_eq!(items, [check(10, false), check(11, true)]);
        assert_eq!(tray_model(&v).item_ids().filter(|i| i.starts_with("profile:")).count(), 12);
        let fake = Fake::default();
        tray_action(&fake, &v, ToCore::Menu { id: "profile:11".into() });
        assert_eq!(*fake.did.borrow(), ["start p11"]);
    }

    #[test]
    fn the_stream_adds_its_own_items() {
        let v = TrayView { resync: true, ..view(true) };
        let m = tray_model(&v);
        let ids: Vec<&str> = m.item_ids().collect();
        assert_eq!(ids, ["open", "profile:0", "profile:1", "resync", "disconnect", "exit"]);
        let fake = Fake::default();
        tray_action(&fake, &view(true), ToCore::Menu { id: "resync".into() });
        assert_eq!(*fake.did.borrow(), ["resync"]);
    }

    /// Submenus: the volume in steps, the nearest one checked, and the
    /// headset modes of the window's buttons
    #[test]
    fn the_volume_and_the_headset_mode_are_submenus() {
        use ipc::HeadsetMicMode::{Auto, Off};
        let v = TrayView { volume: Some(100), headset: Some((Auto, false)), ..view(true) };
        let m = tray_model(&v);
        let submenu = |label: &str| {
            let found = m.items.iter().find_map(|i| match i {
                TrayItem::Submenu { label: l, items } if l == label => Some(items),
                _ => None,
            });
            let shown = |i: &TrayItem| match i {
                TrayItem::Check { id, label, checked, .. } => {
                    format!("{id}={label}{}", if *checked { "*" } else { "" })
                }
                other => format!("{other:?}"),
            };
            found.unwrap_or_else(|| panic!("no submenu {label}")).iter().map(shown).collect::<Vec<_>>()
        };
        // 100 of 127 is 79 %
        let levels =
            ["volume:100=100%", "volume:80=80%*", "volume:60=60%", "volume:40=40%", "volume:20=20%", "volume:0=0%"];
        assert_eq!(submenu("Volume"), levels);
        assert_eq!(submenu("Headset microphone"), ["headset:off=Off", "headset:auto=Auto*"]);
        // On is developer mode's
        let developer = tray_model(&TrayView { headset: Some((Off, true)), ..view(true) });
        assert!(developer.item_ids().any(|i| i == "headset:on"));
        assert!(!developer.item_ids().any(|i| i.starts_with("volume:")));
        let fake = Fake::default();
        for id in ["volume:100", "volume:60", "volume:0", "volume:101", "headset:off", "headset:auto"] {
            tray_action(&fake, &v, ToCore::Menu { id: id.into() });
        }
        assert_eq!(*fake.did.borrow(), ["volume 127", "volume 76", "volume 0", "headset Off", "headset Auto"]);
    }

    /// One entry for the adapter, the way it can go now
    #[test]
    fn the_adapter_goes_to_the_other_owner() {
        let entry = |v: &TrayView| {
            tray_model(v).items.into_iter().find_map(|i| match i {
                TrayItem::Item { id, label, enabled } if id.starts_with("adapter:") => Some((id, label, enabled)),
                _ => None,
            })
        };
        assert_eq!(entry(&view(false)), None);
        let v = TrayView { adapter: Some(Owner::Windows), ..view(true) };
        assert_eq!(entry(&v), Some(("adapter:windows".into(), "Return the adapter to Windows".into(), true)));
        let v = TrayView { adapter: Some(Owner::BlueCaster), adapter_busy: true, ..view(false) };
        let (id, label, enabled) = entry(&v).unwrap();
        assert_eq!((id.as_str(), enabled), ("adapter:connect", false));
        assert_eq!(label, "Switch the adapter to BlueCaster and connect");
        let fake = Fake::default();
        for id in ["adapter:windows", "adapter:connect"] {
            tray_action(&fake, &v, ToCore::Menu { id: id.into() });
        }
        assert_eq!(*fake.did.borrow(), ["adapter Windows", "adapter BlueCaster"]);
    }

    /// The streaming device's battery goes to the agent, which draws it as
    /// the icon (#807)
    #[test]
    fn the_battery_level_goes_to_the_agent() {
        assert_eq!(tray_model(&view(true)).battery, None);
        let v = TrayView { battery: Some(55), ..view(true) };
        assert_eq!(tray_model(&v).battery, Some(55));
    }

    #[derive(Default)]
    struct Fake {
        flyout: bool,
        quick_settings: bool,
        did: RefCell<Vec<String>>,
    }

    impl TrayCore for Fake {
        fn state(&self) -> Option<Arc<CoreState>> {
            None
        }
        fn set_headset_mic(&self, mode: ipc::HeadsetMicMode) {
            self.did.borrow_mut().push(format!("headset {mode:?}"));
        }
        fn set_volume(&self, volume: u8) {
            self.did.borrow_mut().push(format!("volume {volume}"));
        }
        fn resync(&self) {
            self.did.borrow_mut().push("resync".into());
        }
        fn turn_eq(&self, on: bool) {
            self.did.borrow_mut().push(format!("eq {on}"));
        }
        fn mute_output(&self, muted: bool) {
            self.did.borrow_mut().push(format!("mute output {muted}"));
        }
        fn switch_adapter(&self, to: Owner) {
            self.did.borrow_mut().push(format!("adapter {to:?}"));
        }
        fn start_profile(&self, name: &str) {
            self.did.borrow_mut().push(format!("start {name}"));
        }
        fn stop(&self) {
            self.did.borrow_mut().push("stop".into());
        }
        fn set_noise_control(&self, mode: ipc::NoiseMode) {
            self.did.borrow_mut().push(format!("noise {mode:?}"));
        }
        fn quit(&self) {
            self.did.borrow_mut().push("quit".into());
        }
        fn launch_ui(&self, page: UiPage) {
            self.did.borrow_mut().push(format!("ui {page:?}"));
        }
        fn click_opens_flyout(&self) -> bool {
            self.flyout
        }
        fn flyout_with_quick_settings(&self) -> bool {
            self.quick_settings
        }
        fn agent_ready(&self) {
            self.did.borrow_mut().push("ready".into());
        }
    }

    /// The equalizer and the output mute: check items while they apply, each
    /// click the other way round from what the menu showed
    #[test]
    fn the_equalizer_and_the_output_mute_are_check_items() {
        let v = TrayView { eq: Some(true), mute_output: Some(false), ..view(true) };
        let m = tray_model(&v);
        let ids: Vec<&str> = m.item_ids().collect();
        assert_eq!(ids, ["open", "profile:0", "profile:1", "eq", "mute_output", "disconnect", "exit"]);
        let label = "Equalizer".to_string();
        assert!(m.items.contains(&TrayItem::Check { id: "eq".into(), label, enabled: true, checked: true }));
        let label = "Mute Windows default output while connected".to_string();
        assert!(m.items.contains(&TrayItem::Check { id: "mute_output".into(), label, enabled: true, checked: false }));
        let fake = Fake::default();
        let menu = |id: &str| ToCore::Menu { id: id.into() };
        tray_action(&fake, &v, menu("eq"));
        tray_action(&fake, &v, menu("mute_output"));
        // Of an older menu: the device has no equalizer, the mixer is off
        tray_action(&fake, &view(true), menu("eq"));
        tray_action(&fake, &view(true), menu("mute_output"));
        assert_eq!(*fake.did.borrow(), ["eq false", "mute output true"]);
        assert!(!tray_model(&view(true)).item_ids().any(|id| id == "eq" || id == "mute_output"));
    }

    #[test]
    fn an_item_does_what_it_says() {
        let v = view(true);
        let menu = |id: &str| ToCore::Menu { id: id.into() };
        let fake = Fake::default();
        for a in [
            ToCore::Ready,
            menu("open"),
            menu("profile:1"),
            menu("profile:7"),
            menu("profile:x"),
            menu("nonsense"),
            menu("disconnect"),
            ToCore::Click,
            ToCore::QuickSettingsOpened,
            menu("exit"),
        ] {
            tray_action(&fake, &v, a);
        }
        assert_eq!(*fake.did.borrow(), ["ready", "ui Main", "start p2", "stop", "ui Main", "quit"]);
        // Settings: the click opens the flyout, or the flyout opens with
        // Quick Settings (then the click opens the window)
        let flyout = Fake { flyout: true, ..Fake::default() };
        tray_action(&flyout, &v, ToCore::Click);
        let qs = Fake { quick_settings: true, ..Fake::default() };
        tray_action(&qs, &v, ToCore::QuickSettingsOpened);
        assert_eq!(*flyout.did.borrow(), ["ui Flyout"]);
        assert_eq!(*qs.did.borrow(), ["ui QuickSettings"]);
    }
}
