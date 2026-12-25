//! Whether a controller can be shared: read from its own answers to the
//! commands every stack sends while it starts. No list of vendors or chips.
//!
//! LE peripherals need LE itself, a command to connect with (legacy or
//! extended: the broker rewrites Windows' to the one the scan uses), and a
//! pool of buffers for LE data that can be split. That pool is the
//! controller's own LE one, or the BR/EDR one when it has none. Classic
//! devices need BR/EDR and a BR/EDR pool that can be split.
//!
//! A pool can be split from two buffers up (broker/credits.rs): of one,
//! Windows gets nothing and the broker refuses its connections. Sharing is
//! for the listed LE peripherals, so an adapter that cannot share those
//! shares nothing; one that can only not share classic devices still shares
//! the peripherals.

const EVENT: u8 = 4;
const COMMAND_COMPLETE: u8 = 0x0E;
const OP_RESET: u16 = 0x0C03;
const OP_READ_COMMANDS: u16 = 0x1002;
const OP_READ_FEATURES: u16 = 0x1003;
const OP_READ_BUFFER_SIZE: u16 = 0x1005;
const OP_LE_READ_BUFFER_SIZE: u16 = 0x2002;
const OP_LE_READ_BUFFER_SIZE_V2: u16 = 0x2060;

/// The fewest buffers a pool split between this host and Windows may have
const FEWEST_BUFFERS: u16 = 2;

/// Why a controller cannot be shared. The text is shown under Share with
/// Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refusal {
    NoLe,
    NoLeConnections,
    TooFewBuffers,
    BuffersUnknown,
}

impl Refusal {
    pub fn text(self) -> &'static str {
        match self {
            Self::NoLe => "This adapter does not support Bluetooth LE, so it cannot share LE peripherals.",
            Self::NoLeConnections => "This adapter cannot connect to LE peripherals, so it cannot share them.",
            Self::TooFewBuffers => {
                "This adapter can hold only one data packet at a time. Sharing requires room for at least two."
            }
            Self::BuffersUnknown => {
                "This adapter did not report how many data packets it can hold, so it cannot share LE peripherals."
            }
        }
    }
}

/// What the controller said since its last reset
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Capabilities {
    le: Option<bool>,
    classic: Option<bool>,
    le_connections: Option<bool>,
    /// BR/EDR ACL buffers
    acl: Option<u16>,
    /// LE's own buffers (0: LE uses the BR/EDR ones), once it answered
    le_acl: Option<Result<u16, ()>>,
}

impl Capabilities {
    /// Reads a packet of the controller, as it sent it; true: it was one of
    /// the answers the verdict comes from
    pub fn observe(&mut self, packet_type: u8, packet: &[u8]) -> bool {
        let &[COMMAND_COMPLETE, _, _, lo, hi, status, ref ret @ ..] = packet else { return false };
        if packet_type != EVENT {
            return false;
        }
        let ok = status == 0;
        match u16::from_le_bytes([lo, hi]) {
            OP_RESET if ok => *self = Self::default(),
            OP_READ_COMMANDS if ok => {
                let bit = |octet: usize, bit: u8| ret.get(octet).is_some_and(|b| b & (1 << bit) != 0);
                // LE Create Connection, LE Extended Create Connection
                self.le_connections = Some(bit(26, 4) || bit(37, 7));
            }
            OP_READ_FEATURES if ok => {
                self.le = ret.get(4).map(|b| b & 0x40 != 0);
                // The bit says BR/EDR is *not* supported
                self.classic = ret.get(4).map(|b| b & 0x20 == 0);
            }
            OP_READ_BUFFER_SIZE if ok => {
                self.acl = ret.get(3..5).map(|n| u16::from_le_bytes([n[0], n[1]]));
            }
            OP_LE_READ_BUFFER_SIZE | OP_LE_READ_BUFFER_SIZE_V2 => {
                self.le_acl = Some(match *ret {
                    [len_lo, len_hi, count, ..] if ok => Ok(if (len_lo, len_hi) == (0, 0) { 0 } else { count.into() }),
                    _ => Err(()),
                });
            }
            _ => return false,
        }
        true
    }

    /// Whether LE peripherals can be shared; None: not known yet. The LE
    /// buffers are asked for last, so everything else has been answered by
    /// then or never will be.
    pub fn le(&self) -> Option<Result<(), Refusal>> {
        if self.le == Some(false) {
            return Some(Err(Refusal::NoLe));
        }
        let own = self.le_acl?;
        if self.le_connections == Some(false) {
            return Some(Err(Refusal::NoLeConnections));
        }
        let pool = match own {
            Ok(0) => self.acl,
            Ok(n) => Some(n),
            Err(()) => None,
        };
        Some(match pool {
            None => Err(Refusal::BuffersUnknown),
            Some(n) if n < FEWEST_BUFFERS => Err(Refusal::TooFewBuffers),
            Some(_) => Ok(()),
        })
    }

    /// Whether classic devices can be shared, on what is known
    pub fn classic(&self) -> bool {
        self.classic == Some(true) && self.acl.is_some_and(|n| n >= FEWEST_BUFFERS)
    }
}

/// The answers of a controller, for tests
#[cfg(test)]
pub(super) mod fake {
    use super::*;

    /// What a controller answers `opcode` with (an event without its packet
    /// type); None: not one of the commands above
    #[derive(Debug, Clone, Copy)]
    pub struct Controller {
        pub le: bool,
        /// Octet and bit of the connect command it lists
        pub connect: Option<(usize, u8)>,
        pub acl: u16,
        /// Length and count of its LE buffers
        pub le_acl: (u16, u8),
    }

    impl Controller {
        /// As most adapters: LE buffers of its own
        pub const USUAL: Controller = Controller { le: true, connect: Some((26, 4)), acl: 8, le_acl: (251, 8) };

        pub fn answer(&self, opcode: u16) -> Option<Vec<u8>> {
            let ret = match opcode {
                OP_RESET => vec![0],
                OP_READ_COMMANDS => {
                    let mut ret = vec![0; 65];
                    if let Some((octet, bit)) = self.connect {
                        ret[1 + octet] = 1 << bit;
                    }
                    ret
                }
                OP_READ_FEATURES => vec![0, 0, 0, 0, 0, if self.le { 0x40 } else { 0 }, 0, 0, 0],
                OP_READ_BUFFER_SIZE => {
                    let [lo, hi] = self.acl.to_le_bytes();
                    vec![0, 0xFD, 0x03, 64, lo, hi, 2, 0]
                }
                OP_LE_READ_BUFFER_SIZE => {
                    let [lo, hi] = self.le_acl.0.to_le_bytes();
                    vec![0, lo, hi, self.le_acl.1]
                }
                _ => return None,
            };
            let [lo, hi] = opcode.to_le_bytes();
            Some([vec![COMMAND_COMPLETE, ret.len() as u8 + 3, 1, lo, hi], ret].concat())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::Controller;
    use super::*;

    /// In the order the stacks ask
    const START: [u16; 5] = [OP_RESET, OP_READ_COMMANDS, OP_READ_BUFFER_SIZE, OP_READ_FEATURES, OP_LE_READ_BUFFER_SIZE];

    fn verdict(c: Controller) -> Option<Result<(), Refusal>> {
        let mut seen = Capabilities::default();
        for op in START {
            assert!(seen.observe(EVENT, &c.answer(op).unwrap()));
        }
        seen.le()
    }

    #[test]
    fn separate_and_common_le_buffers() {
        assert_eq!(verdict(Controller::USUAL), Some(Ok(())));
        // No LE buffers of its own: the BR/EDR ones carry LE
        for le_acl in [(0, 0), (0, 4), (251, 0)] {
            assert_eq!(verdict(Controller { le_acl, ..Controller::USUAL }), Some(Ok(())), "{le_acl:?}");
        }
        // Only the extended connect command
        assert_eq!(verdict(Controller { connect: Some((37, 7)), ..Controller::USUAL }), Some(Ok(())));
    }

    #[test]
    fn one_buffer_is_too_few_in_the_pool_that_carries_le() {
        let one_le = Controller { le_acl: (27, 1), ..Controller::USUAL };
        assert_eq!(verdict(one_le), Some(Err(Refusal::TooFewBuffers)));
        assert_eq!(verdict(Controller { le_acl: (27, 2), ..one_le }), Some(Ok(())));
        let one_common = Controller { acl: 1, le_acl: (0, 0), ..Controller::USUAL };
        assert_eq!(verdict(one_common), Some(Err(Refusal::TooFewBuffers)));
        assert_eq!(verdict(Controller { acl: 2, ..one_common }), Some(Ok(())));
        // BR/EDR has one, LE its own: Windows takes nothing from BR/EDR
        assert_eq!(verdict(Controller { acl: 1, ..Controller::USUAL }), Some(Ok(())));
    }

    #[test]
    fn classic_devices_need_a_br_edr_pool_that_can_be_split() {
        let classic = |c: Controller| {
            let mut seen = Capabilities::default();
            for op in START {
                seen.observe(EVENT, &c.answer(op).unwrap());
            }
            seen.classic()
        };
        assert!(!Capabilities::default().classic());
        assert!(classic(Controller::USUAL));
        assert!(classic(Controller { le: false, acl: 2, ..Controller::USUAL }));
        assert!(!classic(Controller { acl: 1, ..Controller::USUAL }));
    }

    #[test]
    fn a_classic_only_controller_is_refused() {
        let classic = Controller { le: false, ..Controller::USUAL };
        let mut seen = Capabilities::default();
        // It is never asked for its LE buffers
        for op in &START[..4] {
            assert_eq!(seen.le(), None);
            seen.observe(EVENT, &classic.answer(*op).unwrap());
        }
        assert_eq!(seen.le(), Some(Err(Refusal::NoLe)));
        assert_eq!(verdict(Controller { connect: None, ..Controller::USUAL }), Some(Err(Refusal::NoLeConnections)));
    }

    #[test]
    fn buffers_not_told_are_refused() {
        let mut seen = Capabilities::default();
        for op in &START[..4] {
            seen.observe(EVENT, &Controller::USUAL.answer(*op).unwrap());
        }
        // Unknown Command for the newer command, then the older one works
        assert!(seen.observe(EVENT, &[COMMAND_COMPLETE, 4, 1, 0x60, 0x20, 0x01]));
        assert_eq!(seen.le(), Some(Err(Refusal::BuffersUnknown)));
        seen.observe(EVENT, &Controller::USUAL.answer(OP_LE_READ_BUFFER_SIZE).unwrap());
        assert_eq!(seen.le(), Some(Ok(())));
        // LE without buffers of its own, and BR/EDR's never told
        let mut seen = Capabilities::default();
        let common = Controller { le_acl: (0, 0), ..Controller::USUAL };
        seen.observe(EVENT, &common.answer(OP_LE_READ_BUFFER_SIZE).unwrap());
        assert_eq!(seen.le(), Some(Err(Refusal::BuffersUnknown)));
    }

    /// The ROM code's answers do not count once new firmware has reset the
    /// controller
    #[test]
    fn a_reset_forgets_what_was_said() {
        let mut seen = Capabilities::default();
        for op in START {
            seen.observe(EVENT, &Controller { le: false, ..Controller::USUAL }.answer(op).unwrap());
        }
        assert!(seen.le().is_some());
        seen.observe(EVENT, &Controller::USUAL.answer(OP_RESET).unwrap());
        assert_eq!(seen, Capabilities::default());
        assert_eq!(seen.le(), None);
    }

    #[test]
    fn other_packets_say_nothing() {
        let mut seen = Capabilities::default();
        assert!(!seen.observe(2, &Controller::USUAL.answer(OP_READ_FEATURES).unwrap()));
        assert!(!seen.observe(EVENT, &[COMMAND_COMPLETE, 4, 1, 0x14, 0x0C, 0]));
        assert!(!seen.observe(EVENT, &[COMMAND_COMPLETE, 3, 1]));
        assert!(!seen.observe(EVENT, &[]));
        assert_eq!(seen, Capabilities::default());
    }
}
