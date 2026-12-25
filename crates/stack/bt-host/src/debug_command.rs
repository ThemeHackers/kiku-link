//! What a MediaTek controller is sent around HCI init (bt-chips'
//! mtk_command, shared with KikuLink's own stack), and Developer > Debug's
//! queue depth for this stack's ISO sender

pub use bt_chips::mtk_command::*;

/// Adapters > Developer: SDUs queued per CIS on a MediaTek controller for the
/// next streams; 0: the MediaTek default (crate::le::iso_send)
pub fn set_iso_queue(depth: u8) {
    crate::le::iso_send::set_debug_depth(depth);
}
