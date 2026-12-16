//! Offscreen pictures of KikuLink Island states for visual layout verification.
//!
//! Enabled only with `--features island-shot` and activated when
//! `KIKULINK_ISLAND_SHOT=<output-dir>` is set. Never touches the live core pipe,
//! single-instance mutex, or desktop focus.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{App, AsyncApp, Bounds, Pixels, QuitMode, Window, px, size};
use ipc::{BudBattery, BudsStatus, NoiseMode, SecondaryStream, Snapshot, StreamState};
use serde_json::{Value, json};
use win_sys::media_session::{MediaNowPlaying, MediaSessionChoice, unix_now_ms};

use crate::window::MediaLayout;

static FAILED: AtomicBool = AtomicBool::new(false);

fn out_dir() -> Option<PathBuf> {
    std::env::var_os("KIKULINK_ISLAND_SHOT").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty())
}

pub fn wanted() -> bool {
    out_dir().is_some()
}

pub fn exit_code() -> i32 {
    i32::from(FAILED.load(Ordering::Relaxed))
}

struct Scenario {
    name: &'static str,
    snap: Snapshot,
    media: Option<MediaNowPlaying>,
    live_kbps: Option<u32>,
    latency_ms: Option<f64>,
    expanded: bool,
    media_expanded: bool,
    media_layout: MediaLayout,
    app_mixer_mode: bool,
    hovered: bool,
    actions_open: bool,
    volume_flash: Option<u8>,
    samples: Vec<u32>,
}

fn base_snapshot(state: StreamState) -> Snapshot {
    let raw = json!({
        "adapter": { "status": "ready", "adapters": [], "le_audio": true },
        "devices": [],
        "scanning": false,
        "stream": {
            "state": "streaming",
            "message": { "key": "status.streaming", "args": [] },
            "profile": "iSUPER SOUND PRO Ultra | LDAC",
            "info": {
                "codec": "LDAC",
                "bitrate_kbps": 672,
                "sample_rate": 48000,
                "channels": 2,
                "bits": 24,
                "source_sample_rate": 48000,
                "source_channels": 2,
                "source_bits": 32,
                "requested_codec": null,
                "requested_in_use": true
            },
            "volume": 64,
            "battery": 90
        },
        "profiles": [],
        "active_profile": "iSUPER SOUND PRO Ultra | LDAC",
        "settings": {
            "language": "th",
            "theme": "dark",
            "ui_style": "glass",
            "glass_backdrop": "acrylic",
            "glass_tone": "neutral",
            "island_enabled": true,
            "island_media": true,
            "island_metrics": ["bitrate", "graph", "codec", "battery", "latency", "loss"],
            "island_menu": ["main", "eq_next", "mic_toggle", "click_through", "disconnect", "off"],
            "start_with_windows": false,
            "start_minimized": false,
            "minimize_to_tray": true,
            "check_updates_on_startup": false,
            "include_prereleases": true,
            "media_keys": true,
            "developer_mode": false,
            "bt_chip_pid": 0,
            "bt_chip_fw_stem": "",
            "afh": "auto",
            "remote_sink": "auto"
        },
        "update": { "checking": false, "current_version": env!("CARGO_PKG_VERSION") },
        "config_dir": ""
    });
    let mut snap: Snapshot = serde_json::from_value(raw).expect("valid demo snapshot");
    snap.stream.state = state;
    if state == StreamState::Idle {
        snap.stream.info = None;
        snap.stream.battery = None;
        snap.stream.buds = None;
    } else {
        snap.stream.buds = Some(BudsStatus {
            left: Some(BudBattery { percent: 91, charging: false }),
            right: Some(BudBattery { percent: 90, charging: false }),
            case: Some(BudBattery { percent: 34, charging: true }),
            noise: Some(NoiseMode::Adaptive),
            noise_raw: Some([1, 5, 0]),
            low_latency: Some(false),
            ldac: Some(true),
            sleep_mode: Some(false),
            multipoint: Some(true),
            firmware: Some("3.0.9 / 3.0.9".into()),
            source: Some("gatt".into()),
            read_only: true,
            ..Default::default()
        });
    }
    snap
}

fn demo_samples() -> Vec<u32> {
    (0..crate::window::GRAPH_SAMPLES)
        .map(|i| match i % 8 {
            0 => 651,
            1 => 672,
            2 => 880,
            3 => 967,
            4 => 740,
            5 => 672,
            6 => 695,
            _ => 665,
        })
        .collect()
}

fn demo_media(playing: bool) -> MediaNowPlaying {
    MediaNowPlaying {
        title: "Lofi Beats to Study & Relax (YouTube)".into(),
        artist: "ChilledCow".into(),
        player_name: "Google Chrome".into(),
        playing,
        can_play_pause: true,
        can_next: true,
        can_previous: true,
        can_seek: true,
        duration_ms: 245_000,
        position_ms: 84_000,
        position_at_ms: unix_now_ms(),
        rate_milli: 1000,
        source_app: "chrome.exe".into(),
        thumbnail: None,
        sessions: vec![
            MediaSessionChoice {
                source_app: "chrome.exe".into(),
                player_name: "Google Chrome".into(),
                title: "Lofi Beats to Study & Relax (YouTube)".into(),
                playing,
            },
            MediaSessionChoice {
                source_app: "Spotify.exe".into(),
                player_name: "Spotify".into(),
                title: "Midnight City".into(),
                playing: false,
            },
        ],
    }
}

fn scenarios() -> Vec<Scenario> {
    let samples = demo_samples();
    let mut snap_secondary = base_snapshot(StreamState::Streaming);
    snap_secondary.secondary_streams.push(SecondaryStream {
        id: "sec-1".into(),
        adapter_id: "usb-2".into(),
        adapter_name: "USB BT 2".into(),
        profile_name: "Secondary".into(),
        device_address: "11:22:33:44:55:66".into(),
        device_name: "Secondary".into(),
        codec: "AAC".into(),
        state: "streaming".into(),
        volume: 60,
        bitrate_kbps: Some(256),
        error: None,
    });
    vec![
        Scenario {
            name: "folded-streaming",
            snap: base_snapshot(StreamState::Streaming),
            media: Some(demo_media(true)),
            live_kbps: Some(672),
            latency_ms: Some(200.0),
            expanded: false,
            media_expanded: false,
            media_layout: MediaLayout::Split,
            app_mixer_mode: false,
            hovered: false,
            actions_open: false,
            volume_flash: None,
            samples: samples.clone(),
        },
        Scenario {
            name: "folded-idle",
            snap: base_snapshot(StreamState::Idle),
            media: None,
            live_kbps: None,
            latency_ms: None,
            expanded: false,
            media_expanded: false,
            media_layout: MediaLayout::Split,
            app_mixer_mode: false,
            hovered: false,
            actions_open: false,
            volume_flash: None,
            samples: Vec::new(),
        },
        Scenario {
            name: "expanded-full-media",
            snap: base_snapshot(StreamState::Streaming),
            media: Some(demo_media(true)),
            live_kbps: Some(672),
            latency_ms: Some(200.0),
            expanded: true,
            media_expanded: false,
            media_layout: MediaLayout::Split,
            app_mixer_mode: false,
            hovered: true,
            actions_open: false,
            volume_flash: None,
            samples: samples.clone(),
        },
        Scenario {
            name: "expanded-media-stage",
            snap: base_snapshot(StreamState::Streaming),
            media: Some(demo_media(true)),
            live_kbps: Some(672),
            latency_ms: Some(200.0),
            expanded: true,
            media_expanded: true,
            media_layout: MediaLayout::Stage,
            app_mixer_mode: true,
            hovered: true,
            actions_open: false,
            volume_flash: None,
            samples: samples.clone(),
        },
        Scenario {
            name: "expanded-media-split",
            snap: base_snapshot(StreamState::Streaming),
            media: Some(demo_media(true)),
            live_kbps: Some(672),
            latency_ms: Some(200.0),
            expanded: true,
            media_expanded: true,
            media_layout: MediaLayout::Split,
            app_mixer_mode: true,
            hovered: true,
            actions_open: false,
            volume_flash: None,
            samples: samples.clone(),
        },
        Scenario {
            name: "expanded-paused-vol",
            snap: snap_secondary,
            media: Some(demo_media(false)),
            live_kbps: Some(990),
            latency_ms: Some(185.0),
            expanded: true,
            media_expanded: false,
            media_layout: MediaLayout::Split,
            app_mixer_mode: false,
            hovered: false,
            actions_open: false,
            volume_flash: Some(72),
            samples: samples.clone(),
        },
        Scenario {
            name: "expanded-menu",
            snap: base_snapshot(StreamState::Streaming),
            media: Some(demo_media(true)),
            live_kbps: Some(672),
            latency_ms: Some(200.0),
            expanded: true,
            media_expanded: false,
            media_layout: MediaLayout::Split,
            app_mixer_mode: false,
            hovered: true,
            actions_open: true,
            volume_flash: None,
            samples: samples.clone(),
        },
        // A track change in flight: several players clear their metadata for
        // a moment, so the watcher reports no media while the card is still
        // the expanded Stage. The size this scenario gets is the shrink the
        // island used to flicker through on every track change.
        Scenario {
            name: "media-stage-transient-nomedia",
            snap: base_snapshot(StreamState::Streaming),
            media: None,
            live_kbps: Some(672),
            latency_ms: Some(200.0),
            expanded: true,
            media_expanded: true,
            media_layout: MediaLayout::Stage,
            app_mixer_mode: true,
            hovered: true,
            actions_open: false,
            volume_flash: None,
            samples: samples.clone(),
        },
        Scenario {
            name: "expanded-transient-nomedia",
            snap: base_snapshot(StreamState::Streaming),
            media: None,
            live_kbps: Some(672),
            latency_ms: Some(200.0),
            expanded: true,
            media_expanded: false,
            media_layout: MediaLayout::Split,
            app_mixer_mode: false,
            hovered: true,
            actions_open: false,
            volume_flash: None,
            samples,
        },
    ]
}

pub fn run() {
    let Some(dir) = out_dir() else { return };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("island-shot: cannot create {}: {e}", dir.display());
        FAILED.store(true, Ordering::Relaxed);
        return;
    }
    gpui_kit::application().with_quit_mode(QuitMode::Explicit).run(move |cx| {
        gpui_kit::init(cx);
        crate::theme::register_fonts(cx);
        crate::state::init_demo(cx);
        cx.spawn(async move |cx: &mut AsyncApp| {
            if let Err(err) = run_all(&dir, cx).await {
                eprintln!("island-shot: {err}");
                FAILED.store(true, Ordering::Relaxed);
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

async fn run_all(dir: &Path, cx: &mut AsyncApp) -> Result<(), String> {
    let list = scenarios();
    let handle = cx.update(|cx| crate::window::open_shot_window(312., 188., cx))?;
    // Allow embedded fonts to finish registering on the first paint.
    cx.background_executor().timer(Duration::from_millis(250)).await;
    for sc in list {
        let name = sc.name;
        cx.update(|cx| {
            crate::state::set_demo_state(sc.snap, sc.media, sc.live_kbps, sc.latency_ms, cx);
            let (w, h) = crate::window::configure_shot(
                crate::window::ShotConfig {
                    expanded: sc.expanded,
                    media_expanded: sc.media_expanded,
                    media_layout: sc.media_layout,
                    app_mixer_mode: sc.app_mixer_mode,
                    hovered: sc.hovered,
                    actions_open: sc.actions_open,
                    volume_flash: sc.volume_flash,
                    samples: &sc.samples,
                },
                cx,
            );
            let _ = handle.update(cx, |_, window, cx| {
                window.resize(size(px(w), px(h)));
                window.bounds_changed(cx);
                // Render one frame now so any cross-fade animation starts immediately.
                window.render_frame(cx);
            });
        });
        // Wait past the 240 ms cross-fade animation so the captured frame is at opacity 1.0.
        cx.background_executor().timer(Duration::from_millis(320)).await;
        let out_base = dir.join(name);
        cx.update(|cx| {
            handle.update(cx, |_, window, cx| capture_window(&out_base, window, cx)).map_err(|e| e.to_string())?
        })?;
        println!("island-shot: wrote {}.png", out_base.display());
    }
    Ok(())
}

fn capture_window(base: &Path, window: &mut Window, cx: &mut App) -> Result<(), String> {
    window.render_frame(cx);
    let image = window.render_to_image().map_err(|e| format!("render_to_image failed: {e:#}"))?;
    let png = base.with_extension("png");
    image.save(&png).map_err(|e| format!("failed to write {}: {e}", png.display()))?;
    let json_path = base.with_extension("json");
    std::fs::write(&json_path, format!("{:#}\n", describe(window)))
        .map_err(|e| format!("failed to write {}: {e}", json_path.display()))
}

fn rect(b: Bounds<Pixels>) -> Value {
    let r = |v: Pixels| (f64::from(f32::from(v)) * 10.).round() / 10.;
    json!([r(b.origin.x), r(b.origin.y), r(b.size.width), r(b.size.height)])
}

fn describe(window: &Window) -> Value {
    let viewport = window.viewport_size();
    let elements: Vec<Value> = window
        .elements()
        .iter()
        .map(|e| {
            let path = e.path().iter().map(ToString::to_string).collect::<Vec<_>>().join("/");
            json!({ "path": path, "bounds": rect(e.bounds()), "visible": e.visible() })
        })
        .collect();
    let past_edge = |b: Bounds<Pixels>| {
        b.left() < px(-0.5)
            || b.top() < px(-0.5)
            || b.right() > viewport.width + px(0.5)
            || b.bottom() > viewport.height + px(0.5)
    };
    let issues: Vec<Value> = window
        .elements()
        .iter()
        .filter(|e| e.visible() && past_edge(e.bounds()))
        .map(|e| {
            let path = e.path().iter().map(ToString::to_string).collect::<Vec<_>>().join("/");
            json!({ "kind": "past_window_edge", "path": path, "bounds": rect(e.bounds()) })
        })
        .collect();
    json!({
        "window": {
            "width": f32::from(viewport.width),
            "height": f32::from(viewport.height),
            "scale": window.scale_factor(),
        },
        "issues": issues,
        "elements": elements,
    })
}
