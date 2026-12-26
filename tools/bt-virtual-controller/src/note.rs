use crate::{BdAddr, ControllerId, FaultId, LeParameters, Role, Time};

/// Something that happened at a controller
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub at: Time,
    pub controller: ControllerId,
    pub what: What,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    Reset,
    /// This controller pages a peer
    Paging {
        peer: BdAddr,
    },
    /// A page of this controller failed
    PageFailed {
        peer: BdAddr,
        status: u8,
    },
    Connected {
        peer: BdAddr,
        handle: u16,
        role: Role,
    },
    Disconnected {
        peer: BdAddr,
        handle: u16,
        reason: u8,
    },
    /// Both sides have a new link key
    Paired {
        peer: BdAddr,
    },
    /// An authentication this host asked for has ended
    Authenticated {
        peer: BdAddr,
        status: u8,
    },
    Encryption {
        peer: BdAddr,
        on: bool,
    },
    RoleChanged {
        peer: BdAddr,
        role: Role,
    },
    /// The host turned scanning on or off, or its time was up
    LeScanning {
        on: bool,
    },
    LeConnected {
        peer: BdAddr,
        handle: u16,
        role: Role,
    },
    LeDisconnected {
        peer: BdAddr,
        handle: u16,
        reason: u8,
    },
    LeEncryption {
        peer: BdAddr,
        on: bool,
    },
    /// An LE connection has these parameters now
    LeParameters {
        peer: BdAddr,
        parameters: LeParameters,
    },
    /// A connected isochronous stream; `group` and `stream`: the numbers the
    /// central gave
    LeStreamUp {
        peer: BdAddr,
        handle: u16,
        group: u8,
        stream: u8,
    },
    LeStreamDown {
        peer: BdAddr,
        handle: u16,
        reason: u8,
    },
    /// The host sent an SDU after the start of its SDU interval. `count`: how
    /// many of this stream were late so far; not every one is told.
    LeSduLate {
        handle: u16,
        sequence: u16,
        by: Time,
        count: u32,
    },
    /// A rule was used
    Fault {
        id: FaultId,
        name: &'static str,
    },
    /// The host did something the specification forbids
    HostMistake(&'static str),
}

impl What {
    pub fn name(&self) -> &'static str {
        match self {
            What::Reset => "reset",
            What::Paging { .. } => "paging",
            What::PageFailed { .. } => "page_failed",
            What::Connected { .. } => "connected",
            What::Disconnected { .. } => "disconnected",
            What::Paired { .. } => "paired",
            What::Authenticated { .. } => "authenticated",
            What::Encryption { .. } => "encryption",
            What::RoleChanged { .. } => "role_changed",
            What::LeScanning { .. } => "le_scanning",
            What::LeConnected { .. } => "le_connected",
            What::LeDisconnected { .. } => "le_disconnected",
            What::LeEncryption { .. } => "le_encryption",
            What::LeParameters { .. } => "le_parameters",
            What::LeStreamUp { .. } => "le_stream_up",
            What::LeStreamDown { .. } => "le_stream_down",
            What::LeSduLate { .. } => "le_sdu_late",
            What::Fault { .. } => "fault",
            What::HostMistake(_) => "host_mistake",
        }
    }
}
