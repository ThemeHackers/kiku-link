//! BTstack's thread also paces the audio, so it never waits for the disk to
//! save a pairing. Whoever changes a pairing for a user still gets an answer
//! only once it is saved, and a stack that stopped has saved everything,
//! unless the disk takes too long.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use bt_api::ImportedLeBond;
use bt_hci::{HciBackend, TransportKind, TransportSource, Upstream, UsbNeeds};
use bt_host::{A2dpSetup, BtHost, HostConfig, LeKeysConfig};
use bt_store::saver::{self, SAVE_LIMIT, STOP_LIMIT};
use bt_store::secret_files::{self, SecretFiles};
use bt_store::{le_bond_file, le_import, link_keys};
use media_queue::stats::LinkStats;

const COMMAND: u8 = 1;
const EVENT: u8 = 4;
const ADAPTER: [u8; 6] = [0x00, 0xA2, 0xD0, 0, 0, 0x11];
const OTHER_ADAPTER: [u8; 6] = [0x00, 0xA2, 0xD0, 0, 0, 0x12];
const FIRST: [u8; 6] = [0x00, 0xA2, 0xD0, 0, 0, 0x21];
const SECOND: [u8; 6] = [0x00, 0xA2, 0xD0, 0, 0, 0x22];
const THIRD: [u8; 6] = [0x00, 0xA2, 0xD0, 0, 0, 0x24];
const FROM_WINDOWS: [u8; 6] = [0x00, 0xA2, 0xD0, 0, 0, 0x23];

/// A controller that answers every command
#[derive(Debug)]
struct Adapter([u8; 6]);

struct Controller {
    address: [u8; 6],
    upstream: Option<Upstream>,
}

impl TransportSource for Adapter {
    fn kind(&self) -> TransportKind {
        TransportKind::Tcp
    }

    fn backend(&self, _: UsbNeeds) -> Box<dyn HciBackend> {
        Box::new(Controller { address: self.0, upstream: None })
    }
}

impl HciBackend for Controller {
    fn is_async(&self) -> bool {
        false
    }

    fn open(&mut self, upstream: Upstream) -> Result<(), String> {
        self.upstream = Some(upstream);
        Ok(())
    }

    fn close(&mut self) {
        self.upstream = None;
    }

    fn send(&mut self, packet_type: u8, packet: &[u8]) -> bool {
        if packet_type != COMMAND {
            return true;
        }
        let ret: Vec<u8> = match u16::from_le_bytes([packet[0], packet[1]]) {
            0x1001 => vec![0x0C, 0, 0, 0x0C, 0xF1, 0x05, 0, 0],
            0x1002 => vec![0; 64],
            // LE Supported (Controller)
            0x1003 => vec![0, 0, 0, 0, 0x40, 0, 0, 0],
            0x1005 => vec![0xFD, 0x03, 0, 8, 0, 0, 0],
            0x1009 => self.address.iter().rev().copied().collect(),
            0x0C14 => vec![0; 248],
            0x2002 => vec![0xFB, 0x00, 1],
            0x2003 => vec![0; 8],
            0x200F => vec![8],
            _ => vec![],
        };
        let mut event = vec![0x0E, ret.len() as u8 + 4, 1, packet[0], packet[1], 0];
        event.extend(ret);
        if let Some(upstream) = &self.upstream {
            upstream.deliver(EVENT, &event);
        }
        true
    }
}

/// Whether the disk takes nothing for now
static BUSY: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
/// The threads that wrote files
static WRITERS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// It is until this is dropped, also by a check that fails
struct BusyDisk;

impl BusyDisk {
    fn new() -> BusyDisk {
        *BUSY.0.lock().unwrap() = true;
        BusyDisk
    }
}

impl Drop for BusyDisk {
    fn drop(&mut self) {
        *BUSY.0.lock().unwrap() = false;
        BUSY.1.notify_all();
    }
}

/// A thread with this name reads slowly
const SLOW_READER: &str = "slow reader";
const SLOW_READ: Duration = Duration::from_secs(1);

fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    if std::thread::current().name() == Some(SLOW_READER) {
        std::thread::sleep(SLOW_READ);
    }
    std::fs::read(path)
}

fn write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    WRITERS.lock().unwrap().push(std::thread::current().name().unwrap_or("").to_owned());
    drop(BUSY.1.wait_while(BUSY.0.lock().unwrap(), |busy| *busy).unwrap());
    // As the platform layers do it: nobody reads half a file
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

/// The first byte of the device's key, read without bt-store
fn on_disk(file: &Path, device: &[u8; 6]) -> Option<u8> {
    let text = std::fs::read_to_string(file).ok()?;
    let line = text.lines().find(|l| l.split(' ').next().and_then(bt_api::parse_addr) == Some(*device))?;
    u8::from_str_radix(line.split(' ').nth(1)?.get(..2)?, 16).ok()
}

struct Files {
    dir: PathBuf,
    keys: PathBuf,
    bonds: PathBuf,
    imported: PathBuf,
    /// BTstack runs once per process: one test at a time
    _turn: MutexGuard<'static, ()>,
}

impl Files {
    fn new(name: &str) -> Files {
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        secret_files::set(SecretFiles { read, write });
        let dir = std::env::temp_dir().join(format!("bluecaster-host-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Files {
            keys: dir.join("link_keys.txt"),
            bonds: dir.join("le_audio_bonds.tlv"),
            imported: dir.join("windows_le_keys.txt"),
            dir,
            _turn: turn,
        }
    }

    /// The adapter's link key file, and the shared one
    fn key_of(&self, device: &[u8; 6]) -> [Option<u8>; 2] {
        [&link_keys::adapter_file(&self.keys, &ADAPTER), &self.keys].map(|f| on_disk(f, device))
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        saver::settle();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn start(files: &Files) -> BtHost {
    start_on(files, ADAPTER)
}

fn start_on(files: &Files, adapter: [u8; 6]) -> BtHost {
    let mut c = HostConfig::new(A2dpSetup::default());
    c.link_key_file = Some(files.keys.clone());
    c.le_keys =
        Some(LeKeysConfig { bonds_file: files.bonds.clone(), imported_bonds_file: Some(files.imported.clone()) });
    BtHost::start(c, Box::new(Adapter(adapter)), Arc::new(LinkStats::default())).unwrap()
}

const BOND: ImportedLeBond = ImportedLeBond {
    identity_addr_type: 0,
    identity_addr: FROM_WINDOWS,
    irk: [7; 16],
    ltk: [8; 16],
    key_size: 16,
    ediv: 0,
    rand: [0; 8],
    authenticated: false,
    secure_connection: true,
};

const A_WHILE: Duration = Duration::from_millis(300);

#[test]
fn a_pairing_is_saved_beside_the_run_loop() {
    let files = Files::new("saves");
    let own = link_keys::adapter_file(&files.keys, &ADAPTER);
    let others = link_keys::adapter_file(&files.keys, &OTHER_ADAPTER);
    link_keys::store_for_adapter(&files.keys, Some(&OTHER_ADAPTER), &FIRST, &[9; 16], 4);
    le_import::add(&files.imported, le_import::PendingLeBond { classic: FROM_WINDOWS, bond: BOND });

    // Not its first start: that one makes the adapter's file before it goes on
    drop(link_keys::FileLinkKeyStore::open_for_adapter(&files.keys, &ADAPTER));
    let busy = BusyDisk::new();
    let host = start(&files);
    // The keys from Windows are in the adapter's file before theirs goes
    std::thread::sleep(A_WHILE);
    assert!(files.imported.exists());
    drop(busy);
    saver::settle();
    let bonds = std::fs::read(le_bond_file::adapter_file(&files.bonds, &ADAPTER)).unwrap();
    assert_eq!(le_bond_file::parse(&bonds).iter().map(|b| b.addr).collect::<Vec<_>>(), [FROM_WINDOWS]);
    assert!(!files.imported.exists());

    // A busy disk: the caller waits, BTstack's thread does not
    WRITERS.lock().unwrap().clear();
    std::thread::scope(|s| {
        let busy = BusyDisk::new();
        let stores = s.spawn(|| host.store_link_key(FIRST, [1; 16], 4));
        std::thread::sleep(A_WHILE);
        assert!(!stores.is_finished());
        assert!(host.le_keys(FROM_WINDOWS).is_some_and(|k| k.is_ok()), "BTstack's thread is held up");
        // Nobody reads the older key
        assert_eq!(link_keys::entries_for_adapter(&files.keys, Some(&ADAPTER))[0].key, [1; 16]);
        assert_eq!((on_disk(&own, &FIRST), on_disk(&files.keys, &FIRST)), (Some(9), Some(9)));
        drop(busy);
        assert!(stores.join().unwrap());
    });
    assert_eq!((on_disk(&own, &FIRST), on_disk(&files.keys, &FIRST)), (Some(1), Some(1)));

    // Taken out and put back
    let backup = host.take_pairing(FIRST, true, true).unwrap();
    assert_eq!((backup.link_key, on_disk(&own, &FIRST)), (Some(([1; 16], 4)), None));
    assert_eq!(host.restore_pairing(&backup), Some(1));
    assert_eq!((on_disk(&own, &FIRST), on_disk(&files.keys, &FIRST)), (Some(1), Some(1)));

    // Forgotten in every adapter's file
    assert_eq!(on_disk(&others, &FIRST), Some(9));
    assert!(host.forget_link_key(FIRST));
    assert_eq!([&own, &others, &files.keys].map(|f| on_disk(f, &FIRST)), [None; 3]);
    assert!(host.forget_le_bond(FROM_WINDOWS));
    assert!(le_bond_file::read(&le_bond_file::adapter_file(&files.bonds, &ADAPTER)).unwrap().is_empty());

    // The stop waits for the disk
    std::thread::scope(|s| {
        let busy = BusyDisk::new();
        s.spawn(|| host.store_link_key(SECOND, [2; 16], 4));
        std::thread::sleep(A_WHILE);
        let stops = s.spawn(|| host.shutdown());
        std::thread::sleep(2 * A_WHILE);
        assert!(!stops.is_finished());
        drop(busy);
    });
    assert_eq!((on_disk(&own, &SECOND), on_disk(&files.keys, &SECOND)), (Some(2), Some(2)));
    let writers = std::mem::take(&mut *WRITERS.lock().unwrap());
    assert!(writers.len() >= 8 && writers.iter().all(|w| w != "bt-runloop"), "{writers:?}");

    // The next stack has the key
    let host = start(&files);
    assert_eq!(host.take_pairing(SECOND, true, true).unwrap().link_key, Some(([2; 16], 4)));
    drop(host);
    assert_eq!(on_disk(&own, &SECOND), None);
}

/// The headphones pair again while they are being forgotten
#[test]
fn a_key_stored_during_a_forget_stays_in_every_file() {
    let files = Files::new("forget");
    let host = start(&files);
    assert!(host.store_link_key(FIRST, [1; 16], 4));
    std::thread::scope(|s| {
        let busy = BusyDisk::new();
        let forgets = s.spawn(|| host.forget_link_key(FIRST));
        std::thread::sleep(A_WHILE);
        let pairs = s.spawn(|| host.store_link_key(FIRST, [2; 16], 4));
        std::thread::sleep(A_WHILE);
        drop(busy);
        assert!(forgets.join().unwrap() && pairs.join().unwrap());
    });
    assert_eq!(files.key_of(&FIRST), [Some(2); 2]);
    // And at once
    for key in 3..40 {
        std::thread::scope(|s| {
            s.spawn(|| host.forget_link_key(FIRST));
            s.spawn(|| host.store_link_key(FIRST, [key; 16], 4));
        });
        let [own, shared] = files.key_of(&FIRST);
        assert_eq!(own, shared);
        assert_eq!(host.take_pairing(FIRST, true, false).unwrap().link_key.map(|k| k.0[0]), own);
    }
}

/// How long a call may take beyond the limit it has for the disk
const SPARE: Duration = Duration::from_secs(3);

#[test]
fn a_disk_that_hangs_holds_nobody_up_and_loses_no_change() {
    let files = Files::new("hangs");
    let host = start(&files);
    assert!(host.store_link_key(FIRST, [1; 16], 4));
    let busy = BusyDisk::new();
    let within = |limit: Duration, call: &dyn Fn() -> bool| {
        let began = Instant::now();
        let answer = call();
        let took = began.elapsed();
        assert!(took >= limit && took < limit + SPARE, "{took:?}");
        answer
    };
    // The stack did it, so that is the answer
    assert!(within(SAVE_LIMIT, &|| host.store_link_key(SECOND, [2; 16], 4)));
    assert!(within(SAVE_LIMIT, &|| host.take_pairing(FIRST, true, true).unwrap().link_key == Some(([1; 16], 4))));
    assert!(within(SAVE_LIMIT, &|| host.forget_link_key(FIRST)));
    assert_eq!((files.key_of(&FIRST), files.key_of(&SECOND)), ([Some(1); 2], [None; 2]));
    within(STOP_LIMIT, &|| {
        host.shutdown();
        true
    });
    drop(host);
    // The next stack does not start with the older files
    let host = start(&files);
    assert_eq!(host.take_pairing(FIRST, true, true).unwrap().link_key, None);
    assert_eq!(host.take_pairing(SECOND, true, true).unwrap().link_key, Some(([2; 16], 4)));
    assert!(host.store_link_key(SECOND, [3; 16], 4));
    drop(busy);
    host.shutdown();
    assert_eq!((files.key_of(&FIRST), files.key_of(&SECOND)), ([None; 2], [Some(3); 2]));
}

/// The adapter changes while a device is being forgotten, and the disk is
/// slow: the next stack must not start with the device's old keys
#[test]
fn a_forgotten_device_does_not_come_back_with_another_adapter() {
    let files = Files::new("adapter-change");
    let host = start_on(&files, OTHER_ADAPTER);
    assert!(host.store_link_key(FIRST, [1; 16], 4));
    assert!(host.add_le_bond(FROM_WINDOWS, BOND).is_some());
    host.shutdown();
    let bonds = le_bond_file::adapter_file(&files.bonds, &OTHER_ADAPTER);
    assert_eq!(le_bond_file::read(&bonds).unwrap().len(), 1);
    let others = link_keys::adapter_file(&files.keys, &OTHER_ADAPTER);

    let forgets: [fn(&BtHost) -> bool; 2] = [|h| h.forget_link_key(FIRST), |h| h.forget_le_bond(FROM_WINDOWS)];
    for (forget, new) in forgets.into_iter().zip([SECOND, THIRD]) {
        let host = start(&files);
        std::thread::scope(|s| {
            let slow = std::thread::Builder::new().name(SLOW_READER.into());
            let forgets = slow.spawn_scoped(s, || forget(&host)).unwrap();
            std::thread::sleep(A_WHILE);
            assert!(!forgets.is_finished());
            host.shutdown();
            let next = start_on(&files, OTHER_ADAPTER);
            assert!(forgets.join().unwrap());
            // Its next change writes the whole file
            assert!(next.store_link_key(new, [2; 16], 4));
            assert!(next.add_le_bond(new, ImportedLeBond { identity_addr: new, ..BOND }).is_some());
        });
    }
    assert_eq!((on_disk(&others, &FIRST), on_disk(&others, &SECOND)), (None, Some(2)));
    let left: Vec<_> = le_bond_file::read(&bonds).unwrap().iter().map(|b| b.addr).collect();
    assert_eq!(left, [SECOND, THIRD]);
}

const CHILD: &str = "BLUECASTER_CHECK_FAILED_FOLDER";
const REPORT: &str = "report";

/// Run by [`a_failed_check_is_reported_before_the_disk_is_waited_for`]
#[test]
#[ignore = "ends its process"]
fn failed_check_child() {
    static FAILED: OnceLock<(Instant, PathBuf)> = OnceLock::new();
    let Some(dir) = std::env::var_os(CHILD).map(PathBuf::from) else { return };
    let mut files = Files::new("failed-check");
    // The parent removes its folder
    std::fs::remove_dir(&files.dir).unwrap();
    files.keys = dir.join("link_keys.txt");
    files.bonds = dir.join("le_audio_bonds.tlv");
    files.imported = dir.join("windows_le_keys.txt");
    bt_host::set_check_failed_hook(|_| {
        let (failed, dir) = FAILED.get().unwrap();
        std::fs::write(dir.join(REPORT), failed.elapsed().as_millis().to_string()).unwrap();
    });
    let host = Arc::new(start(&files));
    let busy = BusyDisk::new();
    std::thread::spawn(move || host.store_link_key(FIRST, [1; 16], 4));
    std::thread::sleep(A_WHILE);
    std::thread::spawn(|| {
        std::thread::sleep(2 * A_WHILE);
        drop(busy);
    });
    FAILED.set((Instant::now(), dir)).unwrap();
    btstack_sys::fail_a_check(c"hci.c", 683)
}

#[test]
fn a_failed_check_is_reported_before_the_disk_is_waited_for() {
    let files = Files::new("failed-check-of");
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    // No terminal window
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut child, 0x0800_0000);
    let status = child
        .args(["--exact", "failed_check_child", "--ignored", "--nocapture"])
        .env(CHILD, &files.dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(!status.success());
    // The disk was free 600 ms after the check
    let reported: u64 = std::fs::read_to_string(files.dir.join(REPORT)).unwrap().parse().unwrap();
    assert!(reported < 500, "{reported} ms");
    assert_eq!(files.key_of(&FIRST), [Some(1); 2], "the process did not wait for the disk");
}
