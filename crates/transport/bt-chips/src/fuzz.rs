//! Any firmware file and any answers of a chip: a file is taken or refused,
//! and a bring-up ends, without a panic

use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::{Index, select};

use crate::bringup::sim::{self, SimController, command_complete, command_status, opcode};
use crate::bringup::{ChipLoader, ControlData, ControlRequest, FileReader};
use crate::firmware_pick::plain_check;
use crate::realtek_common::image::{self, build};
use crate::{
    atheros, broadcom, broadcom_hcd, intel, mediatek, mtk_command, probe, qualcomm, realtek_btnic, realtek_common,
    script,
};

/// One file each vendor's loader takes, or nearly
fn whole_files() -> Vec<Vec<u8>> {
    let mut sfi: Vec<u8> = (0..964).map(|i| (i % 251) as u8).collect();
    sfi[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    sfi[644] = 0x06;
    sfi[652..656].copy_from_slice(&0x0002_0000u32.to_le_bytes());
    sfi.extend([0x0E, 0xFC, 7, 0, 8, 4, 0, 0x0A, 0x22, 0x15, 0x02, 0xFC, 3, 0, 0, 0]);
    let bseq = [&[0x01, 0x8B, 0xFC, 0x02, 0x03, 0x28][..], &[0x02, 0x0E, 0x04, 0x01, 0x8B, 0xFC, 0x00]].concat();
    let mut container = b"MTK-\x01\x00\0\0\0\0\0\0\0\0\0\0".to_vec();
    container.extend([0u8; 0x4C]);
    container[0x10..0x2E].copy_from_slice(b"BT_RAM_CODE_MT6639_2_1_hdr.bin");
    container[0x50..0x58].copy_from_slice(&[0x5C, 0, 0, 0, 3, 0, 0, 0]);
    container.extend([1, 2, 3]);
    vec![
        sfi,
        bseq,
        // Settings of Intel's: length, ID, value
        vec![0x03, 0x01, 0x00, 0xAA, 0x04, 0x02, 0x00, 0xBB, 0xCC],
        container,
        mediatek::tests::file_with_maps(&[(0x200, 0x40, 0x40, 2), (0x240, 0x100, 0x100, 0x80), (0x340, 0x3A, 0, 0)]),
        mediatek::mt7663::tests::patch(600),
        atheros::tests::patch(0x3101_0000, 0x41, 300),
        atheros::tests::syscfg(40),
        qualcomm::tests::rampatch(0x0000_0302, 9, 200),
        qualcomm::tests::rampatch(0x0013_0201, 9, 200),
        qualcomm::tests::nvm(80),
        broadcom::tests::sample_hex(),
        realtek_btnic::tests::sample_file(),
        realtek_btnic::tests::rtl8922a_file(),
        build::realtech(14, &[(0, &[1; 20]), (1, &[2; 12])]),
        build::core(14, &[(1, &[(0, 1, 0, &[1; 20]), (1, 0, 0, &[2; 9])]), (2, &[(0, 0, 0, &[3; 4])])]),
        build::config(&[(0x3C, &[1, 2, 3, 4, 5, 6]), (0x0C, &[9; 4])]),
    ]
}

/// A number as sizes, counts and offsets are damaged
fn number() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        any::<u8>().prop_map(|v| vec![v]),
        any::<u16>().prop_map(|v| v.to_le_bytes().to_vec()),
        select(vec![0u32, 1, 0xFFFF_FFFF, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFF0])
            .prop_map(|v| v.to_le_bytes().to_vec()),
    ]
}

/// A file, most changes at its start and its end, where the headers are
fn file() -> impl Strategy<Value = Vec<u8>> {
    let place = (0u8..3, any::<Index>());
    let changed = (select(whole_files()), vec((place, number()), 0..4), any::<Option<Index>>()).prop_map(
        |(mut f, changes, cut)| {
            for ((part, at), bytes) in changes {
                let near = f.len().min(80);
                let at = match part {
                    0 => at.index(near),
                    1 => f.len() - 1 - at.index(near),
                    _ => at.index(f.len()),
                };
                for (to, from) in f[at..].iter_mut().zip(bytes) {
                    *to = from;
                }
            }
            if let Some(cut) = cut {
                f.truncate(cut.index(f.len() + 1));
            }
            f
        },
    );
    prop_oneof![8 => changed, 1 => vec(any::<u8>(), 0..300)]
}

/// Names each vendor's check goes by
const NAMES: [&str; 14] = [
    "ibt-0040-0041.sfi",
    "ibt-0040-0041.ddc",
    "ibt-hw-37.7.bseq",
    "BT_RAM_CODE_MT7925_1_1_hdr.bin",
    "BT_RAM_CODE_MT6639_2_1_hdr.bin",
    "mt7663_patch_e2_hdr.bin",
    "AthrBT_0x31010000.dfu",
    "ramps_0x31010000_40.dfu",
    "rampatch_usb_00000302.bin",
    "nvm_usb_00130201.bin",
    "BCM20702A1_001.002.014.1443.1467.hex",
    "rtl8852bt_mp_chip_new.dat",
    "rtl8761bu_fw.bin",
    "rtl8761bu_config.bin",
];

/// A chip that answers a request in some way: with these bytes, repeated as
/// long as asked for, or not at all
struct Anything {
    answers: Vec<(u8, Vec<u8>)>,
    next: usize,
}

impl Anything {
    fn take(&mut self) -> (u8, Vec<u8>) {
        self.next += 1;
        self.answers[self.next % self.answers.len()].clone()
    }
}

impl SimController for Anything {
    fn command(&mut self, command: &[u8]) -> Vec<Vec<u8>> {
        let (how, bytes) = self.take();
        let op = if command.len() < 2 { 0 } else { opcode(command) };
        let ret = &bytes[..bytes.len().min(200)];
        match how {
            0 => vec![],
            1 => vec![command_status(op, bytes.first().copied().unwrap_or(0))],
            2 => vec![command_complete(op, bytes.first().copied().unwrap_or(1), &[])],
            3 => vec![bytes],
            4 => vec![sim::vendor_event(ret), command_complete(op, 0, ret)],
            5 => vec![command_complete(op, 0, ret), sim::vendor_event(ret)],
            6 => vec![command_complete(op, 0, ret), sim::event(0xE4, ret)],
            _ => vec![command_complete(op, 0, ret)],
        }
    }

    fn control(&mut self, request: &ControlRequest) -> Result<Vec<u8>, String> {
        let (how, bytes) = self.take();
        match &request.data {
            _ if how == 0 => Err("stall".into()),
            ControlData::Out(_) => Ok(vec![]),
            ControlData::In(n) => {
                let mut b: Vec<u8> = bytes.iter().copied().cycle().take(usize::from(*n)).collect();
                if how == 1 {
                    b.truncate(b.len() / 2);
                }
                Ok(b)
            }
        }
    }
}

/// A chip that works, but for some answers: changed, cut, twice or not
/// there
struct Damaged {
    chip: Box<dyn SimController>,
    /// By number of the answer: how, where and with what
    damage: Vec<(usize, u8, Index, u8)>,
    next: usize,
}

impl Damaged {
    fn hurt(&mut self, answers: &mut Vec<Vec<u8>>) {
        self.next += 1;
        for (_, how, at, value) in self.damage.iter().filter(|d| d.0 == self.next) {
            let Some(answer) = answers.first_mut().filter(|a| !a.is_empty()) else { return };
            let at = at.index(answer.len());
            match how {
                0 => answer.truncate(at),
                1 => answers.clear(),
                2 => answers.push(answers[0].clone()),
                _ => answer[at] = *value,
            }
        }
    }
}

impl SimController for Damaged {
    fn command(&mut self, command: &[u8]) -> Vec<Vec<u8>> {
        let mut answers = self.chip.command(command);
        self.hurt(&mut answers);
        answers
    }

    fn bulk_command(&mut self, command: &[u8]) -> Vec<Vec<u8>> {
        let mut answers = self.chip.bulk_command(command);
        self.hurt(&mut answers);
        answers
    }

    fn control(&mut self, request: &ControlRequest) -> Result<Vec<u8>, String> {
        let mut answers = vec![self.chip.control(request)?];
        self.hurt(&mut answers);
        answers.into_iter().next().ok_or("stall".into())
    }
}

fn working() -> [(Box<dyn SimController>, Box<dyn ChipLoader>); 7] {
    [
        mediatek::tests::working(),
        mediatek::mt7663::tests::working(),
        qualcomm::tests::working(),
        atheros::tests::working(),
        broadcom::tests::working(),
        realtek_btnic::tests::working(),
        realtek_common::tests::working(),
    ]
}

/// Without damage they all load: the damage below is met on the way there
#[test]
fn the_chips_work() {
    for (n, (mut chip, mut loader)) in working().into_iter().enumerate() {
        let r = sim::run(&mut *loader, &mut *chip);
        assert!(matches!(r.result, Ok(crate::bringup::Outcome::Loaded { .. })), "{n}: {:?}", r.result);
    }
}

fn answers() -> impl Strategy<Value = Vec<(u8, Vec<u8>)>> {
    // What a chip may say: versions of several makers, WMT events
    let known = select(vec![
        vec![0x37, 0x0B, 0, 6, 0, 0, 0, 0, 0],
        vec![0x37, 7, 1, 1, 0, 2, 3, 13, 0],
        vec![0x37, 0x12, 0x10, 6, 0, 0, 0, 0, 0],
        vec![0x0A, 0x0B, 0x00, 0x0A, 0x5D, 0x00, 0x61, 0x87],
        vec![0x0A, 0x0E, 0x10, 0x0A, 0x0F, 0x00, 0x0E, 0x61],
        vec![0x25, 0x79, 0, 0],
        vec![0x39, 0x66, 0, 0],
        vec![0x63, 0x76, 0, 0],
        vec![2, 1, 1, 0, 0],
        vec![2, 6, 1, 0, 0],
        vec![0, 0, 1, 0x31, 0x0A, 0, 0, 0, 0x40, 0, 0, 0, 1, 0, 0, 0],
        vec![2, 3, 0, 0, 1, 0, 0, 0],
        vec![0x10, 4, 0, 4, 0, 0, 0x11, 4, 0, 4, 0, 0, 0x12, 4, 0, 0x37, 0x17, 0, 0x1C, 1, 1],
        vec![0],
        vec![1],
    ]);
    let bytes = prop_oneof![3 => known, 1 => vec(any::<u8>(), 0..40), 1 => vec(0u8..4, 0..24)];
    vec((0u8..20, bytes), 1..12)
}

fn loaders(file: &[u8]) -> Vec<Box<dyn ChipLoader>> {
    let read = || -> FileReader {
        let file = file.to_vec();
        Box::new(move |_| Some(file.clone()))
    };
    vec![
        Box::new(intel::Loader::new(read())),
        Box::new(mediatek::Loader::new(read())),
        Box::new(qualcomm::Loader::new(read())),
        Box::new(atheros::Loader::new(read())),
        Box::new(broadcom::Loader::new(read())),
        Box::new(realtek_btnic::Loader::new(read(), "RTL8922D", "rtl8922d_mp_chip_new.dat")),
        Box::new(realtek_common::Loader::new(read(), realtek_common::Files::default())),
        Box::new(probe::Probe::new()),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn any_firmware_file(f in file(), (project, rom, key) in any::<(u8, u8, u8)>(), variant in 0u8..0x24) {
        let _ = plain_check(&f);
        for name in NAMES {
            let _ = (intel::check_file(name, &f), mediatek::check_file(name, &f), qualcomm::check_file(name, &f));
            let _ = (atheros::check_named(name, &f), broadcom::check_file(name, &f));
            let _ = (realtek_btnic::check_file(name, &f), realtek_common::check_file(name, &f));
            mediatek::driver_container_file(&f, name);
        }
        for sbe_type in 0..3 {
            if let Ok(image) = intel::parse_sfi(&f, variant, sbe_type) {
                prop_assert!(image.commands.iter().map(Vec::len).sum::<usize>() < 4 * f.len());
            }
        }
        let _ = (intel::parse_ddc(&f), intel::parse_bseq(&f), broadcom::parse_hex(&f), broadcom_hcd::parse(&f));
        for (_, data) in mediatek::driver_container_entries(&f) {
            prop_assert!(data.len() <= f.len());
        }
        for chip in [0x7925, 0x7922, 0x7961, 0x6639] {
            let _ = mediatek::parse_firmware(&f, chip);
        }
        let _ = realtek_btnic::sections(&f);
        for part in realtek_btnic::core_parts(&f).unwrap_or_default() {
            prop_assert!(f.get(part.payload).is_some());
        }
        let _ = (image::project_id(&f), image::check_firmware(&f), image::check_config(&f));
        for (project, rom, key) in [(project, rom, key), (14, 0, 0), (14, 1, 0), (44, 1, 1)] {
            if let Ok(i) = image::image(&f, project, rom, key) {
                prop_assert!(i.len() <= f.len());
            }
        }
    }

    /// Whatever a chip answers and whatever the file is, a bring-up ends
    /// ([`sim::run`] fails one that does not)
    #[test]
    fn any_chip_with_any_file(f in file(), answers in answers()) {
        for mut loader in loaders(&f) {
            sim::run(&mut *loader, &mut Anything { answers: answers.clone(), next: 0 });
            loader.take_report();
        }
    }

    #[test]
    fn any_damage_on_the_way(damage in vec((1usize..24, 0u8..8, any::<Index>(), any::<u8>()), 1..5)) {
        for (chip, mut loader) in working() {
            sim::run(&mut *loader, &mut Damaged { chip, damage: damage.clone(), next: 0 });
            loader.take_report();
        }
    }

    #[test]
    fn any_text(text in prop_oneof![
        "(hci|usb|bulk|wait|expect|upload|bootloader|on|off|timeout=|ack=|x\\.bin|in|out|vendor|[0-9a-f]{0,8}|é|#| |\n){0,30}",
        "[ -~é\n]{0,60}",
    ], answers in answers()) {
        let _ = (mtk_command::parse(&text), mtk_command::parse_register(&text));
        if let Ok(s) = script::parse(&text) {
            let mut loader = script::ScriptLoader::new(s, Box::new(|_| Some(vec![1, 0xFC, 1, 0, 2])));
            sim::run(&mut loader, &mut Anything { answers, next: 0 });
        }
    }
}
