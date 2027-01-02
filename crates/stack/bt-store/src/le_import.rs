//! LE keys taken from Windows (issue #86) that wait for LE: the import runs
//! while LE Audio may be off, and only SM keeps LE bonds. The next stack
//! with LE adds them and removes the file (bt-host's `le_import::apply`). One line per bond,
//! hex:
//!
//! ```text
//! <classic address> <identity type> <identity address> <IRK> <LTK> <key size> <EDIV> <Rand> <authenticated> <secure connection>
//! ```
//!
//! Addresses as `XX:XX:..`, keys and Rand most significant octet first (as
//! BTstack keeps them). Lives in `pairing\`, which no bundle takes,
//! encrypted for the Windows user ([`crate::secret_files`]).

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use bt_api::pairing::ImportedLeBond;
use bt_api::{addr_str, parse_addr};

use crate::saver::{self, Saver};

/// The target of this module's log lines: its path from when it was in
/// bt-host, which the diagnostics match on
const LOG_TARGET: &str = "bt_host::le_import";

/// A bond and the classic device it belongs to
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingLeBond {
    pub classic: [u8; 6],
    pub bond: ImportedLeBond,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn format_line(p: &PendingLeBond) -> String {
    let b = &p.bond;
    format!(
        "{} {} {} {} {} {} {} {} {} {}\n",
        addr_str(&p.classic),
        b.identity_addr_type,
        addr_str(&b.identity_addr),
        hex(&b.irk),
        hex(&b.ltk),
        b.key_size,
        b.ediv,
        hex(&b.rand),
        u8::from(b.authenticated),
        u8::from(b.secure_connection)
    )
}

fn parse_line(line: &str) -> Option<PendingLeBond> {
    let f: Vec<&str> = line.split_whitespace().collect();
    let [classic, ty, identity, irk, ltk, key_size, ediv, rand, auth, sc] = f[..] else { return None };
    Some(PendingLeBond {
        classic: parse_addr(classic)?,
        bond: ImportedLeBond {
            identity_addr_type: ty.parse().ok().filter(|t: &u8| *t <= 1)?,
            identity_addr: parse_addr(identity)?,
            irk: unhex(irk)?,
            ltk: unhex(ltk)?,
            key_size: key_size.parse().ok().filter(|k: &u8| (7..=16).contains(k))?,
            ediv: ediv.parse().ok()?,
            rand: unhex(rand)?,
            authenticated: auth == "1",
            secure_connection: sc == "1",
        },
    })
}

pub fn load(file: &Path) -> Vec<PendingLeBond> {
    crate::secret_files::read(file)
        .map(|b| String::from_utf8_lossy(&b).lines().filter_map(parse_line).collect())
        .unwrap_or_default()
}

/// Keeps `bond` for the next stack with LE (one per classic device: a
/// newer import replaces it)
pub fn add(file: &Path, bond: PendingLeBond) {
    /// One at a time: each begins with a read
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = load(file);
    all.retain(|p| p.classic != bond.classic);
    all.push(bond);
    let text: String = all.iter().map(format_line).collect();
    if let Err(e) = crate::secret_files::write(file, text.as_bytes()) {
        tracing::error!(target: LOG_TARGET, "Windows' LE keys: cannot write the file: {e}");
    }
}

/// The bonds are taken. With a `saver` the file goes after what was handed
/// over to that before, the bonds' new file: until then it is their only copy.
pub fn remove(file: &Path, saver: Option<&Arc<Saver>>) {
    match saver {
        Some(saver) => saver::delete_later(saver, file),
        None => {
            if let Err(e) = saver::delete(file) {
                tracing::warn!(target: LOG_TARGET, "Windows' LE keys: cannot remove the file: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PendingLeBond {
        let mut ltk = [0u8; 16];
        ltk[0] = 0xAB;
        PendingLeBond {
            classic: [0x00, 0xA2, 0xD0, 0x00, 0x00, 0x02],
            bond: ImportedLeBond {
                identity_addr_type: 1,
                identity_addr: [0xC0, 0x11, 0x22, 0x33, 0x44, 0x55],
                irk: [7; 16],
                ltk,
                key_size: 16,
                ediv: 0x1234,
                rand: [1, 2, 3, 4, 5, 6, 7, 8],
                authenticated: false,
                secure_connection: true,
            },
        }
    }

    #[test]
    fn lines_round_trip() {
        let p = sample();
        assert_eq!(parse_line(&format_line(&p)), Some(p));
        assert_eq!(parse_line("00:A2:D0:00:00:02 2 C0:11:22:33:44:55"), None);
        let bad_type = format_line(&p).replacen(" 1 ", " 2 ", 1);
        assert_eq!(parse_line(&bad_type), None);
    }

    #[test]
    fn one_bond_per_classic_device() {
        let file = std::env::temp_dir().join(format!("bluecaster-le-import-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let mut p = sample();
        add(&file, p);
        p.bond.ediv = 1;
        add(&file, p);
        let all = load(&file);
        let encrypted = crate::secret_files::for_tests::is_encrypted(&std::fs::read(&file).unwrap());
        let _ = std::fs::remove_file(&file);
        assert!(encrypted);
        assert_eq!(all, vec![p]);
    }

    mod fuzz {
        use proptest::prelude::*;

        use super::*;

        proptest! {
            #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

            /// Any line; what is taken is written so that it is read the same
            #[test]
            fn any_line(line in prop_oneof![
                "([0-9A-Fa-f]{2}[:-]?){5}[0-9A-Fa-f]{2} [0-2] ([0-9A-F]{2}[:-]){5}[0-9A-F]{2} [0-9a-f]{32} [0-9a-fé]{31,33} [0-9]{1,2} [0-9]{1,6} [0-9a-f]{16} [01] [01]",
                "[ -~é]{0,120}",
            ]) {
                if let Some(p) = parse_line(&line) {
                    let again = parse_line(&format_line(&p));
                    prop_assert_eq!(again.map(|a| (a.classic, a.bond)), Some((p.classic, p.bond)));
                }
            }
        }
    }
}
