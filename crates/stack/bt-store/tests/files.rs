//! Every file kind against a file that the code before this crate wrote
//! (`tests/fixtures`, made with bt-host's own modules; the addresses and keys
//! are made up): it reads as the same values, and the same values are
//! written as the same bytes. A failure here means that users' pairings do
//! not survive an update.

use std::path::{Path, PathBuf};

use bt_api::le::{LeAddr, LeGattChar, LeGattService};
use bt_api::pairing::ImportedLeBond;
use bt_api::store::{LinkKeyStore, TlvStore};
use bt_store::{hid_files, le_bond_file, le_gatt_cache, le_import, le_sets, link_keys};

#[path = "../src/secret_files/for_tests.rs"]
mod for_tests;

/// The adapter of link_keys_00A2D0000001.txt
const ADAPTER: [u8; 6] = [0x00, 0xA2, 0xD0, 0, 0, 0x01];

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)).unwrap()
}

/// A text fixture with the line ends the program writes: CI checks text out
/// with CRLF
fn text(name: &str) -> String {
    String::from_utf8(fixture(name)).unwrap().replace("\r\n", "\n")
}

/// An empty folder of its own, removed at the end
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        // As the program does at start
        bt_store::secret_files::set(bt_store::secret_files::SecretFiles {
            read: for_tests::read_secret,
            write: for_tests::write_secret,
        });
        let dir = std::env::temp_dir().join(format!("bluecaster-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    fn put(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let file = self.0.join(name);
        std::fs::write(&file, bytes).unwrap();
        file
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An encrypted file's content
fn decrypted(file: &Path) -> Vec<u8> {
    assert!(for_tests::is_encrypted(&std::fs::read(file).unwrap()));
    for_tests::read_secret(file).unwrap()
}

fn dev(last: u8) -> [u8; 6] {
    [0x00, 0xA2, 0xD0, 0, 0, last]
}

fn random(last: u8) -> [u8; 6] {
    [0xC0, 0xA2, 0xD0, 0, 0, last]
}

#[test]
fn link_keys_read_and_written_as_before() {
    let key: [u8; 16] = std::array::from_fn(|i| (i * 0x11) as u8);
    let expected = [(dev(0x10), [0x10; 16], 4), (dev(0x11), key, 5), (dev(0x12), [0x12; 16], 8)];
    let dir = Dir::new("link-keys");
    let names = ["link_keys.txt", "link_keys_00A2D0000001.txt", "link_keys_replaced.txt", "link_keys_refused.txt"];
    for name in names {
        dir.put(name, text(name));
    }
    let shared = dir.0.join(names[0]);
    let entries =
        |s: &link_keys::FileLinkKeyStore| s.entries().iter().map(|e| (e.addr, e.key, e.key_type)).collect::<Vec<_>>();
    assert_eq!(entries(&link_keys::FileLinkKeyStore::open(&shared)), expected);
    let mut own = link_keys::FileLinkKeyStore::open_for_adapter(&shared, &ADAPTER);
    assert_eq!(entries(&own), expected);
    // The marks: 0x10 copied, 0x12 derived
    assert!(own.is_from_le(&dev(0x12)) && !own.is_from_le(&dev(0x10)) && !own.is_from_le(&dev(0x11)));
    assert!(own.refuses_from_le(&dev(0x11)) && own.refuses_from_le(&dev(0x13)) && !own.refuses_from_le(&dev(0x12)));
    // Reading changed nothing but the encryption
    for name in &names[..2] {
        assert_eq!(String::from_utf8(decrypted(&dir.0.join(name))).unwrap(), text(name), "{name}");
    }
    assert_eq!(std::fs::read_to_string(dir.0.join(names[3])).unwrap(), text(names[3]));
    assert_eq!(own.take_replaced(&dev(0x12)), Some(([0x21; 16], 4)));

    // The same steps write the same files
    let dir = Dir::new("link-keys-new");
    let shared = dir.0.join(names[0]);
    link_keys::store(&shared, &dev(0x10), &[0x10; 16], 4);
    let mut own = link_keys::FileLinkKeyStore::open_for_adapter(&shared, &ADAPTER);
    own.put(&dev(0x11), &key, 5);
    own.put(&dev(0x12), &[0x12; 16], 8);
    own.mark_from_le(&dev(0x12));
    own.keep_replaced(&dev(0x12), &[0x21; 16], 4);
    own.refuse_from_le(&dev(0x11));
    own.refuse_from_le(&dev(0x13));
    for name in &names[..3] {
        assert_eq!(String::from_utf8(decrypted(&dir.0.join(name))).unwrap(), text(name), "{name}");
    }
    assert_eq!(std::fs::read_to_string(dir.0.join(names[3])).unwrap(), text(names[3]));
}

#[test]
fn le_bonds_read_and_written_as_before() {
    let bond = |addr_type, addr, ltk: u8, secure_connection| le_bond_file::StoredLeBond {
        addr_type,
        addr,
        irk: [0x11; 16],
        ltk: std::array::from_fn(|i| ltk + i as u8),
        ediv: 0x1234,
        rand: [1, 2, 3, 4, 5, 6, 7, 8],
        key_size: 16,
        authenticated: true,
        secure_connection,
    };
    let bytes = fixture("le_audio_bonds.tlv");
    let dir = Dir::new("bonds");
    let file = dir.put("le_audio_bonds.tlv", &bytes);
    assert_eq!(
        le_bond_file::read(&file).unwrap(),
        [bond(0, dev(0x10), 0x20, true), bond(1, random(0x11), 0x60, false)]
    );
    assert_eq!(decrypted(&file), bytes);

    // Every value out of the file into a new one: the same bytes
    let mut old = le_bond_file::TlvFile::open(&file);
    let copy = dir.0.join("copy.tlv");
    let mut new = le_bond_file::TlvFile::open(&copy);
    for tag in [*b"BTD\0", *b"BTC\0", *b"BTDB", *b"BTD\x01", *b"AWS\x01"].map(u32::from_be_bytes) {
        new.store(tag, &old.get(tag).unwrap());
    }
    assert_eq!(decrypted(&copy), bytes);
}

#[test]
fn windows_le_keys_read_and_written_as_before() {
    let pending = |n: u8, random_addr: bool| le_import::PendingLeBond {
        classic: dev(n),
        bond: ImportedLeBond {
            identity_addr_type: u8::from(random_addr),
            identity_addr: if random_addr { random(n) } else { dev(n) },
            irk: [n; 16],
            ltk: std::array::from_fn(|i| 0xF0 - n + i as u8),
            key_size: 16,
            ediv: 0x1234,
            rand: [1, 2, 3, 4, 5, 6, 7, 8],
            authenticated: random_addr,
            secure_connection: !random_addr,
        },
    };
    let all = [pending(0x10, false), pending(0x11, true)];
    let dir = Dir::new("windows-keys");
    let file = dir.put("windows_le_keys.txt", text("windows_le_keys.txt"));
    assert_eq!(le_import::load(&file), all);
    let new = dir.0.join("new.txt");
    for p in all {
        le_import::add(&new, p);
    }
    assert_eq!(String::from_utf8(decrypted(&new)).unwrap(), text("windows_le_keys.txt"));
}

#[test]
fn coordinated_sets_read_and_written_as_before() {
    let member = |n: u8, sirk: u8, size, rank| le_sets::Stored {
        addr: LeAddr { addr: random(n), addr_type: u8::from(n != 0x12) },
        sirk: std::array::from_fn(|i| sirk + i as u8),
        size,
        rank,
    };
    let all = [member(0x10, 0x40, 2, 1), member(0x12, 0x80, 0, 0), member(0x11, 0x40, 2, 2)];
    let dir = Dir::new("sets");
    let file = dir.put(le_sets::FILE_NAME, text("le_audio_csip.txt"));
    assert_eq!(le_sets::read_file(&file).unwrap(), all);
    assert_eq!(le_sets::stored_sets(&dir.0), [vec![random(0x10), random(0x11)], vec![random(0x12)]]);
    let new = dir.0.join("new.txt");
    le_sets::write_file(&new, &all).unwrap();
    assert_eq!(String::from_utf8(decrypted(&new)).unwrap(), text("le_audio_csip.txt"));
}

#[test]
fn gatt_services_read_and_written_as_before() {
    let chr = |uuid16, start_handle, value_handle, end_handle, properties| LeGattChar {
        uuid16,
        uuid128: [0; 16],
        start_handle,
        value_handle,
        end_handle,
        properties,
    };
    let service = |uuid16, uuid128, start_handle, end_handle, primary, included_by, chars| LeGattService {
        uuid16,
        uuid128,
        start_handle,
        end_handle,
        primary,
        included_by,
        chars,
    };
    let services = vec![
        service(0x1801, [0; 16], 1, 9, true, 0, vec![chr(0x2A05, 2, 3, 4, 0x20), chr(0x2B2A, 6, 7, 7, 0x02)]),
        service(0, std::array::from_fn(|i| 0xD0 + i as u8), 0x10, 0x2F, true, 0, vec![]),
        service(0x1846, [0; 16], 0x30, 0xFFFF, false, 0x10, vec![]),
    ];
    let with_hash = le_gatt_cache::CachedDb {
        address: "00:A2:D0:00:00:10".into(),
        address_type: 0,
        hash: Some([0xAB; 16]),
        services: services.clone(),
    };
    let without = le_gatt_cache::CachedDb {
        address: "C0:A2:D0:00:00:11".into(),
        address_type: 1,
        hash: None,
        services: services[1..].to_vec(),
    };
    let dir = Dir::new("gatt");
    let file = dir.put(le_gatt_cache::FILE_NAME, text("le_gatt_cache.txt"));
    assert_eq!(le_gatt_cache::load(&file, "00:A2:D0:00:00:10"), Some(with_hash.clone()));
    assert_eq!(le_gatt_cache::load(&file, "C0:A2:D0:00:00:11"), Some(without.clone()));
    let new = dir.0.join("new.txt");
    assert!(le_gatt_cache::store(&new, with_hash, None) && le_gatt_cache::store(&new, without, None));
    assert_eq!(std::fs::read_to_string(&new).unwrap(), text("le_gatt_cache.txt"));
}

#[test]
fn hid_files_read_and_written_as_before() {
    let keyboard = dev(0x20);
    let report = |instance, value_handle, id, kind| hid_files::KeptReport { instance, value_handle, id, kind };
    let reports = [report(0, 0x12, 1, 1), report(0, 0x16, 1, 2), report(1, 0x31, 0, 1)];
    let dir = Dir::new("hid");
    dir.put("00A2D0000020.reports", text("00A2D0000020.reports"));
    assert_eq!(hid_files::read_reports(&dir.0, &keyboard), reports);

    let new = dir.0.join("hid_descriptors");
    hid_files::write_reports(&new, &keyboard, &reports).unwrap();
    assert_eq!(std::fs::read_to_string(new.join("00A2D0000020.reports")).unwrap(), text("00A2D0000020.reports"));
    for (instance, name) in ["00A2D0000020.bin", "00A2D0000020-1.bin"].into_iter().enumerate() {
        // Under another name: the repository ignores *.bin
        let descriptor = fixture(&format!("keyboard-{instance}.descriptor"));
        hid_files::write_descriptor(&new, &keyboard, instance, &descriptor).unwrap();
        assert_eq!(std::fs::read(new.join(name)).unwrap(), descriptor);
        assert_eq!(hid_files::read_descriptor(&new.join(name)), Some(descriptor));
    }
}
