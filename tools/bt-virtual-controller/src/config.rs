use crate::{BdAddr, Time, commands};

/// A controller as its maker built it. What a host writes is not here.
#[derive(Debug, Clone)]
pub struct Config {
    pub address: BdAddr,
    /// HCI and LMP version (Assigned Numbers: 12 is Bluetooth 5.3)
    pub version: u8,
    pub company: u16,
    pub subversion: u16,
    /// LMP features, page 0
    pub features: [u8; 8],
    /// Secure Connections on BR/EDR: P-256 pairing and AES-CCM
    pub secure_connections: bool,
    /// Bytes of data in an ACL packet from the host, and how many packets
    /// the controller buffers
    pub acl_length: u16,
    pub acl_packets: u16,
    /// Voice: bytes of data in an SCO packet from the host, and how many
    /// packets the controller buffers. None: it has neither SCO nor eSCO.
    pub sco: Option<(u8, u16)>,
    /// How much faster than the computer's clock the slots of voice pass, in
    /// millionths
    pub sco_clock_ppm: i32,
    /// The longest encryption key it can do, in bytes
    pub key_size: u8,
    pub link_quality: u8,
    /// Distance from the ideal receive level in dB; 0: ideal
    pub rssi: i8,
    /// Where the made-up link keys and passkeys begin: the same number gives
    /// the same ones
    pub seed: u64,
    /// None: BR/EDR only
    pub le: Option<LeConfig>,
    /// Commands (opcodes) this controller does not have: not listed, and
    /// answered as unknown
    pub without_commands: Vec<u16>,
    /// How long it takes to answer a new host's first command. What the host
    /// sends meanwhile waits, and is then carried out in order.
    pub first_answer_after: Time,
}

/// The LE side of a dual-mode controller
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeConfig {
    /// Bytes of data in an LE packet from the host, and how many packets the
    /// controller buffers for LE alone. None: LE uses the buffers of BR/EDR.
    pub buffers: Option<(u16, u8)>,
    /// Bytes and number of the buffers for isochronous data. None: it has no
    /// isochronous channels.
    pub iso_buffers: Option<(u16, u8)>,
    /// How long after an SDU was sent its buffer is free, as with a
    /// controller that sends until the flush timeout. The flush timeout it
    /// tells follows this.
    pub iso_completes_after: Time,
    /// Extended advertising and scanning, as from version 5.0 on
    pub extended_advertising: bool,
    /// The level at which others hear it, in dBm
    pub rssi: i8,
}

impl Default for LeConfig {
    fn default() -> LeConfig {
        LeConfig {
            buffers: Some((251, 8)),
            iso_buffers: None,
            iso_completes_after: Time::ZERO,
            extended_advertising: true,
            rssi: -55,
        }
    }
}

/// The LMP features the controllers have (bits of page 0, Core Vol 2 Part C
/// 3.3)
const FEATURES: [u8; 26] = [
    0, 1, 2, 5, 7, // 3 and 5 slot packets, encryption, role switch, sniff mode
    25, 26, 28, 29, 30, // EDR at 2 and 3 Mbit/s, interlaced scans, RSSI with inquiry results
    35, 36, 39, 40, 41, // AFH as the peripheral, 3 and 5 slot EDR packets, sniff subrating
    43, 44, 48, 51, 54, // AFH as the central, EIR, Secure Simple Pairing, non-flushable packets
    56, 57, 63, // supervision timeout event, inquiry power, extended features
    27, 42, 52, // enhanced inquiry scan, pause encryption, encapsulated PDUs
];

/// Those that come with [`Config::sco`]: SCO with HV2 and HV3 packets, CVSD and
/// transparent data, eSCO with EV3 to EV5 packets, and EDR for it
const VOICE_FEATURES: [u8; 11] = [11, 12, 13, 16, 19, 31, 32, 33, 45, 46, 47];

impl Config {
    /// An ordinary USB adapter without LE and voice
    pub fn new(address: BdAddr) -> Config {
        let mut features = [0; 8];
        for bit in FEATURES {
            features[usize::from(bit / 8)] |= 1 << (bit % 8);
        }
        Config {
            address,
            version: 12,
            // Reserved for tests, so no host loads firmware for it
            company: 0xFFFF,
            subversion: 1,
            features,
            secure_connections: false,
            acl_length: 1021,
            acl_packets: 8,
            sco: None,
            sco_clock_ppm: 0,
            key_size: 16,
            link_quality: 255,
            rssi: 0,
            seed: 0,
            le: None,
            without_commands: Vec::new(),
            first_answer_after: Time::ZERO,
        }
    }

    /// LMP features, page 0, with those of what it has
    pub(crate) fn lmp_features(&self) -> [u8; 8] {
        let mut features = self.features;
        // LE, and at the same time as BR/EDR
        let le: &[u8] = if self.le.is_some() { &[38, 49] } else { &[] };
        let voice: &[u8] = if self.sco.is_some() { &VOICE_FEATURES } else { &[] };
        for bit in le.iter().chain(voice) {
            features[usize::from(bit / 8)] |= 1 << (bit % 8);
        }
        features
    }

    /// Whether the controller lists a command and carries it out
    pub(crate) fn has_command(&self, opcode: u16) -> bool {
        let extended = self.le.as_ref().is_some_and(|le| le.extended_advertising);
        let iso = self.le.as_ref().is_some_and(|le| le.iso_buffers.is_some());
        commands::info(opcode).is_some()
            && !self.without_commands.contains(&opcode)
            && (self.le.is_some() || !commands::is_le(opcode))
            && (extended || !commands::is_extended_advertising(opcode))
            && (iso || !commands::is_isochronous(opcode))
            && (self.sco.is_some() || !commands::is_synchronous(opcode))
    }
}
