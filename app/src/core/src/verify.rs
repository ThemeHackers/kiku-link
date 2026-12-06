//! Developer real-hardware verification runner (`dev.verify_hardware`) and
//! automated AFH Auto vs Blend Medium A/B benchmark (`dev.afh_benchmark_*`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ipc::{AfhBenchmarkResult, AfhBenchmarkState, DriverKind, StreamState, VerifyCheck, VerifyReport};

use crate::state::CoreState;

const BENCH_PHASE_SECS: u32 = 15;

/// Executes automated host & hardware readiness probes for field verification.
pub fn run_hardware_verify(state: &CoreState) -> VerifyReport {
    let (_, snap) = state.snapshot();
    let settings = state.service.settings();
    let mut checks = Vec::new();

    // 1. WinUSB Adapter readiness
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
    checks.push(VerifyCheck {
        id: "adapter_winusb".into(),
        name: "Primary Bluetooth Adapter (WinUSB)".into(),
        status: if winusb_count > 0 { "pass" } else { "fail" }.into(),
        detail: if winusb_count > 0 {
            format!("{winusb_count} WinUSB adapter(s) ready (active: {chosen_adapter})")
        } else {
            "No WinUSB Bluetooth adapter detected".into()
        },
    });

    // 2. USB topology & 2.4 GHz co-existence
    let audit = snap.wireless_audit.as_ref();
    let usb3_warn = audit.is_some_and(|w| w.bt_adapter_usb3);
    let hub_warn = audit.is_some_and(|w| w.receivers.iter().any(|r| r.same_hub_as_bt));
    checks.push(VerifyCheck {
        id: "usb_coexistence".into(),
        name: "USB Port & 2.4 GHz Interference Audit".into(),
        status: if !usb3_warn && !hub_warn { "pass" } else { "warn" }.into(),
        detail: match (usb3_warn, hub_warn) {
            (false, false) => "No USB 3.0 noise or shared-hub 2.4 GHz receiver conflict detected".into(),
            (true, true) => "Adapter on USB 3.0 root hub AND shares hub with 2.4 GHz dongle".into(),
            (true, false) => {
                "Bluetooth adapter plugged into USB 3.0 controller (USB 2.0 extender reduces noise)".into()
            }
            (false, true) => "Bluetooth adapter shares USB hub with a 2.4 GHz wireless dongle".into(),
        },
    });

    // 3. HID Host + Mouse Latency Health
    let hid_on = settings.hid_host;
    let hid_prof = state.service.hid_profiler();
    let hid_ok = state.service.hid_counts();
    let blocked = hid_ok.as_ref().map_or(0, |c| c.blocked);
    checks.push(VerifyCheck {
        id: "hid_latency".into(),
        name: "HID Host & Mouse Interval Health".into(),
        status: if !hid_on {
            "warn"
        } else if blocked == 0 {
            "pass"
        } else {
            "warn"
        }
        .into(),
        detail: match hid_prof {
            Some(p) if p.reports > 0 => format!(
                "{} reports | avg {:.1} ms, p99 {:.1} ms, max {:.1} ms ({} blocked)",
                p.reports, p.avg_ms, p.p99_ms, p.max_ms, blocked
            ),
            _ if hid_on => {
                format!("HID host enabled ({} device(s)); move BT mouse to sample latency", snap.hid_devices.len())
            }
            _ => "HID host disabled in Settings".into(),
        },
    });

    // 4. Primary Stream & Packet Drops
    let stats = state.service.stats();
    let pkts = stats.packets_sent.load(Ordering::Relaxed);
    let drops = stats.queue_drops.load(Ordering::Relaxed) + stats.controller_flushes.load(Ordering::Relaxed);
    let drop_pct = if pkts > 0 { drops as f64 * 100.0 / pkts as f64 } else { 0.0 };
    checks.push(VerifyCheck {
        id: "audio_stream".into(),
        name: "Primary Audio Stream & Drop Rate".into(),
        status: if snap.stream.state == StreamState::Streaming && drop_pct < 1.0 { "pass" } else { "warn" }.into(),
        detail: if snap.stream.state == StreamState::Streaming {
            format!(
                "Streaming {} | {pkts} packets, {drops} drops ({drop_pct:.2}%)",
                snap.stream.info.as_ref().map(|i| i.codec.as_str()).unwrap_or("active")
            )
        } else {
            "Idle (start streaming to verify live packet loss and USB timing)".into()
        },
    });

    // 5. Multi-Adapter Secondary Streaming Readiness
    checks.push(VerifyCheck {
        id: "multi_adapter".into(),
        name: "Multi-Adapter Secondary Hardware".into(),
        status: if winusb_count >= 2 { "pass" } else { "warn" }.into(),
        detail: if winusb_count >= 2 {
            format!(
                "{winusb_count} WinUSB adapters available ({} active secondary stream(s))",
                snap.secondary_streams.len()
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

    VerifyReport { timestamp_ms: unix_ms(), adapter: chosen_adapter, checks }
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

struct BenchInner {
    state: AfhBenchmarkState,
    stop: Arc<AtomicBool>,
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
            std::thread::Builder::new().name("afh-bench".into()).spawn(move || runner.run_thread(st, stop)).ok();
        }
        self.status()
    }

    fn run_thread(self: Arc<Self>, core: Arc<CoreState>, stop: Arc<AtomicBool>) {
        let orig_settings = core.service.settings();
        let orig_policy = bt_host::afh::effective_policy(&orig_settings.afh, orig_settings.debug_mode).to_owned();

        let auto_res = self.measure_phase(&core, &stop, "auto", "auto", BENCH_PHASE_SECS, BENCH_PHASE_SECS);
        let blend_res = if auto_res.is_some() && !stop.load(Ordering::Acquire) {
            {
                let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                g.state.auto_result = auto_res.clone();
                g.state.phase = "blend_medium".into();
            }
            self.measure_phase(&core, &stop, "blend:medium", "blend_medium", BENCH_PHASE_SECS, 0)
        } else {
            None
        };

        // Always restore the user's configured AFH policy.
        if let Some(h) = core.service.host() {
            h.set_afh_policy(&orig_policy);
        }

        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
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
