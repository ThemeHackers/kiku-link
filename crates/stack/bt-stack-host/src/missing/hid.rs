//! Keyboards and mice: as a stack started without the HID host

use std::sync::Arc;

use bt_api::{Hid, LeAddr};
use hid_types::{HidCounters, InputSink};

use crate::StackHost;

/// "The stack did not answer", as the role has it
const NO_ANSWER: u8 = 0xFF;

impl Hid for StackHost {
    fn hid_enabled(&self) -> bool {
        false
    }

    fn hid_sink(&self) -> Option<Arc<dyn InputSink>> {
        None
    }

    fn hid_counters(&self) -> &Arc<HidCounters> {
        &self.hid_counters
    }

    fn hid_set_devices(&self, _devices: Vec<[u8; 6]>, _le_devices: Vec<LeAddr>) {}

    fn hid_le_ready(&self) -> bool {
        false
    }

    /// True: nobody waits for it to get ready
    fn hid_le_unavailable(&self) -> bool {
        true
    }

    fn hid_le_connect(&self, _addr: LeAddr) -> Result<(), u8> {
        Err(NO_ANSWER)
    }

    fn hid_connect(&self, _addr: [u8; 6]) -> Result<(), u8> {
        Err(NO_ANSWER)
    }

    fn hid_virtual_keyboard(&self, _addr: Option<[u8; 6]>) {}

    fn hid_pairing_begin(&self, _addr: [u8; 6], _le: bool) -> u32 {
        0
    }

    fn hid_pairing_end(&self, _addr: [u8; 6], _generation: Option<u32>) {}

    fn hid_connected(&self) -> Vec<[u8; 6]> {
        Vec::new()
    }
}
