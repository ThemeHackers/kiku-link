//! Developer real-hardware verification runner (`dev.verify_hardware`) and
//! automated AFH Auto vs Blend Medium A/B benchmark (`dev.afh_benchmark_*`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ipc::{AfhBenchmarkResult, AfhBenchmarkState, DriverKind, StreamState, VerifyCheck, VerifyReport};

use crate::state::CoreState;

const BENCH_PHASE_SECS: u32 = 15;

struct VerifyInput<'a> {
    winusb_count: usize,
    chosen_adapter: &'a str,
    usb3_warn: bool,
    hub_warn: bool,
    hid_enabled: bool,
    hid_device_count: usize,
    hid_blocked: u64,
    hid_prof: Option<(u64, f32, f32, f32)>,
    streaming: bool,
    codec: Option<&'a str>,
    pkts: u64,
    drops: u64,
    secondary_count: usize,
}

fn build_verify_checks(inp: VerifyInput<'_>) -> Vec<VerifyCheck> {
    let mut checks = Vec::new();

    // 1. WinUSB Adapter readiness
    checks.push(VerifyCheck {
        id: "adapter_winusb".into(),
        name: "Primary Bluetooth Adapter (WinUSB)".into(),
        status: if inp.winusb_count > 0 { "pass" } else { "fail" }.into(),
        detail: if inp.winusb_count > 0 {
            format!("{} WinUSB adapter(s) ready (active: {})", inp.winusb_count, inp.chosen_adapter)
        } else {
            "No WinUSB Bluetooth adapter detected".into()
        },
    });

    // 2. USB topology & 2.4 GHz co-existence
    checks.push(VerifyCheck {
        id: "usb_coexistence".into(),
        name: "USB Port & 2.4 GHz Interference Audit".into(),
        status: if !inp.usb3_warn && !inp.hub_warn { "pass" } else { "warn" }.into(),
        detail: match (inp.usb3_warn, inp.hub_warn) {
            (false, false) => "No USB 3.0 noise or shared-hub 2.4 GHz receiver conflict detected".into(),
            (true, true) => "Adapter on USB 3.0 root hub AND shares hub with 2.4 GHz dongle".into(),
            (true, false) => {
                "Bluetooth adapter plugged into USB 3.0 controller (USB 2.0 extender reduces noise)".into()
            }
            (false, true) => "Bluetooth adapter shares USB hub with a 2.4 GHz wireless dongle".into(),
        },
    });

    // 3. HID Host + Mouse Latency Health
    checks.push(VerifyCheck {
        id: "hid_latency".into(),
        name: "HID Host & Mouse Interval Health".into(),
        status: if !inp.hid_enabled {
            "warn"
        } else if inp.hid_blocked == 0 {
            "pass"
        } else {
            "warn"
        }
        .into(),
        detail: match inp.hid_prof {
            Some((reports, avg_ms, p99_ms, max_ms)) if reports > 0 => format!(
                "{reports} reports | avg {avg_ms:.1} ms, p99 {p99_ms:.1} ms, max {max_ms:.1} ms ({} blocked)",
                inp.hid_blocked
            ),
            _ if inp.hid_enabled => {
                format!("HID host enabled ({} device(s)); move BT mouse to sample latency", inp.hid_device_count)
            }
            _ => "HID host disabled in Settings".into(),
        },
    });

    // 4. Primary Stream & Packet Drops
    let drop_pct = if inp.pkts > 0 { inp.drops as f64 * 100.0 / inp.pkts as f64 } else { 0.0 };
    checks.push(VerifyCheck {
        id: "audio_stream".into(),
        name: "Primary Audio Stream & Drop Rate".into(),
        status: if inp.streaming && drop_pct < 1.0 { "pass" } else { "warn" }.into(),
        detail: if inp.streaming {
            format!(
                "Streaming {} | {} packets, {} drops ({drop_pct:.2}%)",
                inp.codec.unwrap_or("active"),
                inp.pkts,
                inp.drops
            )
        } else {
            "Idle (start streaming to verify live packet loss and USB timing)".into()
        },
    });

    // 5. Multi-Adapter Secondary Streaming Readiness
    checks.push(VerifyCheck {
        id: "multi_adapter".into(),
        name: "Multi-Adapter Secondary Hardware".into(),
        status: if inp.winusb_count >= 2 { "pass" } else { "warn" }.into(),
        detail: if inp.winusb_count >= 2 {
            format!(
                "{} WinUSB adapters available ({} active secondary stream(s))",
                inp.winusb_count, inp.secondary_count
            )
        } else {
            "Only 1 WinUSB adapter found; attach a 2nd Bluetooth dongle to verify concurrent multi-adapter audio".into()
        },
    });

    // 6-7. Field Checklist Prompts (Interactive manual acceptance)
    checks.push(VerifyCheck {
        id: "manual_walk_test".into(),
        name: "[Checklist] Walk Test / Range Stability".into(),
        status: "manual".into(),
        detail: "Play 48 kHz music for 2 min while moving away from PC; confirm smooth recovery without prolonged buffer bloat".into(),
    });
    checks.push(VerifyCheck {
        id: "manual_mouse_drag".into(),
        name: "[Checklist] Simultaneous Mouse + Audio Drag Test".into(),
        status: "manual".into(),
        detail:
            "Move Bluetooth mouse in circles during high-bitrate audio; verify p99 <= 15 ms in HID Latency Profiler"
                .into(),
    });

    checks
}

/// Executes automated host & hardware readiness probes for field verification.
pub fn run_hardware_verify(state: &CoreState) -> VerifyReport {
    let (_, snap) = state.snapshot();
    let settings = state.service.settings();
    let winusb_count = snap.adapter.adapters.iter().filter(|a| a.driver == DriverKind::Winusb).count();
    let chosen_adapter = snap
        .adapter
        .active
        .as_ref()
        .map(|a| a.display_name.clone())
        .or_else(|| {
            snap.adapter
                .adapters
                .iter()
                .find(|a| a.instance_id == settings.adapter_id || a.driver == DriverKind::Winusb)
                .map(|a| if a.display_name.is_empty() { a.device_name.clone() } else { a.display_name.clone() })
        })
        .unwrap_or_else(|| "None".into());
    let audit = snap.wireless_audit.as_ref();
    let hid_prof = state.service.hid_profiler().map(|p| (p.reports, p.avg_ms, p.p99_ms, p.max_ms));
    let blocked = state.service.hid_counts().map_or(0, |c| c.blocked);
    let stats = state.service.stats();
    let pkts = stats.packets_sent.load(Ordering::Relaxed);
    let drops = stats.queue_drops.load(Ordering::Relaxed) + stats.controller_flushes.load(Ordering::Relaxed);

    let checks = build_verify_checks(VerifyInput {
        winusb_count,
        chosen_adapter: &chosen_adapter,
        usb3_warn: audit.is_some_and(|w| w.bt_adapter_usb3),
        hub_warn: audit.is_some_and(|w| w.receivers.iter().any(|r| r.same_hub_as_bt)),
        hid_enabled: settings.hid_host,
        hid_device_count: snap.hid_devices.len(),
        hid_blocked: blocked,
        hid_prof,
        streaming: snap.stream.state == StreamState::Streaming,
        codec: snap.stream.info.as_ref().map(|i| i.codec.as_str()),
        pkts,
        drops,
        secondary_count: snap.secondary_streams.len(),
    });

    VerifyReport { timestamp_ms: unix_ms(), adapter: chosen_adapter, checks }
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

struct BenchInner {
    state: AfhBenchmarkState,
    stop: Arc<AtomicBool>,
    run_id: u64,
}

impl Default for BenchInner {
    fn default() -> Self {
        Self {
            state: AfhBenchmarkState {
                running: false,
                phase: "idle".into(),
                remaining_s: 0,
                auto_result: None,
                blend_result: None,
                error: None,
            },
            stop: Arc::new(AtomicBool::new(false)),
            run_id: 0,
        }
    }
}

#[derive(Default)]
pub struct AfhBenchmark {
    inner: Mutex<BenchInner>,
}

impl Drop for AfhBenchmark {
    fn drop(&mut self) {
        self.stop_signal();
    }
}

impl AfhBenchmark {
    pub fn status(&self) -> AfhBenchmarkState {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).state.clone()
    }

    pub fn stop_signal(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.stop.store(true, Ordering::Release);
        g.state.running = false;
        if matches!(g.state.phase.as_str(), "auto" | "blend_medium") {
            g.state.phase = "idle".into();
            g.state.remaining_s = 0;
        }
    }

    pub fn start(self: &Arc<Self>, core: &Arc<CoreState>) -> AfhBenchmarkState {
        if core.snapshot().1.stream.state != StreamState::Streaming {
            return AfhBenchmarkState {
                running: false,
                phase: "error".into(),
                remaining_s: 0,
                auto_result: None,
                blend_result: None,
                error: Some("Start a stream before running AFH A/B benchmark".into()),
            };
        }
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if g.state.running {
                return g.state.clone();
            }
            g.stop.store(true, Ordering::Release);
            let stop = Arc::new(AtomicBool::new(false));
            g.stop = Arc::clone(&stop);
            g.run_id = g.run_id.wrapping_add(1);
            let run_id = g.run_id;
            g.state = AfhBenchmarkState {
                running: true,
                phase: "auto".into(),
                remaining_s: BENCH_PHASE_SECS * 2,
                auto_result: None,
                blend_result: None,
                error: None,
            };
            let runner = Arc::clone(self);
            let st = Arc::clone(core);
            std::thread::Builder::new()
                .name("afh-bench".into())
                .spawn(move || runner.run_thread(st, stop, run_id))
                .ok();
        }
        self.status()
    }

    fn run_thread(self: Arc<Self>, core: Arc<CoreState>, stop: Arc<AtomicBool>, run_id: u64) {
        let orig_settings = core.service.settings();
        let orig_policy = kikulink_core::afh::effective_policy(&orig_settings.afh, orig_settings.debug_mode).to_owned();

        let auto_res = self.measure_phase(&core, &stop, "auto", "auto", BENCH_PHASE_SECS, BENCH_PHASE_SECS);
        let blend_res = if auto_res.is_some() && !stop.load(Ordering::Acquire) {
            {
                let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if g.run_id != run_id {
                    return;
                }
                g.state.auto_result = auto_res.clone();
                g.state.phase = "blend_medium".into();
            }
            self.measure_phase(&core, &stop, "blend:medium", "blend_medium", BENCH_PHASE_SECS, 0)
        } else {
            None
        };

        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        // If a newer benchmark run superseded this thread, leave its state and live AFH policy intact.
        if g.run_id != run_id {
            return;
        }
        // Always restore the user's configured AFH policy.
        if let Some(h) = core.service.host() {
            h.set_afh_policy(&orig_policy);
        }
        g.state.running = false;
        g.state.remaining_s = 0;
        if let (Some(a), Some(b)) = (auto_res, blend_res) {
            g.state.auto_result = Some(a);
            g.state.blend_result = Some(b);
            g.state.phase = "done".into();
        } else if !stop.load(Ordering::Acquire) {
            g.state.phase = "error".into();
            g.state.error = Some("Stream stopped during AFH A/B benchmark".into());
        } else {
            g.state.phase = "idle".into();
        }
    }

    fn measure_phase(
        &self,
        core: &CoreState,
        stop: &AtomicBool,
        policy: &str,
        label: &str,
        secs: u32,
        trailing_s: u32,
    ) -> Option<AfhBenchmarkResult> {
        let host = core.service.host()?;
        host.set_afh_policy(policy);
        let stats = core.service.stats();
        let base_drops = stats.queue_drops.load(Ordering::Relaxed) + stats.controller_flushes.load(Ordering::Relaxed);

        let mut sum_wait = 0.0f64;
        let mut max_wait = 0.0f32;
        let mut sum_depth = 0.0f64;
        let mut samples = 0u32;

        for step in 0..secs {
            if stop.load(Ordering::Acquire) || core.snapshot().1.stream.state != StreamState::Streaming {
                return None;
            }
            {
                let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                g.state.remaining_s = (secs - step) + trailing_s;
            }
            std::thread::sleep(Duration::from_secs(1));
            let wait_ms = stats.queue_wait_ms.load(Ordering::Relaxed) as f32;
            let depth = stats.queue_depth.load(Ordering::Relaxed) as f64;
            sum_wait += f64::from(wait_ms);
            if wait_ms > max_wait {
                max_wait = wait_ms;
            }
            sum_depth += depth;
            samples += 1;
        }
        let end_drops = stats.queue_drops.load(Ordering::Relaxed) + stats.controller_flushes.load(Ordering::Relaxed);
        Some(AfhBenchmarkResult {
            mode: label.to_string(),
            samples,
            avg_gap_ms: if samples > 0 { (sum_wait / f64::from(samples)) as f32 } else { 0.0 },
            max_gap_ms: max_wait,
            total_drops: end_drops.saturating_sub(base_drops),
            avg_usb_ms: if samples > 0 { (sum_depth / f64::from(samples)) as f32 } else { 0.0 },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status_of<'a>(checks: &'a [VerifyCheck], id: &str) -> &'a str {
        checks.iter().find(|c| c.id == id).map(|c| c.status.as_str()).expect("check id missing")
    }

    #[test]
    fn verify_checks_report_failures_warnings_and_passes() {
        let idle = build_verify_checks(VerifyInput {
            winusb_count: 0,
            chosen_adapter: "None",
            usb3_warn: true,
            hub_warn: true,
            hid_enabled: false,
            hid_device_count: 0,
            hid_blocked: 0,
            hid_prof: None,
            streaming: false,
            codec: None,
            pkts: 0,
            drops: 0,
            secondary_count: 0,
        });
        assert_eq!(idle.len(), 7);
        assert_eq!(status_of(&idle, "adapter_winusb"), "fail");
        assert_eq!(status_of(&idle, "usb_coexistence"), "warn");
        assert_eq!(status_of(&idle, "hid_latency"), "warn");
        assert_eq!(status_of(&idle, "audio_stream"), "warn");
        assert_eq!(status_of(&idle, "multi_adapter"), "warn");
        assert_eq!(status_of(&idle, "manual_walk_test"), "manual");
        assert_eq!(status_of(&idle, "manual_mouse_drag"), "manual");

        let ready = build_verify_checks(VerifyInput {
            winusb_count: 2,
            chosen_adapter: "ASUS BT600",
            usb3_warn: false,
            hub_warn: false,
            hid_enabled: true,
            hid_device_count: 1,
            hid_blocked: 0,
            hid_prof: Some((120, 7.5, 11.2, 14.0)),
            streaming: true,
            codec: Some("LDAC"),
            pkts: 1000,
            drops: 2,
            secondary_count: 1,
        });
        assert_eq!(status_of(&ready, "adapter_winusb"), "pass");
        assert_eq!(status_of(&ready, "usb_coexistence"), "pass");
        assert_eq!(status_of(&ready, "hid_latency"), "pass");
        assert_eq!(status_of(&ready, "audio_stream"), "pass");
        assert_eq!(status_of(&ready, "multi_adapter"), "pass");
    }

    #[test]
    fn verify_checks_flag_high_packet_drop_rate() {
        let high_drops = build_verify_checks(VerifyInput {
            winusb_count: 1,
            chosen_adapter: "UB500",
            usb3_warn: false,
            hub_warn: false,
            hid_enabled: true,
            hid_device_count: 0,
            hid_blocked: 3,
            hid_prof: None,
            streaming: true,
            codec: Some("aptX"),
            pkts: 100,
            drops: 5,
            secondary_count: 0,
        });
        assert_eq!(status_of(&high_drops, "audio_stream"), "warn");
        assert_eq!(status_of(&high_drops, "hid_latency"), "warn");
    }

    #[test]
    fn afh_benchmark_stop_resets_running_phase_only() {
        let bench = AfhBenchmark::default();
        assert_eq!(bench.status().phase, "idle");
        assert!(!bench.status().running);

        {
            let mut g = bench.inner.lock().unwrap();
            g.state.running = true;
            g.state.phase = "auto".into();
            g.state.remaining_s = 20;
        }
        bench.stop_signal();
        let st = bench.status();
        assert!(!st.running);
        assert_eq!(st.phase, "idle");
        assert_eq!(st.remaining_s, 0);

        {
            let mut g = bench.inner.lock().unwrap();
            g.state.phase = "done".into();
        }
        bench.stop_signal();
        assert_eq!(bench.status().phase, "done");
    }
}
