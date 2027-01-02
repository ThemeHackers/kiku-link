//! The loader against a simulated chip

use std::collections::HashMap;

use super::image::build::{VERSION, config, core, realtech};
use super::*;
use crate::bringup::sim::{SimController, SimRun, command_complete, command_status, opcode, params, run, vendor_event};

/// What a simulated chip does wrong
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    /// No answer to this command
    Silent(u16),
    /// This status
    Status(u16, u8),
    /// The status as a Command Status event
    Refuses(u16, u8),
    /// An answer without return parameters
    Bare(u16),
    /// The key ID's register is not there
    NoKeyRegister,
    /// Takes the firmware but does not run it
    StaysInRom,
    /// Answers the download with another index
    OddIndex,
    /// Silent from this download command on
    StopsAt(usize),
}

struct SimChip {
    rom: Version,
    rom_version: u8,
    key_id: u8,
    fault: Fault,
    /// Firmware runs: from the start, or once the download ended
    running: bool,
    /// What it answers while it runs
    firmware: Version,
    received: Vec<u8>,
    indexes: Vec<u8>,
}

const fn version(hci_version: u8, hci_revision: u16, lmp_subversion: u16) -> Version {
    Version { hci_version, hci_revision, manufacturer: REALTEK, lmp_subversion }
}

impl SimChip {
    fn of(chip: &Chip) -> SimChip {
        SimChip {
            rom: version(chip.hci_version, chip.hci_revision, chip.lmp_subversion),
            rom_version: 1,
            key_id: 0,
            fault: Fault::None,
            running: false,
            firmware: version(chip.hci_version, 0xDFC6, 0xD922),
            received: Vec::new(),
            indexes: Vec::new(),
        }
    }

    fn answer(&mut self, op: u16, p: &[u8]) -> Vec<u8> {
        match op {
            OP_READ_LOCAL_VERSION => {
                let v = if self.running { self.firmware } else { self.rom };
                let (r, m, s) =
                    (v.hci_revision.to_le_bytes(), v.manufacturer.to_le_bytes(), v.lmp_subversion.to_le_bytes());
                command_complete(op, 0, &[&[v.hci_version][..], &r, &[v.hci_version], &m, &s].concat())
            }
            OP_READ_ROM_VERSION => command_complete(op, 0, &[self.rom_version]),
            OP_READ_REGISTER => {
                assert_eq!(p[0], 0x10);
                match u32::from_le_bytes(p[1..].try_into().unwrap()) {
                    0xB000_ADA4 if self.fault == Fault::NoKeyRegister => command_complete(op, 0x12, &[]),
                    0xB000_ADA4 | 0xB000_0DA4 => command_complete(op, 0, &[self.key_id, 0xEE]),
                    other => panic!("register {other:08X}"),
                }
            }
            OP_DOWNLOAD => {
                self.indexes.push(p[0]);
                self.received.extend(&p[1..]);
                self.running = p[0] & 0x80 != 0 && self.fault != Fault::StaysInRom;
                command_complete(op, 0, &[p[0] ^ u8::from(self.fault == Fault::OddIndex)])
            }
            other => panic!("command {other:04X}"),
        }
    }
}

impl SimController for SimChip {
    fn command(&mut self, command: &[u8]) -> Vec<Vec<u8>> {
        let (op, p) = (opcode(command), params(command));
        assert_eq!(usize::from(command[2]), p.len());
        if op == OP_DROP_FIRMWARE {
            self.running = false;
        }
        match self.fault {
            Fault::Silent(o) if o == op => vec![],
            Fault::StopsAt(n) if op == OP_DOWNLOAD && self.indexes.len() == n => vec![],
            Fault::Status(o, status) if o == op => vec![command_complete(op, status, &[])],
            Fault::Refuses(o, status) if o == op => vec![command_status(op, status)],
            Fault::Bare(o) if o == op => vec![command_complete(op, 0, &[])],
            _ if op == OP_DROP_FIRMWARE => vec![],
            // Events that answer nothing are passed over
            _ => vec![
                vendor_event(&[0x34, 1]),
                vec![],
                command_complete(OP_DROP_FIRMWARE, 1, &[]),
                command_status(op, 0),
                self.answer(op, p),
            ],
        }
    }
}

type Folder = HashMap<String, Vec<u8>>;

fn folder(files: &[(&str, Vec<u8>)]) -> Folder {
    files.iter().map(|(n, d)| ((*n).to_owned(), d.clone())).collect()
}

fn load(sim: &mut SimChip, files: &Folder) -> SimRun {
    load_with(sim, files, Files::default())
}

fn load_with(sim: &mut SimChip, files: &Folder, choice: Files) -> SimRun {
    let files = files.clone();
    let mut loader = Loader::new(Box::new(move |n| files.get(n).cloned()), choice);
    let run = run(&mut loader, sim);
    // After its end it asks for nothing more
    assert!(loader.on_timeout().is_empty());
    assert!(loader.on_event(&command_complete(OP_DOWNLOAD, 0, &[0])).is_empty());
    run
}

fn chip(name: &str) -> &'static Chip {
    table::CHIPS.iter().find(|c| c.name == name).unwrap()
}

fn loaded(file: &str, config: bool) -> Result<Outcome, LoadError> {
    Ok(Outcome::Loaded { firmware: file.into(), detail: config.then_some("with its config file") })
}

fn code(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7 % 251) as u8).collect()
}

#[test]
fn every_chip_is_loaded_from_either_container_under_each_of_its_names() {
    let code = code(980);
    for c in table::CHIPS {
        for (i, name) in c.firmware.iter().enumerate() {
            let config = config(&[(0x30, &[1, 2])]);
            let older = realtech(c.project, &[(0, &[9; 8]), (1, &code)]);
            let newer = core(c.project, &[(1, &[(0, 1, 0, &[9; 8]), (1, 1, 0, &code)])]);
            for (file, image) in [(older, [&code[..976], &VERSION].concat()), (newer, code.clone())] {
                let config_name = c.config[i.min(c.config.len() - 1)];
                let mut sim = SimChip::of(c);
                let run = load(&mut sim, &folder(&[(name, file), (config_name, config.clone())]));
                assert_eq!(run.result, loaded(name, true), "{}", c.name);
                assert_eq!(sim.received, [image, config.clone()].concat(), "{}", c.name);
                assert_eq!(sim.indexes, [0, 1, 2, 0x83]);
                assert_eq!((run.timeouts, run.bootloader), (0, false));
                let ops: Vec<u16> = run.commands.iter().map(|c| c.opcode()).collect();
                assert_eq!(ops, [0x1001, 0xFC6D, 0xFC61, 0xFC20, 0xFC20, 0xFC20, 0xFC20, 0x1001]);
            }
        }
    }
}

/// A chip that takes the files, and the loader with them (crate::fuzz)
pub(crate) fn working() -> (Box<dyn SimController>, Box<dyn ChipLoader>) {
    let (sim, files) = ub500();
    (Box::new(sim), Box::new(Loader::new(Box::new(move |n| files.get(n).cloned()), Files::default())))
}

fn ub500() -> (SimChip, Folder) {
    let files = [("rtl8761bu_fw.bin", realtech(14, &[(1, &code(600))])), ("rtl8761bu_config.bin", config(&[]))];
    (SimChip::of(chip("RTL8761BU")), folder(&files))
}

/// TP-Link's UB600 and the two IDs beside it in its driver: from the USB ID
/// to firmware that runs. Silent after a bad shutdown, it is told as a
/// timeout, and loads once a port reset has it back in its ROM.
#[test]
fn the_ub600_and_its_siblings_load_also_after_a_hang() {
    for pid in [0x0600, 0x0601, 0x0602] {
        let realtek = crate::chips::resolve_realtek_pid(0x37AD, pid, table::USB_FIRMWARE).unwrap();
        let known = crate::chips::REALTEK_CHIPS.iter().find(|c| c.pid == realtek).unwrap();
        let c = table::named(known.chip_name).unwrap();
        assert_eq!(c.name, "RTL8761BU", "37AD:{pid:04X}");
        let (_, files) = ub500();
        let mut hung = SimChip { fault: Fault::Silent(0x1001), ..SimChip::of(c) };
        assert!(matches!(load(&mut hung, &files).result, Err(LoadError::Timeout(_))), "37AD:{pid:04X}");
        assert!(hung.received.is_empty());
        hung.fault = Fault::None;
        assert_eq!(load(&mut hung, &files).result, loaded("rtl8761bu_fw.bin", true), "37AD:{pid:04X}");
        assert!(hung.running);
    }
}

#[test]
fn the_index_skips_0_when_it_starts_again() {
    let (mut sim, mut files) = ub500();
    // 129 full commands, and a rest that image and config share
    let len = 252 * 129 + 250;
    files.insert("rtl8761bu_fw.bin".into(), realtech(14, &[(1, &code(len))]));
    assert_eq!(load(&mut sim, &files).result, loaded("rtl8761bu_fw.bin", true));
    let expected: Vec<u8> = (0..=0x7F).chain([1, 2, 0x83]).collect();
    assert_eq!(sim.indexes, expected);
    assert_eq!(sim.received.len(), len + 6);
    // An exact multiple: the last full one ends it
    let (mut sim, mut files) = ub500();
    files.insert("rtl8761bu_fw.bin".into(), realtech(14, &[(1, &code(504))]));
    files.remove("rtl8761bu_config.bin");
    assert_eq!(load(&mut sim, &files).result, loaded("rtl8761bu_fw.bin", false));
    assert_eq!(sim.indexes, [0, 0x81]);
}

#[test]
fn firmware_that_runs_is_kept() {
    let (mut sim, files) = ub500();
    sim.running = true;
    let run = load(&mut sim, &files);
    assert_eq!((run.result, run.commands.len()), (Ok(Outcome::AlreadyRunning), 1));
    // The firmware in the chip's flash, under the ROM code's name
    sim.firmware = version(14, 0x000E, 0x8761);
    assert_eq!(load(&mut sim, &files).result, Ok(Outcome::AlreadyRunning));
    // Another maker's chip gets no vendor command
    sim.firmware = Version { manufacturer: 0x000A, ..sim.rom };
    let run = load(&mut sim, &files);
    assert_eq!((run.result, run.commands.len()), (Ok(Outcome::AlreadyRunning), 1));
}

#[test]
fn an_unknown_identity_is_dropped_once() {
    let (mut sim, files) = ub500();
    // Firmware whose version looks like a chip's name
    sim.running = true;
    sim.firmware = version(10, 0x1234, 0x8799);
    let run = load(&mut sim, &files);
    assert_eq!(run.result, loaded("rtl8761bu_fw.bin", true));
    assert_eq!(run.commands[1].bytes, [0x66, 0xFC, 0]);
    assert_eq!((run.timeouts, run.timers[1]), (1, 200));
    // It stays unknown: nothing is loaded
    let (mut sim, files) = ub500();
    sim.rom = version(12, 0x000E, 0x8822);
    let run = load(&mut sim, &files);
    assert!(matches!(run.result, Err(LoadError::Unsupported(_))));
    assert_eq!(run.commands.iter().map(|c| c.opcode()).collect::<Vec<_>>(), [0x1001, 0xFC66, 0x1001]);
}

#[test]
fn a_chip_with_a_key_takes_signed_firmware_without_config() {
    let c = chip("RTL8852C");
    let signed = core(25, &[(1, &[(1, 2, 0, b"code")]), (3, &[(1, 1, 5, b"sign")])]);
    let unsigned = realtech(25, &[(1, &[1; 8])]);
    let files = folder(&[
        ("rtl8852cu_fw_v2.bin", signed),
        ("rtl8852cu_fw.bin", unsigned.clone()),
        ("rtl8852cu_config.bin", config(&[(1, &[1])])),
    ]);
    let mut sim = SimChip { key_id: 5, ..SimChip::of(c) };
    assert_eq!(load(&mut sim, &files).result, loaded("rtl8852cu_fw_v2.bin", false));
    assert_eq!(sim.received, b"signcode");
    // Neither file has its key: the first is named, nothing was sent
    let mut sim = SimChip { key_id: 6, ..SimChip::of(c) };
    let result = load(&mut sim, &files).result;
    let why = "not signed for this chip's key";
    assert_eq!(result, Err(LoadError::BadFile { file: "rtl8852cu_fw_v2.bin".into(), why }));
    assert!(sim.indexes.is_empty());
    // The newer file lacks this ROM: the older one is taken
    let mut sim = SimChip::of(c);
    let mut files = files;
    files.insert("rtl8852cu_fw_v2.bin".into(), core(25, &[(1, &[(7, 2, 0, b"code")])]));
    assert_eq!(load(&mut sim, &files).result, loaded("rtl8852cu_fw.bin", true));
    // A required config file is not asked for with a key
    let files = folder(&[("rtl8822b_fw.bin", core(8, &[(3, &[(1, 1, 5, b"sign")])]))]);
    let mut sim = SimChip { key_id: 5, ..SimChip::of(chip("RTL8822B")) };
    assert_eq!(load(&mut sim, &files).result, loaded("rtl8822b_fw.bin", false));
}

#[test]
fn the_older_key_register_is_read_only_when_the_first_is_refused() {
    let (mut sim, files) = ub500();
    sim.fault = Fault::NoKeyRegister;
    let run = load(&mut sim, &files);
    assert_eq!(run.result, loaded("rtl8761bu_fw.bin", true));
    let reads: Vec<&[u8]> = run.commands.iter().filter(|c| c.opcode() == 0xFC61).map(|c| c.params()).collect();
    assert_eq!(reads, [[0x10, 0xA4, 0xAD, 0, 0xB0], [0x10, 0xA4, 0x0D, 0, 0xB0]]);
}

#[test]
fn missing_and_wrong_files() {
    let (mut sim, mut files) = ub500();
    files.insert("rtl8761bu_fw.bin".into(), realtech(3, &[(1, &[1; 8])]));
    let why = "another chip's firmware (project ID)";
    let bad = LoadError::BadFile { file: "rtl8761bu_fw.bin".into(), why };
    assert_eq!(load(&mut sim, &files).result, Err(bad));
    let missing = |file: &str| Err(LoadError::MissingFile(file.into()));
    assert_eq!(load(&mut sim, &Folder::new()).result, missing("rtl8761bu_fw.bin"));
    // Without a config file: only where the chip does without
    for c in table::CHIPS {
        let files = folder(&[(c.firmware[0], realtech(c.project, &[(1, &[1; 8])]))]);
        let mut sim = SimChip::of(c);
        let result = load(&mut sim, &files).result;
        if c.config_required {
            assert_eq!(result, missing(c.config[0]));
            assert!(sim.indexes.is_empty());
        } else {
            assert_eq!(result, loaded(c.firmware[0], false));
        }
    }
    let loader = Loader::new(Box::new(|_| None), Files::default());
    assert_eq!(loader.missing_files("rtl8761bu_fw.bin"), ["rtl8761bu_fw.bin"]);
    assert_eq!(loader.missing_files("rtl8822b_fw.bin"), ["rtl8822b_fw.bin", "rtl8822b_config.bin"]);
    assert_eq!(loader.missing_files("rtl8822b_config.bin"), ["rtl8822b_config.bin"]);
    assert_eq!(
        loader.missing_file_hint("rtl8822b_fw.bin"),
        "rtl8822b_fw.bin and rtl8822b_config.bin from linux-firmware (rtl_bt/)"
    );
}

#[test]
fn every_step_that_fails_ends_the_loader() {
    for op in [0x1001, 0xFC6D, 0xFC61, 0xFC20] {
        for (fault, timeouts) in [
            (Fault::Silent(op), 1),
            (Fault::Status(op, 0x0C), 0),
            (Fault::Refuses(op, 0x0C), 0),
            // The download's answer needs no index
            (Fault::Bare(op), 0),
        ] {
            let (mut sim, files) = ub500();
            sim.fault = fault;
            let run = load(&mut sim, &files);
            let expected = match (fault, op) {
                (Fault::Silent(_), 0x1001) => Err(LoadError::Timeout("Read Local Version")),
                (Fault::Silent(_), 0xFC6D) => Err(LoadError::Timeout("read ROM version")),
                (Fault::Silent(_), 0xFC61) => Err(LoadError::Timeout("read key ID")),
                (Fault::Silent(_), _) => Err(LoadError::Timeout("firmware download")),
                (Fault::Bare(_), 0xFC20) => Err(LoadError::Rejected(0)),
                (Fault::Bare(_), _) => Err(LoadError::BadVersion),
                _ => Err(LoadError::Command { opcode: op, status: 0x0C }),
            };
            assert_eq!((run.result, run.timeouts), (expected, timeouts), "{fault:?}");
        }
    }
}

#[test]
fn a_download_that_stops_or_does_not_start_the_firmware() {
    let (mut sim, files) = ub500();
    sim.fault = Fault::StopsAt(2);
    assert_eq!(load(&mut sim, &files).result, Err(LoadError::Timeout("firmware download")));
    assert_eq!(sim.indexes, [0, 1]);
    let (mut sim, files) = ub500();
    sim.fault = Fault::StaysInRom;
    assert_eq!(load(&mut sim, &files).result, Err(LoadError::Rejected(0)));
    let (mut sim, files) = ub500();
    sim.fault = Fault::OddIndex;
    assert_eq!(load(&mut sim, &files).result, loaded("rtl8761bu_fw.bin", true));
}

#[test]
fn the_step_and_how_far_it_is() {
    let (mut sim, files) = ub500();
    let mut loader = Loader::new(Box::new(move |n| files.get(n).cloned()), Files::default());
    assert_eq!((loader.step(), loader.progress()), ("", None));
    let mut seen = Vec::new();
    let mut actions = loader.start();
    while let Some(Action::Command(c)) = actions.first().cloned() {
        seen.push((loader.step(), loader.progress()));
        let answer = sim.answer(opcode(&c), params(&c));
        actions = loader.on_event(&answer);
    }
    assert_eq!(actions, [Action::Done(loaded("rtl8761bu_fw.bin", true))]);
    let download = |n| ("download", Some((n, 3)));
    let version = ("version", None);
    assert_eq!(seen, [version, version, version, download(0), download(1), download(2), ("start", None)]);
}

#[test]
fn files_chosen_elsewhere() {
    let dir = std::env::temp_dir().join(format!("bc-rtk-common-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, data: &[u8]| {
        std::fs::write(dir.join(name), data).unwrap();
        dir.join(name)
    };
    let own = realtech(14, &[(1, &[5; 12])]);
    let (mut sim, files) = ub500();

    // Realtek's driver: before the folder's, with the folder's config file
    let driver = Files { driver: Some(write("rtl8761b_x.dll", &own)), ..Files::default() };
    assert_eq!(load_with(&mut sim, &files, driver.clone()).result, loaded("rtl8761b_x.dll", true));
    assert_eq!(sim.received.len(), 12 + 6);
    // Another chip's there, or none: the folder's
    write("rtl8761b_x.dll", &realtech(20, &[(1, &[5; 12])]));
    let (mut sim, _) = ub500();
    assert_eq!(load_with(&mut sim, &files, driver.clone()).result, loaded("rtl8761bu_fw.bin", true));
    std::fs::remove_file(dir.join("rtl8761b_x.dll")).unwrap();
    let (mut sim, _) = ub500();
    assert_eq!(load_with(&mut sim, &files, driver).result, loaded("rtl8761bu_fw.bin", true));

    // The user's own files, and only they
    let custom = Files { custom: Some((dir.join("custom_fw.bin"), dir.join("custom_config.bin"))), ..Files::default() };
    let missing = Err(LoadError::MissingFile("custom_fw.bin".into()));
    let (mut sim, _) = ub500();
    assert_eq!(load_with(&mut sim, &files, custom.clone()).result, missing);
    write("custom_fw.bin", b"<html>");
    assert_eq!(load_with(&mut sim, &files, custom.clone()).result, missing);
    write("custom_fw.bin", &own);
    write("custom_config.bin", b"");
    assert_eq!(load_with(&mut sim, &files, custom.clone()).result, loaded("custom_fw.bin", false));
    let (mut sim, _) = ub500();
    write("custom_config.bin", &config(&[(1, &[1])]));
    assert_eq!(load_with(&mut sim, &files, custom).result, loaded("custom_fw.bin", true));

    // Other names in the folder, before the chip's own
    let named = Files { names: Some(("my_fw.bin".into(), "my_config.bin".into())), ..Files::default() };
    let (mut sim, mut files) = ub500();
    files.insert("my_fw.bin".into(), own);
    assert_eq!(load_with(&mut sim, &files, named.clone()).result, loaded("my_fw.bin", true));
    let (mut sim, _) = ub500();
    let missing = Err(LoadError::MissingFile("my_fw.bin".into()));
    assert_eq!(load_with(&mut sim, &Folder::new(), named).result, missing);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The firmware folder and the system's are searched as for every loader
#[test]
fn the_folder_and_its_subfolder() {
    let dir = std::env::temp_dir().join(format!("bc-rtk-common-dir-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("rtl_bt")).unwrap();
    let pick = |name| firmware_pick::pick(&dir, None, None, None, &SOURCE, name);
    std::fs::write(dir.join("rtl8761bu_fw.bin"), b"<html>").unwrap();
    std::fs::write(dir.join("rtl_bt/rtl8761bu_fw.bin"), realtech(14, &[(1, &[1; 8])])).unwrap();
    std::fs::write(dir.join("rtl_bt/rtl8761bu_config.bin"), config(&[])).unwrap();
    let firmware = pick("rtl8761bu_fw.bin");
    assert_eq!((firmware.data.is_some(), firmware.rejected.len()), (true, 1));
    assert!(pick("rtl8761bu_config.bin").data.is_some());
    // The one under the other's name
    std::fs::copy(dir.join("rtl_bt/rtl8761bu_config.bin"), dir.join("rtl8761bu_fw.bin")).unwrap();
    assert_eq!(pick("rtl8761bu_fw.bin").rejected[0].why, "not Realtek firmware");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The check before the start finds each file the loader takes for a chip
/// that Realtek's Windows driver has too, and none it does not take
#[test]
fn the_check_before_the_start_finds_what_the_loader_takes() {
    let root = std::env::temp_dir().join(format!("bc-rtk-common-pre-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let ids = [("RTL8922A", 0xB892), ("RTL8852BT", 0xB86A)];
    for (name, pid) in ids {
        let chip = table::named(name).unwrap();
        let realtek = crate::chips::ChipVendor::Realtek;
        // On Windows, its driver's file counts
        assert_eq!(firmware_pick::realtek_without_driver(name), (!cfg!(windows)).then_some(chip));
        assert_eq!(firmware_pick::family(realtek, 0x0BDA, pid, &[]).is_some(), cfg!(windows));
        for (i, file) in chip.firmware.iter().enumerate() {
            for sub in ["", "rtl_bt", "realtek"] {
                // A folder each: what was found is kept for a while
                let dir = root.join(format!("{name}-{i}-{sub}"));
                std::fs::create_dir_all(dir.join(sub)).unwrap();
                std::fs::write(dir.join(sub).join(file), core(chip.project, &[(1, &[(1, 1, 0, &[1; 8])])])).unwrap();
                let taken = firmware_pick::pick(&dir, None, None, None, &SOURCE, file).data.is_some();
                assert_eq!(taken, sub != "realtek", "{sub}/{file}");
                let found = preflight(Some(chip), &Files::default(), &dir, None);
                assert_eq!((found.available, found.folder), (taken, taken), "{sub}/{file}");
                // As the adapter's screen asks
                if !cfg!(windows) {
                    let asked = firmware_pick::preflight(realtek, 0x0BDA, pid, &dir, &[]).unwrap();
                    assert_eq!(asked.available, taken, "{sub}/{file}");
                }
            }
            // Another chip's file under this name
            let dir = root.join(format!("{name}-{i}-other"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(file), core(1, &[(1, &[(1, 1, 0, &[1; 8])])])).unwrap();
            let found = preflight(Some(chip), &Files::default(), &dir, None);
            assert!(!found.available && found.rejected[0].why.contains("project ID"), "{}", found.summary());
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Real firmware files on this PC: `BLUECASTER_RTK_FILES` lists them, `;`
/// between, each as project:path
#[test]
#[ignore = "reads files of this PC"]
fn real_files() {
    for entry in std::env::var("BLUECASTER_RTK_FILES").unwrap().split(';') {
        let (project, path) = entry.split_once(':').unwrap();
        let (project, data) = (project.parse().unwrap(), std::fs::read(path).unwrap());
        println!("{} {:?}", file_name(Path::new(path)), check_file(&file_name(Path::new(path)), &data));
        for rom in 0..8 {
            if let Ok(image) = image::image(&data, project, rom, 0) {
                let last = image_commands(&image).last().map(|(i, _)| i);
                println!("  ROM version {rom}: {} bytes, last index {last:02X?}", image.len());
            }
        }
    }
}
