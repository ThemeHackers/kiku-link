//! Listening to advertisers. What they send goes up as it comes: names,
//! services and whose address it is are read above.

use std::collections::VecDeque;

use bt_proto::hci::le::ScanTiming;
use bt_proto::hci::{Command, LeCommand, status};

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Command(Command),
    /// The controller does not scan (HCI status)
    Failed(u8),
}

#[derive(Debug, Default)]
pub struct Scanner {
    /// The commands of extended advertising: a controller takes either
    /// these or the old ones
    extended: bool,
    on: bool,
    out: VecDeque<Output>,
}

impl Scanner {
    pub fn set_extended(&mut self, extended: bool) {
        self.extended = extended;
    }

    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    fn command(&mut self, c: LeCommand) {
        self.out.push_back(Output::Command(Command::Le(c)));
    }

    fn enable(&mut self, on: bool) {
        self.on = on;
        self.command(if self.extended {
            LeCommand::SetExtendedScanEnable { on }
        } else {
            LeCommand::SetScanEnable { on }
        });
    }

    /// Scans until [`Scanner::stop`], with this timing from now on
    pub fn start(&mut self, active: bool, timing: ScanTiming) {
        // The parameters cannot change while it runs
        self.stop();
        self.command(if self.extended {
            LeCommand::SetExtendedScanParameters { active, timing }
        } else {
            LeCommand::SetScanParameters { active, timing }
        });
        self.enable(true);
    }

    pub fn stop(&mut self) {
        if self.on {
            self.enable(false);
        }
    }

    pub fn on_refused(&mut self, command: &Command, status: u8) {
        let on = matches!(
            command,
            Command::Le(LeCommand::SetScanEnable { on: true } | LeCommand::SetExtendedScanEnable { on: true })
        );
        if on && self.on && status != status::SUCCESS {
            self.on = false;
            self.out.push_back(Output::Failed(status));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMING: ScanTiming = ScanTiming { interval: 0x30, window: 0x30 };

    fn sent(s: &mut Scanner) -> Vec<u16> {
        let opcode = |o| if let Output::Command(c) = o { c.opcode() } else { 0 };
        std::iter::from_fn(|| s.next_output()).map(opcode).collect()
    }

    #[test]
    fn a_scan_is_stopped_before_it_changes() {
        for (extended, [params, enable]) in [(false, [0x200B, 0x200C]), (true, [0x2041, 0x2042])] {
            let mut s = Scanner::default();
            s.set_extended(extended);
            s.stop();
            assert_eq!(sent(&mut s), []);
            s.start(true, TIMING);
            assert_eq!(sent(&mut s), [params, enable]);
            s.start(true, TIMING);
            assert_eq!(sent(&mut s), [enable, params, enable]);
            s.stop();
            assert_eq!(sent(&mut s), [enable]);
            assert!(!s.is_on());
        }
    }

    #[test]
    fn a_refused_scan_is_told_once() {
        let mut s = Scanner::default();
        s.start(true, TIMING);
        sent(&mut s);
        let on = Command::Le(LeCommand::SetScanEnable { on: true });
        s.on_refused(&on, 0x0C);
        assert_eq!(s.next_output(), Some(Output::Failed(0x0C)));
        s.on_refused(&on, 0x0C);
        s.on_refused(&Command::Le(LeCommand::SetScanEnable { on: false }), 0x0C);
        assert_eq!(s.next_output(), None);
    }
}
