//! The chip tools: the probe ([`crate::probe`]) and a chip script
//! ([`crate::script`]), as a host stack runs them. Each is a [`ChipLoader`]
//! that no HCI init follows; its report is what is asked for.

use std::path::Path;
use std::time::Duration;

use crate::bringup::ChipLoader;
use crate::probe::{Probe, ProbeReport};
use crate::script::{Script, ScriptLoader, Step};

/// Every step of the probe timing out takes 8 s
const PROBE_LIMIT: Duration = Duration::from_secs(20);

/// [`ProbeReport::error`] of a tool whose adapter did not open
pub const NOT_OPENED: &str = "could not open the Bluetooth adapter";
/// The same after [`Tool::limit`]
pub const TOO_LATE: &str = "it did not finish in time";

/// The report of a tool that has nothing but a failure to tell
pub fn failed(why: &str) -> ProbeReport {
    ProbeReport { error: Some(why.to_owned()), ..ProbeReport::default() }
}

/// A chip tool to run
pub struct Tool {
    /// None: the probe
    script: Option<Script>,
}

impl Tool {
    /// Read commands only
    pub fn probe() -> Tool {
        Tool { script: None }
    }

    /// Whether the script may run (writes, denied opcodes) is the caller's to
    /// decide
    pub fn script(script: Script) -> Tool {
        Tool { script: Some(script) }
    }

    /// How long it may take
    pub fn limit(&self) -> Duration {
        self.script.as_ref().map_or(PROBE_LIMIT, script_limit)
    }

    /// The loader that does the work, made on the stack's thread; a script's
    /// uploads read files of `firmware_dir`
    pub fn loader(self, firmware_dir: &Path) -> Box<dyn ChipLoader> {
        let Some(script) = self.script else { return Box::new(Probe::new()) };
        let dir = firmware_dir.to_path_buf();
        Box::new(ScriptLoader::new(script, Box::new(move |name| std::fs::read(dir.join(name)).ok())))
    }
}

/// A script's waits and every step timing out, and 5 minutes per upload
/// (thousands of acknowledged commands)
fn script_limit(script: &Script) -> Duration {
    let ms: u64 = script
        .lines
        .iter()
        .map(|l| match &l.step {
            Step::Wait(ms) => u64::from(*ms),
            Step::Expect { timeout, .. } => u64::from(*timeout),
            Step::Upload { .. } => 300_000,
            Step::Hci { .. } | Step::Usb(_) | Step::Bootloader(_) => 3_000,
        })
        .sum();
    Duration::from_millis(10_000 + ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_has_time_for_all_its_steps() {
        assert_eq!(Tool::probe().limit(), Duration::from_secs(20));
        let limit = |text: &str| Tool::script(crate::script::parse(text).unwrap()).limit().as_millis();
        assert_eq!(limit("hci 1001"), 13_000);
        assert_eq!(limit("wait 500\nexpect 0e timeout=700\nbootloader off"), 10_000 + 500 + 700 + 3_000);
        assert_eq!(limit("upload x.bin fc6f"), 310_000);
    }
}
