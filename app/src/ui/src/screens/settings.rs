//! Settings: the general ones only, one topic per tab: General (language,
//! theme, startup, notifications), Keyboard shortcuts, Updates, Advanced
//! (developer mode, the settings folder, backup). (A device's buttons and
//! remembered volume are on Audio Devices; LE Audio and its GMAP low latency
//! are chosen per profile.)

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Disableable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, AsyncApp, AsyncWindowContext, Context, Entity, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, PathPromptOptions, Render, SharedString,
    Styled as _, Subscription, Task, WeakEntity, Window, div, px,
};
use ipc::{
    AudioApp, BackupInfo, HotkeyAction, Method, Msg, SIGNAL_ALERT_THRESHOLDS, Settings as CoreSettings,
    SettingsApplied, Snapshot, UpdateState,
};
use ui_model::i18n::{LANGUAGES, t, tm};
use ui_model::links::LINKS;
use ui_model::t;

use crate::app::{self, NoticeKind};
use crate::core::Core;
use crate::host::{
    self, HostState, LLAMA_CPP_BASE_URL, LM_STUDIO_DEFAULT_URL, OLLAMA_BASE_URL, UninstallOutcome, UninstallPlan,
    UpdatePhase, UpdateUnavailable,
};
use crate::offers::Offers;
use crate::screens::shortcut_keys;
use crate::theme::{self, ActivePalette as _, GlassBackdrop, GlassTone, UiStyle};
use crate::ui::ai;
use crate::ui::dialog::{self, Question};
use crate::ui::{self, BannerKind, ButtonKind, Choice, IconName, icon};
use std::path::{Path, PathBuf};

/// The opacity slider's range, percent: below the minimum the glass is
/// hard to read
const OPACITY_MIN: f32 = 40.;
const OPACITY_MAX: f32 = 100.;
const OPACITY_STEP: f32 = 5.;

/// The values the KikuLink Island can show, and their labels (the
/// per-value switches under the detail presets)
const ISLAND_METRICS: [(&str, &str); 6] = [
    ("bitrate", "ui.settings.island_bitrate"),
    ("graph", "ui.settings.island_graph"),
    ("codec", "ui.settings.island_codec"),
    ("battery", "ui.settings.island_battery"),
    ("latency", "ui.settings.island_latency"),
    ("loss", "ui.settings.island_loss"),
];

/// Every button the island's menu can hold, and their labels (the menu
/// shows the chosen ones)
const ISLAND_MENU_BUTTONS: [(&str, &str); 21] = [
    ("main", "island.menu_main"),
    ("diagnostics", "island.menu_diagnostics"),
    ("settings", "island.menu_settings"),
    ("codecs", "island.menu_codecs"),
    ("devices", "island.menu_devices"),
    ("processes", "island.menu_processes"),
    ("flyout", "island.menu_flyout"),
    ("eq_next", "island.menu_eq_cycle"),
    ("noise_cycle", "island.menu_noise_cycle"),
    ("low_latency", "island.menu_low_latency"),
    ("mic_toggle", "island.menu_mute_mic"),
    ("disconnect", "island.menu_disconnect"),
    ("reconnect", "island.menu_reconnect"),
    ("resync", "island.menu_resync"),
    ("output_next", "island.menu_output_next"),
    ("volume_mixer", "island.menu_volume_mixer"),
    ("peek_toggle", "island.menu_peek_toggle"),
    ("click_through", "island.menu_click_through"),
    ("island_top", "island.menu_top_center"),
    ("restart_island", "island.menu_restart_island"),
    ("off", "island.menu_off"),
];

/// The island's detail presets: the `island_metrics` list each one writes
const ISLAND_PRESETS: [(&str, &[&str]); 3] = [
    ("minimal", &["bitrate"]),
    ("standard", &["bitrate", "graph", "codec"]),
    ("rich", &["bitrate", "graph", "codec", "battery", "latency", "loss"]),
];

/// The preset a stored metrics list is closest to (a list from the older
/// per-value switches lands on standard, or rich once it shows the battery)
fn island_preset(metrics: &[String]) -> &'static str {
    let has = |key: &str| metrics.iter().any(|m| m == key);
    if has("battery") || has("latency") || has("loss") {
        "rich"
    } else if has("graph") || has("codec") {
        "standard"
    } else {
        "minimal"
    }
}

/// The theme, here and on the setup's last step
pub fn theme_choice(settings: &CoreSettings, cx: &App) -> gpui_kit::Div {
    let choices = vec![
        Choice::new("system".to_owned(), t("settings.theme_follow")),
        Choice::new("light".to_owned(), t("settings.theme_light")),
        Choice::new("dark".to_owned(), t("settings.theme_dark")),
    ];
    ui::setting_row(cx).child(div().min_w_0().child(t("settings.theme"))).child(ui::segmented(
        "theme",
        &settings.theme,
        choices,
        |v: &String, _, cx| {
            let v = v.clone();
            app::save_settings(move |s| s.theme = v, cx);
        },
    ))
}

/// Visual surface style: Liquid Glass (v0.3.0 default) vs Classic Windows 11
fn ui_style_choice(settings: &CoreSettings, cx: &App) -> gpui_kit::Div {
    let current = match UiStyle::parse(&settings.ui_style) {
        UiStyle::Classic => "classic",
        UiStyle::Glass => "glass",
    }
    .to_owned();
    let choices = vec![
        Choice::new("glass".to_owned(), t("ui.settings.style_glass")),
        Choice::new("classic".to_owned(), t("ui.settings.style_classic")),
    ];
    ui::setting_row(cx).child(div().child(t("ui.settings.ui_style"))).child(ui::segmented(
        "ui-style",
        &current,
        choices,
        |v: &String, _, cx| {
            let v = v.clone();
            app::save_settings(move |s| s.ui_style = v, cx);
        },
    ))
}

/// Window backdrop material in Liquid Glass mode: Acrylic vs Mica
fn glass_backdrop_choice(settings: &CoreSettings, cx: &App) -> gpui_kit::Div {
    let backdrop = GlassBackdrop::parse(&settings.glass_backdrop);
    let current = match backdrop {
        GlassBackdrop::Acrylic => "acrylic",
        GlassBackdrop::Mica => "mica",
    }
    .to_owned();
    let choices = vec![
        Choice::new("acrylic".to_owned(), t("ui.settings.backdrop_acrylic")),
        Choice::new("mica".to_owned(), t("ui.settings.backdrop_mica")),
    ];
    let available = crate::windows::glass_backdrop_available(backdrop);
    let hint =
        if available { t("ui.settings.glass_backdrop_hint") } else { t("ui.settings.glass_backdrop_unavailable") };
    // The hint always under the label (stacked, as Config folder below):
    // inline beside it flipped between one and two lines as the window
    // narrowed, and the row visibly jumped at the wrap threshold
    ui::setting_row(cx)
        .child(
            div().flex().flex_col().flex_1().min_w_0().child(t("ui.settings.glass_backdrop")).child(ui::hint(hint, cx)),
        )
        .child(ui::segmented("glass-backdrop", &current, choices, |v: &String, _, cx| {
            let v = v.clone();
            app::save_settings(move |s| s.glass_backdrop = v, cx);
        }))
}

/// Glass colour tint preset in Liquid Glass mode: Neutral / Deep Ocean / Neon Cyan
fn glass_tone_choice(settings: &CoreSettings, cx: &App) -> gpui_kit::Div {
    let current = match GlassTone::parse(&settings.glass_tone) {
        GlassTone::Neutral => "neutral",
        GlassTone::Ocean => "ocean",
        GlassTone::Cyan => "cyan",
    }
    .to_owned();
    let choices = vec![
        Choice::new("neutral".to_owned(), t("ui.settings.tone_neutral")),
        Choice::new("ocean".to_owned(), t("ui.settings.tone_ocean")),
        Choice::new("cyan".to_owned(), t("ui.settings.tone_cyan")),
    ];
    ui::setting_row(cx).child(div().child(t("ui.settings.glass_tone"))).child(ui::segmented(
        "glass-tone",
        &current,
        choices,
        |v: &String, _, cx| {
            let v = v.clone();
            app::save_settings(move |s| s.glass_tone = v, cx);
        },
    ))
}

/// The order of the saved devices on Home, in the side list and in Audio
/// Devices
fn device_order_choice(settings: &CoreSettings, cx: &App) -> gpui_kit::Div {
    let choices = vec![
        Choice::new("name".to_owned(), t("settings.device_order_name")),
        Choice::new("added".to_owned(), t("settings.device_order_added")),
    ];
    let value = if settings.device_order == "added" { "added" } else { "name" }.to_owned();
    ui::setting_row(cx).child(div().min_w_0().child(t("settings.device_order"))).child(ui::segmented(
        "device-order",
        &value,
        choices,
        |v: &String, _, cx| {
            let v = v.clone();
            app::save_settings(move |s| s.device_order = v, cx);
        },
    ))
}

/// When the low battery notice comes, here and on the setup's last step
pub fn battery_low_choice(settings: &CoreSettings, cx: &App) -> impl IntoElement + use<> {
    let mut choices: Vec<Choice<u8>> =
        [20u8, 10, 5].into_iter().map(|p| Choice::new(p, t!("ui.settings.battery_low_below", p))).collect();
    choices.push(Choice::new(0, t("ui.settings.battery_low_never")));
    ui::field(
        t("ui.settings.battery_low"),
        Some(t("ui.settings.battery_low_hint").into()),
        None,
        ui::select_labelled(
            "battery-low",
            t("ui.settings.battery_low"),
            &settings.battery_low_percent,
            choices,
            false,
            |v: &u8, _, cx| {
                let v = *v;
                app::save_settings(move |s| s.battery_low_percent = v, cx);
            },
        ),
        cx,
    )
}

/// The almost-empty battery notice: repeats while the level stays below
pub fn battery_critical_choice(settings: &CoreSettings, cx: &App) -> impl IntoElement + use<> {
    let mut choices: Vec<Choice<u8>> =
        [10u8, 5].into_iter().map(|p| Choice::new(p, t!("ui.settings.battery_critical_below", p))).collect();
    choices.push(Choice::new(0, t("ui.settings.battery_low_never")));
    ui::field(
        t("ui.settings.battery_critical"),
        Some(t("ui.settings.battery_critical_hint").into()),
        None,
        ui::select_labelled(
            "battery-critical",
            t("ui.settings.battery_critical"),
            &settings.battery_critical_percent,
            choices,
            false,
            |v: &u8, _, cx| {
                let v = *v;
                app::save_settings(move |s| s.battery_critical_percent = v, cx);
            },
        ),
        cx,
    )
}

fn eq_preset_label(preset: u32) -> String {
    match preset {
        1 => t("ui.diag.eq_preset_1"),
        2 => t("ui.diag.eq_preset_2"),
        3 => t("ui.diag.eq_preset_3"),
        4 => t("ui.diag.eq_preset_4"),
        5 => t("ui.diag.eq_preset_5"),
        _ => t("ui.diag.eq_preset_0"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordTarget {
    Hotkey(HotkeyAction),
    Island,
}

/// A tab of Settings
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    /// Appearance, startup, notifications
    General,
    Shortcuts,
    Updates,
    /// Developer mode, the settings folder, backup, reset, the setup
    Advanced,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::General, Tab::Shortcuts, Tab::Updates, Tab::Advanced];

    fn name(self) -> String {
        match self {
            Tab::General => t("ui.settings.general"),
            Tab::Shortcuts => t("ui.settings.shortcuts"),
            Tab::Updates => t("ui.settings.updates"),
            Tab::Advanced => t("ui.settings.advanced"),
        }
    }

    fn icon(self) -> IconName {
        match self {
            Tab::General => IconName::Settings,
            Tab::Shortcuts => IconName::Keyboard,
            Tab::Updates => IconName::ArrowSync,
            Tab::Advanced => IconName::Wrench,
        }
    }

    /// The system has something for it
    fn offered(self, offers: &Offers) -> bool {
        match self {
            Tab::Shortcuts => offers.shortcut_keys,
            Tab::Updates => offers.update_check,
            Tab::General | Tab::Advanced => true,
        }
    }
}

/// One quoted value after `key` in a Steam config text (libraryfolders.vdf,
/// an appmanifest): the token after `"key"` on its line
fn vdf_value(text: &str, key: &str) -> Option<String> {
    vdf_values(text, key).into_iter().next()
}

/// Every quoted value after `key` in a Steam config text, in order
fn vdf_values(text: &str, key: &str) -> Vec<String> {
    let quoted = |s: &str| -> Option<String> {
        let start = s.find('"')? + 1;
        let end = s[start..].find('"')? + start;
        Some(s[start..end].to_owned())
    };
    let mut out = Vec::new();
    for line in text.lines() {
        // "key" "value": the key is the first quoted token, the value next
        let tokens: Vec<&str> = line.split('"').filter(|p| !p.trim().is_empty()).collect();
        if tokens.len() >= 2 && tokens[0] == key {
            // VDF escapes backslashes in paths ("D:\\Steam"): unescape them
            out.push(tokens[1].replace("\\\\", "\\"));
        } else if let Some(v) = line.trim().strip_prefix(&format!("\"{key}\"")).and_then(quoted) {
            out.push(v.replace("\\\\", "\\"));
        }
    }
    out
}

/// A name reduced for matching: lowercase, letters and digits only
fn norm_name(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// How well an executable's stem names the game: an exact name join
/// ("Goose Goose Duck.exe") or an acronym of it (THBT = Too Hot To Be
/// True, wwm = Where Winds Meet) is the game's own binary — the launcher
/// and helpers around it share at most a word
fn exe_name_score(stem: &str, game: &str, installdir: &str) -> i32 {
    let stem = norm_name(stem);
    if stem.is_empty() {
        return 0;
    }
    let names = [norm_name(game), norm_name(installdir)];
    if names.iter().any(|n| !n.is_empty() && *n == stem) {
        return 100;
    }
    // Acronyms, with and without filler words (season, edition, the...)
    let acronym = |text: &str, skip_fillers: bool| -> String {
        text.split_whitespace()
            .map(norm_name)
            .filter(|w| {
                !w.is_empty()
                    && !(skip_fillers
                        && ["season", "edition", "the", "game", "complete", "deluxe"].contains(&w.as_str()))
            })
            .filter_map(|w| w.chars().next())
            .collect()
    };
    for name in [game, installdir] {
        for skip in [false, true] {
            let ac = acronym(name, skip);
            if ac.len() >= 2 && ac == stem {
                return 80;
            }
        }
    }
    // The stem is the game's first word(s) ("GeoGuessr" for GeoGuessr Steam
    // Edition) — a distinctive start, not a stray letter or two
    if names.iter().any(|n| n.len() > stem.len() && n.starts_with(&stem) && stem.len() >= 4) {
        return 60;
    }
    // A distinctive word of the name inside the stem
    let words: Vec<String> = game.split_whitespace().map(norm_name).filter(|w| w.len() >= 4).collect();
    if words.iter().any(|w| stem.contains(w.as_str())) {
        return 30;
    }
    0
}

/// The game executable among a game's executables (path relative to the
/// game folder, size in bytes), judged for `game` in `installdir`:
/// helpers (crash handlers, redistributables, uninstallers, setup stubs)
/// never win; between the rest the game's own binary is found by name
/// (exe_name_score), then by living in a binaries folder, then by size —
/// depth costs a little per level so a root launcher does not beat the
/// game in Binaries\Win64 on depth alone. Measured against real Steam
/// installs: PUBG's TslGame.exe two folders deep, Goose Goose Duck's
/// launcher stubbing its namesake, Unity crash handlers outweighing the
/// tiny player exe beside them.
fn pick_game_exe(candidates: &[(String, u64)], game: &str, installdir: &str) -> Option<String> {
    const SKIP: [&str; 11] = [
        "crashpad",
        "crashhandler",
        "crashreport",
        "crashreporter",
        "unins",
        "redist",
        "vcredist",
        "dxsetup",
        "dotnet",
        "steamerror",
        "ue4prereq",
    ];
    candidates
        .iter()
        .filter_map(|(rel, size)| {
            let file = rel.rsplit(['\\', '/']).next()?;
            let lower = file.to_ascii_lowercase();
            if SKIP.iter().any(|skip| lower.contains(skip)) {
                return None;
            }
            let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
            let mut score = exe_name_score(stem, game, installdir);
            if lower.contains("launcher") || lower.starts_with("exec") {
                score -= 30;
            }
            if lower.contains("setup") {
                score -= 40;
            }
            if lower.contains("updater") || lower.contains("update") {
                score -= 20;
            }
            if lower.contains("crash") {
                score -= 50;
            }
            if lower.contains("subprocess") || lower.contains("cef") {
                score -= 30;
            }
            // Depth under the game folder, and the binaries folders games
            // keep their real executable in (Binaries\Win64 and friends)
            let depth = rel.matches(['\\', '/']).count() as i32;
            score -= depth * 2;
            let rel_lower = rel.to_ascii_lowercase();
            if rel_lower.contains("win64") || rel_lower.contains("binaries") {
                score += 15;
            }
            score += ((*size as f64 / 1_048_576.0) * 0.15).min(30.0) as i32;
            Some((score, *size, file.to_owned()))
        })
        .max_by_key(|(score, size, _)| (*score, *size))
        .map(|(_, _, file)| file)
}

/// The game's executables up to three folders deep (the real binary sits
/// in Binaries\Win64 for Unreal games, at the root for Unity ones):
/// (path relative to the game folder, size), bounded so a huge install
/// tree cannot make detection crawl
fn collect_exes(root: &Path, dir: &Path, depth: u32, out: &mut Vec<(String, u64)>) {
    if depth > 3 || out.len() > 2000 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_exes(root, &path, depth + 1, out);
        } else if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")) {
            let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned();
            out.push((rel, entry.metadata().map(|m| m.len()).unwrap_or(0)));
        }
    }
}

/// The Steam games installed on this machine: (executable file name, game
/// name) per library manifest, the executable judged by pick_game_exe
/// over everything up to three folders deep. Runs on a background thread
fn steam_games() -> Vec<(String, String)> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(p) = win_sys::service_files::hkcu_string(r"Software\Valve\Steam", "SteamPath") {
        roots.push(PathBuf::from(p));
    }
    for p in [r"C:\Program Files (x86)\Steam", r"C:\Program Files\Steam"] {
        let pb = PathBuf::from(p);
        if !roots.contains(&pb) {
            roots.push(pb);
        }
    }
    let mut libraries: Vec<PathBuf> = Vec::new();
    for root in &roots {
        libraries.push(root.join("steamapps"));
        if let Ok(vdf) = std::fs::read_to_string(root.join("steamapps/libraryfolders.vdf")) {
            for lib in vdf_values(&vdf, "path") {
                let p = PathBuf::from(lib).join("steamapps");
                if !libraries.contains(&p) {
                    libraries.push(p);
                }
            }
        }
    }
    let mut out = Vec::new();
    for lib in &libraries {
        let Ok(entries) = std::fs::read_dir(lib) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("appmanifest_") && name.ends_with(".acf")) {
                continue;
            }
            let Ok(acf) = std::fs::read_to_string(entry.path()) else { continue };
            let (Some(game), Some(dir_name)) = (vdf_value(&acf, "name"), vdf_value(&acf, "installdir")) else {
                continue;
            };
            let dir = if Path::new(&dir_name).is_absolute() {
                PathBuf::from(&dir_name)
            } else {
                lib.join("common").join(&dir_name)
            };
            let mut candidates = Vec::new();
            collect_exes(&dir, &dir, 0, &mut candidates);
            if let Some(exe) = pick_game_exe(&candidates, &game, &dir_name) {
                out.push((exe, game));
            }
        }
    }
    out
}

/// One Epic manifest (.item JSON): the display name and the launch
/// executable's file name (the path's last component, as rules match on
/// the foreground process's file name)
fn epic_manifest(text: &str) -> Option<(String, String)> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let name = value.get("DisplayName")?.as_str()?.to_owned();
    let exe = value.get("LaunchExecutable")?.as_str()?;
    let exe = exe.rsplit(['\\', '/']).next()?.to_owned();
    (!exe.is_empty()).then_some((exe, name))
}

/// The Epic games installed on this machine from its launcher manifests
/// (their LaunchExecutable is authoritative, unlike Steam's): (executable
/// file name, game name). Runs on a background thread (file IO)
fn epic_games() -> Vec<(String, String)> {
    let dir = PathBuf::from(r"C:\ProgramData\Epic\EpicGamesLauncher\Data\Manifests");
    let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        if !entry.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("item")) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(entry.path()) else { continue };
        if let Some(pair) = epic_manifest(&text) {
            out.push(pair);
        }
    }
    out
}

/// Detected rule apps merged: running audio apps first, then Steam games,
/// one entry per executable (case-insensitive), sorted by display name
fn merge_detected(apps: Vec<AudioApp>, games: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let add = |exe: &str, name: &str, out: &mut Vec<(String, String)>| {
        if !exe.is_empty() && !out.iter().any(|(e, _)| e.eq_ignore_ascii_case(exe)) {
            out.push((exe.to_owned(), name.to_owned()));
        }
    };
    for app in &apps {
        add(&app.exe, if app.name.is_empty() { &app.exe } else { &app.name }, &mut out);
    }
    for (exe, name) in &games {
        add(exe, name, &mut out);
    }
    out.sort_by_key(|a| a.1.to_lowercase());
    out
}

/// Where the flyout opens from
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlyoutFrom {
    None,
    Tray,
    Quick,
}

pub struct Settings {
    core: Entity<Core>,
    host: Entity<HostState>,
    lm_url: Entity<InputState>,
    lm_url_synced: Option<String>,
    lm_api_key: Entity<InputState>,
    lm_api_key_synced: Option<String>,
    lm_models: Vec<String>,
    lm_testing: bool,
    lm_status: Option<Result<usize, String>>,
    uninstall_loading: bool,
    rule_exe: Entity<InputState>,
    rule_eq: u32,
    rule_ll: bool,
    /// Apps/games detected for a rule (exe, display name): the running
    /// audio apps plus the Steam games found on this machine, loaded when
    /// the screen opens and refreshed by the Detect button
    rule_detected: Vec<(String, String)>,
    rule_detecting: bool,
    /// Window opacity in Liquid Glass mode: the slider, and the value under
    /// the pointer (saved on release: one request, not one a tick)
    opacity: Entity<SliderState>,
    opacity_held: Option<u8>,
    opacity_pending: Option<u8>,
    _subs: Vec<Subscription>,
    tab: Tab,
    /// Shortcut keys or island summon key waiting for a key press
    recording: Option<RecordTarget>,
    /// Takes the key press while a row records
    key_focus: FocusHandle,
    /// Shortcut keys: while it has words, only the rows that match show
    key_search: Entity<InputState>,
}

impl Settings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Settings {
        let core = app::core(cx);
        let host = host::state(cx);
        host::refresh_offers(cx);
        let mut subs = vec![
            cx.observe(&core, |this: &mut Self, core, cx| {
                // The saved opacity lands: stop holding the released one
                if let Some(pending) = this.opacity_pending
                    && core.read(cx).snap().is_some_and(|s| s.settings.glass_opacity == pending)
                {
                    this.opacity_pending = None;
                }
                cx.notify();
            }),
            cx.observe(&host, |_, _, cx| cx.notify()),
        ];
        let lm_url = cx.new(|cx| InputState::new(window, cx).placeholder(LM_STUDIO_DEFAULT_URL));
        let lm_api_key = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("sk-... / bearer token");
            state.set_masked(true, window, cx);
            state
        });
        let rule_exe = cx.new(|cx| InputState::new(window, cx));
        let opacity_value = core.read(cx).snap().map(|s| s.settings.glass_opacity).unwrap_or(100);
        let opacity = cx.new(|_| {
            SliderState::new()
                .min(OPACITY_MIN)
                .max(OPACITY_MAX)
                .step(OPACITY_STEP)
                .default_value(f32::from(opacity_value.clamp(OPACITY_MIN as u8, OPACITY_MAX as u8)))
        });
        subs.push(cx.subscribe(&opacity, |this: &mut Self, _, ev: &SliderEvent, cx| match ev {
            SliderEvent::Change(v) => {
                this.opacity_held = Some(v.end().round().clamp(OPACITY_MIN, OPACITY_MAX) as u8);
                cx.notify();
            }
            SliderEvent::Release(_) => this.save_opacity(cx),
        }));
        subs.push(cx.subscribe_in(&lm_url, window, |this: &mut Self, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.save_lm_url(cx);
            }
        }));
        subs.push(cx.subscribe_in(&lm_api_key, window, |this: &mut Self, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.save_lm_api_key(cx);
            }
        }));
        // The update notice opens the Updates tab, also while Settings shows
        cx.observe(&app::state(cx), |this: &mut Settings, _, cx| this.open_asked_updates(cx)).detach();
        let key_focus = cx.focus_handle();
        // A click elsewhere ends the recording
        cx.on_blur(&key_focus, window, |this: &mut Settings, _, cx| {
            if this.recording.take().is_some() {
                cx.notify();
            }
        })
        .detach();
        // Esc empties it: every row shows again
        let key_search =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("ui.settings.key_search")).clean_on_escape());
        cx.subscribe(&key_search, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let mut settings = Settings {
            core,
            host,
            lm_url,
            lm_url_synced: None,
            lm_api_key,
            lm_api_key_synced: None,
            lm_models: Vec::new(),
            lm_testing: false,
            lm_status: None,
            uninstall_loading: false,
            rule_exe,
            rule_eq: 1,
            rule_ll: true,
            rule_detected: Vec::new(),
            rule_detecting: false,
            opacity,
            opacity_held: None,
            opacity_pending: None,
            _subs: subs,
            tab: Tab::General,
            recording: None,
            key_focus,
            key_search,
        };
        // Asked for before this screen was made
        let me = cx.weak_entity();
        window.defer(cx, move |_, cx| {
            let _ = me.update(cx, |this, cx| this.open_asked_updates(cx));
        });
        // For looking at one screen: open another tab first
        if let Some(name) = crate::demo::settings_tab() {
            settings.tab = match name.as_str() {
                "shortcuts" => Tab::Shortcuts,
                "updates" => Tab::Updates,
                "advanced" => Tab::Advanced,
                _ => Tab::General,
            };
        }
        // The app-rule picker starts filled: what is playing audio (games
        // included) and the Steam games installed on this machine
        settings.detect_rule_apps(cx);
        settings
    }

    fn open_asked_updates(&mut self, cx: &mut Context<Self>) {
        if app::state(cx).update(cx, |s, _| s.take_settings_updates()) && Tab::Updates.offered(&host::offers(cx)) {
            self.select_tab(Tab::Updates, cx);
        }
    }

    fn select_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        // A row that waits for a key stops waiting on another tab
        self.recording = None;
        cx.notify();
    }

    /// A key pressed while a shortcut row records: Esc ends the recording, a
    /// shortcut is saved, any other key is ignored
    fn on_record_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.recording else { return };
        cx.stop_propagation();
        let k = &e.keystroke;
        let m = &k.modifiers;
        if k.key == "escape" && !(m.control || m.alt || m.shift || m.platform) {
            self.recording = None;
            cx.notify();
            return;
        }
        let Some(spec) = shortcut_keys::spec_of(k) else { return };
        self.recording = None;
        cx.notify();
        app::save_settings(
            move |s| match target {
                RecordTarget::Hotkey(action) => {
                    s.hotkeys.insert(action.as_str().to_owned(), spec);
                }
                RecordTarget::Island => {
                    s.island_hotkey = spec;
                }
            },
            cx,
        );
    }

    fn island_hotkey_row(&self, s: &CoreSettings, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let saved = Some(s.island_hotkey.as_str()).filter(|k| !k.trim().is_empty());
        let recording = self.recording == Some(RecordTarget::Island);
        let (label, kind) = match saved {
            _ if recording => (t("ui.settings.key_recording"), ButtonKind::Strong),
            Some(k) => (shortcut_keys::key_label(k), ButtonKind::Default),
            None => (t("ui.settings.key_set"), ButtonKind::Default),
        };
        let record = ui::button("island-summon-key", label, kind).on_click(cx.listener(move |this, _, window, cx| {
            this.recording =
                if this.recording == Some(RecordTarget::Island) { None } else { Some(RecordTarget::Island) };
            this.key_focus.focus(window, cx);
            cx.notify();
        }));
        let clear = saved.filter(|_| !recording).map(|_| {
            ui::icon_button("island-summon-key-clear", IconName::Dismiss, t("ui.settings.key_clear")).on_click(
                |_, _, cx| {
                    app::save_settings(|s| s.island_hotkey.clear(), cx);
                },
            )
        });
        let hint = if recording { t("ui.settings.key_recording_hint") } else { t("ui.settings.island_hotkey_hint") };
        let error = if recording || saved.is_none() {
            None
        } else {
            shortcut_keys::island_conflict_action(&s.hotkeys, &s.island_hotkey)
                .map(|a| SharedString::from(t!("ui.settings.key_in_use_here", shortcut_keys::action_label(a))))
        };
        ui::field(
            t("ui.settings.island_hotkey"),
            Some(hint.into()),
            error,
            ui::inline().flex_nowrap().child(record).map(|d| match clear {
                Some(c) => d.child(c),
                None => d.child(div().flex_none().w(px(30.))),
            }),
            cx,
        )
    }

    /// One shortcut row: the key (a click records another), the button
    /// that removes it, what keeps it from working
    fn shortcut_row(
        &self,
        action: HotkeyAction,
        s: &CoreSettings,
        failed: &[String],
        desktop: Option<&BTreeMap<String, String>>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let name = action.as_str();
        let saved = s.hotkeys.get(name).filter(|k| !k.is_empty());
        let recording = self.recording == Some(RecordTarget::Hotkey(action));
        let (label, kind) = match saved {
            _ if recording => (t("ui.settings.key_recording"), ButtonKind::Strong),
            Some(k) => (shortcut_keys::key_in_force(action, k, desktop), ButtonKind::Default),
            None => (t("ui.settings.key_set"), ButtonKind::Default),
        };
        let record = ui::button(SharedString::from(format!("key-{name}")), label, kind).on_click(cx.listener(
            move |this, _, window, cx| {
                let target = RecordTarget::Hotkey(action);
                this.recording = if this.recording == Some(target) { None } else { Some(target) };
                this.key_focus.focus(window, cx);
                cx.notify();
            },
        ));
        let clear = saved.filter(|_| !recording).map(|_| {
            ui::icon_button(
                SharedString::from(format!("key-clear-{name}")),
                IconName::Dismiss,
                t("ui.settings.key_clear"),
            )
            .on_click(move |_, _, cx| {
                app::save_settings(
                    move |s| {
                        s.hotkeys.remove(name);
                    },
                    cx,
                );
            })
        });
        let hint = if recording {
            Some(shortcut_keys::recording_hint())
        } else if action == HotkeyAction::Resync {
            Some(t("ui.settings.resync_key_hint"))
        } else {
            None
        };
        let error = if recording || saved.is_none() {
            None
        } else if let Some(first) = shortcut_keys::earlier_with_same_key(&s.hotkeys, action) {
            Some(t!("ui.settings.key_in_use_here", shortcut_keys::action_label(first)))
        } else if shortcut_keys::conflicts_with_island(&s.hotkeys, action, &s.island_hotkey, s.island_enabled) {
            Some(t!("ui.settings.key_in_use_here", t("ui.settings.island_hotkey")))
        } else {
            failed.iter().any(|f| f == name).then(shortcut_keys::failed_reason)
        };
        ui::field(
            shortcut_keys::action_label(action),
            hint.map(SharedString::from),
            error.map(SharedString::from),
            // A row without the remove button keeps its room: the keys line up
            ui::inline().flex_nowrap().child(record).map(|d| match clear {
                Some(c) => d.child(c),
                None => d.child(div().flex_none().w(px(30.))),
            }),
            cx,
        )
    }

    fn save_lm_url(&mut self, cx: &mut Context<Self>) {
        let trimmed = self.lm_url.read(cx).value().trim().to_owned();
        let saved = self.core.read(cx).snap().map(|s| s.settings.lm_studio_url.clone()).unwrap_or_default();
        self.lm_url_synced = Some(trimmed.clone());
        if trimmed != saved {
            app::save_settings(move |s| s.lm_studio_url = trimmed, cx);
        }
    }

    fn save_lm_api_key(&mut self, cx: &mut Context<Self>) {
        let trimmed = self.lm_api_key.read(cx).value().trim().to_owned();
        let saved = self.core.read(cx).snap().map(|s| s.settings.lm_studio_api_key.clone()).unwrap_or_default();
        self.lm_api_key_synced = Some(trimmed.clone());
        if trimmed != saved {
            app::save_settings(move |s| s.lm_studio_api_key = trimmed, cx);
        }
    }

    fn set_lm_preset(&mut self, url: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let next = url.to_owned();
        self.lm_url.update(cx, |state, cx| state.set_value(next.clone(), window, cx));
        self.lm_url_synced = Some(next.clone());
        self.lm_models.clear();
        self.lm_status = None;
        app::save_settings(move |s| s.lm_studio_url = next, cx);
        cx.notify();
    }

    fn test_lm_studio(&mut self, cx: &mut Context<Self>) {
        self.save_lm_url(cx);
        self.save_lm_api_key(cx);
        let url = self.lm_url.read(cx).value().trim().to_owned();
        let api_key = self.lm_api_key.read(cx).value().trim().to_owned();
        self.lm_testing = true;
        self.lm_status = None;
        cx.notify();
        let task = host::lm_studio_models(url, api_key, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| {
                this.lm_testing = false;
                match outcome {
                    Ok(models) => {
                        let count = models.len();
                        this.lm_models = models;
                        this.lm_status = Some(Ok(count));
                    }
                    Err(e) => {
                        this.lm_status = Some(Err(ai::error_text(&e)));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn check_now(&mut self, cx: &mut Context<Self>) {
        let task = app::request::<UpdateState>(Method::AppCheckUpdate, cx);
        cx.spawn(async move |_, cx: &mut AsyncApp| match task.await {
            Ok(u) if u.available.is_none() => {
                cx.update(|cx| app::notify(t!("update.uptodate", &u.current_version), NoticeKind::Info, cx));
            }
            Ok(_) => {}
            // A failed check stays in the section (UpdateState.error) with the
            // link to the releases page; other failures (no core) are a notice
            Err(e) if e.code != "update.failed" => {
                cx.update(|cx| app::notify(app::error_text(&e), NoticeKind::Error, cx));
            }
            Err(_) => {}
        })
        .detach();
    }

    fn quit(window: &mut Window, cx: &mut App) {
        dialog::ask(
            Question::new(t("ui.settings.quit")).confirm(t("ui.settings.quit")).danger(),
            |_, cx| {
                let tray = host::offers(cx).tray;
                let text = if tray { "ui.settings.quit_confirm" } else { "ui.settings.quit_confirm_no_tray" };
                div().child(t(text)).into_any_element()
            },
            |_, cx| {
                let quit = app::request::<serde_json::Value>(Method::AppQuit, cx);
                cx.spawn(async move |cx: &mut AsyncApp| {
                    let Err(e) = quit.await else { return };
                    // A core that runs as a service stays: app.close closes
                    // the window and the tray icon instead
                    cx.update(|cx| {
                        if e.code == "ipc.not_in_service" {
                            app::send(Method::AppClose, cx);
                        } else {
                            app::notify(app::error_text(&e), NoticeKind::Error, cx);
                        }
                    });
                })
                .detach();
            },
            window,
            cx,
        );
    }

    /// Saves the opacity the slider was let go at, if it moved
    fn save_opacity(&mut self, cx: &mut Context<Self>) {
        let Some(value) = self.opacity_held.take() else { return };
        if self.core.read(cx).snap().is_some_and(|s| s.settings.glass_opacity == value) {
            self.opacity_pending = None;
            return;
        }
        self.opacity_pending = Some(value);
        let task = app::apply_settings(move |s| s.glass_opacity = value, cx);
        cx.spawn(async move |this, cx| {
            let applied = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.opacity_pending == Some(value) && applied.is_none() {
                    this.opacity_pending = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Window opacity: 100% is solid, and the default
    fn opacity_choice(&self, s: &CoreSettings, window: &mut Window, cx: &mut App) -> gpui_kit::Div {
        let saved = s.glass_opacity.clamp(OPACITY_MIN as u8, OPACITY_MAX as u8);
        let shown = self.opacity_held.or(self.opacity_pending).unwrap_or(saved);
        // A snapshot that arrives late puts the slider on the saved value
        if self.opacity_held.is_none()
            && self.opacity_pending.is_none()
            && self.opacity.read(cx).value().end().round() as u8 != shown
        {
            self.opacity.update(cx, |st, cx| st.set_value(f32::from(shown), window, cx));
        }
        ui::setting_row(cx).child(ui::label_hint(t("ui.settings.opacity"), t("ui.settings.opacity_hint"), cx)).child(
            div()
                .flex()
                .items_center()
                .gap(theme::S2)
                .w(px(220.))
                .child(
                    div()
                        .id("glass-opacity")
                        .flex_1()
                        .child(Slider::new(&self.opacity).accessibility_label(t("ui.settings.opacity"))),
                )
                .child(div().min_w(px(40.)).child(format!("{shown}%"))),
        )
    }

    /// The KikuLink Island: on or off, what it shows, and back to the top
    /// center
    fn island_choice(&self, s: &CoreSettings, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let preset = island_preset(&s.island_metrics).to_owned();
        let preset_choices = vec![
            Choice::new("minimal".to_owned(), t("ui.settings.island_preset_minimal")),
            Choice::new("standard".to_owned(), t("ui.settings.island_preset_standard")),
            Choice::new("rich".to_owned(), t("ui.settings.island_preset_rich")),
        ];
        // The menu's buttons, chosen by hand: the stored island_menu list
        // itself, in the order its buttons were ticked
        let menu = s.island_menu.clone();
        // The menu shows at most ISLAND_MENU_MAX buttons: with that many
        // chosen, the rest cannot be ticked until one comes off
        let menu_full = menu.len() >= ipc::ISLAND_MENU_MAX;
        let menu_checks = ISLAND_MENU_BUTTONS
            .iter()
            .map(|(key, label)| {
                let key = *key;
                let on = menu.iter().any(|m| m == key);
                let base = menu.clone();
                ui::check(format!("island-menu-btn-{key}"), t(label), on, !on && menu_full, move |on, _, cx| {
                    let mut next = base.clone();
                    if *on {
                        if !next.iter().any(|m| m == key) && next.len() < ipc::ISLAND_MENU_MAX {
                            next.push(key.to_owned());
                        }
                    } else {
                        next.retain(|m| m != key);
                    }
                    app::save_settings(move |s| s.island_menu = next, cx);
                })
            })
            .collect::<Vec<_>>();
        // The per-value switches under the preset: the stored list itself,
        // so a hand-picked combination (battery without codec, say) shows
        // exactly as chosen, and the preset above is only a quick pick
        let metrics = s.island_metrics.clone();
        let checks = ISLAND_METRICS
            .iter()
            .map(|(key, label)| {
                let key = *key;
                let on = metrics.iter().any(|m| m == key);
                let base = metrics.clone();
                ui::check(format!("island-metric-{key}"), t(label), on, false, move |on, _, cx| {
                    let mut next = base.clone();
                    if *on {
                        if !next.iter().any(|m| m == key) {
                            next.push(key.to_owned());
                        }
                    } else {
                        next.retain(|m| m != key);
                    }
                    app::save_settings(move |s| s.island_metrics = next, cx);
                })
            })
            .collect::<Vec<_>>();
        // Every attached screen, primary first; the stored choice is its
        // Windows device name, and a screen that is gone falls back to the
        // primary in the list
        let displays = win_sys::window::displays();
        let primary_device = displays.iter().find(|d| d.primary).map(|d| d.device.clone()).unwrap_or_default();
        let current_display = s
            .island_display
            .clone()
            .filter(|device| displays.iter().any(|d| &d.device == device))
            .unwrap_or_else(|| primary_device.clone());
        let display_choices: Vec<Choice<String>> = displays
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let name = if d.primary {
                    t("ui.settings.island_display_primary")
                } else {
                    t!("ui.settings.island_display_n", i + 1)
                };
                Choice::new(d.device.clone(), format!("{name} · {}×{}", d.bounds.width(), d.bounds.height()))
            })
            .collect();
        ui::section(t("ui.settings.island"), None, cx)
            .child(ui::toggle(
                "island-enabled",
                t("ui.settings.island_enable"),
                Some(t("ui.settings.island_hint").into()),
                s.island_enabled,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.island_enabled = v, cx);
                },
                cx,
            ))
            .when(s.island_enabled, |d| {
                d.child(ui::toggle(
                    "island-peek",
                    t("ui.settings.island_peek"),
                    Some(t("ui.settings.island_peek_hint").into()),
                    s.island_peek,
                    false,
                    |v, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.island_peek = v, cx);
                    },
                    cx,
                ))
                .child(ui::toggle(
                    "island-always-on-top",
                    t("ui.settings.island_always_on_top"),
                    Some(t("ui.settings.island_always_on_top_hint").into()),
                    s.island_always_on_top,
                    false,
                    |v, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.island_always_on_top = v, cx);
                    },
                    cx,
                ))
                .child(ui::toggle(
                    "island-exclude-capture",
                    t("ui.settings.island_exclude_capture"),
                    Some(t("ui.settings.island_exclude_capture_hint").into()),
                    s.island_exclude_capture,
                    false,
                    |v, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.island_exclude_capture = v, cx);
                    },
                    cx,
                ))
                .child(ui::toggle(
                    "island-media",
                    t("ui.settings.island_media"),
                    Some(t("ui.settings.island_media_hint").into()),
                    s.island_media,
                    false,
                    |v, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.island_media = v, cx);
                    },
                    cx,
                ))
                .when(s.island_media, |d| {
                    let media_layout = ipc::normalize_island_media_layout(&s.island_media_layout).to_owned();
                    let media_layout_choices = vec![
                        Choice::new(
                            ipc::ISLAND_MEDIA_LAYOUT_SPLIT.to_owned(),
                            t("ui.settings.island_media_layout_split"),
                        ),
                        Choice::new(
                            ipc::ISLAND_MEDIA_LAYOUT_STAGE.to_owned(),
                            t("ui.settings.island_media_layout_stage"),
                        ),
                    ];
                    d.child(ui::field(
                        t("ui.settings.island_media_layout"),
                        Some(t("ui.settings.island_media_layout_hint").into()),
                        None,
                        ui::segmented(
                            "island-media-layout",
                            &media_layout,
                            media_layout_choices,
                            |v: &String, _, cx| {
                                let v = v.clone();
                                app::save_settings(move |s| s.island_media_layout = v, cx);
                            },
                        ),
                        cx,
                    ))
                    .child(ui::toggle(
                        "island-media-tint",
                        t("ui.settings.island_media_tint"),
                        Some(t("ui.settings.island_media_tint_hint").into()),
                        s.island_media_artwork_tint,
                        false,
                        |v, _, cx| {
                            let v = *v;
                            app::save_settings(move |s| s.island_media_artwork_tint = v, cx);
                        },
                        cx,
                    ))
                    .child(ui::toggle(
                        "island-media-auto-expand",
                        t("ui.settings.island_media_auto_expand"),
                        Some(t("ui.settings.island_media_auto_expand_hint").into()),
                        s.island_media_auto_expand,
                        false,
                        |v, _, cx| {
                            let v = *v;
                            app::save_settings(move |s| s.island_media_auto_expand = v, cx);
                        },
                        cx,
                    ))
                })
                .child(ui::toggle(
                    "island-click-through",
                    t("ui.settings.island_click_through"),
                    Some(t("ui.settings.island_click_through_hint").into()),
                    s.island_click_through,
                    false,
                    |v, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.island_click_through = v, cx);
                    },
                    cx,
                ))
                .child(ui::toggle(
                    "island-accent-sync",
                    t("ui.settings.island_accent_sync"),
                    Some(t("ui.settings.island_accent_sync_hint").into()),
                    s.island_accent_sync,
                    false,
                    |v, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.island_accent_sync = v, cx);
                    },
                    cx,
                ))
                .when(!display_choices.is_empty(), |d| {
                    d.child(ui::field(
                        t("ui.settings.island_display"),
                        Some(t("ui.settings.island_display_hint").into()),
                        None,
                        ui::select_labelled(
                            "island-display",
                            t("ui.settings.island_display"),
                            &current_display,
                            display_choices,
                            false,
                            |v: &String, _, cx| {
                                let v = Some(v.clone());
                                app::save_settings(move |s| s.island_display = v, cx);
                            },
                        ),
                        cx,
                    ))
                })
                .child(ui::field(
                    t("ui.settings.island_preset"),
                    Some(t("ui.settings.island_preset_hint").into()),
                    None,
                    ui::segmented("island-preset", &preset, preset_choices, |v: &String, _, cx| {
                        let v = v.clone();
                        app::save_settings(
                            move |s| {
                                s.island_metrics = ISLAND_PRESETS
                                    .iter()
                                    .find(|(key, _)| *key == v.as_str())
                                    .map(|(_, metrics)| metrics.iter().map(|m| (*m).to_owned()).collect())
                                    .unwrap_or_default();
                            },
                            cx,
                        );
                    }),
                    cx,
                ))
                .child(ui::field_stacked(
                    t("ui.settings.island_metrics"),
                    Some(t("ui.settings.island_metrics_hint").into()),
                    None,
                    div().flex().flex_wrap().gap(theme::S2).children(checks),
                    cx,
                ))
                .child(ui::field_stacked(
                    t("ui.settings.island_menu"),
                    Some(t("ui.settings.island_menu_hint").into()),
                    None,
                    div().flex().flex_wrap().gap(theme::S2).children(menu_checks),
                    cx,
                ))
                .child(self.island_hotkey_row(s, cx))
                .child(
                    ui::setting_row(cx)
                        .child(ui::label_hint(
                            t("ui.settings.island_position"),
                            t("ui.settings.island_position_hint"),
                            cx,
                        ))
                        .child(
                            ui::button("island-reset", t("ui.settings.island_reset"), ButtonKind::Default).on_click(
                                |_, _, cx| {
                                    app::save_settings(
                                        move |s| {
                                            s.island_x = None;
                                            s.island_y = None;
                                        },
                                        cx,
                                    )
                                },
                            ),
                        ),
                )
            })
    }

    fn appearance(&self, s: &CoreSettings, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        let language =
            if LANGUAGES.iter().any(|(code, _)| *code == s.language) { s.language.clone() } else { "en".into() };
        let languages = LANGUAGES.iter().map(|(code, name)| Choice::new((*code).to_owned(), *name)).collect();
        ui::section(t("ui.settings.appearance"), None, cx)
            .child(ui::field(
                t("settings.language"),
                None,
                None,
                ui::select("language", &language, languages, false, |v: &String, _, cx| {
                    let v = v.clone();
                    app::save_settings(move |s| s.language = v, cx);
                }),
                cx,
            ))
            .child(theme_choice(s, cx))
            .child(ui_style_choice(s, cx))
            .when(UiStyle::parse(&s.ui_style) == UiStyle::Glass, |sec| {
                sec.child(glass_backdrop_choice(s, cx))
                    .child(glass_tone_choice(s, cx))
                    .child(self.opacity_choice(s, window, cx))
            })
            .child(device_order_choice(s, cx))
    }

    fn startup(&self, snap: &Snapshot, cx: &App) -> impl IntoElement + use<> {
        let s = &snap.settings;
        let from = if s.flyout_with_quick_settings {
            FlyoutFrom::Quick
        } else if s.tray_click_opens_window {
            FlyoutFrom::None
        } else {
            FlyoutFrom::Tray
        };
        let offers = host::offers(cx);
        let hint: Vec<String> = [
            (from != FlyoutFrom::Tray).then(|| t("ui.settings.flyout_from_hint")),
            (!host::mica()).then(|| t("ui.settings.flyout_from_win11")),
        ]
        .into_iter()
        .flatten()
        .collect();
        let hint = (!hint.is_empty()).then(|| SharedString::from(hint.join(" ")));
        ui::section(t("ui.settings.startup"), None, cx)
            // The service add-on starts with Windows whatever this says: on
            // and not changeable while connected to it
            .when(offers.autostart, |d| {
                d.child(ui::toggle(
                    "start-with-windows",
                    t("settings.start_with_windows"),
                    None,
                    s.start_with_windows || snap.service_mode,
                    snap.service_mode,
                    |v, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.start_with_windows = v, cx);
                    },
                    cx,
                ))
            })
            // At logon: on starts KikuLink with --background (only the tray
            // icon), off opens the window; it applies only with Windows
            .when(offers.autostart && offers.tray, |d| {
                d.child(ui::toggle(
                    "start-minimized",
                    t("ui.settings.start_minimized"),
                    (!offers.desktop_tray).then(|| t("ui.settings.start_minimized_logon").into()),
                    s.start_minimized,
                    !s.start_with_windows || snap.service_mode,
                    |v, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.start_minimized = v, cx);
                    },
                    cx,
                ))
            })
            .when(offers.tray, |d| {
                d.child(ui::toggle(
                    "minimize-to-tray",
                    t(if offers.desktop_tray { "settings.close_to_tray" } else { "settings.minimize_to_tray" }),
                    None,
                    s.minimize_to_tray,
                    false,
                    |v, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.minimize_to_tray = v, cx);
                    },
                    cx,
                ))
            })
            .when(offers.autostart, |d| {
                d.child({
                    let supported = app::core(cx).read(cx).supports("auto_restore_driver");
                    let hint = if supported {
                        t("settings.auto_restore_driver_hint")
                    } else if snap.service_mode {
                        t("settings.auto_restore_driver_service_update_hint")
                    } else {
                        t("settings.auto_restore_driver_core_update_hint")
                    };
                    ui::toggle(
                        "auto-restore-driver",
                        t("settings.auto_restore_driver"),
                        Some(hint.into()),
                        s.auto_restore_driver,
                        !supported,
                        |v, _, cx| {
                            let v = *v;
                            app::save_settings(move |s| s.auto_restore_driver = v, cx);
                        },
                        cx,
                    )
                })
            })
            // Off the tray icon, the icon's click opens the main window.
            // Quick Settings are Windows 11's, as Mica is
            .when(offers.tray && !offers.desktop_tray, |d| {
                d.child(ui::field(
                    t("ui.settings.flyout_from"),
                    hint,
                    None,
                    ui::select(
                        "flyout-from",
                        &from,
                        vec![
                            Choice::new(FlyoutFrom::None, t("ui.settings.flyout_from_none")),
                            Choice::new(FlyoutFrom::Tray, t("ui.settings.flyout_from_tray")),
                            Choice::new(FlyoutFrom::Quick, t("ui.settings.flyout_from_quick")).disabled(!host::mica()),
                        ],
                        false,
                        |v: &FlyoutFrom, _, cx| {
                            let v = *v;
                            app::save_settings(
                                move |s| {
                                    s.tray_click_opens_window = v != FlyoutFrom::Tray;
                                    s.flyout_with_quick_settings = v == FlyoutFrom::Quick;
                                },
                                cx,
                            );
                        },
                    ),
                    cx,
                ))
            })
    }

    /// Every notification in one place: the master switch, then each event
    /// with its own switch or level (the Island's live activity has its own
    /// setting under Island)
    fn notifications(&self, s: &CoreSettings, cx: &App) -> impl IntoElement + use<> {
        let threshold = if SIGNAL_ALERT_THRESHOLDS.contains(&s.signal_alert_threshold) {
            s.signal_alert_threshold
        } else {
            SIGNAL_ALERT_THRESHOLDS[0]
        };
        let thresholds: Vec<Choice<i32>> =
            SIGNAL_ALERT_THRESHOLDS.iter().map(|v| Choice::new(*v, t!("ui.diag.signal_value", *v))).collect();
        let on = s.notifications_enabled;
        ui::section(t("ui.settings.notifications"), None, cx)
            .child(ui::toggle(
                "notifications-enabled",
                t("ui.settings.notifications_enabled"),
                Some(t("ui.settings.notifications_enabled_hint").into()),
                s.notifications_enabled,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.notifications_enabled = v, cx);
                },
                cx,
            ))
            .child(ui::toggle(
                "notify-connected",
                t("ui.settings.notify_connected"),
                None,
                s.notify_connected,
                !on,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.notify_connected = v, cx);
                },
                cx,
            ))
            .child(battery_low_choice(s, cx))
            .child(battery_critical_choice(s, cx))
            .child(ui::toggle(
                "notify-disconnected",
                t("ui.settings.notify_disconnected"),
                None,
                s.notify_disconnected,
                !on,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.notify_disconnected = v, cx);
                },
                cx,
            ))
            .child(ui::toggle(
                "notify-stream-error",
                t("ui.settings.notify_stream_error"),
                None,
                s.notify_stream_error,
                !on,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.notify_stream_error = v, cx);
                },
                cx,
            ))
            .child(ui::toggle(
                "notify-mic-failed",
                t("ui.settings.notify_mic_failed"),
                None,
                s.notify_mic_failed,
                !on,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.notify_mic_failed = v, cx);
                },
                cx,
            ))
            .child(ui::toggle(
                "notify-crash",
                t("ui.settings.notify_crash"),
                None,
                s.notify_crash,
                !on,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.notify_crash = v, cx);
                },
                cx,
            ))
            .child(ui::toggle(
                "signal-alert-enabled",
                t("settings.signal_alert_enabled"),
                Some(t("settings.signal_alert_enabled_hint").into()),
                s.signal_alert_enabled,
                !on,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.signal_alert_enabled = v, cx);
                },
                cx,
            ))
            .child(ui::field(
                t("settings.signal_alert_threshold"),
                None,
                None,
                ui::select_labelled(
                    "signal-alert-threshold",
                    t("settings.signal_alert_threshold"),
                    &threshold,
                    thresholds,
                    !on || !s.signal_alert_enabled,
                    |v: &i32, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.signal_alert_threshold = v, cx);
                    },
                ),
                cx,
            ))
            .child(div().child(ui::button("notify-test", t("ui.settings.notify_test"), ButtonKind::Default).on_click(
                |_, _, cx| {
                    app::request::<serde_json::Value>(Method::AppNotifyTest, cx).detach();
                },
            )))
    }

    /// The game audio EQ and the stream's other sound settings (general
    /// settings, not an audio device's; the weak-signal alert is with the
    /// notifications)
    fn sound_and_alerts(&self, s: &CoreSettings, cx: &App) -> impl IntoElement + use<> {
        let presets: Vec<Choice<u32>> = (0..=5).map(|p| Choice::new(p, eq_preset_label(p))).collect();
        let duck_levels: Vec<Choice<u8>> =
            [25u8, 50, 75].into_iter().map(|p| Choice::new(p, t!("ui.settings.ducking_level", p))).collect();
        let idle_choices: Vec<Choice<u16>> = [0u16, 5, 10, 15, 30, 60]
            .into_iter()
            .map(|m| {
                let label = if m == 0 {
                    t("ui.settings.idle_disconnect_off")
                } else {
                    t!("ui.settings.idle_disconnect_min", m)
                };
                Choice::new(m, label)
            })
            .collect();
        ui::section(t("ui.settings.sound_and_alerts"), None, cx)
            .child(ui::toggle(
                "volume-mixer",
                t("ui.settings.volume_mixer"),
                Some(t("ui.settings.volume_mixer_hint").into()),
                s.volume_mixer,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.volume_mixer = v, cx);
                },
                cx,
            ))
            .child(ui::toggle(
                "match-source",
                t("ui.settings.match_source"),
                Some(t("ui.settings.match_source_hint").into()),
                s.match_source,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.match_source = v, cx);
                },
                cx,
            ))
            .child(ui::toggle(
                "mic-ducking",
                t("ui.settings.mic_ducking"),
                Some(t("ui.settings.mic_ducking_hint").into()),
                s.mic_ducking_enabled,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.mic_ducking_enabled = v, cx);
                },
                cx,
            ))
            .child(ui::field(
                t("ui.settings.ducking_percent"),
                None,
                None,
                ui::select_labelled(
                    "ducking-percent",
                    t("ui.settings.ducking_percent"),
                    &s.mic_ducking_percent,
                    duck_levels,
                    !s.mic_ducking_enabled,
                    |v: &u8, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.mic_ducking_percent = v, cx);
                    },
                ),
                cx,
            ))
            .child(ui::field(
                t("ui.settings.idle_disconnect"),
                Some(t("ui.settings.idle_disconnect_hint").into()),
                None,
                ui::select_labelled(
                    "idle-disconnect",
                    t("ui.settings.idle_disconnect"),
                    &s.idle_disconnect_minutes,
                    idle_choices,
                    false,
                    |v: &u16, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.idle_disconnect_minutes = v, cx);
                    },
                ),
                cx,
            ))
            .child(ui::toggle(
                "eq-enabled",
                t("settings.eq_enabled"),
                Some(t("settings.eq_enabled_hint").into()),
                s.eq_enabled,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.eq_enabled = v, cx);
                },
                cx,
            ))
            .child(ui::field(
                t("settings.eq_preset"),
                None,
                None,
                ui::select_labelled(
                    "eq-preset",
                    t("settings.eq_preset"),
                    &s.eq_preset,
                    presets,
                    !s.eq_enabled,
                    |v: &u32, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.eq_preset = v, cx);
                    },
                ),
                cx,
            ))
    }

    /// Finds what a rule could be for: the apps playing audio right now
    /// (audio.apps) and the Steam games installed here (steam_games, on a
    /// background thread): the result fills the picker under the add row
    fn detect_rule_apps(&mut self, cx: &mut Context<Self>) {
        if self.rule_detecting {
            return;
        }
        self.rule_detecting = true;
        let task = app::request::<Vec<AudioApp>>(Method::AudioApps, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let apps = task.await.unwrap_or_default();
            let games = cx
                .background_executor()
                .spawn(async move {
                    let mut games = steam_games();
                    games.extend(epic_games());
                    games
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.rule_detecting = false;
                this.rule_detected = merge_detected(apps, games);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The rule's executable from a file the user picks (a game's .exe
    /// anywhere on disk): its file name goes into the add row's input
    fn browse_rule_exe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("ui.settings.app_rule_browse").into()),
        });
        cx.spawn_in(window, async move |this: WeakEntity<Self>, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                this.rule_exe.update(cx, |s, cx| s.set_value(name, window, cx));
                cx.notify();
            });
        })
        .detach();
    }

    fn app_rules(&self, snap: &Snapshot, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let eq_choices: Vec<Choice<u32>> = (0..=5).map(|p| Choice::new(p, eq_preset_label(p))).collect();
        let mut sec =
            ui::section(t("ui.settings.app_rules"), None, cx).child(ui::muted(t("ui.settings.app_rules_hint"), cx));
        if let Some(active) = snap.active_app_rule.as_ref() {
            sec = sec.child(ui::muted(t!("ui.settings.app_rule_active", active), cx));
        }
        for (idx, rule) in snap.settings.app_rules.iter().enumerate() {
            let eq_txt = rule.eq_preset.map(eq_preset_label).unwrap_or_else(|| "-".into());
            let ll_txt = if rule.low_latency == Some(true) {
                format!(" · {}", t("ui.settings.app_rule_ll"))
            } else {
                String::new()
            };
            sec = sec.child(
                ui::setting_row(cx).child(div().child(format!("{} — {eq_txt}{ll_txt}", rule.app_exe))).child(
                    ui::button(format!("app-rule-del-{idx}"), t("ui.delete"), ButtonKind::Default).on_click(
                        move |_, _, cx| {
                            app::save_settings(
                                move |s| {
                                    if idx < s.app_rules.len() {
                                        s.app_rules.remove(idx);
                                    }
                                },
                                cx,
                            );
                        },
                    ),
                ),
            );
        }
        let add_eq = self.rule_eq;
        let add_ll = self.rule_ll;
        sec = sec.child(
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .gap(theme::S2)
                .child(div().w(px(180.)).child(Input::new(&self.rule_exe)))
                .child(ui::select_labelled(
                    "rule-eq-preset",
                    t("settings.eq_preset"),
                    &self.rule_eq,
                    eq_choices,
                    false,
                    cx.listener(|this, v: &u32, _, cx| {
                        this.rule_eq = *v;
                        cx.notify();
                    }),
                ))
                .child(ui::toggle(
                    "rule-low-latency",
                    t("ui.settings.app_rule_ll"),
                    None,
                    self.rule_ll,
                    false,
                    cx.listener(|this, v: &bool, _, cx| {
                        this.rule_ll = *v;
                        cx.notify();
                    }),
                    cx,
                ))
                .child(ui::button("app-rule-add", t("ui.add"), ButtonKind::Default).on_click(cx.listener(
                    move |this, _, window, cx| {
                        // A typed or pasted path is welcome: the rule matches
                        // on the executable's file name (the foreground app's)
                        let typed = this.rule_exe.read(cx).value();
                        let exe = Path::new(typed.trim())
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| typed.trim().to_owned())
                            .to_ascii_lowercase();
                        if exe.is_empty() {
                            return;
                        }
                        this.rule_exe.update(cx, |s, cx| s.set_value("", window, cx));
                        let eq = Some(add_eq);
                        let ll = Some(add_ll);
                        app::save_settings(
                            move |s| {
                                s.app_rules.retain(|r| !r.app_exe.eq_ignore_ascii_case(&exe));
                                s.app_rules.push(ipc::AppRule {
                                    app_name: exe.clone(),
                                    app_exe: exe,
                                    eq_preset: eq,
                                    low_latency: ll,
                                });
                            },
                            cx,
                        );
                    },
                ))),
        );
        // Finding the app instead of typing it: what is playing audio now
        // and the Steam games on this machine, one button per app (a click
        // fills the input above), or a file picked by hand
        sec = sec.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(theme::S2)
                .child(
                    ui::button("app-rule-detect", t("ui.settings.app_rule_detect"), ButtonKind::Default)
                        .loading(self.rule_detecting)
                        .disabled(self.rule_detecting)
                        .on_click(cx.listener(|this, _, _, cx| this.detect_rule_apps(cx))),
                )
                .child(
                    ui::button("app-rule-browse", t("ui.settings.app_rule_browse"), ButtonKind::Default)
                        .on_click(cx.listener(|this, _, window, cx| this.browse_rule_exe(window, cx))),
                ),
        );
        if !self.rule_detected.is_empty() {
            let mut chips = div().flex().flex_wrap().gap(px(4.));
            for (exe, name) in &self.rule_detected {
                let exe = exe.clone();
                chips =
                    chips.child(ui::button(format!("app-rule-app-{exe}"), name.clone(), ButtonKind::Subtle).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.rule_exe.update(cx, |s, cx| s.set_value(exe.clone(), window, cx));
                            cx.notify();
                        }),
                    ));
            }
            sec = sec.child(chips);
        }
        sec
    }

    fn notifications(&self, s: &CoreSettings, cx: &App) -> impl IntoElement + use<> {
        ui::section(t("ui.settings.notifications"), None, cx)
            .child(ui::toggle(
                "notify-connected",
                t("ui.settings.notify_connected"),
                None,
                s.notify_connected,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.notify_connected = v, cx);
                },
                cx,
            ))
            .child(battery_low_choice(s, cx))
            .child(ui::toggle(
                "ask-device-report",
                t("ui.settings.ask_report"),
                Some(t("ui.settings.ask_report_hint").into()),
                s.ask_device_report,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.ask_device_report = v, cx);
                },
                cx,
            ))
    }

    /// Shortcut keys: the search, then a row per action. Those of the
    /// adapter and those of the earbuds' noise control have a heading of
    /// their own, and show where they can work
    /// ([`shortcut_keys::action_offered`], [`shortcut_keys::noise_keys_shown`]).
    /// While the search has words, only the rows it finds show
    /// ([`shortcut_keys::found`]).
    fn shortcuts(&self, snap: &Snapshot, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (s, failed) = (&snap.settings, &crate::hotkey::failed(snap, cx));
        let offers = host::offers(cx);
        let words = shortcut_keys::search_words(&self.key_search.read(cx).value());
        let noise_shown = shortcut_keys::noise_keys_shown(s.developer_mode, &s.hotkeys, &snap.stream);
        let mute_shown = shortcut_keys::mute_output_key_shown(app::mixer_shown(Some(s), &offers), &s.hotkeys);
        let rows: Vec<HotkeyAction> = HotkeyAction::ALL
            .into_iter()
            .filter(|a| shortcut_keys::action_offered(*a, &offers) && (noise_shown || !a.is_noise()))
            .filter(|a| *a != HotkeyAction::MuteOutput || mute_shown)
            .filter(|a| shortcut_keys::found(*a, &s.hotkeys, &words))
            .collect();
        let search = div().max_w(px(360.)).child(
            Input::new(&self.key_search)
                .prefix(icon(IconName::Search).text_color(cx.palette().text_3))
                .cleanable(true)
                .aria_label(t("ui.settings.key_search")),
        );
        let mut section = ui::section(t("ui.settings.shortcuts"), None, cx)
            .id("shortcut-keys")
            .track_focus(&self.key_focus)
            .on_key_down(cx.listener(Self::on_record_key));
        if rows.is_empty() {
            section = section.child(ui::muted(t("ui.dev.search_none"), cx));
        }
        let mut heading = None;
        for a in rows {
            let under = shortcut_keys::heading_key(a);
            if under != heading {
                heading = under;
                if let Some(key) = under {
                    section = section.child(div().pt(theme::S2).font_weight(FontWeight::SEMIBOLD).child(t(key)));
                    // Another app holds the earbuds' control channel: the
                    // keys reach nothing until it lets go
                    if a.is_noise() && ui_model::view::stream::read_only_buds(&snap.stream) {
                        section = section.child(ui::hint(t("ui.settings.noise_keys_other_app"), cx));
                    }
                }
            }
            section = section.child(self.shortcut_row(a, s, failed, snap.desktop_keys.as_ref(), cx));
        }
        div().flex().flex_col().gap(theme::S3).child(search).child(section)
    }

    fn updates(&self, snap: &Snapshot, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (s, update) = (&snap.settings, &snap.update);
        let phase = self.host.read(cx).update.clone();
        let installs = host::offers(cx).update_install;
        let check = ui::button("check-update", t("update.check"), ButtonKind::Default)
            .icon(icon(IconName::ArrowSync))
            .loading(update.checking)
            .disabled(update.checking)
            .on_click(cx.listener(|this, _, _, cx| this.check_now(cx)));
        let failed = (!update.checking).then_some(update.error.as_ref()).flatten();
        ui::section(t("ui.settings.updates"), Some(check.into_any_element()), cx)
            .when_some(failed, |d, message| d.child(update_check_failed(message, cx)))
            .when_some(update.available.as_ref(), |d, u| {
                let can_install = installs && matches!(phase, UpdatePhase::Idle | UpdatePhase::Failed { .. });
                let unavailable = !installs || matches!(phase, UpdatePhase::Unavailable { .. });
                let manifest = u.manifest_url.clone();
                let progress = update_text(u, &phase, cx);
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(theme::S1)
                    .child(t!("ui.settings.update_available", &u.version, &update.current_version))
                    .when(!progress.is_empty(), |d| d.child(ui::hint(progress, cx)));
                let actions = ui::inline()
                    .when(can_install, |d| {
                        d.child(
                            ui::button("install-update", t("ui.update.install"), ButtonKind::Strong)
                                .icon(icon(IconName::ArrowSync))
                                .on_click(move |_, _, cx| host::update_install(&manifest, cx)),
                        )
                    })
                    .when(unavailable, |d| {
                        d.child(
                            ui::button("open-releases", t("ui.update.open_releases"), ButtonKind::Strong)
                                .icon(icon(IconName::Open))
                                .on_click(|_, _, cx| crate::ui::update::open_portal_for_snapshot(cx)),
                        )
                    });
                d.child(ui::banner(
                    BannerKind::Info,
                    Some(t("update.available_title").into()),
                    Some(body.into_any_element()),
                    Some(actions.into_any_element()),
                    None,
                    cx,
                ))
            })
            .child(ui::toggle(
                "check-updates",
                t("settings.check_updates_on_startup"),
                None,
                s.check_updates_on_startup,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.check_updates_on_startup = v, cx);
                },
                cx,
            ))
            .child(ui::toggle(
                "include-prereleases",
                t("settings.include_prereleases"),
                None,
                s.include_prereleases,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.include_prereleases = v, cx);
                },
                cx,
            ))
            .child(
                ui::setting_row(cx)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().child(t("ui.about.download_portal")))
                            .child(ui::hint(t("ui.update.portal_hint"), cx)),
                    )
                    .child(
                        ui::inline()
                            .child(
                                ui::button(
                                    "settings-download-portal",
                                    t("ui.about.download_portal"),
                                    ButtonKind::Default,
                                )
                                .icon(icon(IconName::Open))
                                .on_click(|_, _, cx| crate::ui::update::open_portal_for_snapshot(cx)),
                            )
                            .child(
                                ui::button("settings-changelog", t("ui.about.changelog"), ButtonKind::Subtle)
                                    .icon(icon(IconName::Open))
                                    .on_click(|_, _, cx| host::open_url(LINKS.changelog, cx)),
                            ),
                    ),
            )
    }

    fn compatibility_data(&self, snap: &Snapshot, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let s = &snap.settings;
        let supported = app::core(cx).read(cx).supports("compat_telemetry");
        let hint = if supported {
            t("settings.share_compat_data_hint")
        } else if snap.service_mode {
            t("settings.share_compat_data_service_update_hint")
        } else {
            t("settings.share_compat_data_core_update_hint")
        };
        ui::section(t("settings.compat_data"), None, cx)
            .child(ui::toggle(
                "share-compat-data",
                t("settings.share_compat_data"),
                Some(hint.into()),
                s.share_compat_data,
                !supported,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.share_compat_data = v, cx);
                },
                cx,
            ))
            .child(ui::hint(t("settings.share_compat_data_privacy"), cx))
    }

    fn ai_assistant(
        &mut self,
        s: &CoreSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        if self.lm_url_synced.as_deref() != Some(s.lm_studio_url.as_str()) {
            let val = s.lm_studio_url.clone();
            self.lm_url.update(cx, |state, cx| state.set_value(val.clone(), window, cx));
            self.lm_url_synced = Some(val);
        }
        // No auto-connect: the model list is fetched only when the user
        // presses Test connection or the refresh beside the dropdown
        // (test_lm_studio), so opening this screen never shows a failed
        // connection for a local server that is simply not running.
        if self.lm_api_key_synced.as_deref() != Some(s.lm_studio_api_key.as_str()) {
            let val = s.lm_studio_api_key.clone();
            self.lm_api_key.update(cx, |state, cx| state.set_value(val.clone(), window, cx));
            self.lm_api_key_synced = Some(val);
        }
        let test = ui::button("lm-studio-test", t("ui.settings.ai_test"), ButtonKind::Default)
            .icon(icon(IconName::ArrowSync))
            .loading(self.lm_testing)
            .disabled(self.lm_testing)
            .on_click(cx.listener(|this, _, _, cx| this.test_lm_studio(cx)));

        let preset_row = ui::inline()
            .child(
                ui::button("lm-preset-lmstudio", "LM Studio", ButtonKind::Subtle)
                    .on_click(cx.listener(|this, _, window, cx| this.set_lm_preset(LM_STUDIO_DEFAULT_URL, window, cx))),
            )
            .child(
                ui::button("lm-preset-ollama", "Ollama", ButtonKind::Subtle)
                    .on_click(cx.listener(|this, _, window, cx| this.set_lm_preset(OLLAMA_BASE_URL, window, cx))),
            )
            .child(
                ui::button("lm-preset-llamacpp", "llama.cpp", ButtonKind::Subtle)
                    .on_click(cx.listener(|this, _, window, cx| this.set_lm_preset(LLAMA_CPP_BASE_URL, window, cx))),
            );

        let url_control = div()
            .flex()
            .flex_col()
            .items_end()
            .gap(theme::S1)
            .child(Input::new(&self.lm_url).aria_label(t("ui.settings.ai_url")).w(px(280.)))
            .child(preset_row);

        let mut model_choices = vec![Choice::new(String::new(), t("ai.model_auto"))];
        if !s.lm_studio_model.is_empty() && !self.lm_models.iter().any(|m| m == &s.lm_studio_model) {
            model_choices.push(Choice::new(s.lm_studio_model.clone(), s.lm_studio_model.clone()));
        }
        for m in &self.lm_models {
            model_choices.push(Choice::new(m.clone(), m.clone()));
        }
        let model_control = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(theme::S2)
            .child(div().flex_1().min_w(px(180.)).child(ui::select_labelled(
                "lm-studio-model",
                t("ui.settings.ai_model"),
                &s.lm_studio_model,
                model_choices,
                false,
                |v: &String, _, cx| {
                    let v = v.clone();
                    app::save_settings(move |s| s.lm_studio_model = v, cx);
                },
            )))
            .child(
                ui::icon_button("lm-studio-refresh", IconName::ArrowSync, t("ui.settings.ai_refresh"))
                    .disabled(self.lm_testing)
                    .on_click(cx.listener(|this, _, _, cx| this.test_lm_studio(cx))),
            );

        let status_banner = self.lm_status.as_ref().map(|res| match res {
            Ok(0) => ui::banner(
                BannerKind::Warn,
                Some(t("ai.connected_no_model").into()),
                Some(div().child(ui::hint(t("ai.connect_hint"), cx)).into_any_element()),
                None,
                None,
                cx,
            ),
            Ok(n) => ui::banner(BannerKind::Good, Some(t!("ai.connected_models", *n).into()), None, None, None, cx),
            Err(msg) => ui::banner(
                BannerKind::Error,
                Some(t("ai.failed_title").into()),
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::S1)
                        .child(ui::text(msg.clone()))
                        .child(ui::hint(t("ai.connect_hint"), cx))
                        .into_any_element(),
                ),
                None,
                None,
                cx,
            ),
        });

        ui::section(t("ui.settings.ai"), Some(test.into_any_element()), cx)
            .child(ui::hint(t("ui.settings.ai_hint"), cx))
            .child(ui::field(t("ui.settings.ai_url"), Some(t("ui.settings.ai_url_hint").into()), None, url_control, cx))
            .child(ui::field(
                t("ui.settings.ai_key"),
                Some(t("ui.settings.ai_key_hint").into()),
                None,
                Input::new(&self.lm_api_key).mask_toggle().aria_label(t("ui.settings.ai_key")).w(px(280.)),
                cx,
            ))
            .child(ui::field(
                t("ui.settings.ai_model"),
                Some(t("ui.settings.ai_model_hint").into()),
                None,
                model_control,
                cx,
            ))
            .children(status_banner)
    }

    fn advanced(&self, snap: &Snapshot, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let config_dir = snap.config_dir.clone();
        ui::section(t("ui.settings.advanced"), None, cx)
            .when(host::offers(cx).windows_tools, |d| {
                let mut hint = t("ui.settings.audio_protection_hint");
                // What Windows granted: technical, so in developer mode only
                if snap.settings.developer_mode
                    && snap.settings.audio_protection
                    && snap.stream.state == ipc::StreamState::Streaming
                {
                    if let Some(key) = ui_model::view::developer::current_priority_key(&snap.settings) {
                        hint.push(' ');
                        hint.push_str(&t!("ui.dev.core_priority_now", t(key)));
                    }
                    if snap.stream.info.as_ref().and_then(|i| i.source.as_ref()).is_some_and(|s| s.pro_audio) {
                        hint.push_str(" · MMCSS Pro Audio ✓");
                    }
                }
                d.child(ui::toggle(
                    "audio-protection",
                    t("ui.settings.audio_protection"),
                    Some(hint.into()),
                    snap.settings.audio_protection,
                    false,
                    |v, _, cx| {
                        let v = *v;
                        app::save_settings(move |s| s.audio_protection = v, cx);
                    },
                    cx,
                ))
            })
            .child(ui::toggle(
                "developer-mode",
                t("ui.settings.developer_mode"),
                Some(t("ui.settings.developer_mode_hint").into()),
                snap.settings.developer_mode,
                false,
                |v, _, cx| {
                    let v = *v;
                    app::save_settings(move |s| s.developer_mode = v, cx);
                },
                cx,
            ))
            // A core that runs as a service keeps its folder protected
            .when(!snap.service_mode, |d| {
                let config_dir = config_dir.clone();
                d.child(
                    ui::setting_row(cx)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(t("ui.settings.config_folder"))
                                .child(ui::hint(config_dir.clone(), cx).font_family(theme::FONT_MONO)),
                        )
                        .child(
                            ui::button("open-config", t("ui.settings.open_config_folder"), ButtonKind::Default)
                                .icon(icon(IconName::FolderOpen))
                                .on_click(move |_, _, cx| host::open_folder(&config_dir, cx)),
                        ),
                )
                .child(
                    ui::setting_row(cx)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(t("ui.settings.backup"))
                                .child(ui::hint(t("ui.settings.backup_hint"), cx)),
                        )
                        .child(
                            ui::inline()
                                .child(
                                    ui::button("backup", t("ui.settings.backup_button"), ButtonKind::Default)
                                        .icon(icon(IconName::ArrowDownload))
                                        .on_click(|_, window, cx| ask_backup(window, cx)),
                                )
                                .child(
                                    ui::button("restore", t("ui.settings.restore_button"), ButtonKind::Default)
                                        .icon(icon(IconName::ArrowReset))
                                        .on_click(|_, _, cx| pick_restore(cx)),
                                ),
                        ),
                )
                .child(
                    ui::setting_row(cx).child(div().min_w_0().child(t("ui.settings.reset_all"))).child(
                        ui::button("reset-all", t("ui.settings.reset_button"), ButtonKind::Danger)
                            .icon(icon(IconName::Delete))
                            .on_click(|_, window, cx| ask_reset(window, cx)),
                    ),
                )
            })
            .when(!snap.service_mode, |d| {
                let config_dir = config_dir.clone();
                d.child(
                    ui::setting_row(cx).child(div().child(t("ui.settings.clear_cache"))).child(
                        ui::button("clear-cache", t("ui.settings.clear_cache_button"), ButtonKind::Default)
                            .icon(icon(IconName::Wrench))
                            .on_click(move |_, window, cx| {
                                Self::clear_cache(window, cx, PathBuf::from(config_dir.clone()))
                            }),
                    ),
                )
            })
            // Every setting back to its default, in one go (the cache is
            // its own button above)
            .child(
                ui::setting_row(cx)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(t("ui.settings.reset_all"))
                            .child(ui::hint(t("ui.settings.reset_all_hint"), cx)),
                    )
                    .child(
                        ui::button("reset-settings", t("ui.settings.reset_all_button"), ButtonKind::Danger)
                            .icon(icon(IconName::ArrowReset))
                            .on_click(|_, window, cx| Settings::reset_all(window, cx)),
                    ),
            )
            .child(
                ui::setting_row(cx).child(div().min_w_0().child(t("ui.setup.title"))).child(
                    ui::button("run-setup", t("ui.settings.run_setup"), ButtonKind::Default)
                        .icon(icon(IconName::Play))
                        .on_click(|_, _, cx| app::state(cx).update(cx, |s, cx| s.set_setup_active(true, cx))),
                ),
            )
            .child(
                ui::setting_row(cx)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(t("ui.settings.uninstall"))
                            .child(ui::hint(t("ui.settings.uninstall_hint"), cx)),
                    )
                    .child(
                        ui::button("uninstall-app", t("ui.settings.uninstall_button"), ButtonKind::Danger)
                            .icon(icon(IconName::Delete))
                            .loading(self.uninstall_loading)
                            .disabled(self.uninstall_loading)
                            .on_click(cx.listener(|this, _, window, cx| this.open_uninstall(window, cx))),
                    ),
            )
    }

    fn open_uninstall(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.uninstall_loading {
            return;
        }
        self.uninstall_loading = true;
        cx.notify();
        let task = host::uninstall_plan(cx);
        let weak = cx.weak_entity();
        window
            .spawn(cx, async move |cx: &mut AsyncWindowContext| {
                let plan = task.await;
                let _ = cx.update(|window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.uninstall_loading = false;
                        cx.notify();
                    });
                    Self::show_uninstall_dialog(plan, window, cx);
                });
            })
            .detach();
    }

    fn show_uninstall_dialog(plan: UninstallPlan, window: &mut Window, cx: &mut App) {
        let remove_cables = cx.new(|_| false);
        let busy = cx.new(|_| false);
        let question = {
            let (remove_cables, busy) = (remove_cables.clone(), busy.clone());
            move |_: &mut Window, cx: &mut App| {
                let mut q = dialog::Question::new(t("ui.settings.uninstall_title"))
                    .confirm(t("ui.settings.uninstall_confirm"))
                    .cancel(t("ui.settings.clear_cache_cancel"))
                    .danger()
                    .warn()
                    .busy(*busy.read(cx));
                if plan.needs_elevation(*remove_cables.read(cx)) {
                    q = q.confirm_icon(IconName::Shield);
                }
                q
            }
        };
        let body = {
            let (remove_cables, busy) = (remove_cables.clone(), busy.clone());
            move |_: &mut Window, cx: &mut App| {
                let text = if plan.installed {
                    t("ui.settings.uninstall_body")
                } else {
                    t("ui.settings.uninstall_portable_body")
                };
                let checked = *remove_cables.read(cx);
                let is_busy = *busy.read(cx);
                let cables = remove_cables.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::S3)
                    .child(text)
                    .when(plan.has_cables, |d| {
                        d.child(ui::check(
                            "uninstall-remove-cables",
                            t("ui.settings.uninstall_cables"),
                            checked,
                            is_busy,
                            move |v, _, cx| {
                                let v = *v;
                                cables.update(cx, |c, cx| {
                                    *c = v;
                                    cx.notify();
                                });
                            },
                        ))
                    })
                    .into_any_element()
            }
        };
        let on_confirm = move |window: &mut Window, cx: &mut App| {
            if *busy.read(cx) {
                return;
            }
            busy.update(cx, |b, cx| {
                *b = true;
                cx.notify();
            });
            let cables = *remove_cables.read(cx);
            let task = host::clean_uninstall(cables, cx);
            let busy = busy.clone();
            window
                .spawn(cx, async move |cx: &mut AsyncWindowContext| {
                    let outcome = task.await;
                    let _ = cx.update(|window, cx| {
                        busy.update(cx, |b, cx| {
                            *b = false;
                            cx.notify();
                        });
                        window.close_dialog(cx);
                        match outcome {
                            UninstallOutcome::Done { .. } => {}
                            UninstallOutcome::Declined => {
                                app::notify(t("ui.settings.uninstall_declined"), NoticeKind::Info, cx);
                            }
                            UninstallOutcome::Failed { code } => {
                                app::notify(t!("ui.settings.uninstall_failed_code", code), NoticeKind::Error, cx);
                            }
                            UninstallOutcome::NotStarted { detail } => {
                                let msg = if detail.is_empty() { t("ui.settings.uninstall_failed") } else { detail };
                                app::notify(msg, NoticeKind::Error, cx);
                            }
                        }
                    });
                })
                .detach();
        };
        dialog::show(question, body, on_confirm, window, cx);
    }

    /// Settings > Reset settings: every setting back to its default. The
    /// profiles, pairings and devices are files of their own and stay.
    fn reset_all(window: &mut Window, cx: &mut App) {
        dialog::ask(
            dialog::Question::new(t("ui.settings.reset_all_title"))
                .confirm(t("ui.settings.reset_all_confirm"))
                .cancel(t("ui.settings.clear_cache_cancel"))
                .danger()
                .warn(),
            |_, _| div().child(t("ui.settings.reset_all_body")).into_any_element(),
            |_, cx| {
                let reset = app::request::<Option<SettingsApplied>>(Method::SettingsReset, cx);
                cx.spawn(async move |cx: &mut AsyncApp| match reset.await {
                    Ok(_) => cx.update(|cx| app::notify(t("ui.settings.reset_all_done"), NoticeKind::Info, cx)),
                    Err(e) => cx.update(|cx| app::notify(app::error_text(&e), NoticeKind::Error, cx)),
                })
                .detach();
            },
            window,
            cx,
        );
    }

    fn clear_cache(window: &mut Window, cx: &mut App, config_dir: PathBuf) {
        dialog::ask(
            dialog::Question::new(t("ui.settings.clear_cache_title"))
                .confirm(t("ui.settings.clear_cache_confirm"))
                .cancel(t("ui.settings.clear_cache_cancel"))
                .danger()
                .warn(),
            |_, _| div().child(t("ui.settings.clear_cache_body")).into_any_element(),
            move |_, cx| {
                let dir = config_dir.clone();
                cx.spawn(async move |cx: &mut AsyncApp| {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| clear_cache_dirs(&dir)));
                    match result {
                        Ok(Ok(deleted)) => {
                            cx.update(|cx| {
                                app::notify(t!("ui.settings.clear_cache_done", deleted), NoticeKind::Info, cx)
                            });
                        }
                        Ok(Err(e)) => {
                            cx.update(|cx| app::notify(e.to_string(), NoticeKind::Error, cx));
                        }
                        Err(_) => {
                            cx.update(|cx| app::notify(t("ui.settings.clear_cache_failed"), NoticeKind::Error, cx));
                        }
                    }
                })
                .detach();
            },
            window,
            cx,
        );
    }
}

/// Deletes cache directories and files under `config_dir`, keeping user
/// data (settings, pairings, devices, adapters, backups). Returns how many
/// entries were deleted.
fn clear_cache_dirs(config_dir: &Path) -> std::io::Result<u64> {
    let mut deleted: u64 = 0;

    let cache_entries = ["logs", "firmware", "pairing/le_gatt_cache.txt"];

    for entry in cache_entries {
        let path = config_dir.join(entry);
        if path.is_dir() {
            let n = remove_dir_count(&path)?;
            deleted += n;
            std::fs::remove_dir_all(&path)?;
        } else if path.is_file() {
            std::fs::remove_file(&path)?;
            deleted += 1;
        }
    }

    // Clear subdirectories of logs (old day folders, hci, crash, probe,
    // bundles) but keep the logs dir itself
    if let Ok(entries) = std::fs::read_dir(config_dir.join("logs")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let n = remove_dir_count(&path)?;
                deleted += n;
                let _ = std::fs::remove_dir_all(&path);
            }
        }
    }

    let driver_progress = config_dir.join("adapters/driver-progress.json");
    if driver_progress.is_file() {
        std::fs::remove_file(&driver_progress)?;
        deleted += 1;
    }

    Ok(deleted)
}

/// Counts files recursively under `dir` (not the dir itself)
fn remove_dir_count(dir: &Path) -> std::io::Result<u64> {
    let mut n: u64 = 0;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                n += remove_dir_count(&path)?;
            } else {
                n += 1;
            }
        }
    }
    Ok(n)
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(snap) = self.core.read(cx).snap().cloned() else { return div().into_any_element() };
        let offers = host::offers(cx);
        let tabs = Tab::ALL
            .into_iter()
            .filter(|tab| tab.offered(&offers))
            .map(|tab| Choice::new(tab, tab.name()).icon(tab.icon()))
            .collect();
        let panel = div()
            .id("settings-panel")
            .track_focus(&self.key_focus)
            .on_key_down(cx.listener(Self::on_record_key))
            .flex()
            .flex_col()
            .gap(theme::S4);
        // One can go while it is open: the desktop's shortcut keys
        let tab = if self.tab.offered(&offers) { self.tab } else { Tab::General };
        let panel = match tab {
            Tab::General => panel
                .child(self.appearance(&snap.settings, window, cx))
                .child(self.island_choice(&snap.settings, cx))
                .when(offers.autostart || offers.tray, |d| d.child(self.startup(&snap, cx)))
                .when(offers.notifications, |d| d.child(self.notifications(&snap.settings, cx)))
                .child(self.sound_and_alerts(&snap.settings, cx))
                .child(self.app_rules(&snap, cx)),
            Tab::Shortcuts => panel.child(self.shortcuts(&snap, cx)),
            Tab::Updates => panel.child(self.updates(&snap, cx)).child(self.compatibility_data(&snap, cx)),
            Tab::Advanced => panel.child(self.advanced(&snap, cx)).child(self.ai_assistant(&snap.settings, window, cx)),
        };
        ui::page("settings", t("settings.header"))
            .child(ui::tab_bar(
                "settings-tabs",
                &tab,
                tabs,
                cx.listener(|this, tab: &Tab, _, cx| this.select_tab(*tab, cx)),
            ))
            .child(panel)
            // Quit shows under every tab
            .child(
                div().flex().child(
                    ui::button("quit", t("ui.settings.quit"), ButtonKind::Danger)
                        .icon(icon(IconName::Power))
                        .on_click(|_, window, cx| Settings::quit(window, cx)),
                ),
            )
            .into_any_element()
    }
}

/// The file name the Save As dialog suggests for a backup
const BACKUP_FILE_NAME: &str = "KikuLink-backup.zip";

/// A small hint under an option in a dialog, aligned with its label
fn option_hint(key: &str, cx: &App) -> gpui_kit::Div {
    div().ml(px(28.)).mb(theme::S2).text_size(theme::FS_SMALL).text_color(cx.palette().text_2).child(t(key))
}

/// Settings > Back up: whether the pairings go in, then where the file goes
fn ask_backup(window: &mut Window, cx: &mut App) {
    let pairings = cx.new(|_| false);
    let busy = dialog::busy_state(cx);
    let shown = pairings.clone();
    dialog::ask_run(
        |_, _| Question::new(t("ui.settings.backup_title")).confirm(t("ui.settings.backup_save")),
        busy,
        move |_, cx| {
            let on = *shown.read(cx);
            let set = shown.clone();
            div()
                .flex()
                .flex_col()
                .gap(theme::S3)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::S1)
                        .child(ui::check(
                            "backup-pairings",
                            t("ui.settings.backup_pairings"),
                            on,
                            false,
                            move |v, window, cx| {
                                let v = *v;
                                set.update(cx, |b, cx| {
                                    *b = v;
                                    cx.notify();
                                });
                                window.refresh();
                            },
                        ))
                        .child(option_hint("ui.settings.backup_pairings_hint", cx)),
                )
                .into_any_element()
        },
        move |_, cx| save_backup(*pairings.read(cx), cx),
        window,
        cx,
    );
}

/// Asks where the backup goes, then has the core write it -> whether it
/// was saved (the dialog stays after a cancel or a failure)
fn save_backup(pairings: bool, cx: &mut App) -> Task<bool> {
    let pick = host::pick_backup_save_path(BACKUP_FILE_NAME, cx);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let path = match pick.await {
            Ok(Some(p)) => p,
            Ok(None) => return false,
            Err(e) => {
                cx.update(|cx| app::notify(t!("error.backup_failed", e), NoticeKind::Error, cx));
                return false;
            }
        };
        let call = Method::SettingsBackup { path: path.display().to_string(), pairings };
        let task = cx.update(|cx| app::request::<BackupInfo>(call, cx));
        match task.await {
            Ok(_) => {
                cx.update(|cx| app::notify(t("ui.settings.backup_saved"), NoticeKind::Info, cx));
                true
            }
            Err(e) => {
                cx.update(|cx| app::notify(app::error_text(&e), NoticeKind::Error, cx));
                false
            }
        }
    })
}

/// Settings > Restore: the file first, then what is in it and what happens
fn pick_restore(cx: &mut App) {
    let pick = host::pick_backup_open_path(cx);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let path = match pick.await {
            Ok(Some(p)) => p.display().to_string(),
            Ok(None) => return,
            Err(e) => {
                cx.update(|cx| app::notify(t!("ui.settings.restore_failed", e), NoticeKind::Error, cx));
                return;
            }
        };
        let task = cx.update(|cx| app::request::<BackupInfo>(Method::SettingsInspectBackup { path: path.clone() }, cx));
        match task.await {
            Ok(info) => cx.update(|cx| {
                let Some(window) = cx.active_window().or_else(|| cx.windows().into_iter().next()) else { return };
                let _ = window.update(cx, |_, window, cx| ask_restore(path, info, window, cx));
            }),
            Err(e) => cx.update(|cx| app::notify(app::error_text(&e), NoticeKind::Error, cx)),
        }
    })
    .detach();
}

/// What restoring the backup `info` at `path` replaces, and Restore
fn ask_restore(path: String, info: BackupInfo, window: &mut Window, cx: &mut App) {
    dialog::ask(
        Question::new(t("ui.settings.restore_title")).confirm(t("ui.settings.restore_confirm")).warn(),
        move |_, _| {
            let pairings = if info.pairings {
                t("ui.settings.restore_pairings_in")
            } else {
                t("ui.settings.restore_pairings_out")
            };
            div()
                .flex()
                .flex_col()
                .gap(theme::S3)
                .child(div().child(t!("ui.settings.restore_made", &info.created, &info.app_version)))
                .child(div().child(pairings))
                .child(div().min_w_0().child(t("ui.settings.restart_note")))
                .into_any_element()
        },
        move |_, cx| {
            let task = app::request::<serde_json::Value>(Method::SettingsRestore { path: path.clone() }, cx);
            restarting(task, false, cx);
        },
        window,
        cx,
    );
}

/// Settings > Reset all: what goes, with a backup offered first
fn ask_reset(window: &mut Window, cx: &mut App) {
    let mut question =
        Question::new(t("ui.settings.reset_title")).confirm(t("ui.settings.reset_button")).danger().warn();
    question.extra = Some(Extra {
        label: t("ui.settings.reset_backup_first").into(),
        icon: Some(IconName::ArrowDownload),
        on_click: Rc::new(|window, cx| {
            window.close_dialog(cx);
            window.defer(cx, ask_backup);
        }),
    });
    dialog::ask(
        question,
        |_, _| {
            div()
                .flex()
                .flex_col()
                .gap(theme::S3)
                .child(div().min_w_0().child(t("ui.settings.reset_text")))
                .child(div().min_w_0().child(t("ui.settings.restart_note")))
                .into_any_element()
        },
        |_, cx| {
            let task = app::request::<serde_json::Value>(Method::SettingsReset, cx);
            restarting(task, true, cx);
        },
        window,
        cx,
    );
}
/// The core restarts after a restore or reset: a notice, or the error.
/// `reset`: the window's own remembered choices go too.
fn restarting(task: Task<Result<serde_json::Value, ipc::ErrorInfo>>, reset: bool, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| match task.await {
        Ok(_) => cx.update(|cx| {
            if reset {
                crate::ui_state::reset();
            }
            app::notify(t("ui.settings.restarting"), NoticeKind::Info, cx);
        }),
        Err(e) => cx.update(|cx| app::notify(app::error_text(&e), NoticeKind::Error, cx)),
    })
    .detach();
}

/// What there is to know of the release `u` besides its version: how to get
/// it, or how far its installation is
fn update_text(u: &ipc::UpdateInfo, phase: &UpdatePhase, cx: &App) -> String {
    if host::update_from_source(u, cx) {
        return t("ui.update.from_source");
    }
    if !host::offers(cx).update_install {
        return String::new();
    }
    let mb = |bytes: u64| format!("{:.1}", bytes as f64 / 1_048_576.);
    match phase {
        UpdatePhase::Unavailable { reason: UpdateUnavailable::Portable } => t("ui.update.portable"),
        UpdatePhase::Unavailable { reason: UpdateUnavailable::Unsigned } => t("ui.update.unsigned"),
        UpdatePhase::Idle => String::new(),
        UpdatePhase::Downloading { version, downloaded, total } => {
            let version = if version.is_empty() { &u.version } else { version };
            let size = match total {
                Some(total) => format!("{} / {} MB", mb(*downloaded), mb(*total)),
                None => format!("{} MB", mb(*downloaded)),
            };
            t!("ui.update.downloading", version, size)
        }
        UpdatePhase::Waiting { version } => t!("ui.update.waiting", version),
        UpdatePhase::Installing { version } => t!("ui.update.installing", version),
        UpdatePhase::Failed { code, .. } => t!("ui.update.failed", code),
    }
}

/// A failed update check (update.error). The server is checked directly;
/// no GitHub release page is opened or offered as a fallback.
pub fn update_check_failed(message: &Msg, cx: &App) -> impl IntoElement + use<> {
    let text = tm(Some(message));
    let text = if text.is_empty() { t("update.error") } else { text };
    let body: AnyElement = div().child(text).into_any_element();
    ui::banner(BannerKind::Error, Some(t("update.check").into()), Some(body), None, None, cx)
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;

    use super::*;
    use crate::testing::{Harness, snapshot};

    #[test]
    fn island_menu_buttons_match_the_core_catalog() {
        // The tick boxes here, the core's normalization list and the
        // island's own catalog must name the same buttons, or a
        // ticked button silently never appears in the island menu
        let ids: Vec<&str> = ISLAND_MENU_BUTTONS.iter().map(|(id, _)| *id).collect();
        assert_eq!(&ids[..], &ipc::ISLAND_MENU_ACTIONS[..]);
    }

    #[gpui_kit::test]
    fn lm_studio_settings_tests_connection_and_populates_models(cx: &mut TestAppContext) {
        let _guard = host::mock_lm_studio(
            Some(Box::new(|url, key| {
                assert_eq!(url, OLLAMA_BASE_URL);
                assert_eq!(key, "sk-local-test");
                Ok(vec!["qwen2.5-7b-instruct".into(), "gemma-3-12b-it".into()])
            })),
            None,
        );
        let mut s = snapshot();
        s["settings"]["lm_studio_api_key"] = serde_json::json!("sk-local-test");
        let mut h = Harness::start(cx, s);
        let (w, view) = h.open_sized(cx, (900., 3600.), |window, cx| cx.new(|cx| Settings::new(window, cx)));
        cx.update(|cx| view.update(cx, |v, cx| v.select_tab(Tab::Advanced, cx)));
        h.settle(cx);
        h.on(cx, w, |window, cx| window.click("lm-preset-ollama", cx));
        h.on(cx, w, |window, cx| window.click("lm-studio-test", cx));
        cx.read(|cx| {
            let s = view.read(cx);
            assert!(!s.lm_testing);
            assert_eq!(s.lm_status, Some(Ok(2)));
            assert_eq!(s.lm_models, vec!["qwen2.5-7b-instruct", "gemma-3-12b-it"]);
        });
    }

    #[gpui_kit::test]
    fn uninstall_dialog_opens_toggles_cables_and_calls_clean_uninstall(cx: &mut TestAppContext) {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let removed_cables = Arc::new(AtomicBool::new(false));
        let called = Arc::new(AtomicBool::new(false));
        let _guard = host::mock_uninstall(
            Some(Box::new(|| UninstallPlan {
                installed: true,
                service_installed: false,
                drivers_to_restore: false,
                has_cables: true,
            })),
            Some(Box::new({
                let removed_cables = Arc::clone(&removed_cables);
                let called = Arc::clone(&called);
                move |cables| {
                    called.store(true, Ordering::SeqCst);
                    removed_cables.store(cables, Ordering::SeqCst);
                    UninstallOutcome::Declined
                }
            })),
        );
        let mut h = Harness::start(cx, snapshot());
        let (w, view) = h.open_sized(cx, (900., 4200.), |window, cx| cx.new(|cx| Settings::new(window, cx)));
        cx.update(|cx| view.update(cx, |v, cx| v.select_tab(Tab::Advanced, cx)));
        h.settle(cx);
        h.on(cx, w, |window, cx| window.click("uninstall-app", cx));
        h.settle(cx);
        h.on(cx, w, |window, cx| window.click("uninstall-remove-cables", cx));
        h.settle(cx);
        h.on(cx, w, |window, cx| window.click("dialog-confirm", cx));
        h.settle(cx);
        assert!(called.load(Ordering::SeqCst));
        assert!(removed_cables.load(Ordering::SeqCst));
    }

    #[test]
    fn steam_config_values_read_their_quoted_value() {
        let libraries = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\SteamLibrary\"\n\t}\n}\n";
        assert_eq!(vdf_values(libraries, "path"), ["D:\\SteamLibrary"]);
        let manifest = "\"AppState\"\n{\n\t\"appid\"\t\t\"730\"\n\t\"name\"\t\t\"Counter-Strike 2\"\n\t\"installdir\"\t\t\"Counter-Strike Global Offensive\"\n}\n";
        assert_eq!(vdf_value(manifest, "name"), Some("Counter-Strike 2".into()));
        assert_eq!(vdf_value(manifest, "installdir"), Some("Counter-Strike Global Offensive".into()));
        assert_eq!(vdf_value(manifest, "missing"), None);
    }

    #[test]
    fn the_game_executable_is_found_by_name_not_size() {
        // Measured on a real install: the launcher (3.8 MB) and the Unity
        // crash handler outweigh the 0.7 MB game binary beside them
        let goose = vec![
            ("GGDLauncher.exe".into(), 3_800_000),
            ("UnityCrashHandler64.exe".into(), 1_500_000),
            ("Goose Goose Duck.exe".into(), 700_000),
            ("EasyAntiCheat\\EasyAntiCheat_EOS_Setup.exe".into(), 900_000),
        ];
        assert_eq!(pick_game_exe(&goose, "Goose Goose Duck", "Goose Goose Duck"), Some("Goose Goose Duck.exe".into()));
        // A Unity player exe is tiny next to its crash handler
        let unity = vec![("UnityCrashHandler64.exe".into(), 1_100_000), ("MilkGame.exe".into(), 600_000)];
        assert_eq!(
            pick_game_exe(&unity, "Five Hearts Under One Roof", "Five Hearts Under One Roof"),
            Some("MilkGame.exe".into())
        );
        // No candidate survives the helper filter
        assert_eq!(pick_game_exe(&[("unins000.exe".into(), 1)], "Game", "Game"), None);
        assert_eq!(pick_game_exe(&[], "Game", "Game"), None);
    }

    #[test]
    fn deep_game_binaries_win_over_their_stubs() {
        // PUBG: the game lives two folders down in Binaries\Win64; a small
        // ExecPubg stub sharing its name must not win on the name alone
        const MB: u64 = 1_048_576;
        let pubg = vec![
            ("TslGame\\Binaries\\Win64\\TslGame.exe".into(), 241 * MB),
            ("TslGame\\Binaries\\Win64\\TslGame_ZK.exe".into(), 46 * MB),
            ("TslGame\\Binaries\\Win64\\ExecPubg.exe".into(), 8 * MB),
            ("Engine\\Binaries\\Win64\\UnrealCEFSubProcess_3071.exe".into(), 4 * MB),
        ];
        assert_eq!(pick_game_exe(&pubg, "PUBG: BATTLEGROUNDS", "PUBG"), Some("TslGame.exe".into()));
        // An acronym-named binary deep in Win64r (Where Winds Meet = wwm)
        let wwm = vec![
            ("Engine\\Binaries\\Win64r\\wwm.exe".into(), 58 * MB),
            ("Engine\\Binaries\\Win64r\\UniCrashReporter.exe".into(), 3 * MB),
        ];
        assert_eq!(pick_game_exe(&wwm, "Where Winds Meet", "Where Winds Meet"), Some("wwm.exe".into()));
    }

    #[test]
    fn epic_manifests_name_their_launch_executable() {
        let item =
            r#"{"DisplayName":"Some Game","LaunchExecutable":"SomeGame/Binaries/Win64/SomeGame-Win64-Shipping.exe"}"#;
        assert_eq!(epic_manifest(item), Some(("SomeGame-Win64-Shipping.exe".into(), "Some Game".into())));
        assert_eq!(epic_manifest("{}"), None);
        assert_eq!(epic_manifest("not json"), None);
    }

    #[test]
    fn detected_apps_dedupe_by_executable_and_sort_by_name() {
        let apps = vec![
            AudioApp { exe: "cs2.exe".into(), name: "Counter-Strike 2".into() },
            AudioApp { exe: "CS2.EXE".into(), name: "duplicate".into() },
        ];
        let games = vec![("cs2.exe".into(), "Counter-Strike 2".into()), ("hl2.exe".into(), "Half-Life 2".into())];
        assert_eq!(
            merge_detected(apps, games),
            [("cs2.exe".into(), "Counter-Strike 2".into()), ("hl2.exe".into(), "Half-Life 2".into())]
        );
    }
}

#[cfg(test)]
mod interaction_tests;
