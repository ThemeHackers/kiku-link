//! `hearing_aid_pairs.txt`: the pairs of hearing aids that played together,
//! one line per pair, so that the other one is connected without a search:
//!
//! ```text
//! <HiSyncId, 16 hex digits> <left address> <type> <P|-> <right address> <type> <P|->
//! ```
//!
//! The addresses are those the bonds are kept under. `P`: the hearing aid
//! advertises with private addresses, and is only found by a scan. The last
//! pair that played comes last.

use std::io;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use bt_api::le::LeAddr;

use crate::saver::{self, Forgetting, Saver};

const LOG_TARGET: &str = "bt_store::asha_pairs";

pub const FILE_NAME: &str = "hearing_aid_pairs.txt";
/// Pairs kept; the one that played least recently goes first
const MAX: usize = 16;

/// One side of a pair
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Side {
    /// Its identity address
    pub addr: LeAddr,
    /// It advertises with private addresses
    pub private: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    pub hi_sync_id: [u8; 8],
    pub left: Side,
    pub right: Side,
}

impl Pair {
    fn has(&self, addr: [u8; 6]) -> bool {
        self.left.addr.addr == addr || self.right.addr.addr == addr
    }

    fn line(&self) -> String {
        let id: String = self.hi_sync_id.iter().map(|b| format!("{b:02x}")).collect();
        let side = |s: Side| format!("{} {} {}", s.addr, s.addr.addr_type, if s.private { 'P' } else { '-' });
        format!("{id} {} {}\n", side(self.left), side(self.right))
    }

    /// None: malformed
    fn parse(line: &str) -> Option<Pair> {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [id, left @ .., _, _, _] = fields.as_slice() else { return None };
        let right = &fields[fields.len() - 3..];
        if id.len() != 16 || !id.is_ascii() {
            return None;
        }
        let mut hi_sync_id = [0; 8];
        for (i, b) in hi_sync_id.iter_mut().enumerate() {
            *b = u8::from_str_radix(&id[2 * i..2 * i + 2], 16).ok()?;
        }
        let side = |fields: &[&str]| {
            let [addr, addr_type, private] = fields else { return None };
            let private = match *private {
                "P" => true,
                "-" => false,
                _ => return None,
            };
            Some(Side { addr: LeAddr { addr: bt_api::parse_addr(addr)?, addr_type: addr_type.parse().ok()? }, private })
        };
        Some(Pair { hi_sync_id, left: side(left)?, right: side(right)? })
    }
}

/// `pair` as the last of `pairs`, in place of those it shares an ID or a
/// hearing aid with
fn with(mut pairs: Vec<Pair>, pair: Pair) -> Vec<Pair> {
    pairs.retain(|p| p.hi_sync_id != pair.hi_sync_id && !p.has(pair.left.addr.addr) && !p.has(pair.right.addr.addr));
    pairs.push(pair);
    pairs.drain(..pairs.len().saturating_sub(MAX));
    pairs
}

fn read_all(path: &Path) -> Vec<Pair> {
    let bytes = saver::read(path, |path| std::fs::read(path)).unwrap_or_default();
    String::from_utf8_lossy(&bytes).lines().filter_map(Pair::parse).collect()
}

/// Reads the pairs, and writes what `change` makes of them, if that differs.
/// Through the saver's thread while a stack runs; the caller waits for the
/// disk then too, so not on a thread that paces audio.
fn change(bond_dir: &Path, change: impl FnOnce(Vec<Pair>) -> Vec<Pair>) {
    /// One at a time: each begins with a read
    static ONE: Mutex<()> = Mutex::new(());
    // Dropped after the lock, which waits for the disk
    let saver = Saver::running();
    let _forgetting = Forgetting::begin();
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let path = bond_dir.join(FILE_NAME);
    let before = read_all(&path);
    let after = change(before.clone());
    if after == before {
        return;
    }
    let text: String = after.iter().map(Pair::line).collect();
    saver::save(saver.as_ref(), &path, text.into_bytes(), |path, data| {
        write(path, data)
            .map_err(|e| tracing::warn!(target: LOG_TARGET, "the pairs of hearing aids were not saved: {}", e.kind()))
    });
}

fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    path.parent().map_or(Ok(()), std::fs::create_dir_all)?;
    saver::replace(path, data)
}

/// The pair with this HiSyncId, kept in the folder of the bonds
pub fn load(bond_dir: &Path, hi_sync_id: [u8; 8]) -> Option<Pair> {
    read_all(&bond_dir.join(FILE_NAME)).into_iter().find(|p| p.hi_sync_id == hi_sync_id)
}

/// Keeps a pair that plays. Not for a thread that paces audio.
pub fn keep(bond_dir: &Path, pair: Pair) {
    change(bond_dir, |pairs| with(pairs, pair));
}

/// Drops the pair of the hearing aid with this address: it was forgotten
pub fn forget(bond_dir: &Path, addr: [u8; 6]) {
    change(bond_dir, |mut pairs| {
        pairs.retain(|p| !p.has(addr));
        pairs
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(id: u8) -> Pair {
        let side = |n, addr_type, private| Side { addr: LeAddr { addr: [0xC0, 0, 0, 0, id, n], addr_type }, private };
        Pair { hi_sync_id: [0xA2, 0xD0, 0, 0, 0, 0, 0, id], left: side(1, 0, false), right: side(2, 1, true) }
    }

    #[test]
    fn a_line_has_the_whole_id_and_both_sides() {
        let line = "a2d0000000000007 C0:00:00:00:07:01 0 - C0:00:00:00:07:02 1 P";
        assert_eq!(pair(7).line().trim_end(), line);
        assert_eq!(Pair::parse(line), Some(pair(7)));
        for (from, to) in
            [("a2d0", "a2"), ("a2d0", "zzd0"), (" 0 -", " 0 x"), (" 1 P", " 1"), ("07:02", "07"), (" 0 -", "")]
        {
            assert_eq!(Pair::parse(&line.replacen(from, to, 1)), None, "{from} -> {to}");
        }
        assert_eq!(Pair::parse(""), None);
    }

    #[test]
    fn a_hearing_aid_is_in_one_pair_only() {
        let pairs = with(vec![pair(1), pair(2)], pair(1));
        assert_eq!(pairs, [pair(2), pair(1)]);
        // A replaced left one: a pair of its own with the same right one
        let new = Pair { hi_sync_id: [9; 8], right: pair(2).right, ..pair(3) };
        assert_eq!(with(pairs, new), [pair(1), new]);
        let many = (0..20).map(pair).fold(Vec::new(), with);
        assert_eq!((many.len(), many[0]), (MAX, pair(4)));
    }

    #[test]
    fn pairs_are_kept_and_forgotten_in_the_file() {
        let dir = std::env::temp_dir().join(format!("bluecaster-asha-pairs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load(&dir, pair(1).hi_sync_id), None);
        keep(&dir, pair(1));
        keep(&dir, pair(2));
        assert_eq!(load(&dir, pair(1).hi_sync_id), Some(pair(1)));
        forget(&dir, pair(1).right.addr.addr);
        assert_eq!(load(&dir, pair(1).hi_sync_id), None);
        assert_eq!(std::fs::read_to_string(dir.join(FILE_NAME)).unwrap(), pair(2).line());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
