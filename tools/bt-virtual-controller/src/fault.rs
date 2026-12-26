//! What a controller does wrong, or meets with, as rules a test installs.

use crate::{BdAddr, Time};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// A command gets no answer at all
    NoAnswer { opcode: u16 },
    /// A command is accepted, and its outcome never comes
    NoOutcome { opcode: u16 },
    /// A command is carried out and answered only after this time
    LateAnswer { opcode: u16, by: Time },
    /// A command is accepted at once and carried out after this time
    LateOutcome { opcode: u16, by: Time },
    /// A command is refused with this error
    Refused { opcode: u16, status: u8 },
    /// An event reaches the host this much later than what follows it
    LateEvent { event: u8, by: Time },
    /// Pages of this controller are not answered, as by headphones that
    /// restart. `reported_after`: the paging host is told of the page
    /// timeout then, not after its own page timeout
    PagesUnanswered { reported_after: Option<Time> },
    /// Authentication this host asks for collides with the peer's own (0x2A)
    AuthenticationCollision { peer: Option<BdAddr> },
    /// Encryption this host asks for collides with the peer's own (0x2A);
    /// the peer encrypts the link this much later, if at all
    EncryptionCollision { peer: Option<BdAddr>, peer_encrypts_after: Option<Time> },
    /// An event of LE reaches the host this much later than what follows it.
    /// With a connection's event, the host can cancel what has succeeded.
    LateLeEvent { subevent: u8, by: Time },
    /// This controller advertises and does not hear who connects to it: the
    /// other side goes on trying
    LeConnectsUnheard,
    /// The next LE connection of this controller goes down for this reason,
    /// this long after it came up
    LeConnectionLost { after: Time, reason: u8 },
    /// LE encryption this host starts fails for this reason; `ends_link`: as
    /// the reason the connection goes down
    LeEncryptionFails { reason: u8, ends_link: bool },
    /// New parameters this host asks for on an LE connection are refused
    LeUpdateRefused { status: u8 },
    /// One stream of an LE Create CIS does not come up, with this error; the
    /// first is 0
    LeStreamRefused { stream: u8, status: u8 },
    /// A connected isochronous stream comes up, and this host is told so
    /// much later
    LeStreamToldLate { by: Time },
    /// One stream of an LE Create CIS, the first is 0, never gives buffers
    /// back while it is up. Its data arrives all the same.
    LeStreamNeverCompletes { stream: u8 },
    /// Nothing gets to this controller and nothing leaves it, for this long.
    /// A link ends when its supervision timeout runs out;
    /// `ends_links`: at the end of the hang at the latest
    Hang { lasts: Time, ends_links: bool },
}

impl Fault {
    pub fn name(&self) -> &'static str {
        match self {
            Fault::NoAnswer { .. } => "no_answer",
            Fault::NoOutcome { .. } => "no_outcome",
            Fault::LateAnswer { .. } => "late_answer",
            Fault::LateOutcome { .. } => "late_outcome",
            Fault::Refused { .. } => "refused",
            Fault::LateEvent { .. } => "late_event",
            Fault::PagesUnanswered { .. } => "pages_unanswered",
            Fault::AuthenticationCollision { .. } => "authentication_collision",
            Fault::EncryptionCollision { .. } => "encryption_collision",
            Fault::LateLeEvent { .. } => "late_le_event",
            Fault::LeConnectsUnheard => "le_connects_unheard",
            Fault::LeConnectionLost { .. } => "le_connection_lost",
            Fault::LeEncryptionFails { .. } => "le_encryption_fails",
            Fault::LeUpdateRefused { .. } => "le_update_refused",
            Fault::LeStreamRefused { .. } => "le_stream_refused",
            Fault::LeStreamToldLate { .. } => "le_stream_told_late",
            Fault::LeStreamNeverCompletes { .. } => "le_stream_never_completes",
            Fault::Hang { .. } => "hang",
        }
    }

    /// The command the rule is about
    pub(crate) fn opcode(&self) -> Option<u16> {
        match *self {
            Fault::NoAnswer { opcode }
            | Fault::NoOutcome { opcode }
            | Fault::LateAnswer { opcode, .. }
            | Fault::LateOutcome { opcode, .. }
            | Fault::Refused { opcode, .. } => Some(opcode),
            _ => None,
        }
    }
}

/// A fault, and for how long it is there
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    pub fault: Fault,
    /// How often it happens; None: every time
    pub times: Option<u32>,
    /// It is gone after this time; None: it stays
    pub lasts: Option<Time>,
}

impl Rule {
    pub fn always(fault: Fault) -> Rule {
        Rule { fault, times: None, lasts: None }
    }

    pub fn once(fault: Fault) -> Rule {
        Rule { fault, times: Some(1), lasts: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct FaultId(pub u32);

#[derive(Debug, Clone, Copy)]
pub(crate) struct Installed {
    pub id: FaultId,
    pub rule: Rule,
    pub until: Option<Time>,
}
