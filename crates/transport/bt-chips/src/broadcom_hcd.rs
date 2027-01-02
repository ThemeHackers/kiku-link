//! A user's own PatchRAM (.hcd) for a Broadcom adapter, from the firmware
//! folder; untested on hardware
//!
//! It goes before the patch of Broadcom's Windows driver (crate::broadcom),
//! as with BTstack: which file is taken ([`find`]) and the order of the
//! upload are the same for both host stacks.
//!
//! A .hcd is a row of HCI commands (opcode, length, parameters): Write RAM
//! (0xFC4C), then the launch (0xFC4E). The sequence, each command on the
//! control pipe and answered by its Command Complete with status 0:
//! 1. HCI Reset and Read Local Version: only a Broadcom controller gets the
//!    file (the folder's file may be for another adapter)
//! 2. 0xFC2E, the download mode; then 100 ms
//! 3. the file's commands, without a 0xFC2E of its own
//! 4. 300 ms, in which the chip starts the patch. HCI init's Reset follows.
//!
//! As in crate::broadcom, a failure before 2. leaves the ROM running, and one
//! after it needs a power cycle. A file with a cut end is not used at all
//! (BTstack sends what there is): its launch command is the last one. No mark
//! is kept: the user chose the file, and removing it ends its use.

use std::path::{Path, PathBuf};

use crate::bringup::{Action, ChipLoader, HciEvent, LoadError, Outcome, hci_command, parse_event};
use crate::driver_files::{self, Rejected, file_name};

const LOG_TARGET: &str = "bt_host::broadcom";

const OP_RESET: u16 = 0x0C03;
const OP_READ_LOCAL_VERSION: u16 = 0x1001;
const OP_DOWNLOAD_MODE: u16 = 0xFC2E;
/// The vendor commands' opcodes
const VENDOR_GROUP: u16 = 0xFC00;

/// Broadcom, and Infineon and Cypress, which sold its chips later
const MANUFACTURERS: [u16; 3] = [0x000F, 0x0009, 0x0131];

const CUT_SHORT: &str = "a command is cut short";

const ANSWER_TIMEOUT_MS: u32 = 2000;
const DOWNLOAD_MODE_WAIT_MS: u32 = 100;
const LAUNCH_WAIT_MS: u32 = 300;

/// The .hcd of the firmware folder for one of these adapters: files are named
/// <chip>-<vid>-<pid>.hcd; one named for a present adapter first, else a lone
/// .hcd is taken as meant for it
///
/// `dir` must be one that only administrators can write when BlueCaster runs as
/// a service: nothing says which .hcd is good (there is no list of known ones),
/// and what it holds runs in the adapter. Never look for one in a folder that a
/// standard user can write.
pub fn find(dir: &Path, adapters: &[(u16, u16)]) -> Option<PathBuf> {
    let files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("hcd")))
        .collect();
    tracing::debug!(target: LOG_TARGET, "broadcom: .hcd files {:?}", files.iter().map(|f| file_name(f)).collect::<Vec<_>>());
    for (vid, pid) in adapters {
        let tag = format!("-{vid:04x}-{pid:04x}.");
        if let Some(f) = files.iter().find(|f| file_name(f).to_lowercase().contains(&tag)) {
            return Some(f.clone());
        }
    }
    if files.len() == 1 {
        return files.into_iter().next();
    }
    if !files.is_empty() {
        tracing::info!(target: LOG_TARGET, "{} .hcd files but none named for the adapter's VID:PID - skipping PatchRAM", files.len());
    }
    None
}

/// The commands of a .hcd, without a download mode command of its own; an
/// error if it is not one or is cut short
pub fn parse(data: &[u8]) -> Result<Vec<Vec<u8>>, &'static str> {
    let mut commands = Vec::new();
    let mut rest = data;
    while !rest.is_empty() {
        let [lo, hi, len, ..] = *rest else { return Err(CUT_SHORT) };
        let opcode = u16::from_le_bytes([lo, hi]);
        if opcode < VENDOR_GROUP {
            return Err("not a PatchRAM file");
        }
        let end = 3 + usize::from(len);
        let command = rest.get(..end).ok_or(CUT_SHORT)?;
        if opcode != OP_DOWNLOAD_MODE {
            commands.push(command.to_vec());
        }
        rest = &rest[end..];
    }
    if commands.is_empty() { Err("no data") } else { Ok(commands) }
}

/// How many commands are whole before the end of `data`
fn whole_commands(data: &[u8]) -> usize {
    let mut rest = data;
    let mut n = 0;
    while let Some(next) = rest.get(2).and_then(|len| rest.get(3 + usize::from(*len)..)) {
        rest = next;
        n += 1;
    }
    n
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    Reset,
    Version,
    DownloadMode,
    DownloadModeWait,
    Writing(usize),
    LaunchWait,
    Done,
}

pub struct Loader {
    path: PathBuf,
    commands: Vec<Vec<u8>>,
    state: State,
}

impl Loader {
    /// `path`: from [`find`]
    pub fn new(path: PathBuf) -> Loader {
        Loader { path, commands: Vec::new(), state: State::Idle }
    }

    fn finish(&mut self, result: Result<Outcome, LoadError>) -> Vec<Action> {
        self.state = State::Done;
        vec![Action::Done(result)]
    }

    fn fail(&mut self, error: LoadError) -> Vec<Action> {
        let file = file_name(&self.path);
        if matches!(self.state, State::Idle | State::Reset | State::Version) {
            tracing::warn!(target: LOG_TARGET, "broadcom {file}: {error}; nothing changed in the chip, its ROM runs");
            return self.finish(Ok(Outcome::Rom));
        }
        tracing::warn!(target: LOG_TARGET, "broadcom {file}: {error}; without this file the adapter runs its ROM");
        self.finish(Err(LoadError::Replug(Box::new(error))))
    }

    fn send(&mut self, state: State, command: Vec<u8>) -> Vec<Action> {
        self.state = state;
        vec![Action::Command(command), Action::Timer(ANSWER_TIMEOUT_MS)]
    }

    fn wait(&mut self, state: State, ms: u32) -> Vec<Action> {
        self.state = state;
        vec![Action::Timer(ms)]
    }

    fn write(&mut self, next: usize) -> Vec<Action> {
        match self.commands.get(next).cloned() {
            Some(command) => self.send(State::Writing(next), command),
            None => self.wait(State::LaunchWait, LAUNCH_WAIT_MS),
        }
    }

    fn awaited(&self) -> Option<u16> {
        match self.state {
            State::Reset => Some(OP_RESET),
            State::Version => Some(OP_READ_LOCAL_VERSION),
            State::DownloadMode => Some(OP_DOWNLOAD_MODE),
            State::Writing(n) => self.commands.get(n).map(|c| u16::from_le_bytes([c[0], c[1]])),
            _ => None,
        }
    }

    fn on_version(&mut self, ret: &[u8]) -> Vec<Action> {
        // HCI version and revision, LMP version, manufacturer, LMP subversion
        let Some(manufacturer) = ret.get(4..6).map(|b| u16::from_le_bytes([b[0], b[1]])) else {
            return self.fail(LoadError::BadVersion);
        };
        if !MANUFACTURERS.contains(&manufacturer) {
            tracing::info!(target: LOG_TARGET, "broadcom: the controller is not Broadcom's (manufacturer 0x{manufacturer:04X}), no .hcd for it");
            return self.finish(Ok(Outcome::Rom));
        }
        self.send(State::DownloadMode, hci_command(OP_DOWNLOAD_MODE, &[]))
    }
}

impl ChipLoader for Loader {
    fn vendor(&self) -> &'static str {
        "Broadcom"
    }

    fn start(&mut self) -> Vec<Action> {
        let file = file_name(&self.path);
        let read = std::fs::read(&self.path);
        let data = read.as_deref().unwrap_or_default();
        match read.as_ref().map_err(|_| "it could not be read").and_then(|data| parse(data)) {
            Ok(commands) => self.commands = commands,
            Err(why) => {
                driver_files::note_rejected(Rejected { file: file.clone(), folder: true, why: why.into() });
                if why == CUT_SHORT {
                    tracing::warn!(
                        target: LOG_TARGET,
                        "broadcom: the .hcd file is incomplete ({} whole commands, then a part of one) and is not used; the adapter runs its ROM",
                        whole_commands(data)
                    );
                    return self.finish(Ok(Outcome::Rom));
                }
                return self.fail(LoadError::BadFile { file, why });
            }
        }
        tracing::info!(target: LOG_TARGET, "Broadcom PatchRAM {file}, {} commands", self.commands.len());
        self.send(State::Reset, hci_command(OP_RESET, &[]))
    }

    fn on_event(&mut self, event: &[u8]) -> Vec<Action> {
        let (opcode, status, ret) = match parse_event(event) {
            HciEvent::Complete { opcode, status, ret } => (opcode, status, ret),
            HciEvent::Status { opcode, status } if status != 0 => (opcode, status, &[][..]),
            _ => return Vec::new(),
        };
        if self.awaited() != Some(opcode) {
            // A late or unrelated answer
            return Vec::new();
        }
        if status != 0 {
            return self.fail(LoadError::Command { opcode, status });
        }
        match self.state {
            State::Reset => self.send(State::Version, hci_command(OP_READ_LOCAL_VERSION, &[])),
            State::Version => self.on_version(ret),
            State::DownloadMode => self.wait(State::DownloadModeWait, DOWNLOAD_MODE_WAIT_MS),
            State::Writing(n) => self.write(n + 1),
            _ => Vec::new(),
        }
    }

    fn on_timeout(&mut self) -> Vec<Action> {
        let step = match self.state {
            State::DownloadModeWait => return self.write(0),
            State::LaunchWait => {
                let firmware = file_name(&self.path);
                driver_files::note_folder_file_named(&firmware);
                return self.finish(Ok(Outcome::Loaded { firmware, detail: None }));
            }
            State::Reset => "reset",
            State::Version => "read version",
            State::DownloadMode => "download mode",
            State::Writing(_) => "patch download",
            State::Idle | State::Done => return Vec::new(),
        };
        self.fail(LoadError::Timeout(step))
    }

    fn step(&self) -> &'static str {
        if matches!(self.state, State::Writing(_)) { "download" } else { "" }
    }

    fn progress(&self) -> Option<(usize, usize)> {
        match self.state {
            State::Writing(n) => Some((n, self.commands.len())),
            _ => None,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::bringup::sim::{self, SimController, SimRun, command_complete};

    const WRITE_RAM: u16 = 0xFC4C;
    const LAUNCH: u16 = 0xFC4E;

    /// Two pieces after a download mode command of the file's own, and the
    /// launch
    pub(crate) fn sample() -> Vec<u8> {
        [
            hci_command(OP_DOWNLOAD_MODE, &[]),
            hci_command(WRITE_RAM, &[0xA5; 20]),
            hci_command(WRITE_RAM, &[0x5A; 255]),
            hci_command(LAUNCH, &[0xFF; 4]),
        ]
        .concat()
    }

    struct Chip {
        manufacturer: u16,
        /// This opcode is answered with this status; or never (None)
        refuse: Option<(u16, Option<u8>)>,
        download_mode: bool,
        written: usize,
        launched: bool,
    }

    impl SimController for Chip {
        fn command(&mut self, c: &[u8]) -> Vec<Vec<u8>> {
            let (opcode, p) = (sim::opcode(c), sim::params(c));
            match self.refuse {
                Some((o, None)) if o == opcode => return Vec::new(),
                Some((o, Some(status))) if o == opcode => return vec![command_complete(opcode, status, &[])],
                _ => {}
            }
            let mut ret = Vec::new();
            match opcode {
                OP_RESET => {}
                OP_READ_LOCAL_VERSION => {
                    let [lo, hi] = self.manufacturer.to_le_bytes();
                    ret = vec![6, 0, 0, 6, lo, hi, 0, 0];
                }
                OP_DOWNLOAD_MODE => self.download_mode = true,
                WRITE_RAM if self.download_mode => self.written += p.len(),
                LAUNCH if self.download_mode => self.launched = true,
                _ => return Vec::new(),
            }
            vec![command_complete(opcode, 0, &ret)]
        }
    }

    fn run(name: &str, data: &[u8], manufacturer: u16, refuse: Option<(u16, Option<u8>)>) -> (SimRun, Chip) {
        let path = std::env::temp_dir().join(format!("bc-hcd-{name}-{}.hcd", std::process::id()));
        std::fs::write(&path, data).unwrap();
        let mut chip = Chip { manufacturer, refuse, download_mode: false, written: 0, launched: false };
        let run = sim::run(&mut Loader::new(path.clone()), &mut chip);
        std::fs::remove_file(&path).unwrap();
        (run, chip)
    }

    #[test]
    fn the_file_goes_to_the_chip_after_the_download_mode() {
        let (r, chip) = run("ok", &sample(), 0x000F, None);
        assert!(
            matches!(&r.result, Ok(Outcome::Loaded { firmware, .. }) if firmware.ends_with(".hcd")),
            "{:?}",
            r.result
        );
        assert_eq!(
            r.opcodes(),
            [OP_RESET, OP_READ_LOCAL_VERSION, OP_DOWNLOAD_MODE, WRITE_RAM, WRITE_RAM, LAUNCH],
            "one download mode command"
        );
        assert!(r.commands.iter().all(|c| !c.bulk));
        assert_eq!((chip.written, chip.launched), (275, true));
        assert_eq!(r.timers.last(), Some(&LAUNCH_WAIT_MS));
        assert_eq!(r.timeouts, 2, "the two waits");
        assert!(r.controls.is_empty());
    }

    #[test]
    fn another_makers_controller_gets_nothing() {
        for (manufacturer, taken) in [(0x000A, false), (0x005D, false), (0x0009, true), (0x0131, true)] {
            let (r, chip) = run("maker", &sample(), manufacturer, None);
            assert_eq!(chip.launched, taken, "0x{manufacturer:04X}");
            assert_eq!(r.result == Ok(Outcome::Rom), !taken);
        }
    }

    #[test]
    fn a_file_that_is_none_leaves_the_rom_running() {
        let mut short = sample();
        short.pop();
        assert_eq!((whole_commands(&short), whole_commands(&sample()), whole_commands(&[0x4C])), (3, 4, 0));
        let reset = hci_command(OP_RESET, &[]);
        let cases: [(&[u8], &str); 5] = [
            (&short, "a command is cut short"),
            (&[0x4C, 0xFC], "a command is cut short"),
            (&reset, "not a PatchRAM file"),
            (b"<!DOCTYPE html>", "not a PatchRAM file"),
            (&[], "no data"),
        ];
        for (data, why) in cases {
            assert_eq!(parse(data), Err(why));
            let (r, _) = run("bad", data, 0x000F, None);
            assert_eq!((r.result, r.commands.len()), (Ok(Outcome::Rom), 0), "{why}");
        }
    }

    #[test]
    fn a_failure_after_the_download_mode_needs_a_replug() {
        for refuse in [Some(0x0C), None] {
            for (opcode, replug) in [
                (OP_RESET, false),
                (OP_READ_LOCAL_VERSION, false),
                (OP_DOWNLOAD_MODE, true),
                (WRITE_RAM, true),
                (LAUNCH, true),
            ] {
                let (r, _) = run("refused", &sample(), 0x000F, Some((opcode, refuse)));
                assert_eq!(matches!(r.result, Err(LoadError::Replug(_))), replug, "{opcode:04X}: {:?}", r.result);
                assert_eq!(r.result == Ok(Outcome::Rom), !replug);
            }
        }
    }

    #[test]
    fn the_file_named_for_the_adapter_comes_first() {
        let dir = std::env::temp_dir().join(format!("bc-hcd-find-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let find = |adapters: &[(u16, u16)]| find(&dir, adapters).map(|p| file_name(&p));
        assert_eq!(find(&[(0x0B05, 0x17CB)]), None);
        std::fs::write(dir.join("other.hcd"), []).unwrap();
        assert_eq!(find(&[(0x0B05, 0x17CB)]).as_deref(), Some("other.hcd"), "a lone one");
        std::fs::write(dir.join("BCM20702A1-0B05-17CB.HCD"), []).unwrap();
        assert_eq!(find(&[(0x0B05, 0x17CB)]).as_deref(), Some("BCM20702A1-0B05-17CB.HCD"));
        assert_eq!(find(&[(0x0A5C, 0x21E8)]), None, "two, none for it");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
