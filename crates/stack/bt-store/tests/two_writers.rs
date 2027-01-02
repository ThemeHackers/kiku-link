//! Two threads, or two processes, that change one file. Nobody may read a
//! file as it was before for long: the next change is made from what was read
//! and would put the older keys back.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use bt_api::le::LeAddr;
use bt_api::store::{LinkKeyStore, TlvStore};
use bt_store::link_keys::{self, FileLinkKeyStore};
use bt_store::saver::{self, Saver};
use bt_store::secret_files::{self, SecretFiles};
use bt_store::{le_bond_file, le_sets};

const ADAPTER: [u8; 6] = [0xA1; 6];
const FIRST: [u8; 6] = [1; 6];
const SECOND: [u8; 6] = [2; 6];

/// As the platform layers do it: every writer of a file has the same
/// temporary one
fn to_disk(path: &Path, data: &[u8]) -> io::Result<()> {
    std::thread::sleep(Duration::from_millis(SLOW_WRITES.load(Ordering::Relaxed)));
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::thread::sleep(Duration::from_micros(300));
    std::fs::rename(&tmp, path)
}

/// How long every write takes, in milliseconds
static SLOW_WRITES: AtomicU64 = AtomicU64::new(0);
/// How long every read of the disk takes, in milliseconds
static SLOW_READS: AtomicU64 = AtomicU64::new(0);
/// How long the next read of an unencrypted file takes to encrypt it
static SLOW_ENCRYPTION: AtomicU64 = AtomicU64::new(0);

/// "Encrypted" files begin with the comment. As the platform layers do it,
/// another one is encrypted as it is read.
fn from_disk(path: &Path) -> io::Result<Vec<u8>> {
    let data = std::fs::read(path)?;
    std::thread::sleep(Duration::from_millis(SLOW_READS.load(Ordering::Relaxed)));
    if !data.is_empty() && !data.starts_with(b"#") {
        std::thread::sleep(Duration::from_millis(SLOW_ENCRYPTION.swap(0, Ordering::Relaxed)));
        to_disk(path, &[b"# encrypted\n", data.as_slice()].concat())?;
    }
    Ok(data)
}

/// One test at a time: they differ in whether there is a saver
fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    secret_files::set(SecretFiles { read: from_disk, write: to_disk });
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("bluecaster-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }

    fn keys(&self) -> PathBuf {
        self.0.join("link_keys.txt")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type Keys = Vec<([u8; 6], u8)>;

fn read(file: &Path) -> Keys {
    FileLinkKeyStore::open(file).entries().iter().map(|e| (e.addr, e.key[0])).collect()
}

/// Read without the crate
fn on_disk(file: &Path) -> Keys {
    let text = std::fs::read_to_string(file).unwrap();
    let of = |l: &str| {
        let mut words = l.split_whitespace();
        Some((bt_api::parse_addr(words.next()?)?, u8::from_str_radix(words.next()?.get(..2)?, 16).ok()?))
    };
    text.lines().filter(|l| !l.starts_with('#')).filter_map(of).collect()
}

/// Another process gives the device another key. The file keeps its size and
/// the time of its last write, as clocks do not tell two quick writes apart.
fn rewrite(file: &Path, old: u8, new: u8) {
    let time = std::fs::metadata(file).unwrap().modified().unwrap();
    let key = |k: u8| format!("{k:02x}").repeat(16);
    let text = std::fs::read_to_string(file).unwrap().replace(&key(old), &key(new));
    std::fs::write(file, text).unwrap();
    std::fs::File::options().write(true).open(file).unwrap().set_modified(time).unwrap();
}

fn a_rewrite_with_the_same_size_and_time_is_read(folder: &Folder, within: Duration) {
    let file = folder.keys();
    link_keys::store(&file, &FIRST, &[1; 16], 4);
    assert_eq!(read(&file), [(FIRST, 1)]);
    rewrite(&file, 1, 2);
    let rewritten = Instant::now();
    while read(&file) != [(FIRST, 2)] {
        assert!(rewritten.elapsed() < within, "still the older key");
        std::thread::sleep(Duration::from_millis(50));
    }
    // The other process's key is not lost with the next change
    link_keys::store(&file, &SECOND, &[3; 16], 4);
    assert_eq!(on_disk(&file), [(FIRST, 2), (SECOND, 3)]);
}

#[test]
fn a_rewrite_shows_without_a_saver() {
    let _turn = turn();
    a_rewrite_with_the_same_size_and_time_is_read(&Folder::new("rewrite-alone"), Duration::ZERO);
}

/// Not at once: a file that was just written is read again after 5 s
#[test]
fn a_rewrite_shows_with_a_saver_a_little_later() {
    let _turn = turn();
    let _saver = Saver::start().unwrap();
    a_rewrite_with_the_same_size_and_time_is_read(&Folder::new("rewrite-saver"), Duration::from_secs(20));
}

/// Every read is one of the disk, however old the file is
fn nothing_is_kept_in_memory(folder: &Folder) {
    let file = folder.keys();
    link_keys::store(&file, &FIRST, &[1; 16], 4);
    let old = std::time::SystemTime::now() - Duration::from_secs(3600);
    std::fs::File::options().write(true).open(&file).unwrap().set_modified(old).unwrap();
    assert_eq!(read(&file), [(FIRST, 1)]);
    rewrite(&file, 1, 2);
    assert_eq!(read(&file), [(FIRST, 2)]);
}

#[test]
fn nothing_is_kept_in_memory_without_a_saver() {
    let _turn = turn();
    nothing_is_kept_in_memory(&Folder::new("nothing-kept"));
}

/// Somebody may still read the files then
#[test]
fn nothing_is_kept_in_memory_once_the_stack_stopped() {
    let _turn = turn();
    let saver = Saver::start().unwrap();
    saver.finish();
    nothing_is_kept_in_memory(&Folder::new("nothing-kept-after"));
}

/// As the core does when the stack did not answer in time and still runs
#[test]
fn two_threads_without_a_saver_lose_no_key() {
    let _turn = turn();
    let folder = Folder::new("two-threads");
    let file = folder.keys();
    for round in 0..200u8 {
        std::thread::scope(|s| {
            for device in [FIRST, SECOND] {
                let file = &file;
                s.spawn(move || link_keys::store(file, &device, &[round; 16], 4));
            }
        });
        let mut keys = read(&file);
        assert_eq!(keys, on_disk(&file), "round {round}");
        keys.sort();
        assert_eq!(keys, [(FIRST, round), (SECOND, round)], "round {round}");
    }
}

/// A device is forgotten while the stack stores the key of another one
#[test]
fn forgetting_a_device_loses_no_new_key_of_another() {
    let _turn = turn();
    let folder = Folder::new("forget-and-pair");
    let shared = folder.keys();
    let saver = Arc::new(Saver::start().unwrap());
    let mut own = FileLinkKeyStore::open_for_adapter(&shared, &ADAPTER).saved_by(Some(saver.clone()));
    let held = link_keys::adapter_file(&shared, &ADAPTER);
    for round in 0..200u8 {
        own.put(&SECOND, &[round; 16], 4);
        own.delete(&SECOND);
        link_keys::store(&shared, &SECOND, &[round; 16], 4);
        std::thread::scope(|s| {
            s.spawn(|| link_keys::forget_shared(&shared, Some(&held), &SECOND, Some(&saver)));
            s.spawn(|| own.put(&FIRST, &[round; 16], 4));
        });
        saver::settle();
        assert_eq!((read(&shared), on_disk(&shared)), (vec![(FIRST, round)], vec![(FIRST, round)]), "round {round}");
        assert_eq!(on_disk(&held), [(FIRST, round)], "round {round}");
    }
}

/// A device pairs again while it is being forgotten: what the stack stored
/// after it deleted the old key stays, in every file
#[test]
fn a_device_that_pairs_again_while_it_is_forgotten_keeps_its_new_key() {
    let _turn = turn();
    let folder = Folder::new("forget-and-pair-again");
    let shared = folder.keys();
    let other = [0xB2; 6];
    link_keys::store_for_adapter(&shared, Some(&other), &FIRST, &[9; 16], 4);
    let saver = Arc::new(Saver::start().unwrap());
    let mut own = FileLinkKeyStore::open_for_adapter(&shared, &ADAPTER).saved_by(Some(saver.clone()));
    let held = link_keys::adapter_file(&shared, &ADAPTER);
    own.keep_replaced(&FIRST, &[8; 16], 4);
    own.refuse_from_le(&FIRST);
    // The stack's thread, at once
    own.delete(&FIRST);
    link_keys::forget_shared(&shared, Some(&held), &FIRST, Some(&saver));
    assert!((own.take_replaced(&FIRST), own.refuses_from_le(&FIRST)) == (None, false));
    assert!(read(&shared).is_empty());
    // It goes on
    own.put(&FIRST, &[2; 16], 4);
    own.keep_replaced(&FIRST, &[3; 16], 4);
    own.refuse_from_le(&FIRST);
    // The caller's thread
    link_keys::forget_in_others(&shared, Some(&held), &FIRST, Some(&saver));
    saver::settle();
    assert_eq!((on_disk(&held), on_disk(&shared)), (vec![(FIRST, 2)], vec![(FIRST, 2)]));
    assert!(on_disk(&link_keys::adapter_file(&shared, &other)).is_empty());
    assert_eq!((own.refuses_from_le(&FIRST), own.take_replaced(&FIRST)), (true, Some(([3; 16], 4))));
}

/// le_device_db_entry_t
fn le_bond(addr: [u8; 6]) -> [u8; 60] {
    let mut v = [0; 60];
    v[8..14].copy_from_slice(&addr);
    v[30..46].fill(7);
    v[56] = 16;
    v
}

/// Two LE devices are forgotten at once: each change begins with a read, and
/// the later one would put the other's bond back
fn two_forgotten_at_once_both_go(folder: &Folder) {
    let bonds = folder.0.join("le_audio_bonds.tlv");
    let set = |device: [u8; 6]| le_sets::Stored {
        addr: LeAddr { addr: device, addr_type: 0 },
        sirk: [1; 16],
        size: 2,
        rank: 1,
    };
    SLOW_WRITES.store(3, Ordering::Relaxed);
    for round in 0..30 {
        let _ = std::fs::remove_file(&bonds);
        let mut store = le_bond_file::TlvFile::open(&bonds);
        for (i, device) in [FIRST, SECOND].into_iter().enumerate() {
            store.store(u32::from_be_bytes([b'B', b'T', b'D', i as u8]), &le_bond(device));
        }
        le_sets::write_file(&folder.0.join(le_sets::FILE_NAME), &[set(FIRST), set(SECOND)]).unwrap();
        std::thread::scope(|s| {
            for device in [FIRST, SECOND] {
                let bonds = &bonds;
                s.spawn(move || assert_eq!(le_bond_file::forget(bonds, &device).unwrap(), 1));
                s.spawn(move || assert!(le_sets::forget(&folder.0, device)));
            }
        });
        let left = le_bond_file::parse(&std::fs::read(&bonds).unwrap());
        assert_eq!(left.len(), 0, "bonds left in round {round}");
        assert_eq!(le_sets::read_file(&folder.0.join(le_sets::FILE_NAME)).unwrap(), [], "round {round}");
    }
    SLOW_WRITES.store(0, Ordering::Relaxed);
}

#[test]
fn two_le_devices_forgotten_at_once_both_go_without_a_saver() {
    let _turn = turn();
    two_forgotten_at_once_both_go(&Folder::new("two-forgotten"));
}

#[test]
fn two_le_devices_forgotten_at_once_both_go_with_a_saver() {
    let _turn = turn();
    let _saver = Saver::start().unwrap();
    two_forgotten_at_once_both_go(&Folder::new("two-forgotten-saver"));
}

fn time_of(call: impl FnOnce()) -> Duration {
    let began = Instant::now();
    call();
    began.elapsed()
}

/// The time of a read, in milliseconds
const SLOW: u64 = 300;
/// Without any read of the disk
const AT_ONCE: Duration = Duration::from_millis(SLOW / 2);

/// The stack's thread stores keys while audio plays
#[test]
fn a_key_right_after_another_waits_for_no_read() {
    let _turn = turn();
    let folder = Folder::new("key-after-key");
    let shared = folder.keys();
    let saver = Arc::new(Saver::start().unwrap());
    let mut own = FileLinkKeyStore::open_for_adapter(&shared, &ADAPTER).saved_by(Some(saver.clone()));
    own.keep_replaced(&FIRST, &[9; 16], 4);
    own.put(&FIRST, &[1; 16], 4);
    own.refuse_from_le(&FIRST);
    saver::settle();
    SLOW_READS.store(SLOW, Ordering::Relaxed);
    let took = time_of(|| {
        own.put(&SECOND, &[2; 16], 4);
        own.keep_replaced(&SECOND, &[8; 16], 4);
        own.delete(&FIRST);
    });
    SLOW_READS.store(0, Ordering::Relaxed);
    assert!(took < AT_ONCE, "{took:?}");
    saver::settle();
    assert_eq!(on_disk(&shared), [(SECOND, 2)]);
}

#[test]
fn a_key_stored_while_a_device_is_forgotten_waits_for_no_read() {
    let _turn = turn();
    let folder = Folder::new("key-while-forgetting");
    let shared = folder.keys();
    // Another adapter's file, not in memory
    link_keys::store_for_adapter(&shared, Some(&[0xB2; 6]), &SECOND, &[2; 16], 4);
    let saver = Arc::new(Saver::start().unwrap());
    let mut own = FileLinkKeyStore::open_for_adapter(&shared, &ADAPTER).saved_by(Some(saver.clone()));
    let held = link_keys::adapter_file(&shared, &ADAPTER);
    own.delete(&SECOND);
    link_keys::forget_shared(&shared, Some(&held), &SECOND, Some(&saver));
    own.put(&FIRST, &[1; 16], 4);
    saver::settle();
    SLOW_READS.store(SLOW, Ordering::Relaxed);
    let mut longest = Duration::ZERO;
    std::thread::scope(|s| {
        let forgets = s.spawn(|| link_keys::forget_in_others(&shared, Some(&held), &SECOND, Some(&saver)));
        let mut key = 1;
        while !forgets.is_finished() {
            key += 1;
            longest = longest.max(time_of(|| own.put(&FIRST, &[key; 16], 4)));
            std::thread::sleep(Duration::from_millis(5));
        }
        own.put(&FIRST, &[0; 16], 4);
    });
    SLOW_READS.store(0, Ordering::Relaxed);
    assert!(longest < AT_ONCE, "{longest:?}");
    saver::settle();
    assert_eq!((on_disk(&shared), on_disk(&held)), (vec![(FIRST, 0)], vec![(FIRST, 0)]));
    assert!(on_disk(&link_keys::adapter_file(&shared, &[0xB2; 6])).is_empty());
}

/// The first start with the file of an old version: it is encrypted as it is
/// read, and not over a key that was stored meanwhile
#[test]
fn encrypting_an_old_file_loses_no_new_key() {
    let _turn = turn();
    for with_a_saver in [false, true] {
        let folder = Folder::new("old-file");
        let file = folder.keys();
        std::fs::write(&file, format!("01-01-01-01-01-01 {} 4\n", "01".repeat(16))).unwrap();
        let _saver = with_a_saver.then(|| Saver::start().unwrap());
        SLOW_ENCRYPTION.store(200, Ordering::Relaxed);
        std::thread::scope(|s| {
            s.spawn(|| read(&file));
            while SLOW_ENCRYPTION.load(Ordering::Relaxed) != 0 {
                std::thread::yield_now();
            }
            link_keys::store(&file, &SECOND, &[2; 16], 4);
        });
        assert_eq!((read(&file), on_disk(&file)), (vec![(FIRST, 1), (SECOND, 2)], vec![(FIRST, 1), (SECOND, 2)]));
    }
}

/// A backup encrypts the file of an old version while a stack stores a key
#[test]
fn a_backup_that_encrypts_an_old_file_loses_no_new_key() {
    let _turn = turn();
    let folder = Folder::new("backup-old-file");
    let file = folder.keys();
    let saver = Arc::new(Saver::start().unwrap());
    std::fs::write(&file, format!("01-01-01-01-01-01 {} 4\n", "01".repeat(16))).unwrap();
    // The stack read it as it was: it is a plain file again by now
    let mut own = FileLinkKeyStore::open(&file).saved_by(Some(saver.clone()));
    std::fs::write(&file, format!("01-01-01-01-01-01 {} 4\n", "01".repeat(16))).unwrap();
    SLOW_ENCRYPTION.store(200, Ordering::Relaxed);
    std::thread::scope(|s| {
        s.spawn(|| saver::alone(&file, || from_disk(&file)));
        while SLOW_ENCRYPTION.load(Ordering::Relaxed) != 0 {
            std::thread::yield_now();
        }
        // The stack's thread does not wait for the backup
        assert!(time_of(|| own.put(&SECOND, &[2; 16], 4)) < Duration::from_millis(100));
    });
    saver::settle();
    assert_eq!((read(&file), on_disk(&file)), (vec![(FIRST, 1), (SECOND, 2)], vec![(FIRST, 1), (SECOND, 2)]));
}

/// Windows' keys are taken for an adapter while the stack of another one
/// stores a key
#[test]
fn a_key_stored_while_others_are_imported_waits_for_no_write() {
    let _turn = turn();
    let folder = Folder::new("key-while-importing");
    let shared = folder.keys();
    let other = [0xB2; 6];
    link_keys::store_for_adapter(&shared, Some(&other), &SECOND, &[2; 16], 4);
    let saver = Arc::new(Saver::start().unwrap());
    let mut own = FileLinkKeyStore::open_for_adapter(&shared, &ADAPTER).saved_by(Some(saver.clone()));
    SLOW_WRITES.store(SLOW, Ordering::Relaxed);
    let mut longest = Duration::ZERO;
    std::thread::scope(|s| {
        let imports = s.spawn(|| link_keys::store_for_adapter(&shared, Some(&other), &SECOND, &[3; 16], 4));
        // Not until it is done: it waits for these as well
        for key in 1..=15 {
            longest = longest.max(time_of(|| own.put(&FIRST, &[key; 16], 4)));
            std::thread::sleep(Duration::from_millis(20));
        }
        imports.join().unwrap();
        own.put(&FIRST, &[0; 16], 4);
        saver::settle();
    });
    SLOW_WRITES.store(0, Ordering::Relaxed);
    assert!(longest < AT_ONCE, "{longest:?}");
    let sorted = |file: &Path| {
        let mut keys = on_disk(file);
        keys.sort();
        keys
    };
    assert_eq!(sorted(&shared), [(FIRST, 0), (SECOND, 3)]);
    assert_eq!(sorted(&link_keys::adapter_file(&shared, &other)), [(SECOND, 3)]);
}
