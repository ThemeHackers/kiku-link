//! Listening to advertisers. What they send goes up as it comes: names,
//! services and whose address it is are read above.
//!
//! There are two scans, and the controller runs one of them. The one asked
//! for by [`Scanner::start`] goes first; the background scan
//! ([`Scanner::set_background`]) waits for known devices that come back, and
//! runs whenever nothing else does.

use std::collections::VecDeque;

use bt_proto::hci::le::ScanTiming;
use bt_proto::hci::{Command, LeCommand, status};

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Command(Command),
    /// The controller does not scan (HCI status)
    Failed(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scan {
    Asked,
    Background,
}

#[derive(Debug, Default)]
pub struct Scanner {
    /// The commands of extended advertising: a controller takes either
    /// these or the old ones
    extended: bool,
    on: Option<Scan>,
    background: Option<ScanTiming>,
    /// The background scan waits while a link is made
    paused: bool,
    out: VecDeque<Output>,
}

impl Scanner {
    pub fn set_extended(&mut self, extended: bool) {
        self.extended = extended;
    }

    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    /// The scan that runs
    pub fn running(&self) -> Option<Scan> {
        self.on
    }

    fn command(&mut self, c: LeCommand) {
        self.out.push_back(Output::Command(Command::Le(c)));
    }

    fn enable(&mut self, on: bool) {
        self.command(if self.extended {
            LeCommand::SetExtendedScanEnable { on }
        } else {
            LeCommand::SetScanEnable { on }
        });
    }

    fn turn_off(&mut self) {
        if self.on.take().is_some() {
            self.enable(false);
        }
    }

    fn turn_on(&mut self, scan: Scan, active: bool, timing: ScanTiming) {
        // The parameters cannot change while it runs
        self.turn_off();
        self.command(if self.extended {
            LeCommand::SetExtendedScanParameters { active, timing }
        } else {
            LeCommand::SetScanParameters { active, timing }
        });
        self.on = Some(scan);
        self.enable(true);
    }

    /// Scans until [`Scanner::stop`], with this timing from now on
    pub fn start(&mut self, active: bool, timing: ScanTiming) {
        self.turn_on(Scan::Asked, active, timing);
    }

    pub fn stop(&mut self) {
        if self.on == Some(Scan::Asked) {
            self.turn_off();
            self.resume();
        }
    }

    /// Listens like this whenever no other scan runs; it asks nobody for
    /// more. None: not any more.
    pub fn set_background(&mut self, timing: Option<ScanTiming>) {
        if self.background != timing {
            self.background = timing;
            self.rest();
            self.resume();
        }
    }

    /// Whether the background scan leaves the air to a link that is made
    pub fn pause(&mut self, paused: bool) {
        self.paused = paused;
        if paused {
            self.rest();
        } else {
            self.resume();
        }
    }

    fn rest(&mut self) {
        if self.on == Some(Scan::Background) {
            self.turn_off();
        }
    }

    fn resume(&mut self) {
        if let Some(timing) = self.background.filter(|_| self.on.is_none() && !self.paused) {
            self.turn_on(Scan::Background, false, timing);
        }
    }

    pub fn on_refused(&mut self, command: &Command, status: u8) {
        let on = matches!(
            command,
            Command::Le(LeCommand::SetScanEnable { on: true } | LeCommand::SetExtendedScanEnable { on: true })
        );
        if !on || status == status::SUCCESS {
            return;
        }
        // The background scan is tried again after the next other scan or
        // link
        if self.on.take() == Some(Scan::Asked) {
            self.out.push_back(Output::Failed(status));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMING: ScanTiming = ScanTiming { interval: 0x30, window: 0x30 };
    const QUIET: ScanTiming = ScanTiming { interval: 0x100, window: 0x18 };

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
            assert_eq!(s.running(), None);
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

    #[test]
    fn the_background_scan_runs_when_nothing_else_does() {
        let (params, enable) = (0x200B, 0x200C);
        let mut s = Scanner::default();
        s.set_background(Some(QUIET));
        assert_eq!(s.next_output(), {
            let c = LeCommand::SetScanParameters { active: false, timing: QUIET };
            Some(Output::Command(Command::Le(c)))
        });
        assert_eq!((sent(&mut s), s.running()), (vec![enable], Some(Scan::Background)));
        // Nothing new, and nothing for the caller to stop
        s.set_background(Some(QUIET));
        s.stop();
        assert_eq!(sent(&mut s), []);
        s.start(true, TIMING);
        assert_eq!((sent(&mut s), s.running()), (vec![enable, params, enable], Some(Scan::Asked)));
        // A link is made meanwhile: the scan asked for goes on
        s.pause(true);
        s.pause(false);
        assert_eq!(sent(&mut s), []);
        s.stop();
        assert_eq!((sent(&mut s), s.running()), (vec![enable, params, enable], Some(Scan::Background)));
        s.pause(true);
        assert_eq!((sent(&mut s), s.running()), (vec![enable], None));
        s.pause(false);
        assert_eq!(sent(&mut s), [params, enable]);
        // Refused: not told, and tried again when there is reason to
        let on = Command::Le(LeCommand::SetScanEnable { on: true });
        s.on_refused(&on, 0x0C);
        assert_eq!((s.next_output(), s.running()), (None, None));
        s.pause(false);
        assert_eq!(sent(&mut s), [params, enable]);
        s.set_background(None);
        assert_eq!((sent(&mut s), s.running()), (vec![enable], None));
    }
}
