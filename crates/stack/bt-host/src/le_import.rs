//! LE keys taken from Windows that wait for LE (the file: crate bt-store),
//! handed to BTstack by the first stack with LE

use std::path::Path;
use std::sync::Arc;

pub use bt_store::le_import::{PendingLeBond, add, load, remove};
use bt_store::saver::Saver;
use btstack_sys::{LeBondAdded, Stack};

use crate::events::addr_str;

/// After le_init: adds the waiting bonds and removes the file once they are
/// saved, without waiting for that (a bond SM
/// could not take is not tried again: the device can still give its keys
/// itself). HCI init calls this, before any audio.
pub(crate) fn apply(stack: &Stack, file: &Path, saver: Option<&Arc<Saver>>) {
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
    remove(file, saver);
}
