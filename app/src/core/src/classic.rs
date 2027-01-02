//! Classic surround (developer mode): 4.0 over A2DP on two adapters, from
//! the Auracast tab. Each pair is a stream to its left speaker with its
//! right one as the TWS pair's second (More headphones), so a pair plays
//! in step as a TWS pair of More headphones does (its shift).
//!
//! BTstack runs one controller per process, so the rear pair goes through a
//! core of its own on the second adapter (the Auracast assistant's): this
//! core starts it (`bluecaster-core.exe --background` with an instance and
//! a settings folder of its own, `<config>\classic-rear`, where the rear
//! speakers are paired) and drives it over its pipe like a client. Each
//! core's stream takes its half of the Auracast mixer
//! ([`bluecaster_core::matrix_mix::classic_part`]): this one the fronts,
//! the other the rear; the mixer is sent there as it changes, so the
//! delays and levels between front and rear are the mixer's. Both follow
//! the Windows volume of the source.
//!
//! The rear core watches this one ([`watch_parent`]) and quits with it.

use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bluecaster_core::adapter_registry::{Claim, Role, registry};
use ipc::{
    ClassicConfig, ClassicDevice, ClassicStatus, ClientMessage, Method, PROTOCOL_VERSION, read_frame, write_frame,
};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};

/// The rear core's instance tag (its pipe's and mutex's suffix)
const TAG: &str = "classic-rear";
/// BLUECASTER_CLASSIC_PARENT: the process id of the core that started it
const PARENT_VAR: &str = "BLUECASTER_CLASSIC_PARENT";
/// How long the rear core may take to start: to serve its pipe, and then to
/// answer (it serves the pipe before it reads the adapters)
const RUN_WAIT: Duration = Duration::from_secs(30);
/// How long one of its answers may take
const ANSWER_WAIT: Duration = Duration::from_secs(20);
/// How long a call waits for the rear core's pipe while all its instances
/// are taken
const BUSY_WAIT: Duration = Duration::from_secs(3);
const ERROR_PIPE_BUSY: i32 = 231;
/// A core that ended is started again no sooner than this
const RESPAWN_AFTER: Duration = Duration::from_secs(10);
/// How long it may take to quit before it is ended
const QUIT_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Phase {
    #[default]
    Off,
    Starting,
    Up,
    Failed,
}

impl Phase {
    fn key(self) -> &'static str {
        match self {
            Phase::Off => "off",
            Phase::Starting => "starting",
            Phase::Up => "up",
            Phase::Failed => "failed",
        }
    }
}

#[derive(Default)]
struct Inner {
    child: Option<Child>,
    /// When it was started last
    spawned: Option<Instant>,
    /// The adapter it was started on
    claim: Option<Claim>,
    phase: Phase,
    detail: Option<String>,
    /// classic.start ran, no classic.stop since
    on: bool,
}

/// The rear core and whether classic surround is on
#[derive(Default)]
pub struct Classic(Arc<Mutex<Inner>>);

/// The rear core's settings folder
pub fn rear_dir(config: &Path) -> PathBuf {
    config.join(TAG)
}

/// BLUECASTER_INSTANCE of the rear core: this core's own with "-classic-rear"
pub fn rear_instance() -> String {
    let own = ipc::instance_suffix();
    let own = own.trim_start_matches('-');
    let mut v = if own.is_empty() { TAG.to_string() } else { format!("{own}-{TAG}") };
    if v.len() > 32 {
        v = v[v.len() - 32..].to_string();
    }
    v
}

fn config_file(config: &Path) -> PathBuf {
    config.join("classic.json")
}

/// The last configuration (none saved: empty)
pub fn load_config(config: &Path) -> ClassicConfig {
    std::fs::read_to_string(config_file(config)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_config(config: &Path, c: &ClassicConfig) {
    let text = serde_json::to_string_pretty(c).unwrap_or_default();
    if let Err(e) = std::fs::write(config_file(config), text) {
        tracing::warn!("classic surround: its settings not saved: {e}");
    }
}

/// The rear core's settings before it starts: its adapter, developer mode
/// with More headphones, the Windows volume followed; the rest as it has
/// them (its pairing stays in its folder)
fn prepare_rear_settings(dir: &Path, adapter: &str) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join("settings.json");
    let mut v: Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    let o = v.as_object_mut().expect("an object");
    o.insert("adapter_id".into(), adapter.into());
    o.insert("debug_mode".into(), true.into());
    o.insert("volume_sync".into(), true.into());
    o.insert("start_with_windows".into(), false.into());
    let features = o.entry("dev_features").or_insert_with(|| serde_json::json!({}));
    if let Some(f) = features.as_object_mut() {
        f.insert("multi_output".into(), true.into());
    }
    std::fs::write(&path, serde_json::to_string_pretty(&v).unwrap_or_default())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// A device's codec keys as the rear core's snapshot lists them: offered,
/// on request, streamed with
fn device_codecs(d: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for k in ["codecs", "codecs_on_request", "codecs_assumed"] {
        for c in d[k].as_array().into_iter().flatten().filter_map(Value::as_str) {
            if !out.iter().any(|x| x.eq_ignore_ascii_case(c)) {
                out.push(c.to_lowercase());
            }
        }
    }
    out
}

impl Classic {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_on(&self) -> bool {
        self.lock().on
    }

    /// The rear core's process runs (classic surround on or not)
    pub fn is_running(&self) -> bool {
        self.lock().child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    pub fn set_on(&self, on: bool) {
        self.lock().on = on;
    }

    fn fail(&self, why: String) -> String {
        tracing::warn!("classic surround: the second adapter's core: {why}");
        let mut g = self.lock();
        g.phase = Phase::Failed;
        g.detail = Some(why.clone());
        why
    }

    /// Starts the rear core on `adapter` unless it runs there
    pub fn wake(&self, config: &Path, adapter: &str) -> Result<(), String> {
        let mut g = self.lock();
        let alive = g.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
        if alive && g.claim.as_ref().is_some_and(|c| c.adapter().eq_ignore_ascii_case(adapter)) {
            return Ok(());
        }
        if !alive && g.spawned.is_some_and(|t| t.elapsed() < RESPAWN_AFTER) {
            return Err(g.detail.clone().unwrap_or_else(|| "the second adapter's core ended".into()));
        }
        if let Some(mut old) = g.child.take() {
            tracing::info!("classic surround: the second adapter's core ends (another adapter)");
            let _ = old.kill();
            let _ = old.wait();
        }
        g.claim = None;
        let dir = rear_dir(config);
        if let Err(e) = prepare_rear_settings(&dir, adapter) {
            drop(g);
            return Err(self.fail(e));
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg("--background")
            .env("BLUECASTER_INSTANCE", rear_instance())
            .env("BLUECASTER_CONFIG_DIR", &dir)
            .env("BLUECASTER_CLASSIC_PART", "rear")
            .env(PARENT_VAR, std::process::id().to_string())
            .env_remove("BLUECASTER_UI_IDENTIFIER");
        crate::system::no_window(&mut cmd);
        let claim = registry().claim(Role::ClassicRear, adapter);
        match cmd.spawn() {
            Ok(c) => {
                tracing::info!(
                    "classic surround: the second adapter's core started (pid {}, instance {})",
                    c.id(),
                    rear_instance()
                );
                self.release_when_ended(c.id());
                g.child = Some(c);
                g.spawned = Some(Instant::now());
                g.claim = Some(claim);
                g.phase = Phase::Starting;
                g.detail = None;
                Ok(())
            }
            Err(e) => {
                drop(g);
                Err(self.fail(format!("not started: {e}")))
            }
        }
    }

    /// The adapter of the rear core `pid` is free once that core ended by
    /// itself, also while nobody asks for its state
    fn release_when_ended(&self, pid: u32) {
        let inner = Arc::downgrade(&self.0);
        let _ = std::thread::Builder::new().name("classic-rear-end".into()).spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let Some(inner) = inner.upgrade() else { return };
                let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                // Another one, or none: whoever ended this one released it
                let Some(c) = g.child.as_mut().filter(|c| c.id() == pid) else { return };
                if !matches!(c.try_wait(), Ok(None)) {
                    g.claim = None;
                    return;
                }
            }
        });
    }

    /// The rear core quits (Auracast's assistant needs the adapter back)
    pub async fn shutdown(&self) {
        if self.is_running() {
            tracing::info!("classic surround: the second adapter's core quits");
            if let Err(e) = self.call(Method::AppQuit).await {
                tracing::debug!("classic surround: quit: {e}");
            }
            let until = Instant::now() + QUIT_WAIT;
            while Instant::now() < until && self.lock().child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
            {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        let mut g = self.lock();
        if let Some(mut c) = g.child.take() {
            if matches!(c.try_wait(), Ok(None)) {
                tracing::warn!("classic surround: the second adapter's core did not quit: ended");
                let _ = c.kill();
            }
            let _ = c.wait();
        }
        g.claim = None;
        g.phase = Phase::Off;
        g.detail = None;
        g.spawned = None;
    }

    /// A request to the rear core (it may still be starting); its answer
    pub async fn call(&self, method: Method) -> Result<Value, String> {
        let until = Instant::now() + RUN_WAIT;
        let busy_until = Instant::now() + BUSY_WAIT;
        let address = crate::system::core_address(&rear_dir(&bluecaster_core::paths::config_dir()), &rear_instance())?;
        let mut pipe = loop {
            match crate::system::open_core(&address).await {
                Ok(p) => break p,
                Err(e) => {
                    // Every instance of its pipe taken (other calls at the
                    // same moment): a moment later
                    let busy = e.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < busy_until;
                    if busy {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        continue;
                    }
                    let starting = self.lock().phase == Phase::Starting;
                    if !starting || Instant::now() > until {
                        return Err(format!("the second adapter's core does not answer ({e})"));
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        };
        let phase = self.lock().phase;
        let r = ask(&mut pipe, method, phase).await;
        if r.is_ok() {
            let mut g = self.lock();
            if g.phase == Phase::Starting {
                tracing::info!("classic surround: the second adapter's core is up");
                g.phase = Phase::Up;
            }
        }
        r
    }

    /// classic.status; the rear core's devices and stream when it is up
    pub async fn status(&self, config: &Path) -> ClassicStatus {
        let alive = {
            let mut g = self.lock();
            let alive = g.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
            if !alive {
                g.claim = None;
            }
            if !alive && matches!(g.phase, Phase::Up | Phase::Starting) {
                g.phase = Phase::Failed;
                g.detail = Some("the second adapter's core ended".into());
            }
            alive
        };
        let mut st = ClassicStatus {
            config: load_config(config),
            rear_instance: rear_instance(),
            rear_config_dir: rear_dir(config).display().to_string(),
            ..ClassicStatus::default()
        };
        if alive && let Ok(snap) = self.call(Method::StateSnapshot).await {
            st.rear_devices = snap["devices"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|d| d["saved"].as_bool() == Some(true) && d["audio"].as_bool() != Some(false))
                .map(|d| ClassicDevice {
                    address: d["address"].as_str().unwrap_or_default().to_string(),
                    name: d["name"].as_str().unwrap_or_default().to_string(),
                    codecs: device_codecs(d),
                })
                .collect();
            st.rear_stream = snap["stream"]["state"].as_str().map(str::to_string);
            st.rear_scanning = snap["scanning"].as_bool() == Some(true);
            st.rear_info = serde_json::from_value(snap["stream"]["info"].clone()).ok();
            if st.rear_info.is_some()
                && let Ok(v) = self.call(Method::ClassicLink).await
            {
                st.rear_link = serde_json::from_value(v).unwrap_or_default();
            }
            st.rear_found = snap["devices"]
                .as_array()
                .into_iter()
                .flatten()
                // Seen by a scan (a signal level), not saved there, and
                // not one of the fronts (the main adapter's)
                .filter(|d| {
                    let a = d["address"].as_str().unwrap_or_default();
                    d["saved"].as_bool() != Some(true)
                        && d["audio"].as_bool() != Some(false)
                        && !d["rssi"].is_null()
                        && !st.config.front.iter().any(|f| f.eq_ignore_ascii_case(a))
                })
                .map(|d| ClassicDevice {
                    address: d["address"].as_str().unwrap_or_default().to_string(),
                    name: d["name"].as_str().unwrap_or_default().to_string(),
                    codecs: device_codecs(d),
                })
                .filter(|d| !d.address.is_empty())
                .collect();
            let codec = |v: &serde_json::Value| v.as_str().map(str::to_string);
            let rl = ipc::ClassicSpeaker::of_stream(
                st.rear_stream.as_deref().unwrap_or("idle"),
                codec(&snap["stream"]["info"]["codec"]),
            );
            let rl = ipc::ClassicSpeaker {
                battery: snap["stream"]["battery"].as_u64().and_then(|b| u8::try_from(b).ok()),
                volume: snap["stream"]["volume"].as_u64().and_then(|b| u8::try_from(b).ok()),
                ..rl
            };
            let rr_addr = st.config.rear.get(1).cloned().unwrap_or_default();
            let rr = snap["outputs"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|o| o["address"].as_str().is_some_and(|a| a.eq_ignore_ascii_case(&rr_addr)))
                .map(|o| ipc::ClassicSpeaker {
                    state: o["state"].as_str().unwrap_or("waiting").to_string(),
                    codec: codec(&o["codec"]),
                    battery: None,
                    volume: o["volume"].as_u64().and_then(|b| u8::try_from(b).ok()),
                })
                .unwrap_or_else(|| ipc::ClassicSpeaker { state: "off".into(), ..Default::default() });
            st.speakers = vec![ipc::ClassicSpeaker::default(), ipc::ClassicSpeaker::default(), rl, rr];
        }
        let g = self.lock();
        st.on = g.on;
        st.rear = g.phase.key().to_string();
        st.detail = g.detail.clone();
        st
    }
}

/// This core is a rear one (started by another core): it leaves the
/// start with Windows entry alone, it is the other core's
pub fn is_rear_core() -> bool {
    std::env::var_os(PARENT_VAR).is_some()
}

/// A rear core (BLUECASTER_CLASSIC_PARENT set) quits once the core that
/// started it has ended
pub fn watch_parent(state: &Arc<crate::state::CoreState>) {
    let Some(pid) = std::env::var(PARENT_VAR).ok().and_then(|v| v.trim().parse::<u32>().ok()) else { return };
    let Some(watch) = crate::system::process::ProcessWatch::open(pid) else {
        tracing::warn!("classic surround: the core that started this one ({pid}) is gone: quitting");
        state.quit();
        return;
    };
    let state = state.clone();
    let _ = std::thread::Builder::new().name("classic-parent".into()).spawn(move || {
        while !watch.exited() {
            std::thread::sleep(Duration::from_secs(1));
        }
        tracing::info!("classic surround: the core that started this one ended: quitting");
        state.quit();
    });
}

/// Sends `method` to the rear core at the other end of `pipe` -> its answer.
/// One in [`Phase::Starting`] may first have to finish its start.
async fn ask<S: AsyncRead + AsyncWrite + Unpin>(pipe: &mut S, method: Method, phase: Phase) -> Result<Value, String> {
    let io = |e: ipc::FrameError| e.to_string();
    let client = format!("bluecaster-classic/{}", env!("CARGO_PKG_VERSION"));
    write_frame(pipe, &ClientMessage::Hello { protocol: PROTOCOL_VERSION, client }).await.map_err(io)?;
    write_frame(pipe, &ClientMessage::Request { id: 1, call: method }).await.map_err(io)?;
    let answer = async {
        loop {
            let msg: Value = match read_frame(pipe).await.map_err(io)? {
                Some(m) => m,
                None => return Err("the second adapter's core closed the connection".to_string()),
            };
            match msg.get("type").and_then(Value::as_str) {
                Some("reject") => return Err(format!("refused: {}", msg["reason"])),
                Some("response") if msg.get("id").and_then(Value::as_u64) == Some(1) => {
                    return match msg.get("error").filter(|e| !e.is_null()) {
                        Some(e) => Err(e.get("code").and_then(Value::as_str).unwrap_or("error").to_string()),
                        None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                    };
                }
                _ => {}
            }
        }
    };
    let wait = if phase == Phase::Starting { RUN_WAIT + ANSWER_WAIT } else { ANSWER_WAIT };
    tokio::time::timeout(wait, answer).await.map_err(|_| "no answer".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second core that serves its pipe at once and needs most of
    /// [`RUN_WAIT`] to start is waited for; one that is up has to answer
    /// within [`ANSWER_WAIT`]
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn a_rear_core_that_starts_slowly_is_waited_for() {
        for (phase, answers) in [(Phase::Starting, true), (Phase::Up, false)] {
            let (mut pipe, mut core) = tokio::io::duplex(1 << 16);
            tokio::spawn(async move {
                write_frame(&mut core, &serde_json::json!({"type": "welcome"})).await.unwrap();
                tokio::time::sleep(RUN_WAIT + ANSWER_WAIT / 2).await;
                let _ = write_frame(&mut core, &serde_json::json!({"type": "response", "id": 1, "result": 7})).await;
                std::future::pending::<()>().await;
            });
            let answer = ask(&mut pipe, Method::StateSnapshot, phase).await;
            assert_eq!(answer, if answers { Ok(7.into()) } else { Err("no answer".into()) });
        }
    }

    #[test]
    fn the_rear_settings_keep_what_they_had() {
        let dir = std::env::temp_dir().join(format!("bc-classic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        prepare_rear_settings(&dir, "USB\\A").unwrap();
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("settings.json")).unwrap()).unwrap();
        assert_eq!(v["adapter_id"], "USB\\A");
        assert_eq!(v["dev_features"]["multi_output"], true);
        v["language"] = "ru".into();
        std::fs::write(dir.join("settings.json"), v.to_string()).unwrap();
        prepare_rear_settings(&dir, "USB\\B").unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("settings.json")).unwrap()).unwrap();
        assert_eq!((v["adapter_id"].as_str(), v["language"].as_str()), (Some("USB\\B"), Some("ru")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_rear_instance_is_tagged() {
        assert!(rear_instance().ends_with(TAG));
        assert!(rear_instance().len() <= 32);
    }
}
