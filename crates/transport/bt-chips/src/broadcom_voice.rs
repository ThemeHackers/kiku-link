//! The vendor command a Broadcom controller needs before voice (SCO) goes
//! over USB ([`SCO_OVER_USB`]). By default the controller routes it to its
//! PCM pins, where a USB adapter has nothing connected. The host stacks send
//! the command after each HCI init.

/// Broadcom's Bluetooth SIG company ID, as Read Local Version tells it
pub const COMPANY_ID: u16 = 0x000F;

/// Broadcom's documented vendor command Write_SCO_PCM_Int_Param (0xFC1C), as
/// a packet. Its parameters, one byte each:
/// - SCO routing: 1, the transport (0: PCM, 2: codec, 3: I2S)
/// - PCM interface rate: 0, 128 kbit/s
/// - frame type: 0, short
/// - sync mode and clock mode: 0, slave, so that the unused PCM pins are not
///   driven
///
/// Not tried on hardware.
pub const SCO_OVER_USB: [u8; 8] = [0x1C, 0xFC, 0x05, 0x01, 0x00, 0x00, 0x00, 0x00];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_packet_is_whole() {
        assert_eq!(u16::from_le_bytes([SCO_OVER_USB[0], SCO_OVER_USB[1]]), 0xFC1C);
        assert_eq!(usize::from(SCO_OVER_USB[2]), SCO_OVER_USB.len() - 3);
    }
}
