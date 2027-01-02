//! How long the calls take that a stack makes on the threads that pace audio,
//! with the files written there and on the saver's thread:
//!
//! ```text
//! cargo test --release -p bt-store --test time_of_a_save -- --ignored --nocapture
//! ```

use std::hint::black_box;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bt_api::le::{LeAddr, LeGattChar, LeGattService};
use bt_api::store::{LinkKeyStore, TlvStore};
use bt_store::link_keys::FileLinkKeyStore;
use bt_store::saver::Saver;
use bt_store::{hid_files, le_bond_file, le_gatt_cache, le_sets};

#[allow(unused_imports)]
#[path = "../src/secret_files/for_tests.rs"]
mod for_tests;

const RUNS: u8 = 100;

/// On Linux the program waits for the disk before a secret file replaces the
/// old one, which os-api's stand-in does not
fn write_secret(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if cfg!(windows) {
        return for_tests::write_secret(path, data);
    }
    let tmp = path.with_extension("tmp");
    for_tests::write_secret(&tmp, data)?;
    std::fs::File::open(&tmp)?.sync_all()?;
    std::fs::rename(&tmp, path)
}

/// Median and longest time of the calls
fn time(mut call: impl FnMut(u8)) -> (Duration, Duration) {
    let mut times: Vec<Duration> = (0..RUNS)
        .map(|n| {
            let began = Instant::now();
            call(n);
            let took = began.elapsed();
            // As between two packets
            std::thread::sleep(Duration::from_millis(10));
            took
        })
        .collect();
    times.sort();
    (times[times.len() / 2], times[times.len() - 1])
}

fn services(n: u8) -> le_gatt_cache::CachedDb {
    let service = |s: u16| LeGattService {
        uuid16: 0x1800 + s,
        uuid128: [0; 16],
        start_handle: s * 20 + 1,
        end_handle: s * 20 + 20,
        primary: true,
        included_by: 0,
        chars: (0..6)
            .map(|c| LeGattChar {
                uuid16: 0x2A00 + c,
                uuid128: [0; 16],
                start_handle: s * 20 + c * 3 + 2,
                value_handle: s * 20 + c * 3 + 3,
                end_handle: s * 20 + c * 3 + 4,
                properties: 0x12,
            })
            .collect(),
    };
    le_gatt_cache::CachedDb {
        address: "00:A2:D0:00:00:12".into(),
        address_type: 0,
        hash: Some([n; 16]),
        services: (0..12).map(service).collect(),
    }
}

fn measure(dir: &Path, saver: Option<&Arc<Saver>>) {
    let show = |what: &str, (median, longest): (Duration, Duration)| {
        println!("  {what:<28} median {median:>10.1?}, longest {longest:>10.1?}");
    };
    println!("{}:", if saver.is_some() { "On the saver's thread" } else { "On the calling thread" });
    let addr = [0, 0xA2, 0xD0, 0, 0, 0x12];
    let mut bonds = le_bond_file::TlvFile::open(&dir.join("le_audio_bonds.tlv")).saved_by(saver.cloned());
    show("a subscription (LE bonds)", time(|n| bonds.store(1, &[n + 1; 60])));
    let mut keys = FileLinkKeyStore::open_for_adapter(&dir.join("link_keys.txt"), &[0xA1; 6]).saved_by(saver.cloned());
    show("a new link key", time(|n| keys.put(&addr, &[n; 16], 4)));
    let set = |n| le_sets::Stored { addr: LeAddr { addr, addr_type: 0 }, sirk: [n; 16], size: 2, rank: 1 };
    show("a coordinated set", time(|n| le_sets::save(&dir.join(le_sets::FILE_NAME), &[set(n)], saver)));
    let file = dir.join(le_gatt_cache::FILE_NAME);
    show("a device's GATT services", time(|n| assert!(le_gatt_cache::store(&file, services(n), saver))));
    show("a keyboard's descriptor", time(|n| hid_files::save_descriptor(dir, &addr, 0, &[n; 200], saver)));
    if saver.is_some() {
        bt_store::saver::settle();
    }
    show("reading GATT services", time(|_| drop(black_box(le_gatt_cache::load(&file, "00:A2:D0:00:00:12")))));
}

#[test]
#[ignore = "prints times"]
fn time_of_a_save() {
    bt_store::secret_files::set(bt_store::secret_files::SecretFiles {
        read: for_tests::read_secret,
        write: write_secret,
    });
    // /tmp may be kept in memory: SAVE_FOLDER is a folder on the disk
    let base = std::env::var_os("SAVE_FOLDER").map_or_else(std::env::temp_dir, Into::into);
    let dir = base.join(format!("bluecaster-save-times-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    measure(&dir, None);
    let saver = Arc::new(Saver::start().unwrap());
    measure(&dir, Some(&saver));
    drop(saver);
    let _ = std::fs::remove_dir_all(&dir);
}
