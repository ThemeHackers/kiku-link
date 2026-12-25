//! LE keys taken from Windows that wait for LE (the file: crate bt-store),
//! handed to BTstack by the first stack with LE

use std::path::Path;

pub use bt_store::le_import::{PendingLeBond, add, load};
use btstack_sys::{LeBondAdded, Stack};

use crate::events::addr_str;

/// After le_init: adds the waiting bonds and removes the file (a bond SM
/// could not take is not tried again: the device can still give its keys
/// itself)
pub(crate) fn apply(stack: &Stack, file: &Path) {
    let pending = load(file);
    if pending.is_empty() {
        return;
    }
    for p in &pending {
        let added = stack.add_le_bond_of_classic(&p.classic, &p.bond);
        tracing::info!(target: "le", "Windows' LE keys of {}: {added:?}", addr_str(&p.classic));
        if added == LeBondAdded::NoLe {
            return;
        }
    }
    if let Err(e) = std::fs::remove_file(file) {
        tracing::warn!("Windows' LE keys: cannot remove the file: {e}");
    }
}
