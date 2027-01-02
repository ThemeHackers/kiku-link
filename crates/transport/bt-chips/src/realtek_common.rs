//! Realtek USB chips that start from ROM code and take their firmware as one
//! image: RTL8761B (TP-Link UB500 and most dongles), RTL8723B/D,
//! RTL8821A/C, RTL8822B/C, RTL8851B, RTL8852A/B/C/BT, RTL8922A
//! ([`table::CHIPS`]). Untested on hardware.
//!
//! The ROM code only identifies itself; it connects to nothing. The steps:
//! 1. Read Local Version: the ROM code's identity names the chip. Firmware
//!    that runs already answers its own version, and is kept.
//! 2. An identity that is neither: 0xFC66 drops what runs, 200 ms, and the
//!    chip is asked once more
//! 3. 0xFC6D: the ROM version. 0xFC61: the key ID; one that is not 0 takes
//!    signed firmware only
//! 4. the image for both from the firmware file ([`image`]), with the config
//!    file behind it when the key ID is 0
//! 5. the image in 0xFC20 commands: an index byte and up to 252 bytes, each
//!    after the answer to the one before
//!    ([`realtek_btnic::image_commands`](crate::realtek_btnic))
//! 6. the firmware runs once the last one is answered. Read Local Version
//!    tells whether it does.
//!
//! Nothing is sent to the chip after step 3 unless the whole image is there.
//! All of it is lost when the adapter loses power.

pub mod image;
pub mod table;

use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::bringup::{Action, ChipLoader, FileReader, HciEvent, LoadError, Outcome, hci_command, parse_event};
use crate::driver_files::{self, Rejected, file_name};
use crate::firmware_pick::{self, Origin, Picked, Preflight, full_check};
use crate::quirks::realtek_without_firmware;
use crate::realtek_btnic::{
    KEY_ID_REGISTER, OP_DOWNLOAD, OP_PREPARE as OP_DROP_FIRMWARE, OP_READ_LOCAL_VERSION, OP_READ_REGISTER,
    OP_READ_ROM_VERSION, PREPARE_WAIT_MS as DROP_WAIT_MS, image_commands,
};
use table::{Chip, Version, rom_chip};

/// Log target: beside those of the other loaders (the core's diagnostics
/// and verbose logging match on bt_host targets)
const LOG_TARGET: &str = "bt_host::realtek_common";

/// Realtek's company ID, which its ROM code and firmware both report
const REALTEK: u16 = 0x005D;

/// A 16-bit register read
const ACCESS_16: u8 = 0x10;
/// Where the key ID was read before [`KEY_ID_REGISTER`] was known: asked
/// only when the chip refuses that one
const KEY_ID_REGISTER_OLD: u32 = 0xB000_0DA4;

pub const COMMAND_TIMEOUT_MS: u32 = 2000;
/// For a command of the download
pub const DOWNLOAD_TIMEOUT_MS: u32 = 10_000;

/// Files taken instead of those the chip is known to use
#[derive(Debug, Clone, Default)]
pub struct Files {
    /// The user's own firmware and config file: nothing else is tried
    pub custom: Option<(PathBuf, PathBuf)>,
    /// The firmware of Realtek's Windows driver on this PC: before the
    /// firmware folder's
    pub driver: Option<PathBuf>,
    /// Names of the firmware and config file in the firmware folder, before
    /// the chip's own
    pub names: Option<(String, String)>,
}

/// An image ready to be sent
struct Ready {
    /// The firmware file it is from
    file: String,
    image: Vec<u8>,
    config: bool,
}

enum State {
    Idle,
    /// `dropped`: what ran was dropped before
    Version {
        dropped: bool,
    },
    Drop,
    RomVersion(&'static Chip),
    /// `old`: at [`KEY_ID_REGISTER_OLD`]
    KeyId {
        chip: &'static Chip,
        rom_version: u8,
        old: bool,
    },
    Download {
        chip: &'static Chip,
        file: String,
        config: bool,
        commands: Vec<(u8, Vec<u8>)>,
        next: usize,
    },
    /// Whether the firmware runs
    Check {
        chip: &'static Chip,
        file: String,
        config: bool,
    },
    Done,
}

pub struct Loader {
    read_file: FileReader,
    files: Files,
    state: State,
    /// An answer with another index was told of
    odd_index: bool,
    started: Instant,
}

impl Loader {
    pub fn new(read_file: FileReader, files: Files) -> Loader {
        Loader { read_file, files, state: State::Idle, odd_index: false, started: Instant::now() }
    }

    fn finish(&mut self, result: Result<Outcome, LoadError>) -> Vec<Action> {
        tracing::debug!(target: LOG_TARGET,
            "realtek: loader finished after {} ms: {result:?}",
            self.started.elapsed().as_millis()
        );
        self.state = State::Done;
        vec![Action::Done(result)]
    }

    fn send(&mut self, state: State, opcode: u16, params: &[u8]) -> Vec<Action> {
        self.state = state;
        vec![Action::Command(hci_command(opcode, params)), Action::Timer(COMMAND_TIMEOUT_MS)]
    }

    fn read_key_id(&mut self, chip: &'static Chip, rom_version: u8, old: bool) -> Vec<Action> {
        let register = if old { KEY_ID_REGISTER_OLD } else { KEY_ID_REGISTER };
        let params = [&[ACCESS_16][..], &register.to_le_bytes()].concat();
        self.send(State::KeyId { chip, rom_version, old }, OP_READ_REGISTER, &params)
    }

    fn on_version(&mut self, dropped: bool, ret: &[u8]) -> Vec<Action> {
        let Some(v) = Version::parse(ret) else { return self.finish(Err(LoadError::BadVersion)) };
        log_version("answers", &v);
        if v.manufacturer != REALTEK {
            tracing::info!(target: LOG_TARGET, "realtek: company 0x{:04X} is not Realtek: nothing is loaded", v.manufacturer);
            return self.finish(Ok(Outcome::AlreadyRunning));
        }
        if let Some(chip) = rom_chip(&v) {
            tracing::info!(target: LOG_TARGET, "realtek: {} without firmware", chip.name);
            return self.send(State::RomVersion(chip), OP_READ_ROM_VERSION, &[]);
        }
        if !realtek_without_firmware(v.manufacturer, v.lmp_subversion, v.hci_version) {
            return self.finish(Ok(Outcome::AlreadyRunning));
        }
        if dropped {
            return self.finish(Err(LoadError::Unsupported("a Realtek chip BlueCaster does not know")));
        }
        tracing::debug!(target: LOG_TARGET, "realtek: not a ROM code known here: what runs is dropped once");
        self.state = State::Drop;
        // Its answer does not count, if one comes at all
        vec![Action::Command(hci_command(OP_DROP_FIRMWARE, &[])), Action::Timer(DROP_WAIT_MS)]
    }

    fn on_key_id(&mut self, chip: &'static Chip, rom_version: u8, key_id: u8) -> Vec<Action> {
        tracing::info!(target: LOG_TARGET, "realtek {}: ROM version {rom_version}, key ID {key_id}", chip.name);
        let Ready { file, image, config } = match self.prepare(chip, rom_version, key_id) {
            Ok(r) => r,
            Err(e) => return self.finish(Err(e)),
        };
        let commands: Vec<_> = image_commands(&image).collect();
        tracing::info!(target: LOG_TARGET,
            "realtek {}: {file}, {} bytes in {} commands (config file {config})",
            chip.name,
            image.len(),
            commands.len()
        );
        if image.len() > chip.usual_size {
            tracing::warn!(target: LOG_TARGET,
                "realtek {}: the image is larger than usual for this chip ({} bytes)",
                chip.name,
                chip.usual_size
            );
        }
        self.state = State::Download { chip, file, config, commands, next: 0 };
        self.send_next()
    }

    /// The image and what is sent behind it
    fn prepare(&mut self, chip: &Chip, rom_version: u8, key_id: u8) -> Result<Ready, LoadError> {
        let (file, mut image) = self.firmware(chip, rom_version, key_id)?;
        let config = if key_id == 0 {
            self.config(chip)
        } else {
            tracing::debug!(target: LOG_TARGET, "realtek {}: signed firmware, no config file", chip.name);
            None
        };
        if config.is_none() && key_id == 0 && chip.config_required {
            return Err(LoadError::MissingFile(self.missing_name(chip.config, |n| &n.1, |c| &c.1)));
        }
        if let Some(c) = &config {
            image.extend_from_slice(c);
        }
        Ok(Ready { file, image, config: config.is_some() })
    }

    /// The first firmware file with an image for this chip
    fn firmware(&mut self, chip: &Chip, rom_version: u8, key_id: u8) -> Result<(String, Vec<u8>), LoadError> {
        let mut refused = None;
        let mut take = |file: String, data: &[u8]| match image::image(data, chip.project, rom_version, key_id) {
            Ok(image) => Some((file, image)),
            Err(why) => {
                tracing::warn!(target: LOG_TARGET, "realtek {}: {file} not used: {why}", chip.name);
                refused.get_or_insert(LoadError::BadFile { file, why });
                None
            }
        };
        let mut found = None;
        if let Some((path, _)) = &self.files.custom {
            found = read_path(path, true).and_then(|(file, data)| take(file, &data));
        } else {
            if let Some(path) = &self.files.driver {
                found = read_path(path, false).and_then(|(file, data)| take(file, &data));
            }
            if found.is_none() {
                found = find(&mut self.read_file, self.files.names.as_ref().map(|n| n.0.as_str()), chip.firmware)
                    .find_map(|(file, data)| take(file, &data));
            }
        }
        match (found, refused) {
            (Some(f), _) => Ok(f),
            (None, Some(e)) => Err(e),
            (None, None) => Err(LoadError::MissingFile(self.missing_name(chip.firmware, |n| &n.0, |c| &c.0))),
        }
    }

    /// The config file for the end of the image; None: there is none
    fn config(&mut self, chip: &Chip) -> Option<Vec<u8>> {
        let found = match &self.files.custom {
            // An empty one stands for none
            Some((_, path)) if std::fs::metadata(path).is_ok_and(|m| m.len() == 0) => None,
            Some((_, path)) => read_path(path, true),
            None => {
                let named = self.files.names.as_ref().map(|n| n.1.as_str());
                find(&mut self.read_file, named, chip.config).next()
            }
        };
        found.map(|(_, data)| data)
    }

    /// The name a missing file is asked for by: the one that is in the
    /// firmware folder but broken, if there is one
    fn missing_name(
        &self,
        known: &[&str],
        named: impl Fn(&(String, String)) -> &String,
        custom: impl Fn(&(PathBuf, PathBuf)) -> &PathBuf,
    ) -> String {
        if let Some(c) = &self.files.custom {
            return file_name(custom(c));
        }
        let own = self.files.names.as_ref().map(|n| named(n).as_str());
        let mut names = own.into_iter().chain(known.iter().copied());
        let first = names.clone().next().unwrap_or_default();
        let rejected = driver_files::loaded_firmware().rejected;
        let broken = |n: &&str| rejected.iter().any(|r| r.folder && r.file.eq_ignore_ascii_case(n));
        names.find(broken).unwrap_or(first).to_owned()
    }

    fn send_next(&mut self) -> Vec<Action> {
        let State::Download { commands, next, .. } = &self.state else { return Vec::new() };
        let Some((_, command)) = commands.get(*next) else { return Vec::new() };
        vec![Action::Command(command.clone()), Action::Timer(DOWNLOAD_TIMEOUT_MS)]
    }

    fn on_downloaded(&mut self, ret: &[u8]) -> Vec<Action> {
        let State::Download { chip, file, config, commands, next } = &mut self.state else { return Vec::new() };
        // Not known to be the same on every chip, so it decides nothing
        if let (Some((sent, _)), Some(got)) = (commands.get(*next), ret.first())
            && sent != got
            && !self.odd_index
        {
            self.odd_index = true;
            tracing::warn!(target: LOG_TARGET, "realtek {}: index 0x{sent:02X} was answered with 0x{got:02X}", chip.name);
        }
        *next += 1;
        if *next < commands.len() {
            return self.send_next();
        }
        let check = State::Check { chip, file: std::mem::take(file), config: *config };
        self.send(check, OP_READ_LOCAL_VERSION, &[])
    }

    fn on_checked(&mut self, chip: &'static Chip, firmware: String, config: bool, ret: &[u8]) -> Vec<Action> {
        let Some(v) = Version::parse(ret) else { return self.finish(Err(LoadError::BadVersion)) };
        log_version("now answers", &v);
        if rom_chip(&v) == Some(chip) {
            tracing::error!(target: LOG_TARGET, "realtek {}: took the firmware but still runs its ROM code", chip.name);
            return self.finish(Err(LoadError::Rejected(0)));
        }
        self.finish(Ok(Outcome::Loaded { firmware, detail: config.then_some("with its config file") }))
    }

    /// The command whose answer is waited for
    fn waits_for(&self) -> Option<u16> {
        match self.state {
            State::Version { .. } | State::Check { .. } => Some(OP_READ_LOCAL_VERSION),
            State::RomVersion(_) => Some(OP_READ_ROM_VERSION),
            State::KeyId { .. } => Some(OP_READ_REGISTER),
            State::Download { .. } => Some(OP_DOWNLOAD),
            State::Idle | State::Drop | State::Done => None,
        }
    }

    fn on_answer(&mut self, opcode: u16, status: u8, ret: &[u8]) -> Vec<Action> {
        // A late one: of the dropped firmware, for example
        if self.waits_for() != Some(opcode) {
            return Vec::new();
        }
        if let State::KeyId { chip, rom_version, old: false } = self.state
            && status != 0
        {
            tracing::debug!(target: LOG_TARGET,
                "realtek {}: key ID refused with status 0x{status:02X}, read from the older register",
                chip.name
            );
            return self.read_key_id(chip, rom_version, true);
        }
        if status != 0 {
            return self.finish(Err(LoadError::Command { opcode, status }));
        }
        match &mut self.state {
            &mut State::Version { dropped } => self.on_version(dropped, ret),
            &mut State::RomVersion(chip) => match ret.first() {
                Some(&rom_version) => self.read_key_id(chip, rom_version, false),
                None => self.finish(Err(LoadError::BadVersion)),
            },
            &mut State::KeyId { chip, rom_version, old } => match ret.first() {
                Some(&key_id) => {
                    tracing::debug!(target: LOG_TARGET, "realtek {}: key ID read (older register {old})", chip.name);
                    self.on_key_id(chip, rom_version, key_id)
                }
                None => self.finish(Err(LoadError::BadVersion)),
            },
            State::Download { .. } => self.on_downloaded(ret),
            State::Check { chip, file, config } => {
                let (chip, file, config) = (*chip, std::mem::take(file), *config);
                self.on_checked(chip, file, config, ret)
            }
            State::Idle | State::Drop | State::Done => Vec::new(),
        }
    }
}

fn log_version(what: &str, v: &Version) {
    tracing::info!(target: LOG_TARGET,
        "realtek: the controller {what} HCI version {}, revision 0x{:04X}, LMP subversion 0x{:04X}",
        v.hci_version,
        v.hci_revision,
        v.lmp_subversion
    );
}

/// The files of these names that are there, in turn; `first` before `known`
fn find<'a>(
    read: &'a mut FileReader,
    first: Option<&'a str>,
    known: &'a [&'a str],
) -> impl Iterator<Item = (String, Vec<u8>)> + 'a {
    names(first, known).filter_map(move |n| read(n).map(|data| (n.to_owned(), data)))
}

/// The names in the order they are tried
fn names<'a>(first: Option<&'a str>, known: &'a [&'a str]) -> impl Iterator<Item = &'a str> {
    first.into_iter().chain(known.iter().copied().filter(move |n| Some(*n) != first))
}

/// A file outside the search by name, checked as that one does
fn pick_path(path: &Path, folder: bool) -> Picked {
    let data = if folder { std::fs::read(path).ok() } else { driver_files::read(path) };
    let Some(data) = data else { return Picked { data: None, rejected: Vec::new() } };
    let file = file_name(path);
    // Realtek's driver has the same file under other extensions, too
    let check = if folder { check_file } else { |_: &str, data: &[u8]| image::check_firmware(data) };
    match full_check(check, &file, &data) {
        Ok(()) => {
            let origin = if folder { Origin::Folder } else { Origin::Driver { path: path.to_owned(), own: false } };
            Picked { data: Some((data, origin)), rejected: Vec::new() }
        }
        Err(why) => Picked { data: None, rejected: vec![Rejected { file, folder, why: why.to_owned() }] },
    }
}

/// [`pick_path`], recorded
fn read_path(path: &Path, folder: bool) -> Option<(String, Vec<u8>)> {
    let picked = pick_path(path, folder);
    for r in picked.rejected {
        tracing::warn!(target: LOG_TARGET, "realtek: {} skipped: {}", r.file, r.why);
        driver_files::note_rejected(r);
    }
    let (data, _) = picked.data?;
    let file = file_name(path);
    if folder {
        driver_files::note_folder_file_named(&file);
    } else {
        driver_files::note_driver_file(&file, path);
    }
    Some((file, data))
}

impl ChipLoader for Loader {
    fn vendor(&self) -> &'static str {
        "Realtek"
    }

    fn start(&mut self) -> Vec<Action> {
        self.send(State::Version { dropped: false }, OP_READ_LOCAL_VERSION, &[])
    }

    fn on_event(&mut self, event: &[u8]) -> Vec<Action> {
        match parse_event(event) {
            HciEvent::Complete { opcode, status, ret } => self.on_answer(opcode, status, ret),
            HciEvent::Status { opcode, status } if status != 0 => self.on_answer(opcode, status, &[]),
            _ => Vec::new(),
        }
    }

    fn on_timeout(&mut self) -> Vec<Action> {
        let step = match self.state {
            State::Drop => return self.send(State::Version { dropped: true }, OP_READ_LOCAL_VERSION, &[]),
            State::Idle | State::Done => return Vec::new(),
            State::Version { .. } => "Read Local Version",
            State::RomVersion(_) => "read ROM version",
            State::KeyId { .. } => "read key ID",
            State::Download { .. } => "firmware download",
            State::Check { .. } => "firmware start",
        };
        self.finish(Err(LoadError::Timeout(step)))
    }

    fn missing_file_hint(&self, file: &str) -> String {
        format!("{} from linux-firmware (rtl_bt/)", self.missing_files(file).join(" and "))
    }

    /// With the config file of a chip that needs one
    fn missing_files(&self, file: &str) -> Vec<String> {
        let mut files = vec![file.to_owned()];
        let chip = table::CHIPS.iter().find(|c| c.firmware.contains(&file));
        files.extend(chip.filter(|c| c.config_required).and_then(|c| c.config.first()).map(|&c| c.to_owned()));
        files
    }

    fn step(&self) -> &'static str {
        match self.state {
            State::Version { .. } | State::Drop | State::RomVersion(_) | State::KeyId { .. } => "version",
            State::Download { .. } => "download",
            State::Check { .. } => "start",
            State::Idle | State::Done => "",
        }
    }

    fn progress(&self) -> Option<(usize, usize)> {
        match &self.state {
            State::Download { commands, next, .. } => Some((*next, commands.len())),
            _ => None,
        }
    }
}

/// A file as this loader reads it: a config file by its name, else firmware
pub fn check_file(name: &str, data: &[u8]) -> Result<(), &'static str> {
    if name.to_ascii_lowercase().ends_with("_config.bin") {
        image::check_config(data)
    } else {
        image::check_firmware(data)
    }
}

/// Where this loader finds its files (crate::firmware_pick). Not in
/// Realtek's Windows driver, whose files have names of their own: the one
/// chosen there comes as [`Files::driver`].
pub const SOURCE: firmware_pick::Source = firmware_pick::Source {
    vendor: "Realtek",
    sub: "rtl_bt",
    check: check_file,
    holds: |_| false,
    entries: firmware_pick::plain_entries,
    packages: |_| false,
    extra: firmware_pick::no_extra,
};

/// Whether the loader will find its files, before the chip starts: looked for
/// as [`Loader::firmware`] and [`Loader::config`] do, with nothing recorded.
/// The ROM version and the key ID are not known yet, so a file without a patch
/// for them still counts. `chip`: None for one known by its files only.
/// `system`: the system's own firmware folder. [`Files::driver`] is not
/// looked at.
pub fn preflight(chip: Option<&Chip>, files: &Files, dir: &Path, system: Option<&Path>) -> Preflight {
    let pick = |name: &str| firmware_pick::pick_anywhere(dir, None, None, None, system, &SOURCE, name);
    let mut out = Preflight::default();
    let picks: Vec<(String, Picked)> = match &files.custom {
        Some((path, _)) => vec![(file_name(path), pick_path(path, true))],
        None => {
            let named = files.names.as_ref().map(|n| n.0.as_str());
            names(named, chip.map_or(&[], |c| c.firmware)).map(|n| (n.to_owned(), pick(n))).collect()
        }
    };
    for (file, picked) in picks {
        out.rejected.extend(picked.rejected);
        let Some((data, origin)) = picked.data else { continue };
        let folder = origin == Origin::Folder;
        if let Err(why) = chip.map_or(Ok(()), |c| image::check_project(&data, c.project)) {
            out.rejected.push(Rejected { file, folder, why: why.to_owned() });
            continue;
        }
        let system = origin == Origin::System;
        out = Preflight { available: true, folder: folder || system, system, files: vec![file], ..out };
        break;
    }
    if out.available && chip.is_some_and(|c| c.config_required) {
        let picks: Vec<Picked> = match &files.custom {
            Some((_, path)) => vec![pick_path(path, true)],
            None => {
                let named = files.names.as_ref().map(|n| n.1.as_str());
                names(named, chip.map_or(&[], |c| c.config)).map(pick).collect()
            }
        };
        if picks.iter().all(|p| p.data.is_none()) {
            // Only what is wrong with the config file is in the way
            return Preflight {
                rejected: picks.into_iter().flat_map(|p| p.rejected).collect(),
                ..Preflight::default()
            };
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests;
