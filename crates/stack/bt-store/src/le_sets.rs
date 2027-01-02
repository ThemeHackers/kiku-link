//! `le_audio_csip.txt`: the Set Identity Resolving Keys (SIRK) of bonded
//! members of coordinated sets, one line per device:
//!
//! ```text
//! <identity address> <address type> <SIRK> <set size> <rank>
//! ```
//!
//! The SIRK resolves the set's private addresses, as an IRK does a
//! device's: the file is encrypted for the Windows user
//! ([`crate::secret_files`]).

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use bt_api::le::LeAddr;

use crate::saver::{self, Forgetting, Saver};

/// The target of this module's log lines: its path from when it was in
/// bt-host, which the diagnostics match on
const LOG_TARGET: &str = "bt_host::le::modules::csip";

/// A SIRK, most significant octet first
pub type Key = [u8; 16];

pub const FILE_NAME: &str = "le_audio_csip.txt";
const FILE_HEADER: &str =
    "# BlueCaster LE Audio: SIRK of bonded coordinated set members (identity address, type, SIRK, size, rank)\n";

/// 32 lowercase hex digits, most significant octet first
fn key_hex(k: &Key) -> String {
    k.iter().map(|b| format!("{b:02x}")).collect()
}

/// 32 hex digits, most significant octet first; None if malformed
fn parse_key(hex: &str) -> Option<Key> {
    if hex.len() != 32 || !hex.is_ascii() {
        return None;
    }
    let mut k = [0u8; 16];
    for (i, b) in k.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(k)
}

/// A SIRK kept for a bonded device (le_audio_csip.txt)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    /// Identity address
    pub addr: LeAddr,
    pub sirk: Key,
    pub size: u8,
    pub rank: u8,
}

/// One line of le_audio_csip.txt: "<identity> <type> <SIRK hex> <size>
/// <rank>"; None for a comment or a malformed line
fn parse_stored_line(line: &str) -> Option<Stored> {
    if line.starts_with('#') {
        return None;
    }
    let mut it = line.split_whitespace();
    let addr = bt_api::parse_addr(it.next()?)?;
    let addr_type: u8 = it.next()?.parse().ok()?;
    let sirk = parse_key(it.next()?)?;
    let size: u8 = it.next()?.parse().ok()?;
    let rank: u8 = it.next()?.parse().ok()?;
    Some(Stored { addr: LeAddr { addr, addr_type }, sirk, size, rank })
}

fn format_stored(stored: &[Stored]) -> String {
    let mut s = String::from(FILE_HEADER);
    for x in stored {
        s.push_str(&format!("{} {} {} {} {}\n", x.addr, x.addr.addr_type, key_hex(&x.sirk), x.size, x.rank));
    }
    s
}

/// The kept members in the file `path`; Err when it cannot be read or
/// decrypted
pub fn read_file(path: &Path) -> std::io::Result<Vec<Stored>> {
    let bytes = crate::secret_files::read(path)?;
    Ok(String::from_utf8_lossy(&bytes).lines().filter_map(parse_stored_line).collect())
}

/// Writes the whole file, encrypted, on the thread of `saver` (None: here)
pub fn save(path: &Path, stored: &[Stored], saver: Option<&Arc<Saver>>) {
    saver::save(saver, path, format_stored(stored).into_bytes(), |path, data| {
        crate::secret_files::to_disk(path, data)
            .map_err(|e| tracing::warn!(target: LOG_TARGET, "CSIP: cannot write the SIRK file: {e}"))
    });
}

/// Writes the whole file, encrypted
pub fn write_file(path: &Path, stored: &[Stored]) -> std::io::Result<()> {
    crate::secret_files::write(path, format_stored(stored).as_bytes())
}

/// The identity addresses of the bonded members of each set kept in
/// `<bond_dir>\le_audio_csip.txt`, read without a stack (empty when there
/// is no such file or it cannot be decrypted). Only addresses leave this
/// function: the SIRK stays in the encrypted file.
pub fn stored_sets(bond_dir: &Path) -> Vec<Vec<[u8; 6]>> {
    let Ok(stored) = read_file(&bond_dir.join(FILE_NAME)) else { return Vec::new() };
    group_by_sirk(stored.into_iter())
}

/// The members kept there with a public identity address
pub fn public_members(bond_dir: &Path) -> Vec<[u8; 6]> {
    let Ok(stored) = read_file(&bond_dir.join(FILE_NAME)) else { return Vec::new() };
    stored.iter().filter(|s| s.addr.addr_type == 0).map(|s| s.addr.addr).collect()
}

fn group_by_sirk(stored: impl Iterator<Item = Stored>) -> Vec<Vec<[u8; 6]>> {
    let mut groups: Vec<(Key, Vec<[u8; 6]>)> = Vec::new();
    for s in stored {
        match groups.iter_mut().find(|(k, _)| *k == s.sirk) {
            Some((_, members)) if !members.contains(&s.addr.addr) => members.push(s.addr.addr),
            Some(_) => {}
            None => groups.push((s.sirk, vec![s.addr.addr])),
        }
    }
    groups.into_iter().map(|(_, m)| m).collect()
}

/// Drops `addr`'s line from `<bond_dir>\le_audio_csip.txt` while no stack
/// holds it (a forgotten device). True when a line was dropped.
pub fn forget(bond_dir: &Path, addr: [u8; 6]) -> bool {
    /// One at a time: each begins with a read
    static ONE: Mutex<()> = Mutex::new(());
    // Dropped after the lock, which waits for the disk
    let saver = Saver::running();
    let _forgetting = Forgetting::begin();
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let path = bond_dir.join(FILE_NAME);
    let Ok(stored) = read_file(&path) else { return false };
    let kept: Vec<Stored> = stored.iter().filter(|s| s.addr.addr != addr).cloned().collect();
    if kept.len() == stored.len() {
        return false;
    }
    if saver.is_some() {
        save(&path, &kept, saver.as_ref());
        return true;
    }
    if let Err(e) = write_file(&path, &kept) {
        tracing::warn!(target: LOG_TARGET, "CSIP: cannot write the SIRK file: {e}");
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saver::busy_disk::BusyDisk;
    use crate::secret_files::for_tests;

    /// CSIS 1.0.1 appendix A.1
    const SAMPLE_SIRK: Key =
        [0x45, 0x7d, 0x7d, 0x09, 0x21, 0xa1, 0xfd, 0x22, 0xce, 0xcd, 0x8c, 0x86, 0xdd, 0x72, 0xcc, 0xcd];

    #[test]
    fn keys_as_hex() {
        assert_eq!(key_hex(&SAMPLE_SIRK), "457d7d0921a1fd22cecd8c86dd72cccd");
        assert_eq!(parse_key("457d7d0921a1fd22cecd8c86dd72cccd"), Some(SAMPLE_SIRK));
        assert_eq!(parse_key("457D7D0921A1FD22CECD8C86DD72CCCD"), Some(SAMPLE_SIRK));
        assert_eq!(parse_key("457d7d0921a1fd22cecd8c86dd72ccc"), None);
        assert_eq!(parse_key("457d7d0921a1fd22cecd8c86dd72cccd0"), None);
        assert_eq!(parse_key("x57d7d0921a1fd22cecd8c86dd72cccd"), None);
    }

    #[test]
    fn stored_file_round_trip() {
        let s = Stored {
            addr: LeAddr { addr: [0xC0, 0x01, 0x02, 0x03, 0x04, 0x05], addr_type: 1 },
            sirk: SAMPLE_SIRK,
            size: 2,
            rank: 1,
        };
        let text = format_stored(std::slice::from_ref(&s));
        assert_eq!(
            text,
            "# BlueCaster LE Audio: SIRK of bonded coordinated set members (identity address, type, SIRK, size, rank)\n\
             C0:01:02:03:04:05 1 457d7d0921a1fd22cecd8c86dd72cccd 2 1\n"
        );
        let back: Vec<Stored> = text.lines().filter_map(parse_stored_line).collect();
        assert_eq!(back, vec![s]);
        assert_eq!(parse_stored_line("C0:01:02:03:04:05 1 457d7d0921a1fd22cecd8c86dd72cccd 2"), None);
        assert_eq!(parse_stored_line("C0:01:02:03:04 1 457d7d0921a1fd22cecd8c86dd72cccd 2 1"), None);
        assert_eq!(parse_stored_line("C0:01:02:03:04:05 1 nothex 2 1"), None);
        assert_eq!(parse_stored_line(""), None);
    }

    #[test]
    fn stored_members_group_by_their_set() {
        let other: Key = [0x11; 16];
        let line = |a: u8, k: &Key, rank: u8| Stored {
            addr: LeAddr { addr: [0xC0, 0, 0, 0, 0, a], addr_type: 1 },
            sirk: *k,
            size: 2,
            rank,
        };
        let stored = [
            line(1, &SAMPLE_SIRK, 1),
            line(3, &other, 1),
            line(2, &SAMPLE_SIRK, 2),
            // The same member twice: once
            line(2, &SAMPLE_SIRK, 2),
        ];
        let text = format_stored(&stored);
        let parsed = text.lines().filter_map(parse_stored_line);
        assert_eq!(
            group_by_sirk(parsed),
            vec![vec![[0xC0, 0, 0, 0, 0, 1], [0xC0, 0, 0, 0, 0, 2]], vec![[0xC0, 0, 0, 0, 0, 3]]]
        );
    }

    #[test]
    fn a_forgotten_member_leaves_the_sirk_file() {
        let dir = std::env::temp_dir().join(format!("bluecaster-csip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let line = |a: u8| Stored {
            addr: LeAddr { addr: [0xC0, 0, 0, 0, 0, a], addr_type: 1 },
            sirk: SAMPLE_SIRK,
            size: 2,
            rank: a,
        };
        write_file(&dir.join(FILE_NAME), &[line(1), line(2)]).unwrap();
        assert_eq!(stored_sets(&dir), vec![vec![[0xC0, 0, 0, 0, 0, 1], [0xC0, 0, 0, 0, 0, 2]]]);
        assert!(public_members(&dir).is_empty());
        let public = Stored { addr: LeAddr { addr: [0x70, 0, 0, 0, 0, 3], addr_type: 0 }, ..line(3) };
        write_file(&dir.join(FILE_NAME), &[line(1), line(2), public]).unwrap();
        assert_eq!(public_members(&dir), [[0x70, 0, 0, 0, 0, 3]]);
        assert!(forget(&dir, [0x70, 0, 0, 0, 0, 3]));
        assert!(forget(&dir, [0xC0, 0, 0, 0, 0, 1]));
        assert!(!forget(&dir, [0xC0, 0, 0, 0, 0, 1]));
        assert_eq!(stored_sets(&dir), vec![vec![[0xC0, 0, 0, 0, 0, 2]]]);
        // On the saver's thread
        let saver = Arc::new(Saver::start().unwrap());
        let busy = BusyDisk::new(&saver);
        save(&dir.join(FILE_NAME), &[line(3)], Some(&saver));
        let now = vec![vec![[0xC0, 0, 0, 0, 0, 3]]];
        assert_eq!(stored_sets(&dir), now);
        assert_eq!(for_tests::read_secret(&dir.join(FILE_NAME)).unwrap(), format_stored(&[line(2)]).as_bytes());
        drop(busy);
        crate::saver::settle();
        assert_eq!(for_tests::read_secret(&dir.join(FILE_NAME)).unwrap(), format_stored(&[line(3)]).as_bytes());
        assert_eq!(stored_sets(&dir), now);
        // No file: no sets
        assert!(stored_sets(&dir.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    mod fuzz {
        use proptest::prelude::*;

        use super::*;

        proptest! {
            #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

            /// Any line; what is taken is written so that it is read the same
            #[test]
            fn any_line(line in prop_oneof![
                "([0-9A-F]{2}[:-]){5}[0-9A-F]{2} [0-2] [0-9a-fé]{31,33} [0-9]{1,3} [0-9]{1,3}",
                "[ -~é#]{0,80}",
            ]) {
                if let Some(s) = parse_stored_line(&line) {
                    let text = format_stored(std::slice::from_ref(&s));
                    prop_assert_eq!(text.lines().filter_map(parse_stored_line).collect::<Vec<_>>(), vec![s]);
                }
            }
        }
    }
}
