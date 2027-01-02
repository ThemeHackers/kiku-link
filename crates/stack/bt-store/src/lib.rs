//! The pairing data on disk: one module per file kind.
//!
//! | File | Module |
//! |:--|:--|
//! | `pairing\link_keys*.txt` | [`link_keys`] |
//! | `pairing\le_audio_bonds*.tlv` | [`le_bond_file`] |
//! | `pairing\windows_le_keys.txt` | [`le_import`] |
//! | `pairing\le_audio_csip.txt` | [`le_sets`] |
//! | `pairing\le_gatt_cache.txt` | [`le_gatt_cache`] |
//! | `pairing\hearing_aid_pairs.txt` | [`asha_pairs`] |
//! | `devices\hid_descriptors\*` | [`hid_files`] |
//!
//! Two callers share these files. A running stack holds the link keys and
//! the LE bonds through [`bt_api::store`]'s traits. The core reads and
//! changes the files while no stack runs. The callers name the paths.
//!
//! The formats are what users' pairings are kept in, some since v1: a change
//! that an earlier file does not survive unpairs every device. The fixtures
//! in `tests/fixtures` hold each format to the byte.
//!
//! The files that hold keys are encrypted by the platform layer, through the
//! hook in [`secret_files`]. [`saver`] writes them for threads that must not
//! wait for the disk.
//!
//! Never add here: a dependency on a stack crate (btstack-sys, bt-host) or
//! on win-sys, a decision about when to pair or forget a device, or a key in
//! a log line.
//!
//! Log lines keep the targets they had in bt-host (each module's
//! `LOG_TARGET`): the diagnostics match on them.

#![forbid(unsafe_code)]

pub mod asha_pairs;
pub mod hid_files;
pub mod le_bond_file;
pub mod le_gatt_cache;
pub mod le_import;
pub mod le_sets;
pub mod link_keys;
pub mod saver;
pub mod secret_files;
