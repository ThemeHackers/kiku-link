//! Keys BlueCaster passes to Windows outside the input sinks (hid-types)

use std::io;
use std::time::Duration;

/// The volume key and the Secure Attention Sequence
pub trait Input: Send + Sync {
    /// The volume key sent to show Windows' volume indicator may still
    /// change the default output's volume or mute (see [`SETTLE`])
    fn volume_keys_in_flight(&self) -> bool;
    /// The policy SoftwareSASGeneration, who may generate Ctrl+Alt+Del in
    /// software: 0 none, 1 services, 2 Ease of Access applications, 3 both;
    /// None when it is not configured
    fn software_sas_policy(&self) -> Option<u32>;
    /// Generates Ctrl+Alt+Del. Windows takes it from a service only, and only
    /// when the policy admits services.
    fn send_sas_as_service(&self) -> io::Result<()>;
}

/// How long the key sent takes to arrive at the volume at most (Windows
/// handles it in the shell, after SendInput returns)
pub const SETTLE: Duration = Duration::from_millis(500);
