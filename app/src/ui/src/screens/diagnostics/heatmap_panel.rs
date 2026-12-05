//! Diagnostics > Heat Map:
//! 1. **Bluetooth Proximity Signal Radar & Thermal Heat Map**: scans nearby BLE
//!    advertisers (`diag.bt_survey`), estimates radial distance via Log-Distance
//!    Path Loss with EMA smoothing, renders a concentric thermal density radar
//!    and a detailed device table.
//! 2. **Room Signal Coverage Heat Map (Walk-Test Floor Plan)**: interactive 2D
//!    floor plan where clicking records live Bluetooth RSSI / Link Quality at
//!    any spot in the room and renders an IDW-interpolated coverage heat map
//!    to expose dead zones and optimal adapter placement.

use std::cell::Cell;
use std::f64::consts::TAU;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::Disableable as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AsyncApp, Bounds, ClickEvent, Context, CursorStyle, Div, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Pixels, Render, StatefulInteractiveElement as _,
    Styled as _, Task, WeakEntity, Window, div, px, relative,
};
use ipc::{Method, NearbyBtDevice};
use ui_model::format::mask_identifiers;
use ui_model::heatmap::{
    ProximityZone, RADAR_GRID, RADAR_RINGS_M, ROOM_GRID_H, ROOM_GRID_W, RadarDevice, RoomPreset, RoomSample,
    radar_radius_norm, signal_score_from_br_rssi,
};
use ui_model::i18n::t;
use ui_model::t;
use ui_model::view::charts::Status;

use super::shared::{Link, group, heading, mask, shared, update_shared, want_link};
use crate::app::{self, NoticeKind};
use crate::host;
use crate::theme::{self, ActivePalette as _, Palette};
use crate::ui::charts::{Mark, ViewBox, gauge, plot, status_text};
use crate::ui::{self, BannerKind, ButtonKind, Choice, IconName, icon};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeatMapMode {
    Radar,
    Room,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoomTool {
    RecordPoint,
    MoveAdapter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ManualSignal {
    Strong,
    Fair,
    Weak,
}

impl ManualSignal {
    fn rssi(self) -> i8 {
        match self {
            ManualSignal::Strong => -4,
            ManualSignal::Fair => -18,
            ManualSignal::Weak => -30,
        }
    }
}

const RADAR_BOX: f64 = 420.0;
const RADAR_CENTER: f64 = RADAR_BOX / 2.0;
const RADAR_RADIUS: f64 = 186.0;

const ROOM_W: f64 = 520.0;
const ROOM_H: f64 = 360.0;
const ROOM_PAD_L: f64 = 36.0;
const ROOM_PAD_R: f64 = 16.0;
const ROOM_PAD_T: f64 = 16.0;
const ROOM_PAD_B: f64 = 28.0;
const ROOM_PLOT_W: f64 = ROOM_W - ROOM_PAD_L - ROOM_PAD_R;
const ROOM_PLOT_H: f64 = ROOM_H - ROOM_PAD_T - ROOM_PAD_B;

const AUTO_SCAN_WAIT: Duration = Duration::from_secs(6);

pub struct HeatMapPanel {
    mode: HeatMapMode,
    scanning: bool,
    auto_scan: bool,
    auto_task: Option<Task<()>>,
    selected_addr: Option<String>,
    room_tool: RoomTool,
    manual_signal: ManualSignal,
    room_bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl HeatMapPanel {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> HeatMapPanel {
        want_link(cx);
        cx.observe_global::<super::shared::DiagShared>(|_, cx| cx.notify()).detach();
        HeatMapPanel {
            mode: HeatMapMode::Radar,
            scanning: false,
            auto_scan: false,
            auto_task: None,
            selected_addr: None,
            room_tool: RoomTool::RecordPoint,
            manual_signal: ManualSignal::Strong,
            room_bounds: Rc::new(Cell::new(Bounds::default())),
        }
    }

    fn run_scan(&mut self, cx: &mut Context<Self>) {
        if self.scanning {
            return;
        }
        let seconds = shared(cx).radar_duration;
        self.scanning = true;
        update_shared(cx, |s| s.radar_error = None);
        cx.notify();
        let task = app::request::<Vec<NearbyBtDevice>>(Method::DiagBtSurvey { seconds }, cx);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.scanning = false;
                match result {
                    Ok(list) => update_shared(cx, |s| s.radar.ingest(&list)),
                    // A failed round says why and waits for the next one: the
                    // switch stays as the user set it (the adapter may come
                    // back, the radio may be free again)
                    Err(e) => update_shared(cx, |s| s.radar_error = Some(app::error_text(&e))),
                }
                if this.auto_scan {
                    this.schedule_auto_scan(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_auto_scan(&mut self, on: bool, cx: &mut Context<Self>) {
        self.auto_scan = on;
        self.auto_task = None;
        if on && !self.scanning {
            self.run_scan(cx);
        }
        cx.notify();
    }

    fn schedule_auto_scan(&mut self, cx: &mut Context<Self>) {
        self.auto_task = Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(AUTO_SCAN_WAIT).await;
            let _ = this.update(cx, |this, cx| {
                if this.auto_scan && !this.scanning {
                    this.run_scan(cx);
                }
            });
        }));
    }

    fn on_room_click(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let b = self.room_bounds.get();
        let (bw, bh) = (f64::from(b.size.width), f64::from(b.size.height));
        if bw <= 0.0 || bh <= 0.0 {
            return;
        }
        let vx = f64::from(ev.position.x - b.origin.x) * ROOM_W / bw;
        let vy = f64::from(ev.position.y - b.origin.y) * ROOM_H / bh;
        let nx = ((vx - ROOM_PAD_L) / ROOM_PLOT_W).clamp(0.0, 1.0);
        let ny = ((vy - ROOM_PAD_T) / ROOM_PLOT_H).clamp(0.0, 1.0);
        if vx < ROOM_PAD_L || vx > ROOM_PAD_L + ROOM_PLOT_W || vy < ROOM_PAD_T || vy > ROOM_PAD_T + ROOM_PLOT_H {
            return;
        }

        match self.room_tool {
            RoomTool::MoveAdapter => {
                update_shared(cx, |s| s.room_map.set_adapter_pos(nx, ny));
            }
            RoomTool::RecordPoint => {
                let link = Link::read(cx);
                let live = link.live();
                let (score, rssi_label, lq) = if let Some(rssi) = live.and_then(|s| s.rssi) {
                    let lq = live.and_then(|s| s.link_details.as_deref()).and_then(|d| d.link_quality);
                    (signal_score_from_br_rssi(rssi), format!("{rssi:+} dB"), lq)
                } else {
                    let r = self.manual_signal.rssi();
                    (signal_score_from_br_rssi(r), format!("{r:+} dB (manual)"), None)
                };
                update_shared(cx, |s| {
                    s.room_map.add_sample(RoomSample {
                        x: nx,
                        y: ny,
                        signal_score: score,
                        rssi_label,
                        link_quality: lq,
                    });
                });
            }
        }
        cx.notify();
    }

    fn export_room_csv(&mut self, cx: &mut Context<Self>) {
        let csv = shared(cx).room_map.export_csv();
        let task = host::save_text_file("KikuLink Room HeatMap.csv", csv, cx);
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            if let Err(e) = task.await {
                cx.update(|cx| app::notify(t!("eq.export_failed", e), NoticeKind::Error, cx));
            }
        })
        .detach();
    }

    fn render_radar(&mut self, cx: &mut Context<Self>) -> Div {
        let p = *cx.palette();
        let state = shared(cx);
        let devices = state.radar.devices().to_vec();
        let counts = state.radar.zone_counts();
        let grid = state.radar.thermal_grid();
        let duration = state.radar_duration;
        let radar_error = state.radar_error.clone();
        let scans_completed = state.radar.scans_completed;
        let hide_addr = mask(cx);
        let selected =
            self.selected_addr.as_deref().and_then(|addr| devices.iter().find(|d| d.address == addr)).cloned();

        let controls = group(cx)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(theme::S3)
                    .child(heading(t("ui.heatmap.radar_title")))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(theme::S2)
                            .child(ui::segmented(
                                "radar-duration",
                                &duration,
                                vec![Choice::new(3u32, "3s"), Choice::new(5u32, "5s"), Choice::new(8u32, "8s")],
                                |v: &u32, _, cx| {
                                    let v = *v;
                                    update_shared(cx, |s| s.radar_duration = v);
                                },
                            ))
                            .child(
                                ui::button("bt-radar-scan", t("ui.heatmap.scan"), ButtonKind::Strong)
                                    .icon(icon(IconName::Search))
                                    .loading(self.scanning)
                                    .disabled(self.scanning)
                                    .on_click(cx.listener(|this, _, _, cx| this.run_scan(cx))),
                            )
                            .child(
                                ui::button("bt-radar-clear", t("ui.heatmap.clear"), ButtonKind::Default)
                                    .icon(icon(IconName::Delete))
                                    .disabled(devices.is_empty())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.selected_addr = None;
                                        update_shared(cx, |s| s.radar.clear());
                                    })),
                            ),
                    ),
            )
            .child(ui::toggle(
                "bt-radar-auto",
                t("ui.heatmap.auto_scan"),
                Some(t("ui.heatmap.auto_scan_hint").into()),
                self.auto_scan,
                false,
                cx.listener(|this, v: &bool, _, cx| this.set_auto_scan(*v, cx)),
                cx,
            ))
            .when_some(radar_error, |d, e| {
                d.child(ui::banner(BannerKind::Error, None, Some(div().child(e).into_any_element()), None, None, cx))
            });

        // Build radar canvas marks (thermal cells + rings + crosshairs)
        let mut marks = Vec::new();
        let cell_w = (2.0 * RADAR_RADIUS) / RADAR_GRID as f64;
        for row in 0..RADAR_GRID {
            for col in 0..RADAR_GRID {
                let heat = grid[row * RADAR_GRID + col];
                if heat < 0.04 {
                    continue;
                }
                let x = RADAR_CENTER - RADAR_RADIUS + col as f64 * cell_w;
                let y = RADAR_CENTER - RADAR_RADIUS + row as f64 * cell_w;
                marks.push(Mark::Rect {
                    x,
                    y,
                    w: cell_w + 0.6,
                    h: cell_w + 0.6,
                    fill: thermal_density_color(heat, &p),
                    stroke: None,
                });
            }
        }
        // Concentric distance rings
        for &r_m in &RADAR_RINGS_M {
            let r = radar_radius_norm(r_m) * RADAR_RADIUS;
            marks.push(Mark::Line {
                points: circle_points(RADAR_CENTER, RADAR_CENTER, r, 64),
                color: p.border,
                width: 1.0,
                dashed: r_m < 15.0,
            });
        }
        // Crosshairs
        marks.push(Mark::Line {
            points: vec![(RADAR_CENTER - RADAR_RADIUS, RADAR_CENTER), (RADAR_CENTER + RADAR_RADIUS, RADAR_CENTER)],
            color: Hsla { a: 0.45, ..p.border },
            width: 1.0,
            dashed: true,
        });
        marks.push(Mark::Line {
            points: vec![(RADAR_CENTER, RADAR_CENTER - RADAR_RADIUS), (RADAR_CENTER, RADAR_CENTER + RADAR_RADIUS)],
            color: Hsla { a: 0.45, ..p.border },
            width: 1.0,
            dashed: true,
        });

        let ring_labels = RADAR_RINGS_M.iter().map(|&r_m| {
            let y_frac = (RADAR_CENTER - radar_radius_norm(r_m) * RADAR_RADIUS) / RADAR_BOX;
            div()
                .absolute()
                .left(relative(0.515))
                .top(relative(y_frac as f32))
                .mt(px(-8.))
                .text_size(px(10.))
                .text_color(p.text_3)
                .child(format!("{}m", r_m as u32))
        });

        let blips = devices.iter().enumerate().map(|(i, dev)| {
            let (dx, dy) = dev.xy();
            let px_x = (RADAR_CENTER + dx * RADAR_RADIUS) / RADAR_BOX;
            let px_y = (RADAR_CENTER + dy * RADAR_RADIUS) / RADAR_BOX;
            let is_sel = self.selected_addr.as_deref() == Some(dev.address.as_str());
            let base_col = zone_color(dev.zone, &p);
            let alpha = (1.0 - dev.stale_scans as f32 * 0.22).clamp(0.3, 1.0);
            let dot_col = Hsla { a: alpha, ..base_col };
            let addr = dev.address.clone();
            let sz = if is_sel { 15.0 } else { 11.0 };
            div()
                .id(("radar-blip", i))
                .absolute()
                .left(relative(px_x as f32))
                .top(relative(px_y as f32))
                .ml(px(-sz / 2.0))
                .mt(px(-sz / 2.0))
                .w(px(sz))
                .h(px(sz))
                .rounded_full()
                .bg(dot_col)
                .border_2()
                .border_color(if is_sel { p.text } else { p.surface })
                .cursor(CursorStyle::PointingHand)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.selected_addr = Some(addr.clone());
                    cx.notify();
                }))
        });

        // Center PC anchor badge
        let pc_dot = div()
            .absolute()
            .left(relative(0.5))
            .top(relative(0.5))
            .ml(px(-14.))
            .mt(px(-14.))
            .w(px(28.))
            .h(px(28.))
            .rounded_full()
            .bg(p.accent_fill)
            .border_2()
            .border_color(p.surface)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(10.))
            .font_weight(FontWeight::BOLD)
            .text_color(p.on_accent)
            .child("PC");

        let radar_canvas = div()
            .relative()
            .w(px(360.))
            .h(px(360.))
            .flex_none()
            .rounded(theme::RADIUS)
            .bg(p.surface_2)
            .border_1()
            .border_color(p.border)
            .child(plot(ViewBox::new(0.0, 0.0, RADAR_BOX, RADAR_BOX), marks, None).size_full())
            .children(ring_labels)
            .child(pc_dot)
            .children(blips);

        let zone_card = |zone: ProximityZone, count: usize| {
            let col = zone_color(zone, &p);
            div()
                .flex_1()
                .min_w(px(108.))
                .px(theme::S3)
                .py(theme::S2)
                .rounded(theme::RADIUS)
                .bg(p.surface_2)
                .border_1()
                .border_color(p.border)
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(theme::FS_SMALL).text_color(p.text_2).child(t(zone.label_key())))
                .child(
                    div()
                        .text_size(theme::FS_LARGE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(col)
                        .child(count.to_string()),
                )
        };

        let inspector = selected.map(|d| device_inspector(&d, hide_addr, cx));

        let radar_card = group(cx).child(
            div().flex().flex_wrap().items_start().gap(theme::S4).child(radar_canvas).child(
                div()
                    .flex_1()
                    .min_w(px(220.))
                    .flex()
                    .flex_col()
                    .gap(theme::S3)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(theme::S2)
                            .child(zone_card(ProximityZone::Immediate, counts.immediate))
                            .child(zone_card(ProximityZone::Near, counts.near))
                            .child(zone_card(ProximityZone::Medium, counts.medium))
                            .child(zone_card(ProximityZone::Far, counts.far)),
                    )
                    .when_some(inspector, |d, card| d.child(card))
                    .when(self.selected_addr.is_none() && !devices.is_empty(), |d| {
                        d.child(ui::muted(t("ui.heatmap.select_hint"), cx))
                    })
                    .when(devices.is_empty(), |d| {
                        d.child(ui::muted(
                            if scans_completed == 0 {
                                t("ui.heatmap.radar_empty_start")
                            } else {
                                t("ui.heatmap.radar_empty_none")
                            },
                            cx,
                        ))
                    })
                    .child(ui::hint(t("ui.heatmap.physics_note"), cx)),
            ),
        );

        let list_card = group(cx)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(heading(t("ui.heatmap.devices_heading")))
                    .child(ui::muted(t!("ui.heatmap.device_count", devices.len()), cx)),
            )
            .child(if devices.is_empty() {
                ui::muted(t("ui.heatmap.radar_empty_none"), cx)
            } else {
                radar_table(&devices, self.selected_addr.as_deref(), hide_addr, cx)
            });

        div().flex().flex_col().gap(theme::S4).child(controls).child(radar_card).child(list_card)
    }

    fn render_room(&mut self, cx: &mut Context<Self>) -> Div {
        let p = *cx.palette();
        let link = Link::read(cx);
        let live_rssi = link.live().and_then(|s| s.rssi);
        let room = shared(cx).room_map.clone();
        let (w_m, h_m) = room.dimensions_m();
        let (grid, stats) = room.compute_grid();

        let controls = group(cx)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(theme::S3)
                    .child(heading(t("ui.heatmap.room_title")))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(theme::S2)
                            .child(ui::segmented(
                                "room-preset",
                                &room.preset,
                                vec![
                                    Choice::new(RoomPreset::Small, t(RoomPreset::Small.label_key())),
                                    Choice::new(RoomPreset::Medium, t(RoomPreset::Medium.label_key())),
                                    Choice::new(RoomPreset::Large, t(RoomPreset::Large.label_key())),
                                ],
                                |v: &RoomPreset, _, cx| {
                                    let v = *v;
                                    update_shared(cx, |s| s.room_map.preset = v);
                                },
                            ))
                            .child(
                                ui::button("room-undo", t("ui.heatmap.undo"), ButtonKind::Default)
                                    .icon(icon(IconName::ArrowReset))
                                    .disabled(room.samples.is_empty())
                                    .on_click(|_, _, cx| update_shared(cx, |s| s.room_map.undo())),
                            )
                            .child(
                                ui::button("room-clear", t("ui.heatmap.clear"), ButtonKind::Default)
                                    .icon(icon(IconName::Delete))
                                    .disabled(room.samples.is_empty())
                                    .on_click(|_, _, cx| update_shared(cx, |s| s.room_map.clear())),
                            )
                            .child(
                                ui::button("room-export", t("ui.heatmap.export_csv"), ButtonKind::Default)
                                    .icon(icon(IconName::ArrowDownload))
                                    .disabled(room.samples.is_empty())
                                    .on_click(cx.listener(|this, _, _, cx| this.export_room_csv(cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(theme::S3)
                    .child(ui::segmented(
                        "room-tool",
                        &self.room_tool,
                        vec![
                            Choice::new(RoomTool::RecordPoint, t("ui.heatmap.tool_record")),
                            Choice::new(RoomTool::MoveAdapter, t("ui.heatmap.tool_move_pc")),
                        ],
                        cx.listener(|this, v: &RoomTool, _, cx| {
                            this.room_tool = *v;
                            cx.notify();
                        }),
                    ))
                    .child(if let Some(rssi) = live_rssi {
                        div()
                            .px(theme::S2)
                            .py(px(3.))
                            .rounded(theme::RADIUS)
                            .bg(theme::mix(p.surface_2, p.good, 0.16))
                            .text_size(theme::FS_SMALL)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.good_text)
                            .child(t!("ui.heatmap.live_rssi_badge", format!("{rssi:+} dB")))
                            .into_any_element()
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::S2)
                            .child(
                                div()
                                    .text_size(theme::FS_SMALL)
                                    .text_color(p.text_2)
                                    .child(t("ui.heatmap.offline_signal")),
                            )
                            .child(ui::segmented(
                                "room-manual-signal",
                                &self.manual_signal,
                                vec![
                                    Choice::new(ManualSignal::Strong, t("ui.heatmap.sig_strong")),
                                    Choice::new(ManualSignal::Fair, t("ui.heatmap.sig_fair")),
                                    Choice::new(ManualSignal::Weak, t("ui.heatmap.sig_weak")),
                                ],
                                cx.listener(|this, v: &ManualSignal, _, cx| {
                                    this.manual_signal = *v;
                                    cx.notify();
                                }),
                            ))
                            .into_any_element()
                    }),
            )
            .child(ui::hint(t("ui.heatmap.room_hint"), cx));

        // Build 2D IDW heat map marks
        let mut marks = Vec::new();
        // Floor plan background border
        marks.push(Mark::Rect {
            x: ROOM_PAD_L,
            y: ROOM_PAD_T,
            w: ROOM_PLOT_W,
            h: ROOM_PLOT_H,
            fill: p.surface_2,
            stroke: Some((p.border, 1.5)),
        });

        let cw = ROOM_PLOT_W / ROOM_GRID_W as f64;
        let ch = ROOM_PLOT_H / ROOM_GRID_H as f64;
        for row in 0..ROOM_GRID_H {
            for col in 0..ROOM_GRID_W {
                if let Some((score, alpha)) = grid[row * ROOM_GRID_W + col] {
                    marks.push(Mark::Rect {
                        x: ROOM_PAD_L + col as f64 * cw,
                        y: ROOM_PAD_T + row as f64 * ch,
                        w: cw + 0.5,
                        h: ch + 0.5,
                        fill: coverage_heat_color(score, alpha, &p),
                        stroke: None,
                    });
                }
            }
        }

        // 1-meter interior grid lines
        let x_steps = w_m.round() as usize;
        for m in 1..x_steps {
            let x = ROOM_PAD_L + (m as f64 / w_m) * ROOM_PLOT_W;
            marks.push(Mark::Line {
                points: vec![(x, ROOM_PAD_T), (x, ROOM_PAD_T + ROOM_PLOT_H)],
                color: Hsla { a: 0.35, ..p.border },
                width: 1.0,
                dashed: true,
            });
        }
        let y_steps = h_m.round() as usize;
        for m in 1..y_steps {
            let y = ROOM_PAD_T + (m as f64 / h_m) * ROOM_PLOT_H;
            marks.push(Mark::Line {
                points: vec![(ROOM_PAD_L, y), (ROOM_PAD_L + ROOM_PLOT_W, y)],
                color: Hsla { a: 0.35, ..p.border },
                width: 1.0,
                dashed: true,
            });
        }

        // Adapter marker
        let ax = (ROOM_PAD_L + room.adapter_pos.0 * ROOM_PLOT_W) / ROOM_W;
        let ay = (ROOM_PAD_T + room.adapter_pos.1 * ROOM_PLOT_H) / ROOM_H;
        let pc_marker = div()
            .absolute()
            .left(relative(ax as f32))
            .top(relative(ay as f32))
            .ml(px(-15.))
            .mt(px(-15.))
            .w(px(30.))
            .h(px(30.))
            .rounded_full()
            .bg(p.accent_fill)
            .border_2()
            .border_color(p.surface)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(10.))
            .font_weight(FontWeight::BOLD)
            .text_color(p.on_accent)
            .child("PC");

        // Sample point pins
        let pins = room.samples.iter().enumerate().map(|(i, s)| {
            let sx = (ROOM_PAD_L + s.x * ROOM_PLOT_W) / ROOM_W;
            let sy = (ROOM_PAD_T + s.y * ROOM_PLOT_H) / ROOM_H;
            let pin_color = coverage_heat_color(s.signal_score, 1.0, &p);
            div()
                .absolute()
                .left(relative(sx as f32))
                .top(relative(sy as f32))
                .ml(px(-10.))
                .mt(px(-10.))
                .w(px(20.))
                .h(px(20.))
                .rounded_full()
                .bg(pin_color)
                .border_2()
                .border_color(p.surface)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.))
                .font_weight(FontWeight::BOLD)
                .text_color(p.surface)
                .child((i + 1).to_string())
        });

        let floor_canvas = div()
            .id("room-heatmap-canvas")
            .relative()
            .w_full()
            .max_w(px(620.))
            .aspect_ratio((ROOM_W / ROOM_H) as f32)
            .cursor(CursorStyle::Crosshair)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| this.on_room_click(ev, cx)),
            )
            .child(plot(ViewBox::new(0.0, 0.0, ROOM_W, ROOM_H), marks, Some(self.room_bounds.clone())).size_full())
            .child(
                div()
                    .absolute()
                    .left(relative((ROOM_PAD_L / ROOM_W) as f32))
                    .bottom(px(4.))
                    .text_size(px(11.))
                    .text_color(p.text_3)
                    .child(format!("{w_m:.0} m × {h_m:.0} m")),
            )
            .child(pc_marker)
            .children(pins);

        let stat_pill = |label: String, pct: u8, st: Status| {
            let col = status_text(st, &p);
            div()
                .flex_1()
                .min_w(px(120.))
                .px(theme::S3)
                .py(theme::S2)
                .rounded(theme::RADIUS)
                .bg(p.surface_2)
                .border_1()
                .border_color(p.border)
                .flex()
                .flex_col()
                .gap(theme::S1)
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .text_size(theme::FS_SMALL)
                        .child(div().text_color(p.text_2).child(label))
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(col).child(format!("{pct}%"))),
                )
                .child(gauge(Some(f64::from(pct) / 100.0), Some(st), cx))
        };

        let floor_card = group(cx).child(floor_canvas).child(
            div()
                .flex()
                .flex_wrap()
                .gap(theme::S3)
                .child(stat_pill(t("ui.heatmap.cov_strong"), stats.strong_pct, Status::Good))
                .child(stat_pill(t("ui.heatmap.cov_fair"), stats.fair_pct, Status::Warn))
                .child(stat_pill(t("ui.heatmap.cov_weak"), stats.weak_pct, Status::Bad)),
        );

        div().flex().flex_col().gap(theme::S4).child(controls).child(floor_card)
    }
}

impl Render for HeatMapPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let switcher = div().flex().child(ui::segmented(
            "heatmap-mode",
            &self.mode,
            vec![
                Choice::new(HeatMapMode::Radar, t("ui.heatmap.mode_radar")),
                Choice::new(HeatMapMode::Room, t("ui.heatmap.mode_room")),
            ],
            cx.listener(|this, v: &HeatMapMode, _, cx| {
                this.mode = *v;
                cx.notify();
            }),
        ));

        let body = match self.mode {
            HeatMapMode::Radar => self.render_radar(cx),
            HeatMapMode::Room => self.render_room(cx),
        };
        div().flex().flex_col().gap(theme::S4).child(switcher).child(body)
    }
}

fn circle_points(cx: f64, cy: f64, r: f64, segments: usize) -> Vec<(f64, f64)> {
    (0..=segments)
        .map(|i| {
            let a = (i as f64 / segments as f64) * TAU;
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

fn zone_color(z: ProximityZone, p: &Palette) -> Hsla {
    match z {
        ProximityZone::Immediate => p.good,
        ProximityZone::Near => p.chart_1,
        ProximityZone::Medium => p.warn,
        ProximityZone::Far => p.text_3,
    }
}

fn thermal_density_color(heat: f32, p: &Palette) -> Hsla {
    let base = if heat < 0.35 {
        p.chart_1
    } else if heat < 0.7 {
        theme::mix(p.chart_1, p.warn, (heat - 0.35) / 0.35)
    } else {
        theme::mix(p.warn, p.bad, ((heat - 0.7) / 0.3).min(1.0))
    };
    Hsla { a: (0.08 + 0.44 * heat).min(0.55), ..base }
}

fn coverage_heat_color(score: f32, alpha: f32, p: &Palette) -> Hsla {
    let base = if score >= 0.65 {
        p.good
    } else if score >= 0.35 {
        theme::mix(p.warn, p.good, (score - 0.35) / 0.30)
    } else {
        theme::mix(p.bad, p.warn, (score / 0.35).clamp(0.0, 1.0))
    };
    Hsla { a: alpha, ..base }
}

fn display_device_name(d: &RadarDevice) -> String {
    if !d.name.is_empty() {
        return d.name.clone();
    }
    match d.vendor {
        Some(v) => format!("{v} ({})", t(d.category_key)),
        None => t("device.name_unknown"),
    }
}

fn display_addr(addr: &str, hide: bool) -> String {
    if hide { mask_identifiers(addr) } else { addr.to_owned() }
}

fn device_inspector(d: &RadarDevice, hide_addr: bool, cx: &App) -> Div {
    let p = cx.palette();
    let col = zone_color(d.zone, p);
    let tx = d.tx_power.map_or_else(|| "–".to_owned(), |v| format!("{v:+} dBm"));
    div()
        .flex()
        .flex_col()
        .gap(theme::S1)
        .px(theme::S3)
        .py(theme::S2)
        .rounded(theme::RADIUS)
        .bg(p.surface_2)
        .border_1()
        .border_color(col)
        .text_size(theme::FS_SMALL)
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .gap(theme::S2)
                .child(div().font_weight(FontWeight::SEMIBOLD).child(display_device_name(d)))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(col).child(t(d.zone.label_key()))),
        )
        .child(div().text_color(p.text_2).child(format!(
            "RSSI {:.0} dBm ({}..{} dBm, {}x) · TX {} · ~{:.1} m",
            d.rssi_ema, d.rssi_min, d.rssi_max, d.samples, tx, d.distance_m
        )))
        .child(div().text_color(p.text_3).child(format!(
            "{} · {} · {}",
            d.vendor.unwrap_or("–"),
            t(d.category_key),
            display_addr(&d.address, hide_addr)
        )))
}

fn radar_table(
    devices: &[RadarDevice],
    selected: Option<&str>,
    hide_addr: bool,
    cx: &mut Context<HeatMapPanel>,
) -> Div {
    let p = *cx.palette();
    let cell = |text: String, muted: bool| {
        div()
            .flex_1()
            .min_w_0()
            .px(theme::S2)
            .py(theme::S1)
            .truncate()
            .when(muted, |d| d.text_color(p.text_2))
            .child(text)
    };
    let line = || div().flex().border_b_1().border_color(p.border);
    div()
        .flex()
        .flex_col()
        .text_size(theme::FS_SMALL)
        .child(
            line()
                .font_weight(FontWeight::SEMIBOLD)
                .child(cell(t("ui.heatmap.col_device"), false))
                .child(cell(t("ui.heatmap.col_type"), false))
                .child(cell(t("ui.radio.signal"), false))
                .child(cell(t("ui.heatmap.col_distance"), false))
                .child(cell(t("ui.heatmap.col_zone"), false)),
        )
        .children(devices.iter().enumerate().map(|(i, d)| {
            let is_sel = selected == Some(d.address.as_str());
            let addr = d.address.clone();
            let col = zone_color(d.zone, &p);
            line()
                .id(("radar-row", i))
                .cursor(CursorStyle::PointingHand)
                .when(is_sel, |row| row.bg(p.surface_2))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.selected_addr = Some(addr.clone());
                    cx.notify();
                }))
                .child(cell(
                    format!("{} ({})", display_device_name(d), display_addr(&d.address, hide_addr)),
                    d.name.is_empty(),
                ))
                .child(cell(
                    match d.vendor {
                        Some(v) => format!("{v} · {}", t(d.category_key)),
                        None => t(d.category_key),
                    },
                    true,
                ))
                .child(cell(format!("{:.0} dBm", d.rssi_ema), false))
                .child(cell(format!("~{:.1} m", d.distance_m), false))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(theme::S2)
                        .py(theme::S1)
                        .truncate()
                        .text_color(col)
                        .child(t(d.zone.label_key())),
                )
        }))
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext};
    use serde_json::json;

    use super::*;
    use crate::testing::{Answer, Harness, click_at, snapshot};

    #[gpui_kit::test]
    fn radar_scan_populates_devices_and_room_walk_test_records_samples(cx: &mut TestAppContext) {
        let mut h = Harness::start(cx, snapshot());
        h.answer(
            "diag.bt_survey",
            Answer::Ok(json!([
                {
                    "address": "AA:BB:CC:DD:EE:01",
                    "name": "Sony WH-1000XM5",
                    "rssi": -50,
                    "rssi_min": -53,
                    "rssi_max": -48,
                    "samples": 5,
                    "tx_power": 0,
                    "company_id": 0x012D,
                    "appearance": 0x0942,
                    "random": false,
                    "connectable": true
                },
                {
                    "address": "AA:BB:CC:DD:EE:02",
                    "name": "MX Keys",
                    "rssi": -68,
                    "rssi_min": -70,
                    "rssi_max": -65,
                    "samples": 3,
                    "tx_power": -4,
                    "company_id": 0x01DA,
                    "appearance": 0x03C1,
                    "random": true,
                    "connectable": true
                }
            ])),
        );
        let (w, panel) = h.open_sized(cx, (960., 1000.), |window, cx| cx.new(|cx| HeatMapPanel::new(window, cx)));

        // Trigger proximity scan
        h.on(cx, w, |window, cx| window.click("bt-radar-scan", cx));
        assert_eq!(h.calls("diag.bt_survey").len(), 1);
        assert_eq!(cx.read(|cx| shared(cx).radar.devices().len()), 2);

        // Switch to Room Coverage mode and record a walk-test measurement point on the canvas
        h.on(cx, w, |_, cx| {
            panel.update(cx, |p, cx| {
                p.mode = HeatMapMode::Room;
                cx.notify();
            });
        });
        let center = cx.read(|cx| panel.read(cx).room_bounds.get().center());
        h.on(cx, w, |window, cx| click_at(window, center, cx));
        assert_eq!(cx.read(|cx| shared(cx).room_map.samples.len()), 1);

        // Undo removes the sample
        h.on(cx, w, |window, cx| window.click("room-undo", cx));
        assert_eq!(cx.read(|cx| shared(cx).room_map.samples.len()), 0);
    }

    /// A round that failed (a stack that could not start, the radio busy)
    /// shows the error and waits for the next one: the continuous scan is the
    /// user's choice, so it does not switch itself off under their hand
    #[gpui_kit::test]
    fn a_failed_survey_keeps_the_continuous_scan_on(cx: &mut TestAppContext) {
        let mut h = Harness::start(cx, snapshot());
        h.answer("diag.bt_survey", Answer::Err("adapter.init_failed".into()));
        let (w, panel) = h.open_sized(cx, (960., 1000.), |window, cx| cx.new(|cx| HeatMapPanel::new(window, cx)));

        h.on(cx, w, |window, cx| window.click("bt-radar-auto", cx));
        assert_eq!(h.calls("diag.bt_survey").len(), 1, "the switch started a scan");
        assert!(cx.read(|cx| panel.read(cx).auto_scan), "the switch stays on after a failed round");
        assert!(cx.read(|cx| shared(cx).radar_error.is_some()), "the error is shown");
        assert!(cx.read(|cx| panel.read(cx).auto_task.is_some()), "the next round is scheduled");
    }
}
