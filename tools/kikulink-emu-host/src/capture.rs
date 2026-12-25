//! Writes the HCI traffic in the PacketLogger format (`.pklg`): 4 bytes
//! length, 8 bytes time, 1 byte type, then the packet, all numbers with the
//! highest byte first.

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::hci::h4;

pub struct Capture(File);

impl Capture {
    pub fn create(path: &Path) -> io::Result<Capture> {
        File::create(path).map(Capture)
    }

    /// One packet, H4 type first
    pub fn write(&mut self, packet: &[u8], from_controller: bool) -> io::Result<()> {
        let Some((&kind, packet)) = packet.split_first() else { return Ok(()) };
        let kind = match (kind, from_controller) {
            (h4::COMMAND, _) => 0,
            (h4::EVENT, _) => 1,
            (h4::ACL, false) => 2,
            (h4::ACL, true) => 3,
            _ => return Ok(()),
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let length = (packet.len() as u32 + 9).to_be_bytes();
        let seconds = (now.as_secs() as u32).to_be_bytes();
        // One write: a reader never sees half a record
        self.0.write_all(&[&length, &seconds, &now.subsec_micros().to_be_bytes(), &[kind][..], packet].concat())
    }
}
