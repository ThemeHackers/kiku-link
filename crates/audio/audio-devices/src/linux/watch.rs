//! What PipeWire's registry says about the audio devices, kept up to date by
//! one thread.
//!
//! The core asks for the default device several times a second. A connection
//! to PipeWire for each question would be slow, so the first question starts
//! a thread that stays connected and follows the changes, and the questions
//! read its copy ([`Devices`]). When PipeWire goes away the thread ends, and
//! a later question starts a new one.
//!
//! A device is a PipeWire node, and its ID is the node's name: it stays the
//! same after a restart, and the session manager keeps the default devices by
//! it. The session manager (WirePlumber) chooses the default devices and
//! tells them in the metadata object "default".

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use pipewire::context::ContextRc;
use pipewire::main_loop::MainLoopRc;
use pipewire::metadata::{Metadata, MetadataListener};
use pipewire::node::{Node, NodeListener};
use pipewire::registry::GlobalObject;
use pipewire::spa::utils::dict::DictRef;
use pipewire::types::ObjectType;

use crate::CaptureError;
use crate::notify::Told;

/// The target of audio-capture's device log lines, which log filters match on
const LOG_TARGET: &str = "audio_capture::devices";
/// How long the first question waits for the list
const READY_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a change of the default device may take
const CHANGE_TIMEOUT: Duration = Duration::from_secs(2);
/// PipeWire was not there: not asked again before this time has passed
const RETRY_AFTER: Duration = Duration::from_millis(500);
/// The core object's ID in PipeWire's error events
const CORE_ID: u32 = 0;
/// The connection to PipeWire is gone (EPIPE)
const CONNECTION_LOST: i32 = -32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Output,
    Input,
}

impl Side {
    /// The metadata key of the device in use
    fn default_key(self) -> &'static str {
        match self {
            Side::Output => "default.audio.sink",
            Side::Input => "default.audio.source",
        }
    }

    /// The metadata key of the user's choice, which may be absent
    fn configured_key(self) -> &'static str {
        match self {
            Side::Output => "default.configured.audio.sink",
            Side::Input => "default.configured.audio.source",
        }
    }
}

/// One output or input device
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    /// PipeWire's number for it, which orders the list
    pub global: u32,
    /// node.name: the device's ID
    pub name: String,
    pub description: String,
    pub side: Side,
    pub channels: u16,
    /// The speakers (dwChannelMask bits); 0 = not known
    pub mask: u32,
    pub is_virtual: bool,
}

/// A copy of what PipeWire has
#[derive(Clone, Debug, Default)]
pub(crate) struct Devices {
    pub list: Vec<Entry>,
    /// The metadata "default": key -> the device's name
    defaults: HashMap<String, String>,
    /// The metadata "settings": key -> number
    settings: HashMap<String, u32>,
}

impl Devices {
    /// The default device; None without one, and without a session manager
    pub fn default_of(&self, side: Side) -> Option<&str> {
        self.defaults.get(side.default_key()).map(String::as_str)
    }

    /// The user's own choice, which wins once that device is there
    pub fn configured(&self, side: Side) -> Option<&str> {
        self.defaults.get(side.configured_key()).map(String::as_str)
    }

    pub fn find(&self, side: Side, name: &str) -> Option<&Entry> {
        self.list.iter().find(|e| e.side == side && e.name == name)
    }

    /// The rate PipeWire mixes at
    pub fn rate(&self) -> Option<u32> {
        self.setting("clock.force-rate").or_else(|| self.setting("clock.rate"))
    }

    /// The least frames PipeWire works on at a time, whatever a stream asks
    pub fn least_quantum(&self) -> u32 {
        self.setting("clock.force-quantum").or_else(|| self.setting("clock.min-quantum")).unwrap_or(0)
    }

    fn setting(&self, key: &str) -> Option<u32> {
        self.settings.get(key).copied().filter(|&v| v > 0)
    }
}

struct Change {
    side: Side,
    /// None: no choice of the user's any more
    name: Option<String>,
    done: mpsc::SyncSender<Result<(), CaptureError>>,
}

struct Watch {
    devices: Arc<Mutex<Devices>>,
    alive: Arc<AtomicBool>,
    changes: pipewire::channel::Sender<Change>,
}

struct Slot {
    watch: Option<Watch>,
    failed: Option<Instant>,
}

static SLOT: Mutex<Slot> = Mutex::new(Slot { watch: None, failed: None });

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Who is told that a device or a default device may have changed
static TELL: Mutex<Option<mpsc::Sender<Told>>> = Mutex::new(None);

pub(crate) fn tell(to: Option<mpsc::Sender<Told>>) {
    *lock(&TELL) = to;
}

fn may_have_changed() {
    if let Some(to) = &*lock(&TELL) {
        let _ = to.send(Told::MayHaveChanged);
    }
}

/// The running watch, started if there is none
fn watch(slot: &mut Slot) -> Result<&Watch, CaptureError> {
    if !slot.watch.as_ref().is_some_and(|w| w.alive.load(Ordering::Acquire)) {
        slot.watch = None;
        if slot.failed.is_some_and(|t| t.elapsed() < RETRY_AFTER) {
            return Err(CaptureError::NoAudioServer);
        }
        match start() {
            Ok(w) => {
                slot.failed = None;
                slot.watch = Some(w);
            }
            Err(e) => {
                slot.failed = Some(Instant::now());
                return Err(e);
            }
        }
    }
    slot.watch.as_ref().ok_or(CaptureError::NoAudioServer)
}

/// The devices as they are now
pub(crate) fn devices() -> Result<Devices, CaptureError> {
    let mut slot = lock(&SLOT);
    let devices = lock(&watch(&mut slot)?.devices).clone();
    Ok(devices)
}

/// Makes `name` the user's choice of default device (None: no choice)
pub(crate) fn set_configured(side: Side, name: Option<&str>) -> Result<(), CaptureError> {
    let (done, answer) = mpsc::sync_channel(1);
    {
        let mut slot = lock(&SLOT);
        let change = Change { side, name: name.map(str::to_owned), done };
        watch(&mut slot)?.changes.send(change).map_err(|_| CaptureError::NoAudioServer)?;
    }
    match answer.recv_timeout(CHANGE_TIMEOUT) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => Err(CaptureError::Timeout("changing the default device")),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(CaptureError::NoAudioServer),
    }
}

fn start() -> Result<Watch, CaptureError> {
    let devices = Arc::new(Mutex::new(Devices::default()));
    let alive = Arc::new(AtomicBool::new(true));
    let (changes, receiver) = pipewire::channel::channel();
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let (thread_devices, thread_alive) = (devices.clone(), alive.clone());
    thread::Builder::new()
        .name("audio-devices".into())
        .spawn(move || {
            // Also when the thread panics
            struct Ended(Arc<AtomicBool>);
            impl Drop for Ended {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::Release);
                    may_have_changed();
                }
            }
            let ended = Ended(thread_alive);
            if let Err(e) = run(&thread_devices, &ended.0, receiver, &ready_tx) {
                let _ = ready_tx.try_send(Err(e));
            }
        })
        .map_err(|e| CaptureError::Thread(e.to_string()))?;
    match ready_rx.recv_timeout(READY_TIMEOUT) {
        Ok(Ok(())) => Ok(Watch { devices, alive, changes }),
        Ok(Err(e)) => Err(e),
        Err(e) => {
            // It sees the flag at its next event and ends
            alive.store(false, Ordering::Release);
            Err(match e {
                mpsc::RecvTimeoutError::Timeout => CaptureError::Timeout("reading the audio devices"),
                mpsc::RecvTimeoutError::Disconnected => CaptureError::ThreadGone,
            })
        }
    }
}

/// What the thread is bound to. A listener goes before its object: the
/// fields are dropped in this order.
enum Bound {
    Node { _listener: NodeListener, _node: Node },
    Settings { _listener: MetadataListener, _metadata: Metadata },
    Defaults { _listener: MetadataListener, metadata: Metadata },
}

/// Body of the thread: until PipeWire goes away
fn run(
    devices: &Arc<Mutex<Devices>>,
    alive: &Arc<AtomicBool>,
    changes: pipewire::channel::Receiver<Change>,
    ready: &mpsc::SyncSender<Result<(), CaptureError>>,
) -> Result<(), CaptureError> {
    pipewire::init();
    let failed = |e: pipewire::Error| CaptureError::Wasapi { context: "starting PipeWire", message: e.to_string() };
    let main_loop = MainLoopRc::new(None).map_err(failed)?;
    let context = ContextRc::new(&main_loop, None).map_err(failed)?;
    let core = context.connect_rc(None).map_err(|_| CaptureError::NoAudioServer)?;
    let registry = core.get_registry_rc().map_err(failed)?;
    let bound: Rc<RefCell<HashMap<u32, Bound>>> = Rc::default();

    // Three round trips: the first brings the objects, the next what was
    // asked of them when they came
    const ROUNDS: u32 = 3;
    let rounds = Rc::new(RefCell::new(0));
    let (weak_loop, weak_core, done_ready, done_alive) =
        (main_loop.downgrade(), core.downgrade(), ready.clone(), alive.clone());
    let error_loop = main_loop.downgrade();
    let _core_listener = core
        .add_listener_local()
        .done(move |id, _| {
            if id != CORE_ID {
                return;
            }
            let mut rounds = rounds.borrow_mut();
            *rounds += 1;
            if *rounds < ROUNDS {
                if let Some(core) = weak_core.upgrade() {
                    let _ = core.sync(0);
                }
            } else if *rounds == ROUNDS {
                let _ = done_ready.try_send(Ok(()));
            }
            if !done_alive.load(Ordering::Acquire)
                && let Some(l) = weak_loop.upgrade()
            {
                l.quit(); // `start` gave up waiting
            }
        })
        .error(move |id, _, code, _| {
            if id == CORE_ID
                && code == CONNECTION_LOST
                && let Some(l) = error_loop.upgrade()
            {
                l.quit();
            }
        })
        .register();

    let (weak_registry, add_to, add_devices) = (registry.downgrade(), bound.clone(), devices.clone());
    let (remove_from, remove_devices) = (bound.clone(), devices.clone());
    let _registry_listener = registry
        .add_listener_local()
        .global(move |object| {
            let Some(registry) = weak_registry.upgrade() else { return };
            let made = match object.type_ {
                ObjectType::Node => bind_node(&registry, object, &add_devices),
                ObjectType::Metadata => bind_metadata(&registry, object, &add_devices),
                _ => None,
            };
            if let Some(b) = made {
                add_to.borrow_mut().insert(object.id, b);
            }
        })
        .global_remove(move |id| {
            let gone = remove_from.borrow_mut().remove(&id);
            let mut devices = lock(&remove_devices);
            match gone {
                Some(Bound::Node { .. }) => devices.list.retain(|e| e.global != id),
                Some(Bound::Defaults { .. }) => devices.defaults.clear(),
                Some(Bound::Settings { .. }) => devices.settings.clear(),
                None => return,
            }
            drop(devices);
            may_have_changed();
        })
        .register();

    let _changes = changes.attach(main_loop.loop_(), move |change: Change| {
        let bound = bound.borrow();
        let defaults = bound.values().find_map(|b| match b {
            Bound::Defaults { metadata, .. } => Some(metadata),
            _ => None,
        });
        let result = match defaults {
            Some(metadata) => {
                let value = change.name.map(|n| serde_json::json!({ "name": n }).to_string());
                let kind = value.is_some().then_some("Spa:String:JSON");
                metadata.set_property(0, change.side.configured_key(), kind, value.as_deref());
                Ok(())
            }
            None => Err(CaptureError::Wasapi {
                context: "changing the default device",
                message: "no session manager is running".into(),
            }),
        };
        let _ = change.done.try_send(result);
    });

    core.sync(0).map_err(failed)?;
    main_loop.run();
    tracing::info!(target: LOG_TARGET, "audio devices: the connection to PipeWire ended");
    Ok(())
}

fn bind_node(
    registry: &pipewire::registry::Registry,
    object: &GlobalObject<&DictRef>,
    devices: &Arc<Mutex<Devices>>,
) -> Option<Bound> {
    let new = entry(object.id, object.props?)?;
    lock(devices).list.push(new);
    may_have_changed();
    let node: Node = registry.bind(object).ok()?;
    let (id, devices) = (object.id, devices.clone());
    // The channels are only in the node's own properties
    let listener = node
        .add_listener_local()
        .info(move |info| {
            let Some(new) = info.props().and_then(|p| entry(id, p)) else { return };
            if let Some(e) = lock(&devices).list.iter_mut().find(|e| e.global == id && **e != new) {
                *e = new;
                may_have_changed();
            }
        })
        .register();
    Some(Bound::Node { _listener: listener, _node: node })
}

fn bind_metadata(
    registry: &pipewire::registry::Registry,
    object: &GlobalObject<&DictRef>,
    devices: &Arc<Mutex<Devices>>,
) -> Option<Bound> {
    let defaults = match object.props?.get("metadata.name")? {
        "default" => true,
        "settings" => false,
        _ => return None,
    };
    let metadata: Metadata = registry.bind(object).ok()?;
    let devices = devices.clone();
    let listener = metadata
        .add_listener_local()
        .property(move |subject, key, _, value| {
            if subject != 0 {
                return 0;
            }
            let mut devices = lock(&devices);
            match (defaults, key) {
                (true, Some(key)) => put(&mut devices.defaults, key, value.and_then(name_in)),
                (false, Some(key)) => put(&mut devices.settings, key, value.and_then(|v| v.parse().ok())),
                // Every key is gone
                (true, None) => devices.defaults.clear(),
                (false, None) => devices.settings.clear(),
            }
            drop(devices);
            if defaults {
                may_have_changed();
            }
            0
        })
        .register();
    Some(if defaults {
        Bound::Defaults { _listener: listener, metadata }
    } else {
        Bound::Settings { _listener: listener, _metadata: metadata }
    })
}

fn put<T>(map: &mut HashMap<String, T>, key: &str, value: Option<T>) {
    match value {
        Some(v) => map.insert(key.to_owned(), v),
        None => map.remove(key),
    };
}

/// The device in a value of the metadata "default": `{"name":"..."}`
fn name_in(value: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(value).ok()?;
    value.get("name")?.as_str().map(str::to_owned)
}

/// The device a node with these properties is; None if it is none
fn entry(global: u32, props: &DictRef) -> Option<Entry> {
    let side = match props.get("media.class")? {
        "Audio/Sink" | "Audio/Duplex" => Side::Output,
        "Audio/Source" | "Audio/Source/Virtual" => Side::Input,
        _ => return None,
    };
    let name = props.get("node.name").filter(|n| !n.is_empty())?.to_owned();
    let description = props.get("node.description").or_else(|| props.get("node.nick")).unwrap_or(&name).to_owned();
    let position = props.get("audio.position").unwrap_or_default();
    // Some devices only tell their positions
    let channels =
        props.get("audio.channels").and_then(|c| c.parse().ok()).unwrap_or_else(|| names(position).count() as u16);
    let mask = speakers(position, channels);
    let is_virtual =
        props.get("node.virtual") == Some("true") || props.get("factory.name") == Some("support.null-audio-sink");
    Some(Entry { global, name, description, side, channels, mask, is_virtual })
}

/// The channel names of an audio.position
fn names(position: &str) -> impl Iterator<Item = &str> {
    position.split(|c: char| c == ',' || c.is_whitespace() || c == '[' || c == ']').filter(|n| !n.is_empty())
}

/// The dwChannelMask of a list of PipeWire channel names ("FL,FR",
/// "[ FL, FR ]"); 0 if a name is not one of its speakers, or the list does
/// not have `channels` of them
fn speakers(position: &str, channels: u16) -> u32 {
    let mut mask = 0u32;
    for name in names(position) {
        let bit = match name {
            "FL" => 0x1,
            "FR" => 0x2,
            "FC" => 0x4,
            "LFE" => 0x8,
            "RL" => 0x10,
            "RR" => 0x20,
            "FLC" => 0x40,
            "FRC" => 0x80,
            "RC" => 0x100,
            "SL" => 0x200,
            "SR" => 0x400,
            _ => return 0,
        };
        mask |= bit;
    }
    if mask.count_ones() == u32::from(channels) { mask } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_names_become_a_mask() {
        assert_eq!(speakers("FL,FR", 2), 0x3);
        assert_eq!(speakers("[ FL, FR, FC, LFE, SL, SR ]", 6), 0x60f);
        assert_eq!(speakers("FL,FR,RL,RR,FC,LFE", 6), 0x3f);
        // Not a speaker, one twice, another number of channels
        assert_eq!(speakers("AUX0,AUX1", 2), 0);
        assert_eq!(speakers("FL,FL", 2), 0);
        assert_eq!(speakers("FL,FR", 6), 0);
        assert_eq!(speakers("", 0), 0);
        assert_eq!(names("[ FL, FR ]").count(), 2);
    }

    #[test]
    fn the_defaults_name_a_device() {
        assert_eq!(name_in(r#"{"name":"alsa_output.pci"}"#).as_deref(), Some("alsa_output.pci"));
        assert_eq!(name_in(r#"{ "name": "a \"b\"" }"#).as_deref(), Some("a \"b\""));
        assert_eq!(name_in(r#"{"name":3}"#), None);
        assert_eq!(name_in("x"), None);
    }

    #[test]
    fn a_forced_rate_or_quantum_wins() {
        let set = |pairs: &[(&str, u32)]| Devices {
            settings: pairs.iter().map(|&(k, v)| (k.to_owned(), v)).collect(),
            ..Devices::default()
        };
        assert_eq!(Devices::default().rate(), None);
        assert_eq!(set(&[("clock.rate", 48_000), ("clock.force-rate", 0)]).rate(), Some(48_000));
        assert_eq!(set(&[("clock.rate", 48_000), ("clock.force-rate", 96_000)]).rate(), Some(96_000));
        assert_eq!(set(&[("clock.min-quantum", 32), ("clock.force-quantum", 0)]).least_quantum(), 32);
        assert_eq!(set(&[("clock.min-quantum", 32), ("clock.force-quantum", 2048)]).least_quantum(), 2048);
    }
}
