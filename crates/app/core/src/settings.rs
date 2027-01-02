//! settings.json, read and written in v1's format. Keys v2 does not know are
//! kept (written back as they were), so going back to v1 loses nothing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use media_queue::media::{MEDIA_PAYLOAD_LIMIT_DEFAULT, clamp_media_payload_limit};

/// settings.json's format: 1 is v1's (which wrote no schema_version), 2 is
/// v2's, 3 has LE Audio on by default, 4 remembers each device's volume by
/// default, 5 has one Auto-select for every device, 6 one Windows Volume
/// Sync, media keys and remember volume for every device, 7 has what
/// forgetting a device left behind gone, 8 the folder's sub folders (3.0.0;
/// see migrate.rs), 9 Both for everyone (LE Audio out of developer mode,
/// the Bluetooth mode removed)
pub const SCHEMA_VERSION: u32 = 10;
/// The first schema_version v2 wrote: a lower one is v1's folder
pub const FIRST_V2_SCHEMA: u32 = 2;

fn v1_schema() -> u32 {
    1
}
/// The languages of app/lang
pub const LANGUAGES: [&str; 13] =
    ["en", "ja", "de", "fr", "es", "ko", "zh-CN", "zh-TW", "uk", "ru", "th", "tr", "pt-BR"];

/// One of LANGUAGES for a BCP 47 name ("ja-JP", "zh-Hant-HK", "it-IT"):
/// None when the app has no strings for it
pub fn app_language_for(tag: &str) -> Option<&'static str> {
    let tag = tag.trim().to_ascii_lowercase().replace('_', "-");
    let mut parts = tag.split('-');
    let primary = parts.next().unwrap_or_default();
    if primary == "zh" {
        // Traditional script, or a region that writes it, unless the script
        // says otherwise
        let rest: Vec<&str> = parts.collect();
        let traditional = if rest.contains(&"hant") {
            true
        } else if rest.contains(&"hans") {
            false
        } else {
            rest.iter().any(|r| matches!(*r, "tw" | "hk" | "mo"))
        };
        return Some(if traditional { "zh-TW" } else { "zh-CN" });
    }
    if primary == "pt" {
        // The only Portuguese the app has, for every region
        return Some("pt-BR");
    }
    LANGUAGES.iter().copied().find(|l| *l == primary)
}

/// A new settings file's language: the one chosen in the installer, else
/// the first of the user's Windows display languages the app has, else
/// English (v1's installer wrote the setup's language into settings.json;
/// the display languages also cover the portable copy)
fn default_language() -> String {
    let mut tags: Vec<String> = crate::os_hooks::os().setup_language().into_iter().collect();
    tags.extend(crate::os_hooks::os().preferred_ui_languages());
    pick_language(&tags).into()
}

fn pick_language(tags: &[String]) -> &'static str {
    tags.iter().find_map(|t| app_language_for(t)).unwrap_or("en")
}
fn default_device_order() -> String {
    "name".into()
}

pub const UI_STYLE_CLASSIC: &str = "classic";
pub const UI_STYLE_GLASS: &str = "glass";
pub const GLASS_BACKDROP_ACRYLIC: &str = "acrylic";
pub const GLASS_BACKDROP_MICA: &str = "mica";
pub const GLASS_TONE_NEUTRAL: &str = "neutral";
pub const GLASS_TONE_OCEAN: &str = "ocean";
pub const GLASS_TONE_CYAN: &str = "cyan";

fn default_away_reconnect() -> String {
    "repeat".into()
}
fn default_away_minutes() -> u32 {
    1
}
fn default_away_count() -> u32 {
    10
}
fn default_codec_test_stability_secs() -> u32 {
    15
}

/// The pages for headphones out of range after the quick attempts
/// ([`Settings::away_reconnect`])
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AwayReconnect {
    /// About 9 minutes, less often over time (everyone outside developer
    /// mode)
    Standard,
    /// `times` pages, `every` apart
    Repeat { every: std::time::Duration, times: u32 },
    /// A page `every` apart for as long as reconnecting is on
    Unlimited { every: std::time::Duration },
    /// None: only headphones that connect by themselves come back
    Off,
}

fn default_theme() -> String {
    "system".into()
}
fn default_ui_style() -> String {
    UI_STYLE_GLASS.into()
}
fn default_glass_backdrop() -> String {
    GLASS_BACKDROP_ACRYLIC.into()
}
/// The lowest window opacity Liquid Glass offers: below it the text is
/// hard to read over what shows through
pub const GLASS_OPACITY_MIN: u8 = 40;

fn default_glass_opacity() -> u8 {
    100
}
/// The values the KikuLink Island offers
pub const ISLAND_METRICS: [&str; 6] = ["bitrate", "graph", "codec", "battery", "latency", "loss"];
fn default_island_metrics() -> Vec<String> {
    vec!["bitrate".into(), "graph".into()]
}
/// Known values only, once each, in the order the user chose them
pub fn normalize_island_metrics(metrics: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in metrics {
        if ISLAND_METRICS.contains(&m.as_str()) && !out.iter().any(|o| o == m) {
            out.push(m.clone());
        }
    }
    out
}

/// The buttons the island's menu can hold, in catalog order (the
/// island process renders them in the order chosen). The list itself
/// lives in ipc so the core, the island and the settings screen all
/// normalize/render/tick against the same catalog
pub use ipc::{
    ISLAND_MEDIA_LAYOUT_SPLIT, ISLAND_MEDIA_LAYOUT_STAGE, ISLAND_MENU_ACTIONS, ISLAND_MENU_MAX,
    normalize_island_media_layout,
};
fn default_island_media_layout() -> String {
    ISLAND_MEDIA_LAYOUT_SPLIT.into()
}
fn default_island_menu() -> Vec<String> {
    ["main", "eq_next", "mic_toggle", "disconnect", "off"].into_iter().map(ToOwned::to_owned).collect()
}
/// Known buttons only, once each, in the order the user chose them, at
/// most [`ISLAND_MENU_MAX`] (the menu card's cap: the short menu)
pub fn normalize_island_menu(menu: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in menu {
        if ISLAND_MENU_ACTIONS.contains(&m.as_str()) && !out.iter().any(|o| o == m) {
            out.push(m.clone());
        }
    }
    out.truncate(ISLAND_MENU_MAX);
    out
}

fn default_glass_tone() -> String {
    GLASS_TONE_NEUTRAL.into()
}
fn default_battery_low() -> u8 {
    20
}

fn default_battery_critical() -> u8 {
    10
}

fn default_true() -> bool {
    true
}
/// The Auracast volume ceiling starts low, as a safety cap
fn default_auracast_volume_limit() -> Option<u8> {
    Some(20)
}
fn default_afh() -> String {
    "auto".into()
}
/// A pre-release build ("2.0.2-beta.5") offers pre-releases by default: its
/// user is on the beta channel already
fn default_prereleases() -> bool {
    is_prerelease(env!("CARGO_PKG_VERSION"))
}
fn is_prerelease(version: &str) -> bool {
    version.contains('-')
}
/// An alpha build ("3.0.0-beta.2.alpha.1") offers alphas by default
/// (developer mode on)
fn default_alphas() -> bool {
    crate::update::is_alpha(env!("CARGO_PKG_VERSION"))
}

pub use ipc::SIGNAL_ALERT_THRESHOLDS;

fn default_signal_threshold() -> i32 {
    -70
}

fn default_eq_preset() -> u32 {
    0
}

/// The shared radio's peripherals: Windows' connections go to these, at
/// most this many listed
pub const SHARED_RADIO_MAX_PEERS: usize = 8;

/// A peripheral of the shared radio's list (Adapter > Share with Windows)
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SharedPeer {
    /// "XX:XX:XX:XX:XX:XX"
    pub address: String,
    /// As it advertised when it was added (may be empty)
    #[serde(default)]
    pub name: String,
}

/// The shared radio in force ([`Settings::shared_radio`])
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sharing {
    /// "VID:PID"
    pub adapter: String,
    /// The LE peripherals Windows may connect to
    pub peers: Vec<String>,
    /// It may see and connect to all others too
    pub all: bool,
    /// Voice links work, for both hosts
    pub voice: bool,
}

/// Both modes: a device's choices ([`Settings::device_modes`])
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DeviceModes {
    /// The mode it connects in first: [`LE_MODE_CLASSIC`] or [`LE_MODE_LE`]
    /// ("": LE Audio)
    #[serde(skip_serializing_if = "String::is_empty")]
    pub default: String,
    /// Classic not used: neither first nor as the fallback
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub classic_off: bool,
    /// LE Audio not used
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub le_off: bool,
    /// Codec keys Home's codec list leaves out ("sbc", "aac", "lc3_ll",
    /// ...); Auto and the fallback still take them
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub codecs_off: Vec<String>,
    /// All of the device's playback EQs off (both sides', the call codecs'
    /// own), their settings kept
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub eq_off: bool,
    /// KikuLink never connects the device by itself, on either side
    /// ([`Settings::auto_connects`], Discussion #834)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_auto_connect: bool,
}

impl DeviceModes {
    /// The side is used (`le`: LE Audio, else classic)
    pub fn side_on(&self, le: bool) -> bool {
        if le { !self.le_off } else { !self.classic_off }
    }

    /// The side it connects in first, the other one off or not: LE Audio
    /// unless classic is chosen, or LE Audio is off
    pub fn first_le(&self) -> bool {
        if self.le_off {
            return false;
        }
        if self.classic_off {
            return true;
        }
        self.default != LE_MODE_CLASSIC
    }
}

/// [`Settings::le_mode`]: classic devices only
pub const LE_MODE_CLASSIC: &str = "classic";
/// [`Settings::le_mode`]: LE Audio when available
pub const LE_MODE_LE: &str = "le";
/// [`Settings::le_mode`]: both, one entry per device
pub const LE_MODE_BOTH: &str = "both";

/// The mode `le_mode` names, else the one `le_audio_experimental` meant
pub fn le_mode_of(le_mode: &str, le_audio_experimental: bool) -> &'static str {
    match le_mode {
        LE_MODE_CLASSIC => LE_MODE_CLASSIC,
        LE_MODE_LE => LE_MODE_LE,
        LE_MODE_BOTH => LE_MODE_BOTH,
        _ if le_audio_experimental => LE_MODE_LE,
        _ => LE_MODE_CLASSIC,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Missing in v1's files
    #[serde(default = "v1_schema")]
    pub schema_version: u32,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Visual style: "glass" (Liquid Glass, default) or "classic" (opaque Windows 11).
    #[serde(default = "default_ui_style")]
    pub ui_style: String,
    /// Window backdrop material in Liquid Glass mode: "acrylic" or "mica".
    #[serde(default = "default_glass_backdrop")]
    pub glass_backdrop: String,
    /// Glass color tint in Liquid Glass mode: "neutral", "ocean", or "cyan".
    #[serde(default = "default_glass_tone")]
    pub glass_tone: String,
    /// Window opacity in Liquid Glass mode, percent: 100 is solid (the
    /// default), lower values let the desktop show through the glass
    #[serde(default = "default_glass_opacity")]
    pub glass_opacity: u8,
    /// The KikuLink Island: a compact overlay on the desktop with the
    /// stream's values (off by default)
    #[serde(default)]
    pub island_enabled: bool,
    /// The island opens by itself for a moment when the stream connects,
    /// disconnects or changes its codec (on by default)
    #[serde(default = "default_true")]
    pub island_peek: bool,
    /// The values the island shows: "bitrate", "graph", "codec", "battery",
    /// "latency", "loss" (the Settings detail presets write these lists)
    #[serde(default = "default_island_metrics")]
    pub island_metrics: Vec<String>,
    /// The screen (Windows device name, e.g. `\\.\DISPLAY2`) the island
    /// appears on; absent: the primary screen, or wherever it was dragged
    #[serde(default)]
    pub island_display: Option<String>,
    /// Its top-left on the desktop in physical pixels; absent: top center
    #[serde(default)]
    pub island_x: Option<i32>,
    #[serde(default)]
    pub island_y: Option<i32>,
    /// Global hotkey that toggles the island's card ("" = none): spec like
    /// "ctrl+alt+i", registered by the island process itself
    #[serde(default)]
    pub island_hotkey: String,
    /// The island menu's buttons: action ids (see ISLAND_MENU_ACTIONS) in
    /// the order chosen, at most 20
    #[serde(default = "default_island_menu")]
    pub island_menu: Vec<String>,
    /// Keep the island above every app (fullscreen games and the app's
    /// own window included) instead of stepping aside for them
    #[serde(default = "default_true")]
    pub island_always_on_top: bool,
    /// Exclude the island window from screen capture / screen sharing via
    /// Windows' `WDA_EXCLUDEFROMCAPTURE` while keeping it visible on screen
    #[serde(default = "default_true")]
    pub island_exclude_capture: bool,
    /// Show active Windows media session (SMTC) metadata & controls
    #[serde(default = "default_true")]
    pub island_media: bool,
    /// Expanded media layout style on the island: "split" (dual-wing) or "stage"
    #[serde(default = "default_island_media_layout")]
    pub island_media_layout: String,
    /// Tint the island media card accent/glow dynamically from active album artwork
    #[serde(default = "default_true")]
    pub island_media_artwork_tint: bool,
    /// Automatically expand into the large media card when active playback begins
    #[serde(default)]
    pub island_media_auto_expand: bool,
    /// Pass mouse clicks straight through the island (`WS_EX_TRANSPARENT`)
    #[serde(default)]
    pub island_click_through: bool,
    /// Use Windows' system accent colour on the island instead of default cyan
    #[serde(default)]
    pub island_accent_sync: bool,

    pub start_with_windows: bool,
    pub start_minimized: bool,
    /// Prefer Above Normal while streaming and Pro Audio on local A2DP capture.
    pub audio_protection: bool,
    #[serde(default = "default_true")]
    pub minimize_to_tray: bool,
    /// A click on the tray icon opens the main window instead of the tray
    /// flyout (issue #86; off by default)
    pub tray_click_opens_window: bool,
    /// The flyout opens above Windows 11's Quick Settings, along with them,
    /// and a click on the tray icon opens the main window (off by default)
    pub flyout_with_quick_settings: bool,
    /// The order of the saved devices on Home, in the side list and in
    /// Audio Devices: "name" (by name, the default) or "added"
    #[serde(default = "default_device_order")]
    pub device_order: String,
    /// A notification when a device connects (issue #86): its name, codec,
    /// what the codec runs with and the battery. On by default.
    #[serde(default = "default_true")]
    pub notify_connected: bool,
    /// Home asks for a device report once headphones have worked without
    /// trouble for a while. Off: nothing is asked, and no playing time is
    /// recorded. On by default.
    #[serde(default = "default_true")]
    pub ask_device_report: bool,
    /// The low-battery notification: below this level (percent; 20, 10
    /// or 5), 0: never (issue #86)
    #[serde(default = "default_battery_low")]
    pub battery_low_percent: u8,
    /// Notifications at all (Settings > Notifications). Off: none is shown,
    /// except the one the Settings page sends as a test
    #[serde(default = "default_true")]
    pub notifications_enabled: bool,
    /// The critical-battery notification, told again while the level stays
    /// below this one (percent; 10 or 5), 0: never
    #[serde(default = "default_battery_critical")]
    pub battery_critical_percent: u8,
    /// A notification when the stream, while it played, stopped with an error
    #[serde(default = "default_true")]
    pub notify_stream_error: bool,
    /// A notification when the headset microphone did not open
    #[serde(default = "default_true")]
    pub notify_mic_failed: bool,
    /// A notification when the headphones disconnect. Off by default: the
    /// user's switching them off is no news
    #[serde(default)]
    pub notify_disconnected: bool,
    /// A notification when a crash report is ready
    #[serde(default = "default_true")]
    pub notify_crash: bool,
    /// Before 3.1.5: the one system-wide key, the stream restart, as
    /// "ctrl+alt+r"; empty: none. Read into `hotkeys` at load, and written
    /// again from it, so an older version keeps the key.
    #[serde(default)]
    pub resync_hotkey: String,
    /// The system-wide shortcut keys (issue #867): an action's name
    /// (ipc::HotkeyAction::as_str) -> its key as "ctrl+alt+r"
    #[serde(default)]
    pub hotkeys: BTreeMap<String, String>,
    /// Legacy mirrors of `hotkeys` entries, as `resync_hotkey` above:
    /// written back from the map, read into it at load, so a settings
    /// file from before the map keeps its keys
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connect_hotkey: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub low_latency_hotkey: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub eq_cycle_hotkey: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mic_mute_hotkey: String,
    /// The first-run setup was finished or skipped (issue #86): the window
    /// opens it by itself only before that, not each time no device is
    /// saved. A file written before this key is a folder in use already:
    /// true; a new folder starts with false.
    #[serde(default = "default_true")]
    pub setup_done: bool,

    #[serde(default = "default_true")]
    pub check_updates_on_startup: bool,
    /// ISO date of the last automatic check
    pub last_update_check: String,
    /// Also offer releases marked as pre-release on GitHub (beta channel);
    /// on by default in a pre-release build
    #[serde(default = "default_prereleases")]
    pub include_prereleases: bool,
    /// Developer > Features > also offer alphas (in force only while debug_mode is
    /// on); on by default in an alpha build
    #[serde(default = "default_alphas")]
    pub include_alphas: bool,

    /// The headphones' buttons act as Windows media keys (every device)
    #[serde(default = "default_true")]
    pub media_keys: bool,
    /// A session whose device went away connects it again by itself, and
    /// takes it when it comes back. Off: the session ends and the adapter is
    /// released, so headphones turned off can go to a phone instead.
    #[serde(default = "default_true")]
    pub auto_reconnect: bool,
    /// Also page the headphones again after they disconnect and stay paired,
    /// instead of only waiting for them to connect to the PC (off by default)
    #[serde(default)]
    pub auto_connect_paired: bool,
    /// The output device that plays when the headphones disconnect: its
    /// Windows endpoint id, empty for none. The core makes it Windows'
    /// default output when the headphones go away.
    #[serde(default)]
    pub fallback_output_id: String,
    /// Its friendly name, for display when the device is missing
    #[serde(default)]
    pub fallback_output_name: String,
    /// Enable automatic alerts when Bluetooth signal strength becomes weak
    #[serde(default)]
    pub signal_alert_enabled: bool,
    /// Signal strength threshold for auto alerts (dBm; -70: moderate, -80: weak, -90: very weak)
    #[serde(default = "default_signal_threshold")]
    pub signal_alert_threshold: i32,
    /// Enable EQ/game audio presets
    #[serde(default)]
    pub eq_enabled: bool,
    /// EQ preset for audio devices (0=default, 1=FPS, 2=RPG, 3=MOBA, 4=Music, 5=Movie)
    #[serde(default = "default_eq_preset")]
    pub eq_preset: u32,
    /// Developer mode: the pages for headphones out of range, "repeat"
    /// ([`Settings::away_reconnect_count`] of them), "unlimited" or "off",
    /// [`Settings::away_reconnect_minutes`] apart ([`Settings::away_reconnect`])
    #[serde(default = "default_away_reconnect")]
    pub away_reconnect_mode: String,
    #[serde(default = "default_away_minutes")]
    pub away_reconnect_minutes: u32,
    #[serde(default = "default_away_count")]
    pub away_reconnect_count: u32,
    /// Every start connects `last_profile`, also after the user's
    /// Disconnect or Exit (Discussion #834). Off: only a session still
    /// running as KikuLink stopped is connected again (`resume_session`).
    pub connect_at_startup: bool,
    /// No VB-Cable when last looked: once it is there, it is taken into use
    /// one time (issue #86; the core's watch_cables)
    pub awaiting_vb_cable: bool,
    /// No Hi-Fi Cable when last looked: once it is there, it is taken into
    /// use one time (issue #86; the core's watch_cables)
    #[serde(default)]
    pub awaiting_hifi_cable: bool,
    /// The suggestion to install VB-CABLE was closed
    #[serde(default)]
    pub vb_cable_note_hidden: bool,
    /// The suggestion to get the Hi-Fi Cable was closed
    #[serde(default)]
    pub hifi_cable_note_hidden: bool,
    /// The virtual cables' dialog was opened by itself once after an update
    /// (issue #86). A new folder goes through the setup, which shows the
    /// cables: true; a file written before this key: false.
    #[serde(default)]
    pub cables_dialog_shown: bool,
    /// The warning before options the device does not list are unlocked was
    /// accepted once: it is not asked again for any device or codec (issue #86)
    #[serde(default)]
    pub unlisted_options_warned: bool,
    /// Each device's volume (address -> AVRCP volume 0..127), set again when
    /// it connects (issue #86: one device's volume must not carry over to
    /// another)
    pub saved_volumes: BTreeMap<String, i32>,
    /// Before schema 6: per-device overrides of media_keys and of remembering
    /// the volume. The first is one setting for every device now, the second
    /// always on (issue #86); read (and ignored), not written.
    #[serde(skip_serializing)]
    pub device_options: Option<serde_json::Value>,
    /// Windows Volume Sync for every device (issue #86; each profile had its
    /// own before schema 6): on, the audio device's volume and the captured
    /// device's Windows volume follow each other (a profile can still follow
    /// another device, set in developer mode); off for every stream
    #[serde(default = "default_true")]
    pub volume_sync: bool,
    /// A volume change made on the headphones shows Windows' volume
    /// indicator (issue #900; off by default): Volume Sync sends Windows a
    /// volume key, see os_api::input
    pub volume_indicator: bool,
    /// The volume of headphones and speakers never stays above this, a
    /// percentage (0..=100), whatever moves it; None (the default): no limit.
    /// A broadcast has its own, [`DevDebug::auracast_volume_limit`], which
    /// starts at 20 %: a default here would turn down everyone's headphones.
    pub volume_limit: Option<u8>,
    /// A session that makes its device Windows' default output also makes it
    /// the default communications device, for playback only (issue #1308; off
    /// by default: calls keep their own device). See default_output.rs.
    pub switch_calls_output: bool,
    /// The default output device is muted while streaming, while debug_mode
    /// is on too (issues #86, #223). A key of its own: the `mute_output` of
    /// earlier versions was on by default.
    #[serde(rename = "output_mute")]
    pub mute_output: bool,
    /// Developer > Features > "Volume Mixer" (off by default, issue #86): the mixer
    /// screen, the flyout's app list and the output mute above are there
    /// only with this on as well as debug_mode
    pub volume_mixer: bool,
    /// Developer > Features > "Show every audio device" (off by default, issue #86):
    /// the Output and Input Source lists offer every output, the 16-channel
    /// cable and the other side's cable too (only with debug_mode on)
    pub all_audio_devices: bool,
    /// 3.0.5-beta.11's one crossfeed for every device (issue #699): read
    /// once into each profile by [`crate::migrate::prepare`], not written
    #[serde(rename = "crossfeed", skip_serializing)]
    pub legacy_crossfeed: ipc::Crossfeed,
    /// Developer > "Keyboard and mouse through KikuLink" (experimental,
    /// dangerous; issue #413): in force only with debug_mode on
    /// ([`Settings::hid_host`]). Only crate::hid's confirmation turns it on.
    pub hid_host: bool,
    /// Developer > Adapters > KikuLink's own driver (experimental,
    /// dangerous): adapter.assign may bind by it, in force only with
    /// debug_mode on ([`Settings::own_driver`]). Only
    /// adapter.own_driver_enable turns it on.
    pub own_driver: bool,

    pub debug_mode: bool,
    /// Adapter > Share with Windows (experimental, developer mode): on, and
    /// with an adapter and peripherals, the next stack runs the shared
    /// radio. Kept while developer mode is off, which turns sharing off.
    pub shared_radio_enabled: bool,
    /// The WinUSB adapter ("VID:PID") classic audio shares with Windows
    pub shared_radio_adapter: String,
    /// The LE peripherals Windows may connect to on the shared adapter
    pub shared_radio_peers: Vec<SharedPeer>,
    /// It may see and connect to all other LE devices nearby too
    pub shared_radio_all: bool,
    /// Voice links while sharing (calls, headset microphones), for both hosts:
    /// not tested on real adapters yet, so off by default
    pub shared_radio_voice: bool,
    /// Developer mode: overrides of the codec and media path (in force only
    /// while debug_mode is on)
    pub dev_overrides: codec::dev::DevOverrides,
    /// Developer mode: when each vendor's own protocol is used, and its
    /// options, by vendor id (in force only while debug_mode is on)
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub dev_vendors: crate::vendor::Overrides,
    /// Developer mode: how the core logs (in force only while debug_mode is
    /// on; otherwise [`DevLog::default`])
    pub dev_log: DevLog,
    /// Developer mode's experiments, mostly for LE Audio and MediaTek (in force
    /// only while debug_mode is on)
    #[serde(default, skip_serializing_if = "DevDebug::is_default")]
    pub dev_debug: DevDebug,
    /// The experimental features developer mode shows
    /// and runs (each only while debug_mode is on)
    pub dev_features: ipc::DevFeatures,
    /// PC audio link (in force only while debug_mode and
    /// dev_features.pc_link are on)
    #[serde(default)]
    pub pc_link: ipc::PcLinkSettings,
    /// The stable ID of the output device `pc_link` names, by its endpoint
    /// ID, which a driver update changes ([`Settings::follow_outputs`]).
    /// Empty in files of older versions and before Windows 11 24H2
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stable_device_ids: BTreeMap<String, String>,
    /// Tools > GAIA's choices
    #[serde(default)]
    pub gaia: ipc::GaiaSettings,

    /// Realtek chip for the firmware download: 0 = auto; a Realtek PID for
    /// OEM adapters whose VID is not Realtek's
    pub bt_chip_pid: u16,
    /// Firmware stem for chips not in the chip table (e.g. "rtl8761bu")
    pub bt_chip_fw_stem: String,
    /// A Realtek chip loads the firmware folder's files even where Realtek's
    /// Windows driver on this PC has its firmware, which is loaded by
    /// default (issue #86; adapter::configure)
    pub realtek_custom_firmware: bool,
    /// The adapter to use when several are on WinUSB: its Windows device
    /// instance ID, opened first (adapter::configure); empty: automatic
    /// (the first one found)
    pub adapter_id: String,
    /// How adapters are reached where there are two ways (Linux,
    /// crate::adapter_way): "auto", "direct" or "system" (the system's
    /// driver)
    pub adapter_way: String,
    /// The adapter Auracast broadcasts go on (developer mode), its instance
    /// ID: Bluetooth restarts on it for a broadcast and back on
    /// `adapter_id` for the next scan or connection; empty: the same as
    /// everything else
    pub auracast_adapter_id: String,
    /// The adapter a broadcast's assistants connect to its receivers through
    /// (developer mode), its instance ID: a process of its own
    /// (assist_child) while the broadcast runs on the core's adapter; empty:
    /// the broadcast's own adapter
    pub auracast_assist_adapter_id: String,
    /// Adapters > "Hide devices that are not Bluetooth adapters" (on by
    /// default): the adapter list leaves out USB devices that only look
    /// like one (a dock's Billboard Device on WinUSB, a chip's debug
    /// interface with its own driver); off, the looser rules of before
    /// show them too, in case an adapter is left out (adapter::scan)
    pub adapter_filter: bool,

    /// AFH host channel classification: "auto", "off" or Wi-Fi channels "6,11"
    #[serde(default = "default_afh")]
    pub afh: String,

    /// Peer receiver test: measuring receiver, host[:port] or "auto"
    pub remote_sink: String,

    pub last_profile: String,
    /// A session of `last_profile` was running when KikuLink last stopped
    /// without the user's Disconnect or Exit (the PC shut down or
    /// restarted): the next start connects it again while reconnecting is
    /// on (issue #829)
    pub resume_session: bool,

    /// LE Audio: BTstack starts with LE (SM, GATT, ISO) and LE Audio
    /// profiles can stream. Kept in step with `le_mode` (on unless
    /// "classic"); new settings have Both (schema 9).
    // Absent: off and "", as before schema 9 (new settings: Both)
    #[serde(default)]
    pub le_audio_experimental: bool,
    /// Adapters > the Bluetooth mode of audio devices (experimental, with
    /// LE Audio): "classic" | "le" (LE Audio when available, the device's
    /// LE side only) | "both" (one entry for both sides, a default mode and
    /// the other as a fallback). "": from `le_audio_experimental` (on: "le").
    /// Saved with `le_audio_experimental` kept in step (on unless "classic").
    #[serde(default)]
    pub le_mode: String,
    /// Both modes (`le_mode` "both"): each device's choices, by its address
    /// in capitals; absent: LE Audio first, both modes and every codec used
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub device_modes: BTreeMap<String, DeviceModes>,
    /// The user's own names of adapters: by the adapter's address in
    /// capitals, or its Windows instance ID while the address is unknown
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub adapter_labels: BTreeMap<String, String>,
    /// Hearing aids (ASHA, a proof of concept): BTstack starts with
    /// Bluetooth LE for them, with or without LE Audio. Adapters > "Use
    /// hearing aids" (discussion #584); off for new settings.
    pub hearing_aids: bool,
    /// Before 2.0.1: GMAP low latency for every LE Audio profile. Now a
    /// profile option (`le_low_latency`); kept only so the file round-trips.
    pub le_audio_low_latency: bool,
    /// Check stereo timing more often for all LC3 unicast streams.
    pub le_fast_realign: bool,
    /// An LE Audio headphone that stops answering over LE after a failed
    /// stream (its ASE/CIS left half-open, every LE connect then returns
    /// NoAnswer for minutes, e.g. LE520pro) is reset by a brief classic
    /// (BR/EDR) connection, then LE is retried. On by default, in developer
    /// mode only ([`Settings::relinks_via_classic`]); needs a classic link
    /// key (from the LE pairing, see `classic_instead`).
    pub le_relink_via_classic: bool,
    /// Codec tester: how many seconds a forced stream must stay up before the
    /// sweep calls it stable. A stream that negotiates then drops within this
    /// window is marked Unstable (orange). Longer catches late drops (e.g.
    /// LE520pro's HCI 0x08 after several seconds) at the cost of a slower sweep.
    #[serde(default = "default_codec_test_stability_secs")]
    pub codec_test_stability_secs: u32,

    /// Codecs > "Auto-select the codec with the highest quality", for every
    /// device (issue #86; each device had its own before schema 5): on,
    /// every profile streams as Auto with Auto's defaults; off, each one
    /// with the codec chosen for it (a profile with none chosen, "auto",
    /// still as Auto). LE Audio profiles (LC3) are not affected.
    pub auto_codec: bool,

    // `auto_order` (2.0.2 betas: Codecs > Auto's order, for every device)
    // is no longer read: each device has its own order now (the profile's
    // `codec_order`, issue #86 round 8). A file that has it keeps it in
    // `other`.
    /// Before v1.1 the max media packet size was a setting; it now seeds
    /// profiles saved without one. Read, not written.
    #[serde(skip_serializing)]
    pub max_media_payload: Option<i64>,

    /// Local OpenAI-compatible AI server base URL; empty defaults to
    /// `http://127.0.0.1:1234`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lm_studio_url: String,
    /// Preferred OpenAI-compatible model id; empty auto-selects the first loaded model
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lm_studio_model: String,
    /// Optional API key for OpenAI-compatible endpoints (never exported in diagnostics)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lm_studio_api_key: String,
    /// Automatically restore recorded WinUSB adapters back to Windows Bluetooth on exit
    #[serde(default)]
    pub auto_restore_driver: bool,
    /// Promoted end-user toggle: match sample rate & bit depth to Windows output
    #[serde(default)]
    pub match_source: bool,
    /// Auto-disconnect active stream after N minutes of continuous silence (0 = off)
    #[serde(default)]
    pub idle_disconnect_minutes: u16,
    /// Smoothly duck playback volume while headset microphone is active
    #[serde(default)]
    pub mic_ducking_enabled: bool,
    /// Playback volume kept while ducking is active (0..=100; default 50)
    #[serde(default = "default_mic_ducking_percent")]
    pub mic_ducking_percent: u8,
    /// Per-application automatic EQ / low-latency rules while streaming
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub app_rules: Vec<ipc::AppRule>,
    /// OS scheduling priority class for KikuLink audio processes (core, workers, session agent)
    #[serde(default)]
    pub process_priority: ipc::ProcessPriority,
    /// OS scheduling priority class for UI and Island processes (independent from audio path)
    #[serde(default)]
    pub ui_priority: ipc::ProcessPriority,
    /// Disable Windows Power Throttling (EcoQoS) on audio processes (core, workers, session agent)
    #[serde(default = "default_true")]
    pub disable_power_throttling: bool,
    /// Apply Windows 11 EcoQoS when UI is hidden in tray or Island is folded/hidden
    #[serde(default = "default_true")]
    pub background_eco_qos: bool,
    /// Relax audio process tuning while idle and restore configured tuning when streaming
    #[serde(default)]
    pub dynamic_streaming_boost: bool,
    /// Automatically scale down UI/Island and idle core usage when running on battery
    #[serde(default)]
    pub battery_eco_mode: bool,
    /// Minutes after hiding the UI window before the UI auto-exits (0 = stay resident in tray)
    #[serde(default = "default_ui_idle_exit_minutes")]
    pub ui_idle_exit_minutes: u32,
    /// Opt-in: share anonymous hardware & codec compatibility results with KikuLink's matrix
    #[serde(default)]
    pub share_compat_data: bool,

    /// Keys of other versions, kept as they are
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

/// Daily log files kept by default
pub const LOG_KEEP_DAYS: u32 = 7;
/// What a day's log file takes by default before its debug and trace lines
/// stop
pub const LOG_DAY_CAP_MB: u32 = 100;

/// Experiments of developer mode (issue #86): LE Audio on a MediaTek adapter kept on
/// the bulk pipe instead of its interrupt interface (hci_transport::
/// iso_intr), another padding or queue, and one HCI command sent after
/// init (bt_chips::mtk_command);
/// the driver restore handing Windows the LE keys too
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DevDebug {
    /// ISO stays on the bulk pipe, not the interrupt interface
    pub mtk_iso_bulk: bool,
    /// WinUSB adapters: completions on Windows' default thread pool, not on
    /// the private pool of audio-priority threads
    /// (hci_transport::usb_link::winusb::set_completion_pool). Applied in
    /// developer mode only; read when the adapter opens next
    pub usb_priority_completions_off: bool,
    /// Outgoing ISO packets zero-padded to this length; 0: the default
    /// (hci_transport::iso_intr::DEFAULT_PAD)
    pub mtk_iso_pad: u16,
    /// "FD98 08 01": opcode, then parameter bytes, in hex; empty: none
    pub mtk_command: String,
    /// LE Audio SDUs queued per CIS on a MediaTek controller (within its
    /// ISO buffers); 0: the default
    pub mtk_iso_queue: u8,
    /// The command goes once the firmware loader is done, before HCI init,
    /// instead of after it
    pub mtk_command_before_reset: bool,
    /// "40 02 12345678 9ABCDEF0": request type, request, register, value in
    /// hex, written once the firmware is loaded (bt_chips::mtk_command::
    /// parse_register); empty: none
    pub mtk_register: String,
    /// Restore original driver writes KikuLink's LE keys to Windows too
    /// (core driver.rs; only where Windows keeps LE keys of the device)
    pub le_keys_to_windows: bool,
    /// The core's process priority ([`Settings::process_priority`]). A value
    /// this version does not know (a file edited by hand) is Normal
    #[serde(deserialize_with = "process_priority")]
    pub process_priority: ipc::ProcessPriority,
    /// LE Audio CIG (bt_api::tuning::CigOverrides): max transport latency C->P
    /// and P->C in ms, 0: as planned
    pub le_latency_c_to_p_ms: u16,
    pub le_latency_p_to_c_ms: u16,
    /// RTN C->P and P->C; None: as planned
    pub le_rtn_c_to_p: Option<u8>,
    pub le_rtn_p_to_c: Option<u8>,
    /// Interleaved CIS packing instead of sequential
    pub le_interleaved: bool,
    /// Auracast: interleaved BIS packing in a BIG instead of sequential
    /// (receivers of BIS 2 and 3 of 4 did not sync to a BIG set up again)
    pub auracast_big_interleaved: bool,
    /// Auracast: a BIG that sends slowly while LE links are up beside it
    /// stays (the links took its air; set up again, receivers of BIS 2 and
    /// 3 often did not sync again)
    pub auracast_keep_big_with_links: bool,
    /// Auracast assistant: while the broadcast runs, receivers not found,
    /// not playing again or with their link closed are looked at again
    pub auracast_check_receivers: bool,
    /// Auracast: the receivers (addresses) whose buttons and ear detection
    /// control the PC's player while a broadcast runs; the others' media
    /// commands are ignored then
    pub auracast_control_receivers: Vec<String>,
    /// Auracast (5.1 on two adapters): the channels ("SUB", "C", ...) with no
    /// assistant whose speaker is tuned by hand and must be confirmed with
    /// auracast.confirm_receiver before the front (second) broadcast starts,
    /// so a "dumb" speaker catches the rear's BIS and not the front's
    #[serde(default)]
    pub auracast_wait_channels: Vec<String>,
    /// Auracast: each earbud of a set (one receiver each) has its own
    /// volume; off: the set's earbuds move together
    pub auracast_set_volume_apart: bool,
    /// Auracast: the volume buttons of a receiver that may control the
    /// player (auracast_control_receivers) move the broadcast's volume, its
    /// own level put back (the balance kept); off: they set its own volume
    #[serde(default)]
    pub auracast_sync_master_volume: bool,
    /// Auracast: a safety ceiling the broadcast's overall volume never
    /// passes, a percentage (0..=100) in every Auracast mode, whatever the
    /// slider, Follow Windows or a connecting device asks; None: no ceiling.
    /// Always in force; starts at 20 %.
    #[serde(default = "default_auracast_volume_limit")]
    pub auracast_volume_limit: Option<u8>,
    /// LE Audio jitter buffer: frames buffered over the prefill base
    /// at the start (0..=7); None: the default (3)
    pub le_buffer_margin: Option<u8>,
    /// LE Audio jitter buffer: a set is dropped once the buffer held more
    /// than its first prefill for a while (what underruns and clock drift
    /// added)
    pub le_buffer_trim: bool,
    /// LE Audio: SDU sets the CIS sender runs ahead of real time (1..=4);
    /// 0: the default (2)
    pub le_send_lead: u8,
    /// LE Audio: a CIS that plays a frame behind the others is left as it
    /// is (bt-host's iso_send realigns it otherwise)
    pub le_realign_off: bool,
    /// ASHA: connection-event length (0.625 ms units) asked of the controller
    /// for each hearing-aid link, 1 to 31; None: the default (12). Applied on
    /// the hearing aid's next connection
    #[serde(default)]
    pub asha_ce_length: Option<u16>,
    /// ASHA: peripheral latency (connection events a hearing aid may skip);
    /// 0 to 23; None: the default (10). 0 keeps the aid listening every
    /// interval. Applied on the hearing aid's next connection
    #[serde(default)]
    pub asha_latency: Option<u16>,
    /// The LE Audio microphone's preset ("32_2_1"), taken as it is; empty:
    /// as planned
    pub le_mic_preset: String,
    /// The LE Audio media preset ("32_2_2"), taken as it is, without low
    /// latency; empty: as planned (issue #86: does the SDU size or the
    /// microphone's direction make an MT7925 start at once?)
    pub le_media_preset: String,
    /// With both presets set and the microphone in the stream: the media
    /// preset with the Game context next to the microphone preset
    /// (Conversational), as a whole or the usual way (issue #743)
    pub le_game_context: bool,
    /// Without low latency, the Game context next to the microphone for one
    /// stereo headset of any controller, not only Qualcomm's (issue #799)
    pub le_mic_game_any_chip: bool,
    /// A stream with the microphone that failed is retried without it on
    /// the same link instead of a new one
    pub le_mic_retry_same_link: bool,
    /// Game Mode (vendor codec, experimental) is offered to headphones that
    /// list it, as their own preset; only in a build with the le-game-codec
    /// feature (the setting does nothing otherwise)
    pub le_game_mode: bool,
    /// Game Mode's flush timeout C->P: the ISO intervals an SDU may be sent
    /// in (1..=8); 0: the default (bt_api::tuning::GAME_FLUSH_TIMEOUT_DEFAULT)
    pub le_game_flush_timeout: u8,
    /// Game Mode's presentation delay in ms, the time the headphones have
    /// to decode a frame (kept within what they take); 0: the preset's
    pub le_game_presentation_ms: u8,
}

fn process_priority<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ipc::ProcessPriority, D::Error> {
    let saved = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(saved).unwrap_or_default())
}

impl Default for DevDebug {
    /// Written out by hand rather than derived so `auracast_volume_limit`
    /// starts at its safety ceiling (`default_auracast_volume_limit`), not
    /// `None` ("no ceiling"). `#[derive(Default)]` would give `None`, and the
    /// container's `#[serde(default)]` fills a missing `dev_debug` object from
    /// this impl — so a fresh install and a settings file with no `dev_debug`
    /// would both start uncapped. (A struct literal, not `..Default::default()`,
    /// so a new field forces this to be updated instead of silently rotting.)
    fn default() -> Self {
        DevDebug {
            mtk_iso_bulk: false,
            usb_priority_completions_off: false,
            mtk_iso_pad: 0,
            mtk_command: String::new(),
            mtk_iso_queue: 0,
            mtk_command_before_reset: false,
            mtk_register: String::new(),
            le_keys_to_windows: false,
            process_priority: ipc::ProcessPriority::default(),
            le_latency_c_to_p_ms: 0,
            le_latency_p_to_c_ms: 0,
            le_rtn_c_to_p: None,
            le_rtn_p_to_c: None,
            le_interleaved: false,
            auracast_big_interleaved: false,
            auracast_keep_big_with_links: false,
            auracast_check_receivers: false,
            auracast_control_receivers: Vec::new(),
            auracast_wait_channels: Vec::new(),
            auracast_set_volume_apart: false,
            auracast_sync_master_volume: false,
            auracast_volume_limit: default_auracast_volume_limit(),
            le_buffer_margin: None,
            le_buffer_trim: false,
            le_send_lead: 0,
            le_realign_off: false,
            asha_ce_length: None,
            asha_latency: None,
            le_mic_preset: String::new(),
            le_media_preset: String::new(),
            le_game_context: false,
            le_mic_game_any_chip: false,
            le_mic_retry_same_link: false,
            le_game_mode: false,
            le_game_flush_timeout: 0,
            le_game_presentation_ms: 0,
        }
    }
}

impl DevDebug {
    pub fn is_default(&self) -> bool {
        *self == DevDebug::default()
    }
}

/// Developer mode's logging: retention, the daily size cap, verbose logging
/// that does not run out, and the stream health line every interval
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DevLog {
    /// Daily log files kept (1..=365)
    pub keep_days: u32,
    /// MB a day's file takes before its debug and trace lines stop
    /// (10..=10240)
    pub day_cap_mb: u32,
    /// Verbose logging that stays on (no 24 h / 1 h limit) and covers the
    /// start-up: "debug", "trace", or "" (off)
    pub always_verbose: String,
    /// The stream health line every 10 s for the whole stream, not only in
    /// its first minute (issue #84: comparing sessions)
    pub health_every_interval: bool,
    /// An HCI capture started by hand keeps the audio
    pub capture_audio: bool,
    /// An HCI capture started by hand keeps Bluetooth addresses, device
    /// names, pairing keys, and keyboard and mouse input
    pub capture_private: bool,
}

impl Default for DevLog {
    fn default() -> Self {
        DevLog {
            keep_days: LOG_KEEP_DAYS,
            day_cap_mb: LOG_DAY_CAP_MB,
            always_verbose: String::new(),
            health_every_interval: false,
            capture_audio: false,
            capture_private: false,
        }
    }
}

impl DevLog {
    /// Values in range; an unknown level is off
    pub fn clamped(&self) -> DevLog {
        DevLog {
            keep_days: self.keep_days.clamp(1, 365),
            day_cap_mb: self.day_cap_mb.clamp(10, 10240),
            always_verbose: match self.always_verbose.as_str() {
                "debug" | "trace" => self.always_verbose.clone(),
                _ => String::new(),
            },
            health_every_interval: self.health_every_interval,
            capture_audio: self.capture_audio,
            capture_private: self.capture_private,
        }
    }
}

fn default_mic_ducking_percent() -> u8 {
    50
}

pub fn default_ui_idle_exit_minutes() -> u32 {
    3
}

/// Clamps the UI idle auto-exit timeout to a safe range (`0..=240` minutes; `0` = stay in tray).
pub fn normalize_ui_idle_exit_minutes(minutes: u32) -> u32 {
    minutes.min(240)
}

/// "dark", "light" or "system"; anything else is dark, as v1 read it
pub fn normalize_theme(theme: &str) -> &'static str {
    match theme {
        "light" => "light",
        "system" => "system",
        _ => "dark",
    }
}

/// "classic" or "glass" (Liquid Glass); anything else is glass (v0.3.0 default)
pub fn normalize_ui_style(style: &str) -> &'static str {
    match style {
        UI_STYLE_CLASSIC => UI_STYLE_CLASSIC,
        _ => UI_STYLE_GLASS,
    }
}

/// "acrylic" or "mica"; anything else is acrylic
pub fn normalize_glass_backdrop(backdrop: &str) -> &'static str {
    match backdrop {
        GLASS_BACKDROP_MICA => GLASS_BACKDROP_MICA,
        _ => GLASS_BACKDROP_ACRYLIC,
    }
}

/// "neutral", "ocean", or "cyan"; anything else is neutral
pub fn normalize_glass_opacity(opacity: u8) -> u8 {
    opacity.clamp(GLASS_OPACITY_MIN, 100)
}

pub fn normalize_glass_tone(tone: &str) -> &'static str {
    match tone {
        GLASS_TONE_OCEAN => GLASS_TONE_OCEAN,
        GLASS_TONE_CYAN => GLASS_TONE_CYAN,
        _ => GLASS_TONE_NEUTRAL,
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            schema_version: SCHEMA_VERSION,
            language: default_language(),
            theme: default_theme(),
            ui_style: default_ui_style(),
            glass_backdrop: default_glass_backdrop(),
            glass_tone: default_glass_tone(),
            glass_opacity: default_glass_opacity(),
            island_enabled: false,
            island_peek: true,
            island_metrics: default_island_metrics(),
            island_display: None,
            island_x: None,
            island_y: None,
            island_hotkey: String::new(),
            island_menu: default_island_menu(),
            island_always_on_top: true,
            island_exclude_capture: true,
            island_media: true,
            island_media_layout: default_island_media_layout(),
            island_media_artwork_tint: true,
            island_media_auto_expand: false,
            island_click_through: false,
            island_accent_sync: false,
            start_with_windows: false,
            start_minimized: false,
            audio_protection: false,
            minimize_to_tray: true,
            tray_click_opens_window: false,
            flyout_with_quick_settings: false,
            device_order: default_device_order(),
            notify_connected: true,
            ask_device_report: true,
            battery_low_percent: default_battery_low(),
            notifications_enabled: true,
            battery_critical_percent: default_battery_critical(),
            notify_stream_error: true,
            notify_mic_failed: true,
            notify_disconnected: false,
            notify_crash: true,
            resync_hotkey: String::new(),
            hotkeys: BTreeMap::new(),
            connect_hotkey: String::new(),
            low_latency_hotkey: String::new(),
            eq_cycle_hotkey: String::new(),
            mic_mute_hotkey: String::new(),
            setup_done: false,
            check_updates_on_startup: true,
            last_update_check: String::new(),
            include_prereleases: default_prereleases(),
            include_alphas: default_alphas(),
            media_keys: true,
            auto_reconnect: true,
            auto_connect_paired: false,
            fallback_output_id: String::new(),
            fallback_output_name: String::new(),
            signal_alert_enabled: false,
            signal_alert_threshold: default_signal_threshold(),
            eq_enabled: false,
            eq_preset: default_eq_preset(),
            away_reconnect_mode: default_away_reconnect(),
            away_reconnect_minutes: default_away_minutes(),
            away_reconnect_count: default_away_count(),
            connect_at_startup: false,
            awaiting_vb_cable: false,
            awaiting_hifi_cable: false,
            vb_cable_note_hidden: false,
            hifi_cable_note_hidden: false,
            cables_dialog_shown: true,
            unlisted_options_warned: false,
            saved_volumes: BTreeMap::new(),
            device_options: None,
            volume_sync: true,
            volume_indicator: false,
            volume_limit: None,
            switch_calls_output: false,
            mute_output: false,
            volume_mixer: false,
            all_audio_devices: false,
            legacy_crossfeed: ipc::Crossfeed::Off,
            hid_host: false,
            own_driver: false,
            debug_mode: false,
            shared_radio_enabled: false,
            shared_radio_adapter: String::new(),
            shared_radio_peers: Vec::new(),
            shared_radio_all: false,
            shared_radio_voice: false,
            dev_overrides: codec::dev::DevOverrides::default(),
            dev_vendors: Default::default(),
            dev_log: DevLog::default(),
            dev_debug: DevDebug::default(),
            dev_features: ipc::DevFeatures::default(),
            pc_link: ipc::PcLinkSettings::default(),
            stable_device_ids: BTreeMap::new(),
            gaia: ipc::GaiaSettings::default(),
            bt_chip_pid: 0,
            bt_chip_fw_stem: String::new(),
            realtek_custom_firmware: false,
            adapter_id: String::new(),
            adapter_way: "auto".to_owned(),
            auracast_adapter_id: String::new(),
            auracast_assist_adapter_id: String::new(),
            afh: default_afh(),
            remote_sink: String::new(),
            last_profile: String::new(),
            resume_session: false,
            le_audio_experimental: true,
            le_mode: LE_MODE_BOTH.to_owned(),
            device_modes: BTreeMap::new(),
            adapter_labels: BTreeMap::new(),
            hearing_aids: false,
            adapter_filter: true,
            le_audio_low_latency: false,
            le_fast_realign: true,
            le_relink_via_classic: true,
            codec_test_stability_secs: default_codec_test_stability_secs(),
            auto_codec: true,
            max_media_payload: None,
            lm_studio_url: String::new(),
            lm_studio_model: String::new(),
            lm_studio_api_key: String::new(),
            auto_restore_driver: false,
            match_source: false,
            idle_disconnect_minutes: 0,
            mic_ducking_enabled: false,
            mic_ducking_percent: default_mic_ducking_percent(),
            app_rules: Vec::new(),
            process_priority: ipc::ProcessPriority::default(),
            ui_priority: ipc::ProcessPriority::default(),
            disable_power_throttling: true,
            background_eco_qos: true,
            dynamic_streaming_boost: false,
            battery_eco_mode: false,
            ui_idle_exit_minutes: default_ui_idle_exit_minutes(),
            share_compat_data: false,
            other: BTreeMap::new(),
        }
    }
}

/// Prefix for DPAPI-protected `lm_studio_api_key` values persisted in settings.json.
const DPAPI_KEY_PREFIX: &str = "dpapi:";

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    let hex = hex.trim();
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().as_chunks::<2>().0 {
        let s = std::str::from_utf8(pair).ok()?;
        let byte = u8::from_str_radix(s, 16).ok()?;
        out.push(byte);
    }
    Some(out)
}

fn protect_api_key(plain: &str) -> String {
    let trimmed = plain.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(hex) = trimmed.strip_prefix(DPAPI_KEY_PREFIX)
        && decode_hex(hex).is_some_and(|blob| crate::os_hooks::os().unprotect(&blob).is_ok())
    {
        return trimmed.to_owned();
    }
    match crate::os_hooks::os().protect(trimmed.as_bytes()) {
        Ok(blob) => format!("{DPAPI_KEY_PREFIX}{}", encode_hex(&blob)),
        Err(e) => {
            tracing::warn!("settings: could not DPAPI-protect AI API key; omitting it ({e})");
            String::new()
        }
    }
}

fn unprotect_api_key(stored: &str) -> String {
    let trimmed = stored.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(hex) = trimmed.strip_prefix(DPAPI_KEY_PREFIX) {
        let decrypted = decode_hex(hex)
            .and_then(|blob| crate::os_hooks::os().unprotect(&blob).ok())
            .and_then(|plain| String::from_utf8(plain).ok());
        match decrypted {
            Some(plain) => plain.trim().to_owned(),
            None => {
                tracing::warn!("settings: could not decrypt stored AI API key; clearing it");
                String::new()
            }
        }
    } else {
        trimmed.to_owned()
    }
}

/// The stream restart's name in Settings.hotkeys (ipc::HotkeyAction::Resync)
pub const RESYNC_HOTKEY: &str = "resync";

impl Settings {
    /// Every choice of the adapter `from` (an instance ID) is `to`'s now:
    /// it was plugged in elsewhere. False: none was.
    pub fn move_adapter(&mut self, from: &str, to: &str) -> bool {
        let mut moved = false;
        for id in [&mut self.adapter_id, &mut self.auracast_adapter_id, &mut self.auracast_assist_adapter_id] {
            if id.trim().eq_ignore_ascii_case(from) {
                *id = to.to_owned();
                moved = true;
            }
        }
        let named = self.adapter_labels.keys().find(|k| k.eq_ignore_ascii_case(from)).cloned();
        if let Some(label) = named.and_then(|k| self.adapter_labels.remove(&k)) {
            self.adapter_labels.entry(to.to_owned()).or_insert(label);
            moved = true;
        }
        moved
    }

    /// One legacy field's key into `hotkeys`. Both are written alike, so a
    /// difference is an older version's change: it wins.
    fn take_old_hotkey(&mut self, name: &str, old: &str) {
        if self.hotkeys.get(name).map_or("", String::as_str) == old {
            return;
        }
        if old.is_empty() {
            self.hotkeys.remove(name);
        } else {
            self.hotkeys.insert(name.into(), old.to_owned());
        }
    }

    /// The stream restart key of `resync_hotkey` into `hotkeys`
    fn take_old_resync_hotkey(&mut self) {
        let old = self.resync_hotkey.clone();
        self.take_old_hotkey(RESYNC_HOTKEY, &old);
    }

    /// Every legacy hotkey field into `hotkeys` (the connect, low-latency,
    /// EQ-cycle and microphone keys of the per-field settings), each under
    /// its action's name in the map. Also taken at settings merges, where a
    /// client may send only a legacy key.
    pub fn take_old_hotkeys(&mut self) {
        self.take_old_resync_hotkey();
        let connect = self.connect_hotkey.clone();
        self.take_old_hotkey("connect_toggle", &connect);
        let low_latency = self.low_latency_hotkey.clone();
        self.take_old_hotkey("low_latency", &low_latency);
        let eq_cycle = self.eq_cycle_hotkey.clone();
        self.take_old_hotkey("eq_cycle", &eq_cycle);
        let mic_mute = self.mic_mute_hotkey.clone();
        self.take_old_hotkey("mic_mute", &mic_mute);
    }

    /// Whether adapter_filter applies: its switch is in developer mode
    /// only, so outside it the filter is on whatever was saved (the saved
    /// value stays for when developer mode is on again)
    pub fn adapter_filter_on(&self) -> bool {
        self.adapter_filter || !self.debug_mode
    }

    /// The logging in force: developer mode's, else the defaults
    pub fn log(&self) -> DevLog {
        if self.debug_mode { self.dev_log.clamped() } else { DevLog::default() }
    }

    pub fn path(dir: &Path) -> PathBuf {
        crate::paths::settings_file(dir)
    }

    /// Missing or unreadable: defaults (a broken file is kept as .bad)
    pub fn load(dir: &Path) -> Settings {
        let path = Settings::path(dir);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                tracing::debug!("settings: {} not read ({e}), using defaults", path.display());
                return Settings::default();
            }
        };
        match serde_json::from_str::<Settings>(&text) {
            Ok(mut s) => {
                let volumes = s.saved_volumes.len();
                s.saved_volumes.retain(|_, v| (0..=127).contains(v));
                if s.saved_volumes.len() != volumes {
                    tracing::debug!(
                        "settings: dropped {} saved volume(s) out of range",
                        volumes - s.saved_volumes.len()
                    );
                }
                s.theme = normalize_theme(&s.theme).into();
                s.ui_style = normalize_ui_style(&s.ui_style).into();
                s.glass_backdrop = normalize_glass_backdrop(&s.glass_backdrop).into();
                s.glass_tone = normalize_glass_tone(&s.glass_tone).into();
                s.glass_opacity = normalize_glass_opacity(s.glass_opacity);
                s.island_metrics = normalize_island_metrics(&s.island_metrics);
                s.island_menu = normalize_island_menu(&s.island_menu);
                s.island_media_layout = normalize_island_media_layout(&s.island_media_layout).into();
                s.ui_idle_exit_minutes = normalize_ui_idle_exit_minutes(s.ui_idle_exit_minutes);
                // The island only ever returns to the top center (no edge choice)
                s.other.remove("island_edge");
                s.other.remove("mute_output");
                // No longer a choice (issue #86)
                s.other.remove("remember_volume");
                // Before 2.0.2: "Enable experimental codecs". No codec is
                // experimental any more (issue #86): a file with it off
                // uses every codec too
                s.other.remove("experimental_codecs");
                s.take_old_hotkeys();
                let raw_key = s.lm_studio_api_key.trim().to_owned();
                let needs_encrypt = !raw_key.is_empty() && !raw_key.starts_with(DPAPI_KEY_PREFIX);
                s.lm_studio_api_key = unprotect_api_key(&raw_key);
                if needs_encrypt && !s.lm_studio_api_key.is_empty() {
                    let _ = s.save(dir);
                }
                tracing::debug!(
                    "settings: loaded {} (schema {}, {} unknown key(s))",
                    path.display(),
                    s.schema_version,
                    s.other.len()
                );
                // Not the whole struct: it holds the AI API key, and in the service
                // any client can read the log
                tracing::trace!(
                    "settings: schema {} language {} debug_mode {} profile {}",
                    s.schema_version,
                    s.language,
                    s.debug_mode,
                    s.last_profile
                );
                s
            }
            Err(e) => {
                tracing::warn!("settings: {} is not valid ({e}), using defaults", path.display());
                let _ = std::fs::copy(&path, path.with_extension("json.bad"));
                Settings::default()
            }
        }
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let mut s = self.clone();
        s.schema_version = SCHEMA_VERSION;
        // For a version before the shortcut-keys map, which knows these
        // single keys alone
        s.resync_hotkey = s.hotkeys.get(RESYNC_HOTKEY).cloned().unwrap_or_default();
        s.connect_hotkey = s.hotkeys.get("connect_toggle").cloned().unwrap_or_default();
        s.low_latency_hotkey = s.hotkeys.get("low_latency").cloned().unwrap_or_default();
        s.eq_cycle_hotkey = s.hotkeys.get("eq_cycle").cloned().unwrap_or_default();
        s.mic_mute_hotkey = s.hotkeys.get("mic_mute").cloned().unwrap_or_default();
        s.lm_studio_api_key = protect_api_key(&s.lm_studio_api_key);
        let text = serde_json::to_string_pretty(&s).map_err(std::io::Error::other)?;
        let path = Settings::path(dir);
        let tmp = path.with_extension("json.tmp");
        // One save at a time: saves from several threads share the
        // temporary file, and one rename found it already moved (NotFound)
        static SAVE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = SAVE.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::write(&tmp, text)?;
        let r = std::fs::rename(&tmp, &path);
        tracing::debug!("settings: saved {}: {r:?}", path.display());
        r
    }

    /// The output device the PC audio link plays the other PC's microphone
    /// on, followed over a driver update as the profiles' devices are
    /// ([`crate::profiles::follow_devices`])
    pub fn follow_outputs(&mut self, outputs: &[crate::profiles::Output]) -> crate::profiles::Followed {
        let named = [(&mut self.pc_link.mic_output, None)];
        crate::profiles::follow_devices(named, &mut self.stable_device_ids, outputs)
    }

    /// The releases an update check offers: Beta when pre-releases are
    /// enabled, otherwise Stable. `include_alphas` stays in settings.json for
    /// older versions, while KikuLink ships Stable and Beta channels only.
    pub fn update_channel(&self) -> crate::update::Channel {
        use crate::update::Channel;
        if self.include_prereleases { Channel::Beta } else { Channel::Stable }
    }

    /// LE Audio in force: always, but while Windows sharing is set up
    /// (developer mode), which needs a classic-only stack
    pub fn le_audio(&self) -> bool {
        self.shared_radio().is_none()
    }

    /// The mode in force: always [`LE_MODE_BOTH`] since the Bluetooth mode
    /// was removed (each device's card order says which side connects
    /// first, its side switches which sides it uses); `le_mode` is kept in
    /// the file only for older versions
    pub fn le_mode_chosen(&self) -> &'static str {
        LE_MODE_BOTH
    }

    /// Both modes in force: one entry per device, its default mode first,
    /// the other one when that fails
    pub fn dual_mode(&self) -> bool {
        self.le_audio()
    }

    /// Hearing aids in force: only in developer mode, as LE Audio
    pub fn hearing_aids(&self) -> bool {
        self.debug_mode && self.shared_radio().is_none()
    }

    /// Keyboards and mice through KikuLink in force: only in developer
    /// mode (issue #413; turning developer mode off turns it off)
    pub fn hid_host(&self) -> bool {
        self.hid_host && self.debug_mode
    }

    /// KikuLink's own driver may be used: only in developer mode, once its
    /// risks were confirmed (turning developer mode off turns it off)
    pub fn own_driver(&self) -> bool {
        self.own_driver && self.debug_mode
    }

    /// The process priority in force: raised only in developer mode
    pub fn process_priority(&self) -> ipc::ProcessPriority {
        if self.debug_mode { self.dev_debug.process_priority } else { ipc::ProcessPriority::Normal }
    }

    /// The shared radio in force, only in developer mode with sharing on
    /// (the list stays while it is off). Without a listed peripheral, only
    /// while Windows may see all devices.
    pub fn shared_radio(&self) -> Option<Sharing> {
        let on = self.debug_mode && self.dev_features.peripherals && self.shared_radio_enabled;
        let peers: Vec<String> = self.shared_radio_peers.iter().map(|p| p.address.clone()).collect();
        let all = self.shared_radio_all;
        (on && !self.shared_radio_adapter.is_empty() && (all || !peers.is_empty())).then(|| Sharing {
            adapter: self.shared_radio_adapter.clone(),
            peers,
            all,
            voice: self.shared_radio_voice,
        })
    }

    /// A device's crossfeed in force: developer mode with Features >
    /// Crossfeed on
    pub fn crossfeed(&self) -> bool {
        self.debug_mode && self.dev_features.crossfeed
    }

    /// The codec of developer mode (Opus 05) offered and used: developer
    /// mode with Developer > Stream > Opus (PipeWire) codec on
    pub fn developer_codecs(&self) -> bool {
        self.debug_mode && self.dev_features.developer_codecs
    }

    /// More headphones (Tools): further headphones may be added
    /// to a stream
    pub fn multi_output(&self) -> bool {
        self.debug_mode && self.dev_features.multi_output
    }

    /// The A2DP sink tool (Tools) may run, and what it receives
    /// may be a stream's source: developer mode with Choose tools > A2DP sink on
    pub fn a2dp_sink(&self) -> bool {
        self.debug_mode && self.dev_features.a2dp_sink
    }

    /// The headphones' buttons act as media keys. On macOS that needs
    /// developer mode with Features > media keys on as well: it has not run on
    /// a Mac yet, and takes a permission of the user's.
    pub fn media_keys(&self) -> bool {
        self.media_keys && (!cfg!(target_os = "macos") || self.media_keys_feature())
    }

    fn media_keys_feature(&self) -> bool {
        self.debug_mode && self.dev_features.media_keys
    }

    /// KikuLink's own virtual audio cable may be a stream's source, read
    /// from its driver
    pub fn own_cable(&self) -> bool {
        self.debug_mode && self.dev_features.own_cable
    }

    /// The LE Audio sink tool (Tools) may run: developer mode
    /// with Features > LE Audio sink on
    pub fn le_audio_sink(&self) -> bool {
        self.debug_mode && self.dev_features.le_audio_sink
    }

    /// Tools > Bit rate test offered (issue #897)
    pub fn rate_test(&self) -> bool {
        self.debug_mode && self.dev_features.rate_test
    }

    /// The TWS mixer (Tools) in force for the streams to a
    /// device: developer mode with Choose tools > TWS on
    pub fn tws_mixer(&self) -> bool {
        self.debug_mode && self.dev_features.tws
    }

    /// Measurements (Tools) in force, the microphone's pre-gain,
    /// monitor and recording with it: developer mode with that tool on
    pub fn measurements(&self) -> bool {
        self.debug_mode && self.dev_features.measure
    }

    /// A Magic Keyboard connected through KikuLink shows in Windows as a
    /// USB keyboard (developer mode, keyboards and mice on)
    pub fn virtual_keyboard(&self) -> bool {
        self.hid_host() && self.dev_features.virtual_keyboard
    }

    /// Game controllers and touch devices show in Windows as USB devices
    /// (developer mode, input devices on)
    pub fn hid_as_usb(&self) -> bool {
        self.hid_host() && self.dev_features.hid_as_usb
    }

    /// The game controllers KikuLink knows show in Windows as Xbox 360
    /// controllers (developer mode, input devices on)
    pub fn hid_xbox360(&self) -> bool {
        self.hid_host() && self.dev_features.hid_xbox360
    }

    /// Tools > GAIA is offered (developer mode and its feature
    /// are on)
    pub fn gaia(&self) -> bool {
        self.debug_mode && self.dev_features.gaia
    }

    /// The PC audio link's role in force (Tools): "send" or
    /// "receive"; None while it is off, or developer mode or its feature is
    pub fn pc_link(&self) -> Option<&str> {
        let role = self.pc_link.role.as_str();
        (self.debug_mode && self.dev_features.pc_link && matches!(role, "send" | "receive")).then_some(role)
    }

    /// The PC audio link receives here: its audio may be a stream's source
    pub fn pc_link_receives(&self) -> bool {
        self.pc_link() == Some("receive")
    }

    /// A Realtek chip of BTstack's table other than the RTL8761B may take
    /// the patch of the adapter's own driver package without a config file
    /// (Adapters > Developer); the RTL8761B always may
    /// (bt_chips::realtek_btnic::package_patch_proven)
    pub fn realtek_package_patch(&self, fw_stem: &str) -> bool {
        bt_chips::realtek_btnic::package_patch_proven(fw_stem)
            || (self.debug_mode && self.dev_features.realtek_package_patch)
    }

    /// The experimental AFH blend modes run (else they run as Auto)
    pub fn afh_blend(&self) -> bool {
        self.debug_mode && self.dev_features.afh_blend
    }

    /// Whether a stream mutes the default output device (promoted to regular
    /// settings on Windows; elsewhere a copied setting stays inert).
    pub fn mutes_output(&self) -> bool {
        cfg!(windows) && self.mute_output && self.volume_mixer
    }

    /// KikuLink may connect the device at `address` by itself: at startup,
    /// after a lost connection or sleep, and when the device comes back.
    /// Within what `auto_reconnect` and `connect_at_startup` allow; Connect
    /// works either way.
    pub fn auto_connects(&self, address: &str) -> bool {
        !self.device_modes.get(&address.trim().to_uppercase()).is_some_and(|m| m.no_auto_connect)
    }

    /// [`Settings::le_relink_via_classic`] in force: developer mode only.
    /// Headphones out of range or in use by a phone fail the same way, and
    /// the classic page takes them from the phone.
    pub fn relinks_via_classic(&self) -> bool {
        self.debug_mode && self.le_relink_via_classic
    }

    /// The pages for headphones out of range in force: as set in developer
    /// mode, [`AwayReconnect::Standard`] for everyone else (a page takes
    /// headphones from a phone they went to meanwhile)
    pub fn away_reconnect(&self) -> AwayReconnect {
        if !self.debug_mode {
            return AwayReconnect::Standard;
        }
        let every = std::time::Duration::from_secs(60 * u64::from(self.away_reconnect_minutes.clamp(1, 60)));
        match self.away_reconnect_mode.as_str() {
            "unlimited" => AwayReconnect::Unlimited { every },
            "off" => AwayReconnect::Off,
            _ => AwayReconnect::Repeat { every, times: self.away_reconnect_count.clamp(1, 1000) },
        }
    }

    /// A profile's source as a stream takes it: the received audio only
    /// while the A2DP sink tool may run ([`Settings::received_source`]), the
    /// PC audio link only while it receives here (System Loopback without
    /// it). The "Set as Windows default output while connected" switch is the
    /// profile's own, in every mode (it was forced on outside developer mode
    /// for issue #86; setups such as Voicemeeter keep their own default).
    pub fn source_in_force(&self, source: crate::stream::SourceRequest) -> crate::stream::SourceRequest {
        use crate::stream::SourceRequest::{PcLink, SystemLoopback};
        match self.received_source(source) {
            PcLink if !self.pc_link_receives() => SystemLoopback,
            other => other,
        }
    }

    /// A source as a stream or a broadcast takes it: what the A2DP sink tool
    /// receives only while the tool may run ([`Settings::a2dp_sink`]), the
    /// own cable only with its feature ([`Settings::own_cable`]), System
    /// Loopback without them
    pub fn received_source(&self, source: crate::stream::SourceRequest) -> crate::stream::SourceRequest {
        use crate::stream::SourceRequest::{Cable, Received, SystemLoopback};
        match source {
            Received if !self.a2dp_sink() => SystemLoopback,
            Cable { .. } if !self.own_cable() => SystemLoopback,
            other => other,
        }
    }

    /// The SBC frame setup a stream takes from its profile: the fixed one
    /// outside developer mode (issue #86)
    pub fn sbc_frame(&self, wanted: codec::sbc::SbcParams) -> codec::sbc::SbcParams {
        if self.debug_mode { wanted } else { Default::default() }
    }

    /// The media packet size limit a stream takes from its profile
    /// (`wanted`): the profile's own in developer mode, where its one
    /// control is; outside it the saved value is kept but not used
    /// ([`Settings::legacy_max_media_payload`] applies)
    pub fn media_payload_limit(&self, wanted: u16) -> u16 {
        if self.debug_mode { wanted } else { self.legacy_max_media_payload() }
    }

    /// The media packet size limit of a settings file from before v1.1, for
    /// profiles saved without one
    pub fn legacy_max_media_payload(&self) -> u16 {
        self.max_media_payload
            .map(|v| clamp_media_payload_limit(v.clamp(0, u32::MAX as i64) as u32))
            .unwrap_or(MEDIA_PAYLOAD_LIMIT_DEFAULT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pc_links_microphone_output_follows_its_device() {
        use crate::profiles::{Followed, Output};
        let output = |id: &str, stable: Option<&str>| Output {
            id: id.into(),
            name: "Cable".into(),
            stable_id: stable.map(Into::into),
        };
        // As an older version saved it
        let mut s: Settings = serde_json::from_str(r#"{"pc_link": {"mic_output": "{old}"}}"#).unwrap();
        // No stable ID was kept: nothing to find it by
        assert_eq!(s.follow_outputs(&[output("{new}", Some("s1"))]), Followed::default());
        assert_eq!(s.follow_outputs(&[output("{old}", Some("s1"))]), Followed { moved: 0, changed: 1 });
        // Two with it would be a guess; none listed; an ID still there wins
        let kept = s.clone();
        for outputs in [
            &[output("{x}", Some("s1")), output("{y}", Some("s1"))][..],
            &[output("{x}", None)],
            &[],
            &[output("{x}", Some("s1")), output("{old}", None)],
        ] {
            assert_eq!(s.follow_outputs(outputs), Followed::default());
            assert_eq!(s, kept);
        }
        // Over a save and a load
        let mut s: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(s.follow_outputs(&[output("{new}", Some("s1"))]), Followed { moved: 1, changed: 1 });
        assert_eq!(s.pc_link.mic_output, "{new}");
        // Windows' default output again: its stable ID goes, and is not written
        s.pc_link.mic_output.clear();
        assert_eq!(s.follow_outputs(&[output("{new}", Some("s1"))]), Followed { moved: 0, changed: 1 });
        assert!(!serde_json::to_string(&s).unwrap().contains("stable_device_ids"));
    }

    #[test]
    fn an_unknown_process_priority_is_normal_and_keeps_the_settings() {
        use ipc::ProcessPriority::{High, Normal};
        for (saved, read) in [(r#""high""#, High), (r#""Normal""#, Normal), ("true", Normal)] {
            let text = format!(r#"{{"auto_reconnect": false, "dev_debug": {{"process_priority": {saved}}}}}"#);
            let s: Settings = serde_json::from_str(&text).unwrap();
            assert_eq!((s.auto_reconnect, s.dev_debug.process_priority), (false, read), "{saved}");
        }
    }

    #[test]
    fn fresh_settings_cap_the_auracast_volume() {
        // A fresh install must start with the safety ceiling, not uncapped
        assert_eq!(DevDebug::default().auracast_volume_limit, default_auracast_volume_limit());
        assert_eq!(DevDebug::default().auracast_volume_limit, Some(20));
        assert_eq!(Settings::default().dev_debug.auracast_volume_limit, Some(20));
    }

    /// Calls keep their own device, also with the settings of an older version
    /// (issue #1308)
    #[test]
    fn the_output_for_calls_is_switched_only_when_asked_for() {
        assert!(!serde_json::from_str::<Settings>("{}").unwrap().switch_calls_output);
        let on = Settings { switch_calls_output: true, ..Settings::default() };
        let again: Settings = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(again.switch_calls_output);
    }

    #[test]
    fn headphones_have_no_volume_limit_unless_one_is_set() {
        // New settings, and those of an update: nobody's headphones get
        // quieter. A broadcast's limit, lowered or removed, is not theirs.
        assert_eq!(Settings::default().volume_limit, None);
        for file in ["{}", r#"{"dev_debug":{"auracast_volume_limit":50}}"#, r#"{"dev_debug":{}}"#] {
            assert_eq!(serde_json::from_str::<Settings>(file).unwrap().volume_limit, None, "{file}");
        }
        let set = Settings { volume_limit: Some(40), ..Settings::default() };
        let again: Settings = serde_json::from_str(&serde_json::to_string(&set).unwrap()).unwrap();
        assert_eq!((again.volume_limit, again.dev_debug.auracast_volume_limit), (Some(40), Some(20)));
    }

    #[test]
    fn a_settings_file_without_dev_debug_caps_the_auracast_volume() {
        // No dev_debug object at all: the ceiling still applies
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.dev_debug.auracast_volume_limit, Some(20));
        // An empty dev_debug object: the field default fills it in too
        let s: Settings = serde_json::from_str(r#"{"dev_debug":{}}"#).unwrap();
        assert_eq!(s.dev_debug.auracast_volume_limit, Some(20));
    }

    #[test]
    fn the_shared_radio_runs_only_in_developer_mode() {
        let mut s = Settings {
            shared_radio_enabled: true,
            shared_radio_adapter: "8087:0033".into(),
            shared_radio_peers: vec![SharedPeer { address: "AC:8E:BD:28:83:A3".into(), name: "Xbox".into() }],
            dev_features: ipc::DevFeatures::ALL_ON,
            ..Settings::default()
        };
        assert_eq!(s.shared_radio(), None);
        s.debug_mode = true;
        let peers = vec!["AC:8E:BD:28:83:A3".to_owned()];
        let mut sharing = Sharing { adapter: "8087:0033".into(), peers, all: false, voice: false };
        assert_eq!(s.shared_radio(), Some(sharing.clone()));
        // Off, or with no peripherals: none; the list stays
        s.shared_radio_enabled = false;
        assert_eq!(s.shared_radio(), None);
        s.shared_radio_enabled = true;
        s.shared_radio_peers.clear();
        assert_eq!(s.shared_radio(), None);
        // Windows sees all devices: none has to be listed
        s.shared_radio_all = true;
        sharing.peers.clear();
        sharing.all = true;
        assert_eq!(s.shared_radio(), Some(sharing.clone()));
        s.shared_radio_voice = true;
        sharing.voice = true;
        assert_eq!(s.shared_radio(), Some(sharing));
        s.shared_radio_adapter.clear();
        assert_eq!(s.shared_radio(), None);
    }

    #[test]
    fn language_from_the_windows_display_languages() {
        assert_eq!(app_language_for("ja-JP"), Some("ja"));
        assert_eq!(app_language_for("en-GB"), Some("en"));
        assert_eq!(app_language_for("de"), Some("de"));
        assert_eq!(app_language_for("fr-CA"), Some("fr"));
        assert_eq!(app_language_for("es-419"), Some("es"));
        assert_eq!(app_language_for("ko-KR"), Some("ko"));
        assert_eq!(app_language_for("zh-CN"), Some("zh-CN"));
        assert_eq!(app_language_for("zh-SG"), Some("zh-CN"));
        assert_eq!(app_language_for("zh-Hans-HK"), Some("zh-CN"));
        assert_eq!(app_language_for("zh-TW"), Some("zh-TW"));
        assert_eq!(app_language_for("zh-HK"), Some("zh-TW"));
        assert_eq!(app_language_for("zh-Hant-TW"), Some("zh-TW"));
        assert_eq!(app_language_for("uk-UA"), Some("uk"));
        assert_eq!(app_language_for("ru-RU"), Some("ru"));
        assert_eq!(app_language_for("th-TH"), Some("th"));
        assert_eq!(app_language_for("tr-TR"), Some("tr"));
        assert_eq!(app_language_for("pt-BR"), Some("pt-BR"));
        assert_eq!(app_language_for("pt-PT"), Some("pt-BR"));
        assert_eq!(app_language_for("it-IT"), None);
        assert_eq!(app_language_for(""), None);
        let tags = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(pick_language(&tags(&["it-IT", "fr-FR", "en-US"])), "fr");
        assert_eq!(pick_language(&tags(&["it-IT"])), "en");
        assert_eq!(pick_language(&tags(&["th-TH"])), "th");
        assert_eq!(pick_language(&[]), "en");
        // A file without the key gets one of them
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert!(LANGUAGES.contains(&s.language.as_str()));
    }

    #[test]
    fn both_modes_always_but_while_windows_sharing_is_set_up() {
        // Whatever mode an older file has, without developer mode too
        let mut s = Settings { le_mode: LE_MODE_CLASSIC.into(), le_audio_experimental: false, ..Settings::default() };
        assert!(!s.debug_mode && s.le_audio() && s.dual_mode() && !s.hearing_aids());
        // Developer mode: hearing aids too, no switch of their own
        s.debug_mode = true;
        assert!(s.hearing_aids());
        // Windows sharing needs a classic-only stack: LE Audio and hearing aids give way
        s.dev_features = ipc::DevFeatures::ALL_ON;
        s.shared_radio_enabled = true;
        s.shared_radio_adapter = "8087:0033".into();
        s.shared_radio_peers = vec![SharedPeer { address: "AC:8E:BD:28:83:A3".into(), name: String::new() }];
        assert!(!s.le_audio() && !s.dual_mode() && !s.hearing_aids());
    }

    #[test]
    fn a_feature_turned_off_in_developer_mode_is_not_in_force() {
        // A file without the switches: every feature off
        let mut s: Settings = serde_json::from_str(
            r#"{"debug_mode":true,"le_mode":"both","afh":"blend-mild","shared_radio_enabled":true,
                "shared_radio_adapter":"8087:0033","shared_radio_peers":[{"address":"AC:8E:BD:28:83:A3","name":""}]}"#,
        )
        .unwrap();
        assert_eq!(s.dev_features, ipc::DevFeatures::default());
        assert!(!s.afh_blend() && !s.crossfeed() && !s.developer_codecs() && s.shared_radio().is_none());
        s.dev_features = ipc::DevFeatures::ALL_ON;
        assert!(s.afh_blend() && s.crossfeed() && s.developer_codecs());
        assert!(s.shared_radio().is_some());
        s.dev_features = ipc::DevFeatures {
            peripherals: false,
            afh_blend: false,
            crossfeed: false,
            developer_codecs: false,
            ..Default::default()
        };
        assert!(!s.afh_blend() && !s.crossfeed() && !s.developer_codecs());
        assert_eq!(s.shared_radio(), None);
        // The features' own settings are kept
        assert_eq!((s.le_mode_chosen(), s.afh.as_str()), (LE_MODE_BOTH, "blend-mild"));
        // Developer mode off: none of them, whatever the switches say
        s.dev_features = ipc::DevFeatures::ALL_ON;
        s.debug_mode = false;
        assert!(!s.afh_blend() && !s.crossfeed() && !s.developer_codecs());
        // LE Audio is not one of them any more
        assert!(s.le_audio() && s.dual_mode());
    }

    #[test]
    fn other_realtek_chips_take_their_package_patch_in_developer_mode_only() {
        let mut s = Settings::default();
        // The RTL8761B always may; the others not by default
        assert!(s.realtek_package_patch("rtl8761bu_fw") && s.realtek_package_patch("rtl8761bu_fw.bin"));
        assert!(!s.realtek_package_patch("rtl8852bu_fw") && !s.realtek_package_patch("rtl8821cu_fw.bin"));
        // The switch alone, or developer mode alone, is not enough
        s.dev_features.realtek_package_patch = true;
        assert!(!s.realtek_package_patch("rtl8852bu_fw"));
        s.debug_mode = true;
        assert!(s.realtek_package_patch("rtl8852bu_fw"));
        s.dev_features.realtek_package_patch = false;
        assert!(!s.realtek_package_patch("rtl8852bu_fw") && s.realtek_package_patch("rtl8761bu_fw"));
    }

    #[test]
    fn dev_log_counts_only_in_developer_mode() {
        let mut s: Settings = serde_json::from_str(r#"{"dev_log":{"keep_days":0,"always_verbose":"loud"}}"#).unwrap();
        assert_eq!(s.dev_log.day_cap_mb, LOG_DAY_CAP_MB);
        assert_eq!(s.log(), DevLog::default());
        s.debug_mode = true;
        let l = s.log();
        assert_eq!((l.keep_days, l.always_verbose.as_str()), (1, ""));
        s.dev_log.always_verbose = "trace".into();
        s.dev_log.day_cap_mb = 1 << 20;
        assert_eq!((s.log().always_verbose.as_str(), s.log().day_cap_mb), ("trace", 10240));
    }

    #[test]
    fn the_adapter_filter_turned_off_counts_only_in_developer_mode() {
        let mut s = Settings { adapter_filter: false, ..Settings::default() };
        assert!(s.adapter_filter_on());
        s.debug_mode = true;
        assert!(!s.adapter_filter_on());
        s.adapter_filter = true;
        assert!(s.adapter_filter_on());
    }

    #[test]
    fn out_of_range_pages_follow_the_setting_in_developer_mode_only() {
        use std::time::Duration;
        let mut s =
            Settings { away_reconnect_mode: "unlimited".into(), away_reconnect_minutes: 5, ..Settings::default() };
        assert_eq!(s.away_reconnect(), AwayReconnect::Standard);
        s.debug_mode = true;
        assert_eq!(s.away_reconnect(), AwayReconnect::Unlimited { every: Duration::from_secs(300) });
        s.away_reconnect_mode = "off".into();
        assert_eq!(s.away_reconnect(), AwayReconnect::Off);
        s.away_reconnect_mode = "repeat".into();
        s.away_reconnect_minutes = 0;
        assert_eq!(s.away_reconnect(), AwayReconnect::Repeat { every: Duration::from_secs(60), times: 10 });
        // A settings file without the keys: the developer default
        let read: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(
            (read.away_reconnect_mode.as_str(), read.away_reconnect_minutes, read.away_reconnect_count),
            ("repeat", 1, 10)
        );
    }

    #[test]
    fn default_device_switch_is_the_profiles_own_in_every_mode() {
        use crate::stream::SourceRequest;
        let off = || SourceRequest::VirtualDevice { id: "{x}".into(), name: "CABLE".into(), auto_switch: false };
        let on = || SourceRequest::VirtualDevice { id: "{x}".into(), name: "CABLE".into(), auto_switch: true };
        let out_off =
            || SourceRequest::OutputDevice { id: "{spk}".into(), name: "Speakers".into(), auto_switch: false };
        let out_on = || SourceRequest::OutputDevice { id: "{spk}".into(), name: "Speakers".into(), auto_switch: true };
        for debug_mode in [false, true] {
            let s = Settings { debug_mode, ..Settings::default() };
            assert_eq!(s.source_in_force(off()), off());
            assert_eq!(s.source_in_force(out_off()), out_off());
            assert_eq!(s.source_in_force(on()).default_switch(), Some("{x}"));
            assert_eq!(s.source_in_force(out_on()).default_switch(), Some("{spk}"));
            assert_eq!(s.source_in_force(SourceRequest::SystemLoopback), SourceRequest::SystemLoopback);
        }
    }

    #[test]
    fn mixer_mute_respects_stored_for_all_users() {
        let mut s = Settings { volume_mixer: true, mute_output: true, ..Settings::default() };
        assert!(s.mutes_output());
        s.debug_mode = true;
        assert!(s.mutes_output());
    }

    #[test]
    fn the_received_audio_is_a_source_only_with_the_a2dp_sink_feature() {
        use crate::stream::SourceRequest;
        let mut s = Settings::default();
        s.dev_features.a2dp_sink = true;
        assert!(!s.a2dp_sink());
        assert_eq!(s.source_in_force(SourceRequest::Received), SourceRequest::SystemLoopback);
        s.debug_mode = true;
        assert!(s.a2dp_sink());
        assert_eq!(s.source_in_force(SourceRequest::Received), SourceRequest::Received);
        assert_eq!(s.received_source(SourceRequest::Received), SourceRequest::Received);
        // Developer mode alone: the feature's switch is off
        s.dev_features.a2dp_sink = false;
        assert!(!s.a2dp_sink());
        assert_eq!(s.source_in_force(SourceRequest::Received), SourceRequest::SystemLoopback);
        assert_eq!(s.received_source(SourceRequest::Received), SourceRequest::SystemLoopback);
        assert_eq!(s.received_source(SourceRequest::TestTone), SourceRequest::TestTone);
    }

    #[test]
    fn the_own_cable_is_a_source_only_with_its_feature() {
        use crate::stream::SourceRequest;
        let cable = SourceRequest::Cable { number: Some(1) };
        let mut s = Settings::default();
        assert!(!s.dev_features.own_cable, "off by default");
        s.debug_mode = true;
        assert_eq!(s.source_in_force(cable.clone()), SourceRequest::SystemLoopback);
        s.dev_features.own_cable = true;
        assert_eq!(s.source_in_force(cable.clone()), cable);
        s.debug_mode = false;
        assert_eq!(s.source_in_force(cable.clone()), SourceRequest::SystemLoopback);
        assert_eq!(s.received_source(cable), SourceRequest::SystemLoopback);
    }

    /// Untested on a Mac, and it takes a permission there
    #[test]
    fn the_headphones_buttons_take_developer_mode_on_a_mac_only() {
        let mac = cfg!(target_os = "macos");
        let mut s = Settings::default();
        assert!(s.media_keys && !s.dev_features.media_keys, "the defaults");
        assert_eq!(s.media_keys(), !mac);
        s.dev_features.media_keys = true;
        assert_eq!(s.media_keys(), !mac, "developer mode is off");
        s.debug_mode = true;
        assert!(s.media_keys());
        s.media_keys = false;
        assert!(!s.media_keys(), "turned off for every system");
    }

    #[test]
    fn a_profile_packet_size_limit_counts_only_in_developer_mode() {
        let mut s = Settings::default();
        assert_eq!(s.media_payload_limit(679), MEDIA_PAYLOAD_LIMIT_DEFAULT);
        s.debug_mode = true;
        assert_eq!(s.media_payload_limit(679), 679);
        // A settings file from before v1.1: its limit outside developer mode
        s.max_media_payload = Some(800);
        assert_eq!(s.media_payload_limit(679), 679);
        s.debug_mode = false;
        assert_eq!(s.media_payload_limit(679), 800);
    }

    #[test]
    fn the_tws_mixer_and_measurements_need_developer_mode_and_their_feature() {
        let mut s = Settings::default();
        s.dev_features.tws = true;
        s.dev_features.measure = true;
        assert!(!s.tws_mixer() && !s.measurements());
        s.debug_mode = true;
        assert!(s.tws_mixer() && s.measurements());
        s.dev_features.tws = false;
        assert!(!s.tws_mixer() && s.measurements());
        s.dev_features.measure = false;
        assert!(!s.measurements());
    }

    #[test]
    fn the_pc_link_is_in_force_only_in_developer_mode_with_its_feature() {
        let mut s = Settings::default();
        assert_eq!(s.pc_link.role, "off");
        s.pc_link.role = "send".into();
        assert_eq!(s.pc_link(), None);
        s.debug_mode = true;
        s.dev_features.pc_link = false;
        assert_eq!(s.pc_link(), None);
        s.dev_features.pc_link = true;
        assert_eq!(s.pc_link(), Some("send"));
        assert!(!s.pc_link_receives());
        s.pc_link.role = "receive".into();
        assert_eq!(s.pc_link(), Some("receive"));
        assert!(s.pc_link_receives());
        for role in ["off", "", "other"] {
            s.pc_link.role = role.into();
            assert_eq!(s.pc_link(), None, "{role}");
        }
    }

    #[test]
    fn the_pc_link_is_a_source_only_while_it_receives() {
        use crate::stream::SourceRequest;
        let mut s = Settings::default();
        s.pc_link.role = "receive".into();
        assert_eq!(s.source_in_force(SourceRequest::PcLink), SourceRequest::SystemLoopback);
        s.debug_mode = true;
        assert_eq!(s.source_in_force(SourceRequest::PcLink), SourceRequest::SystemLoopback);
        s.dev_features.pc_link = true;
        assert_eq!(s.source_in_force(SourceRequest::PcLink), SourceRequest::PcLink);
        s.pc_link.role = "send".into();
        assert_eq!(s.source_in_force(SourceRequest::PcLink), SourceRequest::SystemLoopback);
        s.pc_link.role = "receive".into();
        s.dev_features.pc_link = false;
        assert_eq!(s.source_in_force(SourceRequest::PcLink), SourceRequest::SystemLoopback);
    }

    #[test]
    fn sbc_frame_counts_only_in_developer_mode() {
        let wanted = codec::sbc::SbcParams { blocks: 8, subbands: 4, ..Default::default() };
        let mut s = Settings::default();
        assert!(s.sbc_frame(wanted).is_default());
        s.debug_mode = true;
        assert_eq!(s.sbc_frame(wanted), wanted);
    }

    #[test]
    fn v1_file_round_trips_unknown_keys() {
        let v1 = r#"{"language":"ja","theme":"light","media_keys":false,"saved_volumes":{"AA:BB:CC:DD:EE:FF":64,"X":999},
                    "le_audio_experimental":true,"max_media_payload":1500,"window_x":10}"#;
        let s: Settings = serde_json::from_str(v1).unwrap();
        assert_eq!(s.language, "ja");
        assert!(!s.media_keys);
        assert!(s.minimize_to_tray);
        assert!(s.notify_connected);
        assert!(s.ask_device_report);
        assert_eq!(s.battery_low_percent, 20);
        assert_eq!(s.legacy_max_media_payload(), 1500);
        assert!(s.le_audio_experimental);
        assert!(!s.le_audio_low_latency);
        assert!(!s.other.contains_key("le_audio_experimental"));
        let out = serde_json::to_value(&s).unwrap();
        assert_eq!(out["window_x"], 10);
        // v1 wrote both LE Audio keys
        assert_eq!(out["le_audio_experimental"], true);
        assert_eq!(out["le_audio_low_latency"], false);
        // v1 wrote no schema; save() writes the current one (migrate.rs)
        assert_eq!(out["schema_version"], 1);
        assert!(out.get("max_media_payload").is_none());
    }

    #[test]
    fn auto_order_of_the_betas_is_loaded_and_left_alone() {
        // 2.0.2 betas: Auto's order for every device; each device has its
        // own now (the profile's codec_order, issue #86 round 8)
        let s: Settings = serde_json::from_str(r#"{"auto_codec":false,"auto_order":["aac","sbc"]}"#).unwrap();
        assert!(!s.auto_codec);
        assert_eq!(serde_json::to_value(&s).unwrap()["auto_order"], serde_json::json!(["aac", "sbc"]));
    }

    #[test]
    fn old_device_options_are_read_but_not_written() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert!(s.volume_sync && s.media_keys);
        // Schema 5's per-device overrides: read without error, never in force
        // nor written back (nor kept as an unknown key)
        let s: Settings = serde_json::from_str(
            r#"{"media_keys":true,"volume_sync":false,
                "device_options":{"AA:BB:CC:DD:EE:FF":{"media_keys":false}}}"#,
        )
        .unwrap();
        assert!(s.media_keys && !s.volume_sync);
        assert!(s.device_options.is_some() && s.other.is_empty());
        let out = serde_json::to_value(&s).unwrap();
        assert!(out.get("device_options").is_none());
        assert_eq!(out["volume_sync"], false);
    }

    #[test]
    fn lhdcv5_ignore_sink_max_loads_for_every_codec() {
        // 2.0.2-beta.17 saved it under LHDC V5's name
        let s: Settings = serde_json::from_str(r#"{"dev_overrides":{"lhdcv5_ignore_sink_max":true}}"#).unwrap();
        assert!(s.dev_overrides.ignore_sink_max);
        let out = serde_json::to_value(&s).unwrap();
        assert_eq!(out["dev_overrides"]["ignore_sink_max"], true);
        assert!(out["dev_overrides"].get("lhdcv5_ignore_sink_max").is_none());
    }

    #[test]
    fn the_removed_realtek_driver_setting_still_loads() {
        // Developer > Debug until issue #86 made the driver's firmware the
        // default: a saved file keeps loading, the key is dropped
        let s: Settings =
            serde_json::from_str(r#"{"dev_debug":{"realtek_driver_firmware":true,"le_keys_to_windows":true}}"#)
                .unwrap();
        assert!(s.dev_debug.le_keys_to_windows);
        let out = serde_json::to_value(&s).unwrap();
        assert!(out["dev_debug"].get("realtek_driver_firmware").is_none());
    }

    #[test]
    fn prereleases_by_default_in_a_prerelease_build() {
        assert!(is_prerelease("2.0.2-beta.5"));
        assert!(!is_prerelease("2.0.2"));
        let expected = env!("CARGO_PKG_VERSION").contains('-');
        assert_eq!(Settings::default().include_prereleases, expected);
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.include_prereleases, expected);
        // A saved choice stays
        let s: Settings = serde_json::from_str(r#"{"include_prereleases":false}"#).unwrap();
        assert!(!s.include_prereleases);
    }

    #[test]
    fn le_fast_realign_defaults_on_and_an_explicit_off_round_trips() {
        assert!(Settings::default().le_fast_realign);
        assert!(serde_json::from_str::<Settings>("{}").unwrap().le_fast_realign);

        let off = Settings { le_fast_realign: false, ..Settings::default() };
        let saved = serde_json::to_string(&off).unwrap();
        let loaded: Settings = serde_json::from_str(&saved).unwrap();
        assert!(!loaded.le_fast_realign);
    }

    #[test]
    fn le_relink_via_classic_defaults_on_and_an_explicit_off_round_trips() {
        assert!(Settings::default().le_relink_via_classic);
        assert!(serde_json::from_str::<Settings>("{}").unwrap().le_relink_via_classic);

        let off = Settings { le_relink_via_classic: false, ..Settings::default() };
        let saved = serde_json::to_string(&off).unwrap();
        let loaded: Settings = serde_json::from_str(&saved).unwrap();
        assert!(!loaded.le_relink_via_classic);

        // Developer mode only
        let on = |debug_mode, le_relink_via_classic| {
            Settings { debug_mode, le_relink_via_classic, ..Settings::default() }.relinks_via_classic()
        };
        assert!(on(true, true) && !on(true, false) && !on(false, true));
    }

    #[test]
    fn alphas_only_in_developer_mode() {
        use crate::update::Channel;
        let alpha = crate::update::is_alpha(env!("CARGO_PKG_VERSION"));
        assert_eq!(Settings::default().include_alphas, alpha);
        let mut s: Settings = serde_json::from_str(r#"{"include_prereleases":false,"include_alphas":true}"#).unwrap();
        assert_eq!(s.update_channel(), Channel::Stable);
        s.debug_mode = true;
        assert_eq!(s.update_channel(), Channel::Stable);
        s.include_prereleases = true;
        assert_eq!(s.update_channel(), Channel::Beta);
        s.include_alphas = false;
        assert_eq!(s.update_channel(), Channel::Beta);
        s.include_prereleases = false;
        assert_eq!(s.update_channel(), Channel::Stable);
    }

    #[test]
    fn setup_runs_by_itself_in_a_new_folder_only() {
        // No file yet: the first run
        assert!(!Settings::default().setup_done);
        // A file of an earlier version: a folder in use already
        let s: Settings = serde_json::from_str(r#"{"schema_version":8,"language":"en"}"#).unwrap();
        assert!(s.setup_done);
        let s = Settings { setup_done: true, ..Settings::default() };
        let back: Settings = serde_json::from_value(serde_json::to_value(&s).unwrap()).unwrap();
        assert!(back.setup_done);
        // Saved before the setup ended (its last step saves settings)
        let back: Settings = serde_json::from_value(serde_json::to_value(Settings::default()).unwrap()).unwrap();
        assert!(!back.setup_done);
    }

    #[test]
    fn cables_dialog_opens_by_itself_after_an_update_only() {
        // No file yet: the setup shows the cables
        assert!(Settings::default().cables_dialog_shown);
        let back: Settings = serde_json::from_value(serde_json::to_value(Settings::default()).unwrap()).unwrap();
        assert!(back.cables_dialog_shown);
        // A file of an earlier version: once
        let s: Settings = serde_json::from_str(r#"{"schema_version":8,"language":"en","setup_done":true}"#).unwrap();
        assert!(!s.cables_dialog_shown);
        let s = Settings { cables_dialog_shown: true, ..s };
        let back: Settings = serde_json::from_value(serde_json::to_value(&s).unwrap()).unwrap();
        assert!(back.cables_dialog_shown);
    }

    #[test]
    fn unlisted_options_warning_is_kept_once_accepted() {
        assert!(!Settings::default().unlisted_options_warned);
        let s: Settings = serde_json::from_str(r#"{"schema_version":8,"language":"en"}"#).unwrap();
        assert!(!s.unlisted_options_warned);
        let s = Settings { unlisted_options_warned: true, ..Settings::default() };
        let back: Settings = serde_json::from_value(serde_json::to_value(&s).unwrap()).unwrap();
        assert!(back.unlisted_options_warned);
    }

    #[test]
    fn unknown_theme_is_dark_as_in_v1() {
        let dir = std::env::temp_dir().join(format!("kikulink-theme-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (v1, v2) in [("white", "dark"), ("light", "light"), ("system", "system"), ("", "dark")] {
            std::fs::write(Settings::path(&dir), format!(r#"{{"theme":"{v1}"}}"#)).unwrap();
            assert_eq!(Settings::load(&dir).theme, v2, "{v1}");
        }
        // A file without one follows Windows, as a new install does
        std::fs::write(Settings::path(&dir), "{}").unwrap();
        assert_eq!(Settings::load(&dir).theme, "system");
        assert_eq!(Settings::default().theme, "system");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_at_the_same_time_all_succeed() {
        let dir = std::env::temp_dir().join(format!("kikulink-save-race-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let dir = dir.clone();
                std::thread::spawn(move || (0..20).all(|_| Settings::default().save(&dir).is_ok()))
            })
            .collect();
        assert!(threads.into_iter().all(|t| t.join().unwrap()));
        assert!(!Settings::path(&dir).with_extension("json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dropped_settings_do_not_carry_over() {
        let dir = std::env::temp_dir().join(format!("kikulink-experimental-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            Settings::path(&dir),
            r#"{"schema_version":7,"mute_output":true,"remember_volume":false,"debug_mode":true}"#,
        )
        .unwrap();
        // The old mute (on by default) does not carry over; neither does
        // turning the remembered volume off
        let s = Settings::load(&dir);
        assert!(!s.mute_output);
        assert!(s.other.is_empty());

        std::fs::write(Settings::path(&dir), r#"{"schema_version":5,"experimental_codecs":false}"#).unwrap();
        assert!(Settings::load(&dir).other.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn liquid_glass_settings_default_and_normalize() {
        let def = Settings::default();
        assert_eq!(def.ui_style, UI_STYLE_GLASS);
        assert_eq!(def.glass_backdrop, GLASS_BACKDROP_ACRYLIC);
        assert_eq!(def.glass_tone, GLASS_TONE_NEUTRAL);
        assert_eq!(def.glass_opacity, 100);

        let dir = std::env::temp_dir().join(format!("kikulink-glass-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(Settings::path(&dir), r#"{"ui_style":"classic","glass_backdrop":"mica","glass_tone":"cyan"}"#)
            .unwrap();
        let loaded = Settings::load(&dir);
        assert_eq!(loaded.ui_style, UI_STYLE_CLASSIC);
        assert_eq!(loaded.glass_backdrop, GLASS_BACKDROP_MICA);
        assert_eq!(loaded.glass_tone, GLASS_TONE_CYAN);

        // Unknown values safely fall back to Liquid Glass defaults
        std::fs::write(
            Settings::path(&dir),
            r#"{"ui_style":"unknown","glass_backdrop":"invalid","glass_tone":"amber"}"#,
        )
        .unwrap();
        let fallback = Settings::load(&dir);
        assert_eq!(fallback.ui_style, UI_STYLE_GLASS);
        assert_eq!(fallback.glass_backdrop, GLASS_BACKDROP_ACRYLIC);
        assert_eq!(fallback.glass_tone, GLASS_TONE_NEUTRAL);
        assert_eq!(fallback.glass_opacity, 100);

        // Out-of-range opacities clamp to what stays readable
        std::fs::write(Settings::path(&dir), r#"{"glass_opacity":0}"#).unwrap();
        assert_eq!(Settings::load(&dir).glass_opacity, GLASS_OPACITY_MIN);
        std::fs::write(Settings::path(&dir), r#"{"glass_opacity":200}"#).unwrap();
        assert_eq!(Settings::load(&dir).glass_opacity, 100);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_settings_default_and_clamp() {
        let def = Settings::default();
        assert_eq!(def.process_priority, ipc::ProcessPriority::Normal);
        assert_eq!(def.ui_priority, ipc::ProcessPriority::Normal);
        assert!(def.disable_power_throttling);
        assert!(def.background_eco_qos);
        assert!(!def.dynamic_streaming_boost);
        assert!(!def.battery_eco_mode);
        assert_eq!(def.ui_idle_exit_minutes, 3);

        let dir = std::env::temp_dir().join(format!("kikulink-proc-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            Settings::path(&dir),
            r#"{"process_priority":"high","ui_priority":"below_normal","disable_power_throttling":false,"background_eco_qos":false,"dynamic_streaming_boost":true,"battery_eco_mode":true,"ui_idle_exit_minutes":999}"#,
        )
        .unwrap();
        let loaded = Settings::load(&dir);
        assert_eq!(loaded.process_priority, ipc::ProcessPriority::High);
        assert_eq!(loaded.ui_priority, ipc::ProcessPriority::BelowNormal);
        assert!(!loaded.disable_power_throttling);
        assert!(!loaded.background_eco_qos);
        assert!(loaded.dynamic_streaming_boost);
        assert!(loaded.battery_eco_mode);
        assert_eq!(loaded.ui_idle_exit_minutes, 240);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_old_stream_restart_key_moves_into_the_shortcut_keys() {
        let dir = std::env::temp_dir().join(format!("kikulink-hotkeys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let resync = |s: &Settings| s.hotkeys.get(RESYNC_HOTKEY).cloned();
        // 3.1.4's file
        std::fs::write(Settings::path(&dir), r#"{"resync_hotkey":"ctrl+alt+r"}"#).unwrap();
        let mut s = Settings::load(&dir);
        assert_eq!(resync(&s).as_deref(), Some("ctrl+alt+r"));

        // Saved with more keys: the old key goes on for an older version
        s.hotkeys.insert("noise_cycle".into(), "win+alt+n".into());
        s.hotkeys.insert(RESYNC_HOTKEY.into(), "ctrl+alt+s".into());
        s.save(&dir).unwrap();
        let text = std::fs::read_to_string(Settings::path(&dir)).unwrap();
        assert!(text.contains(r#""resync_hotkey": "ctrl+alt+s""#), "{text}");
        let s = Settings::load(&dir);
        assert_eq!(resync(&s).as_deref(), Some("ctrl+alt+s"));
        assert_eq!(s.hotkeys.len(), 2);

        // An older version changed or removed it meanwhile: its change wins
        let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
        v["resync_hotkey"] = "ctrl+shift+f9".into();
        std::fs::write(Settings::path(&dir), v.to_string()).unwrap();
        assert_eq!(resync(&Settings::load(&dir)).as_deref(), Some("ctrl+shift+f9"));
        v["resync_hotkey"] = "".into();
        std::fs::write(Settings::path(&dir), v.to_string()).unwrap();
        let s = Settings::load(&dir);
        assert_eq!(resync(&s), None);
        assert_eq!(s.hotkeys.get("noise_cycle").map(String::as_str), Some("win+alt+n"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_old_single_hotkey_fields_move_into_the_shortcut_keys() {
        let dir = std::env::temp_dir().join(format!("kikulink-legacy-hotkeys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            Settings::path(&dir),
            r#"{"connect_hotkey":"ctrl+alt+c","low_latency_hotkey":"ctrl+alt+l","eq_cycle_hotkey":"ctrl+alt+e","mic_mute_hotkey":"ctrl+alt+m"}"#,
        )
        .unwrap();
        let s = Settings::load(&dir);
        assert_eq!(s.hotkeys.get("connect_toggle").map(String::as_str), Some("ctrl+alt+c"));
        assert_eq!(s.hotkeys.get("low_latency").map(String::as_str), Some("ctrl+alt+l"));
        assert_eq!(s.hotkeys.get("eq_cycle").map(String::as_str), Some("ctrl+alt+e"));
        assert_eq!(s.hotkeys.get("mic_mute").map(String::as_str), Some("ctrl+alt+m"));

        // Saved back for a version with only the single keys
        s.save(&dir).unwrap();
        let text = std::fs::read_to_string(Settings::path(&dir)).unwrap();
        assert!(text.contains(r#""connect_hotkey": "ctrl+alt+c""#), "{text}");
        assert!(text.contains(r#""eq_cycle_hotkey": "ctrl+alt+e""#), "{text}");
        let s = Settings::load(&dir);
        assert_eq!(s.hotkeys.len(), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lm_studio_api_key_is_dpapi_encrypted_on_disk_and_round_trips() {
        let dir = std::env::temp_dir().join(format!("kikulink-apikey-dpapi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let s = Settings { lm_studio_api_key: "sk-local-secret-value".into(), ..Settings::default() };
        s.save(&dir).unwrap();
        let raw = std::fs::read_to_string(Settings::path(&dir)).unwrap();
        assert!(!raw.contains("sk-local-secret-value"), "plaintext key leaked to settings.json: {raw}");
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert!(v["lm_studio_api_key"].as_str().is_some_and(|k| k.starts_with(DPAPI_KEY_PREFIX)), "{raw}");
        let loaded = Settings::load(&dir);
        assert_eq!(loaded.lm_studio_api_key, "sk-local-secret-value");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_plaintext_api_key_migrates_to_dpapi_on_load() {
        let dir = std::env::temp_dir().join(format!("kikulink-apikey-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(Settings::path(&dir), r#"{"lm_studio_api_key":"sk-legacy-plain"}"#).unwrap();
        let loaded = Settings::load(&dir);
        assert_eq!(loaded.lm_studio_api_key, "sk-legacy-plain");
        let rewritten = std::fs::read_to_string(Settings::path(&dir)).unwrap();
        assert!(!rewritten.contains("sk-legacy-plain"), "{rewritten}");
        let v: serde_json::Value = serde_json::from_str(&rewritten).unwrap();
        assert!(v["lm_studio_api_key"].as_str().is_some_and(|k| k.starts_with(DPAPI_KEY_PREFIX)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupted_dpapi_api_key_clears_safely() {
        let dir = std::env::temp_dir().join(format!("kikulink-apikey-corrupt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(Settings::path(&dir), r#"{"lm_studio_api_key":"dpapi:deadbeef"}"#).unwrap();
        let loaded = Settings::load(&dir);
        assert_eq!(loaded.lm_studio_api_key, "");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
