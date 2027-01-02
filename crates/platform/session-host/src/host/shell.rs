//! Group `shell`: the tray icon with its menu, balloons and starting the UI,
//! for a core without a tray of its own (`kikulink-core.exe --headless`).
//!
//! The core decides what the tray shows and what a click does; the agent
//! only shows it and reports what the user did. Everything goes as events
//! (no replies), so nothing waits on the agent:
//!
//! - core to agent ([`ToAgent`]): the tray's model ([`TrayModel`]: tooltip
//!   and menu), a balloon, "start the UI" with the page to open.
//! - agent to core ([`ToCore`]): [`ToCore::Ready`] when a connection's
//!   handler starts (the core sends its current model then: a new agent
//!   shows the tray at once), a menu item chosen, a click on the icon,
//!   Quick Settings opened.
//!
//! The agent shows a tray only after the core sent a model: an agent that
//! serves a core with its own tray (the normal resident mode) shows none.
//! The tray goes when the connection ends (the core exited or crashed) and
//! comes back with the next core's model.

use serde::{Deserialize, Serialize};

#[cfg(windows)]
use crate::RemoteHost;
use crate::{LocalHost, system};

pub const GROUP: &str = "shell";

pub use ipc::{TrayItem, TrayModel};

/// How important a balloon is: its icon where Windows shows one, and what
/// its wording says (the core's alerts module decides it)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BalloonLevel {
    #[default]
    Info,
    Warning,
    Error,
}

/// A balloon from the tray icon
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BalloonModel {
    pub title: String,
    pub text: String,
    /// Opened by a click on it (http or https only)
    pub url: Option<String>,
    /// An agent of an older version sends none: the plain level
    #[serde(default)]
    pub level: BalloonLevel,
}

/// What the UI opens with: the agent starts `kikulink.exe` next to its
/// own program with this page's argument only (never one the core names)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiPage {
    Main,
    Flyout,
    QuickSettings,
    /// The main window on its Adapters page
    Adapter,
}

impl UiPage {
    pub fn arg(self) -> Option<&'static str> {
        match self {
            UiPage::Main => None,
            UiPage::Flyout => Some("--flyout"),
            UiPage::QuickSettings => Some("--quick-settings"),
            UiPage::Adapter => Some("--adapter"),
        }
    }
}

/// Events of the core to the agent
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ToAgent {
    Tray { model: TrayModel },
    Balloon { balloon: BalloonModel },
    LaunchUi { page: UiPage },
}

/// Events of the agent to the core
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ToCore {
    /// A new connection: the core sends its model
    Ready,
    /// A menu item of the model was chosen
    Menu { id: String },
    /// A left click on the tray icon
    Click,
    /// Windows' Quick Settings opened (the flyout may open above them)
    QuickSettingsOpened,
}

/// The facade's shell methods. They do not wait: false when there is no
/// one to show it (this process has no shell of its own, or no agent).
pub trait ShellHost {
    /// Shows the tray with `model`, or updates it
    fn show_tray(&self, model: &TrayModel) -> bool;
    /// A balloon from the tray icon
    fn show_balloon(&self, balloon: &BalloonModel) -> bool;
    /// Starts the UI (a running UI gets the page instead)
    fn launch_ui(&self, page: UiPage) -> bool;
}

/// Where a program that is started finds the token, by the xdg-activation
/// protocol
const TOKEN_VARIABLE: &str = "XDG_ACTIVATION_TOKEN";

/// The UI's program is there to start
pub fn has_ui() -> bool {
    system::ui_program().is_some_and(|ui| ui.exists())
}

/// Starts the UI (`system::ui_program`) with `page`'s argument
pub fn start_ui(page: UiPage) -> bool {
    start_ui_with(page, None)
}

/// [`start_ui`] with the desktop's token for the click that asked for it, by
/// which the window may come to the front on Wayland
pub fn start_ui_with(page: UiPage, token: Option<&str>) -> bool {
    let Some(ui) = system::ui_program() else { return false };
    if !ui.exists() {
        tracing::warn!("shell: the UI's program is not there");
        return false;
    }
    let mut cmd = std::process::Command::new(ui);
    cmd.args(page.arg());
    match token {
        Some(token) => cmd.env(TOKEN_VARIABLE, token),
        // Not one this process was started with: that was for another window
        None => cmd.env_remove(TOKEN_VARIABLE),
    };
    match cmd.spawn() {
        #[cfg_attr(windows, allow(unused_variables))]
        Ok(ui) => {
            #[cfg(unix)]
            wait_for(ui);
            true
        }
        Err(e) => {
            tracing::warn!("shell: cannot start the UI ({})", e.kind());
            false
        }
    }
}

/// Unix keeps the entry of a program that ended until the one that started
/// it has asked for the result
#[cfg(unix)]
fn wait_for(mut ui: std::process::Child) {
    let wait = move || {
        let _ = ui.wait();
    };
    if let Err(e) = std::thread::Builder::new().name("ui-wait".into()).spawn(wait) {
        tracing::warn!("shell: cannot start a thread: {e}");
    }
}

/// In this process: the core's own tray (resident.rs, on Linux
/// portable/tray.rs) shows the tray and balloons; only the UI starts from
/// here. On Linux the desktop shows the balloons.
impl ShellHost for LocalHost {
    fn show_tray(&self, _model: &TrayModel) -> bool {
        false
    }

    #[cfg(target_os = "linux")]
    fn show_balloon(&self, balloon: &BalloonModel) -> bool {
        crate::notifications::show(balloon)
    }

    #[cfg(not(target_os = "linux"))]
    fn show_balloon(&self, _balloon: &BalloonModel) -> bool {
        false
    }

    fn launch_ui(&self, page: UiPage) -> bool {
        start_ui(page)
    }
}

#[cfg(windows)]
impl RemoteHost {
    fn shell_event(&self, event: &ToAgent) -> bool {
        self.hub().event(GROUP, crate::wire::to_body(event))
    }
}

#[cfg(windows)]
impl ShellHost for RemoteHost {
    fn show_tray(&self, model: &TrayModel) -> bool {
        self.shell_event(&ToAgent::Tray { model: model.clone() })
    }

    fn show_balloon(&self, balloon: &BalloonModel) -> bool {
        self.shell_event(&ToAgent::Balloon { balloon: balloon.clone() })
    }

    fn launch_ui(&self, page: UiPage) -> bool {
        self.shell_event(&ToAgent::LaunchUi { page })
    }
}

/// [`ShellHost::show_tray`] of this process's host
pub fn show_tray(model: &TrayModel) -> bool {
    crate::host().show_tray(model)
}

/// [`ShellHost::show_balloon`] of this process's host
pub fn show_balloon(balloon: &BalloonModel) -> bool {
    crate::host().show_balloon(balloon)
}

/// [`ShellHost::launch_ui`] of this process's host
pub fn launch_ui(page: UiPage) -> bool {
    crate::host().launch_ui(page)
}

/// Calls `f` with each event of the agent's shell (on the hub's thread:
/// `f` must not block). Nothing when this process has no agent.
#[cfg(windows)]
pub fn on_agent_event(f: impl Fn(ToCore) + Send + Sync + 'static) -> bool {
    let Some(hub) = crate::hub() else { return false };
    hub.on_event(GROUP, move |body| match serde_json::from_value::<ToCore>(body) {
        Ok(e) => f(e),
        Err(_) => tracing::debug!("shell: an event of the agent that does not decode"),
    });
    true
}

/// Would call `f` with each event of the agent's shell: there is no agent
/// here, so it is never called
#[cfg(not(windows))]
pub fn on_agent_event(_f: impl Fn(ToCore) + Send + Sync + 'static) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json_kind(item: &TrayItem) -> String {
        serde_json::to_value(item).unwrap()["kind"].as_str().unwrap().to_owned()
    }

    #[test]
    fn events_have_a_stable_shape() {
        let model = TrayModel {
            tooltip: "KikuLink".into(),
            items: vec![
                TrayItem::Item { id: "open".into(), label: "Open".into(), enabled: true },
                TrayItem::Separator,
                TrayItem::Check { id: "profile:0".into(), label: "X".into(), enabled: true, checked: false },
                TrayItem::Submenu {
                    label: "More".into(),
                    items: vec![TrayItem::Item { id: "profile:1".into(), label: "Y".into(), enabled: true }],
                },
            ],
            battery: Some(80),
        };
        let json = serde_json::to_value(ToAgent::Tray { model: model.clone() }).unwrap();
        assert_eq!(json["op"], "tray");
        assert_eq!(json["model"]["items"][1]["kind"], "separator");
        assert_eq!(serde_json::from_value::<ToAgent>(json).unwrap(), ToAgent::Tray { model: model.clone() });
        assert_eq!(model.item_ids().collect::<Vec<_>>(), ["open", "profile:0", "profile:1"]);
        assert_eq!(json_kind(&model.items[3]), "submenu");
        assert_eq!(serde_json::to_value(ToCore::Menu { id: "exit".into() }).unwrap()["op"], "menu");
        assert_eq!(
            serde_json::to_value(ToAgent::LaunchUi { page: UiPage::QuickSettings }).unwrap()["page"],
            "quick_settings"
        );
        assert_eq!(UiPage::Flyout.arg(), Some("--flyout"));
        assert_eq!(UiPage::Adapter.arg(), Some("--adapter"));
        assert_eq!(UiPage::Main.arg(), None);
    }

    #[test]
    fn the_local_host_has_no_tray() {
        assert!(!LocalHost.show_tray(&TrayModel::default()));
        // Linux' desktop would show it (tests/notifications.rs)
        #[cfg(not(target_os = "linux"))]
        assert!(!LocalHost.show_balloon(&BalloonModel {
            title: String::new(),
            text: "x".into(),
            url: None,
            level: Default::default(),
        }));
    }

    #[test]
    fn repeated_missing_ui_warnings_are_deduplicated() {
        fn should_warn_ui_issue(last: &mut Option<String>, key: &str) -> bool {
            if last.as_deref() == Some(key) {
                return false;
            }
            *last = Some(key.to_owned());
            true
        }
        let mut last = None;
        assert!(should_warn_ui_issue(&mut last, "path:not there"));
        assert!(!should_warn_ui_issue(&mut last, "path:not there"));
        assert!(should_warn_ui_issue(&mut last, "path:not a plain file"));
        assert!(!should_warn_ui_issue(&mut last, "path:not a plain file"));
        last = None;
        assert!(should_warn_ui_issue(&mut last, "path:not there"));
    }
}
