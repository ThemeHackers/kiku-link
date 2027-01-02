//! The decisions behind About, the service add-on (its row on the Tools
//! screen and the connection screen's notices) and VB-Audio's cables (the
//! line, the dialog, the dialog once after an update).

use ipc::{AudioDevice, Settings};

use crate::i18n::t;
use crate::links::{LINKS, third_party_url};
use crate::profile::{hifi_cable, vb_cable};
use crate::t;

// ---- About -----------------------------------------------------------------

/// Update release channel derived from user settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateChannel {
    Stable,
    Beta,
    Alpha,
}

impl UpdateChannel {
    /// Resolves the update channel configured in user settings.
    pub fn from_settings(s: &Settings) -> Self {
        if s.developer_mode && s.include_prereleases {
            Self::Alpha
        } else if s.include_prereleases {
            Self::Beta
        } else {
            Self::Stable
        }
    }

    /// Translation key for this channel's display badge.
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Stable => "ui.about.channel_stable",
            Self::Beta => "ui.about.channel_beta",
            Self::Alpha => "ui.about.channel_alpha",
        }
    }
}

/// Extracts a concise pre-release tag ("Alpha", "Beta", "RC") from a semver string.
pub fn version_tag(version: &str) -> Option<&'static str> {
    let (_, pre) = version.split_once('-')?;
    let lower = pre.to_ascii_lowercase();
    if lower.contains("alpha") {
        Some("Alpha")
    } else if lower.contains("beta") {
        Some("Beta")
    } else if lower.contains("rc") {
        Some("RC")
    } else {
        None
    }
}

/// Human-friendly CPU architecture label for system info display.
pub fn arch_label(arch: &str) -> String {
    match arch.trim() {
        "x86_64" => "x64 (x86_64)".into(),
        "aarch64" => "ARM64 (aarch64)".into(),
        "x86" => "x86".into(),
        "" => "-".into(),
        other => other.into(),
    }
}

/// Fraction (0.0..=1.0) completed for a download with a known total byte size.
pub fn download_progress_ratio(downloaded: u64, total: Option<u64>) -> Option<f32> {
    let total = total.filter(|&n| n > 0)?;
    Some((downloaded as f64 / total as f64).clamp(0.0, 1.0) as f32)
}

/// Compact byte-progress string shown inside `ui.update.downloading`.
pub fn format_download_size(downloaded: u64, total: Option<u64>) -> String {
    const MB: f64 = 1_048_576.0;
    let dl = downloaded as f64 / MB;
    match total.filter(|&n| n > 0) {
        Some(t) => {
            let pct = ((downloaded as f64 / t as f64) * 100.0).clamp(0.0, 100.0).round() as u32;
            format!("{dl:.1} / {:.1} MB ({pct}%)", t as f64 / MB)
        }
        None => format!("{dl:.1} MB"),
    }
}

/// System/build fields copied by "Copy version info" on the About screen.
pub struct VersionSummary<'a> {
    pub ui_version: &'a str,
    pub core_version: &'a str,
    pub arch: &'a str,
    pub run_mode: &'a str,
    pub updater_mode: &'a str,
    pub channel: &'a str,
}

/// Formats a clean clipboard summary of KikuLink's build and update runtime info.
pub fn format_version_summary(info: &VersionSummary<'_>) -> String {
    let core = if info.core_version.is_empty() { "-" } else { info.core_version };
    format!(
        "KikuLink {} ({})\nCore: {}\nMode: {}\nUpdater: {} ({})\nPortal: {}",
        info.ui_version,
        arch_label(info.arch),
        core,
        info.run_mode,
        info.updater_mode,
        info.channel,
        LINKS.portal,
    )
}

/// Where the licence texts are
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Licenses {
    /// The folder shipped next to the programs
    Folder(String),
    /// A development build has none: the release's copy online
    Online(String),
}

/// The licence texts shipped next to the programs; a development build has
/// none, so the release's copy online
pub fn licenses(dir: Option<String>, version: &str) -> Licenses {
    match dir {
        Some(dir) if !dir.is_empty() => Licenses::Folder(dir),
        _ => Licenses::Online(third_party_url(version)),
    }
}

// ---- The service add-on ----------------------------------------------------

/// The service's state, without the versions it carries
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceKind {
    NotAdded,
    Running,
    Stopped,
    NeedsUpdate,
    AppOlder,
}

/// How a set-up ended
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupOutcome {
    Done,
    /// Removed, but not all of its data
    DataLeft,
    Declined,
    /// The set-up tool's exit code
    Failed(u32),
    NotStarted,
}

/// The message for a set-up that did not end well, or None
pub fn setup_error(outcome: SetupOutcome) -> Option<String> {
    match outcome {
        SetupOutcome::Done => None,
        SetupOutcome::DataLeft => Some(t("ui.service.data_left")),
        SetupOutcome::Declined => Some(t("error.admin_declined")),
        SetupOutcome::Failed(code) => Some(t!("ui.service.failed", code)),
        SetupOutcome::NotStarted => Some(t("ui.service.not_started")),
    }
}

/// The state's line under "Keyboards and mice on every screen"
pub fn service_state_text(kind: ServiceKind) -> &'static str {
    match kind {
        ServiceKind::NotAdded => "ui.service.state_not_added",
        ServiceKind::Running => "ui.service.state_running",
        ServiceKind::Stopped => "ui.service.state_stopped",
        ServiceKind::NeedsUpdate => "ui.service.state_needs_update",
        ServiceKind::AppOlder => "ui.service.state_app_older",
    }
}

/// The row's first button
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceButton {
    /// Asks first (ServiceAddDialog), then installs
    Add,
    /// Runs the update
    Update,
    /// Interactive users may not start a service: the update starts it,
    /// with an administrator's approval
    Start,
}

/// The row's buttons: the first one, and whether Remove is offered
pub fn service_buttons(kind: ServiceKind) -> (Option<ServiceButton>, bool) {
    let first = match kind {
        ServiceKind::NotAdded => Some(ServiceButton::Add),
        ServiceKind::NeedsUpdate => Some(ServiceButton::Update),
        ServiceKind::Stopped => Some(ServiceButton::Start),
        ServiceKind::Running | ServiceKind::AppOlder => None,
    };
    (first, !matches!(kind, ServiceKind::NotAdded | ServiceKind::AppOlder))
}

// ---- VB-Audio's cables -----------------------------------------------------

/// The warning hidden on the Developer page (developer mode only)
pub fn cable_warning_hidden(s: &Settings) -> bool {
    s.developer_mode && (s.vb_cable_note_hidden || s.hifi_cable_note_hidden)
}

/// A cable is among Windows' outputs; None until they are read
pub fn cable_installed(devices: Option<&[AudioDevice]>, hifi: bool) -> Option<bool> {
    let list = devices?;
    Some(if hifi { hifi_cable(list).is_some() } else { vb_cable(list).is_some() })
}

/// The line on Audio Devices and the setup: None while hidden (outputs not
/// read yet, or hidden in developer mode); Some(true) while a cable is
/// missing (amber), Some(false) once both are installed (green)
pub fn cable_line(devices: Option<&[AudioDevice]>, s: &Settings) -> Option<bool> {
    let list = devices?;
    if cable_warning_hidden(s) {
        return None;
    }
    Some(vb_cable(list).is_none() || hifi_cable(list).is_none())
}

/// What the dialog once after an update does when the main window opens
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CablesOnceStart {
    /// Shown already, or a first setup (which shows the line itself)
    Nothing,
    /// The warning is hidden in developer mode: nothing to show, it only
    /// counts as shown
    CountAsShown,
    /// Read Windows' outputs, then [`cables_once_opens`]
    Read,
}

pub fn cables_once_start(s: &Settings) -> CablesOnceStart {
    if s.cables_dialog_shown || !s.setup_done {
        CablesOnceStart::Nothing
    } else if cable_warning_hidden(s) {
        CablesOnceStart::CountAsShown
    } else {
        CablesOnceStart::Read
    }
}

/// Outputs read: the dialog opens while a cable is missing; both cables
/// installed only counts as shown
pub fn cables_once_opens(devices: &[AudioDevice]) -> bool {
    vb_cable(devices).is_none() || hifi_cable(devices).is_none()
}

/// A cable's button
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CableButton {
    Uninstall,
    /// VB-CABLE: the core fetches VB-Audio's pack and runs its setup
    Install,
    /// VB-Audio's page (the Hi-Fi Cable, or VB-CABLE after a failed install)
    Download,
}

/// A cable's buttons: none until Windows' outputs are read
pub fn cable_buttons(installed: Option<bool>, hifi: bool, failed: bool) -> Vec<CableButton> {
    match installed {
        None => vec![],
        Some(true) => vec![CableButton::Uninstall],
        Some(false) if hifi => vec![CableButton::Download],
        Some(false) if failed => vec![CableButton::Install, CableButton::Download],
        Some(false) => vec![CableButton::Install],
    }
}

/// How an install or uninstall ended, for the cable's row
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CableAfter {
    /// "Restart" note, and Windows' outputs read again for a while
    pub restart: bool,
    /// The error goes to the notice line
    pub notify: bool,
    /// Install failed: VB-Audio's page is offered
    pub failed: bool,
}

/// `answer`: the request's result (done), or the error's code
pub fn cable_after(answer: Result<bool, &str>, uninstall: bool) -> CableAfter {
    match answer {
        Ok(true) => CableAfter::default(),
        // Done, but Windows still lists it, or does not list it yet
        Ok(false) => CableAfter { restart: true, ..CableAfter::default() },
        // No answer in time: the setup may still be running
        Err("ipc.timeout") => CableAfter { restart: true, ..CableAfter::default() },
        Err(_) => CableAfter { restart: false, notify: true, failed: !uninstall },
    }
}

/// How long Windows' outputs are read again after an install or removal
/// that did not see the cable change: every 2 s for 30 s
pub const POLL_MS: u64 = 2000;
pub const POLLS: u32 = 15;

/// VB-Audio's site as a link shows it: "vb-cable.com"
pub fn link_text(url: &str) -> &str {
    let s = url.strip_prefix("https://").unwrap_or(url);
    s.strip_suffix('/').unwrap_or(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str, is_virtual: bool) -> AudioDevice {
        AudioDevice {
            id: name.to_owned(),
            name: name.to_owned(),
            short_name: None,
            adapter_name: None,
            is_default: false,
            is_virtual,
            is_display: false,
            mix_rate: None,
            mix_channels: None,
            mix_bits: None,
            capture_name: None,
            capture_rate: None,
            capture_is_default: false,
        }
    }

    fn vb() -> AudioDevice {
        device("CABLE Input (VB-Audio Virtual Cable)", true)
    }

    fn hifi() -> AudioDevice {
        device("Hi-Fi Cable Input (VB-Audio Hi-Fi Cable)", true)
    }

    fn settings() -> Settings {
        serde_json::from_value(serde_json::json!({
            "language": "en", "theme": "system", "start_with_windows": false, "start_minimized": false,
            "minimize_to_tray": false, "check_updates_on_startup": true, "include_prereleases": false,
            "media_keys": true, "developer_mode": false, "bt_chip_pid": 0, "bt_chip_fw_stem": "",
            "afh": "auto", "remote_sink": "", "setup_done": true, "cables_dialog_shown": true
        }))
        .unwrap()
    }

    #[test]
    fn licenses_online_in_a_development_build() {
        assert_eq!(licenses(Some("C:\\x".into()), "0.2.1-beta"), Licenses::Folder("C:\\x".into()));
        assert!(
            matches!(licenses(None, "0.2.1-beta"), Licenses::Online(u) if u.ends_with("/blob/main/THIRD_PARTY_LICENSES.md"))
        );
    }

    // The service add-on is offered by what it gives, removed after asking,
    // and started from the connection screen
    #[test]
    fn service_row_buttons_by_state() {
        assert_eq!(service_buttons(ServiceKind::NotAdded), (Some(ServiceButton::Add), false));
        assert_eq!(service_buttons(ServiceKind::Running), (None, true));
        assert_eq!(service_buttons(ServiceKind::Stopped), (Some(ServiceButton::Start), true));
        assert_eq!(service_buttons(ServiceKind::NeedsUpdate), (Some(ServiceButton::Update), true));
        assert_eq!(service_buttons(ServiceKind::AppOlder), (None, false));
        assert_eq!(service_state_text(ServiceKind::NotAdded), "ui.service.state_not_added");
        assert_eq!(service_state_text(ServiceKind::Running), "ui.service.state_running");
    }

    // "says so when the administrator prompt is declined", "shows the set-up
    // tool's error code"
    #[test]
    fn setup_errors() {
        assert_eq!(setup_error(SetupOutcome::Done), None);
        assert_eq!(setup_error(SetupOutcome::DataLeft), Some(t("ui.service.data_left")));
        assert_eq!(setup_error(SetupOutcome::Declined), Some(t("error.admin_declined")));
        assert_eq!(setup_error(SetupOutcome::Failed(7)), Some(t!("ui.service.failed", 7)));
        assert_eq!(setup_error(SetupOutcome::NotStarted), Some(t("ui.service.not_started")));
    }

    // Audio Devices without a virtual device: the line, and
    // the developer switch that hides it only in developer mode
    #[test]
    fn the_line_amber_green_or_hidden() {
        let s = settings();
        assert_eq!(cable_line(None, &s), None);
        assert_eq!(cable_line(Some(&[]), &s), Some(true));
        assert_eq!(cable_line(Some(&[vb()]), &s), Some(true));
        assert_eq!(cable_line(Some(&[vb(), hifi()]), &s), Some(false));
        let hidden = Settings { vb_cable_note_hidden: true, hifi_cable_note_hidden: true, ..settings() };
        assert_eq!(cable_line(Some(&[]), &hidden), Some(true));
        let dev = Settings { developer_mode: true, ..hidden };
        assert_eq!(cable_line(Some(&[]), &dev), None);
        let dev_vb = Settings { developer_mode: true, vb_cable_note_hidden: true, ..settings() };
        assert_eq!(cable_line(Some(&[vb(), hifi()]), &dev_vb), None);
    }

    // "VB-CABLE installs here, the Hi-Fi Cable is downloaded from VB-Audio",
    // "offers VB-Audio's page when VB-CABLE cannot be downloaded"
    #[test]
    fn cable_rows_buttons() {
        assert_eq!(cable_installed(None, false), None);
        assert_eq!(cable_installed(Some(&[vb()]), false), Some(true));
        assert_eq!(cable_installed(Some(&[vb()]), true), Some(false));
        assert_eq!(cable_buttons(None, false, false), vec![]);
        assert_eq!(cable_buttons(Some(false), false, false), vec![CableButton::Install]);
        assert_eq!(cable_buttons(Some(false), true, false), vec![CableButton::Download]);
        assert_eq!(cable_buttons(Some(false), false, true), vec![CableButton::Install, CableButton::Download]);
        assert_eq!(cable_buttons(Some(true), true, false), vec![CableButton::Uninstall]);
        assert_eq!(cable_buttons(Some(true), false, true), vec![CableButton::Uninstall]);
    }

    // "shows VB-CABLE installed when the setup's answer comes too late, with
    // no error or Download (issue #86)"
    #[test]
    fn install_answers() {
        assert_eq!(cable_after(Ok(true), false), CableAfter::default());
        assert_eq!(cable_after(Ok(false), true), CableAfter { restart: true, notify: false, failed: false });
        assert_eq!(cable_after(Err("ipc.timeout"), false), CableAfter { restart: true, notify: false, failed: false });
        assert_eq!(cable_after(Err("audio.failed"), false), CableAfter { restart: false, notify: true, failed: true });
        assert_eq!(cable_after(Err("audio.failed"), true), CableAfter { restart: false, notify: true, failed: false });
    }

    // "virtual audio devices after an update (issue #86)"
    #[test]
    fn the_dialog_once_after_an_update() {
        let updated = Settings { cables_dialog_shown: false, ..settings() };
        assert_eq!(cables_once_start(&updated), CablesOnceStart::Read);
        // A new install, or a first setup
        assert_eq!(cables_once_start(&settings()), CablesOnceStart::Nothing);
        assert_eq!(cables_once_start(&Settings { setup_done: false, ..updated.clone() }), CablesOnceStart::Nothing);
        let hidden = Settings { developer_mode: true, hifi_cable_note_hidden: true, ..updated };
        assert_eq!(cables_once_start(&hidden), CablesOnceStart::CountAsShown);
        // The Hi-Fi Cable is missing: it opens; both: only counted as shown
        assert!(cables_once_opens(&[vb()]));
        assert!(!cables_once_opens(&[vb(), hifi()]));
    }

    #[test]
    fn links_show_the_site() {
        assert_eq!(link_text("https://vb-cable.com/"), "vb-cable.com");
        assert_eq!(link_text("https://vb-audio.com/"), "vb-audio.com");
    }

    #[test]
    fn channel_version_and_progress_helpers() {
        let s = settings();
        assert_eq!(UpdateChannel::from_settings(&s), UpdateChannel::Stable);
        assert_eq!(
            UpdateChannel::from_settings(&Settings { include_prereleases: true, ..s.clone() }),
            UpdateChannel::Beta
        );
        assert_eq!(
            UpdateChannel::from_settings(&Settings { include_prereleases: true, developer_mode: true, ..s }),
            UpdateChannel::Alpha
        );

        assert_eq!(version_tag("0.4.0-beta.4"), Some("Beta"));
        assert_eq!(version_tag("0.4.0-alpha.1"), Some("Alpha"));
        assert_eq!(version_tag("0.4.0-rc.2"), Some("RC"));
        assert_eq!(version_tag("0.4.0"), None);

        assert_eq!(arch_label("x86_64"), "x64 (x86_64)");
        assert_eq!(arch_label("aarch64"), "ARM64 (aarch64)");

        assert_eq!(download_progress_ratio(50, Some(100)), Some(0.5));
        assert_eq!(download_progress_ratio(50, None), None);
        assert_eq!(format_download_size(1_048_576, Some(2_097_152)), "1.0 / 2.0 MB (50%)");
        assert_eq!(format_download_size(1_572_864, None), "1.5 MB");

        let summary = format_version_summary(&VersionSummary {
            ui_version: "0.4.0-beta.3",
            core_version: "0.4.0-beta.3",
            arch: "x86_64",
            run_mode: "Windows Service",
            updater_mode: "Signed (Minisign)",
            channel: "Beta",
        });
        assert!(summary.contains("KikuLink 0.4.0-beta.3 (x64 (x86_64))"));
        assert!(summary.contains("https://dashsecurity.kpltgroup.com/kikulink"));
    }
}
