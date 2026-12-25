//! Realtek firmware and config files: from a file's bytes to the image one
//! chip takes
//!
//! A firmware file holds the patches of several ROM versions of one chip, in
//! one of two containers. Numbers are little-endian.
//!
//! "Realtech":
//! - "Realtech", the firmware version (4 bytes), the patch count N (u16)
//! - three lists of N: the ROM version + 1 (u16 each), the length (u16
//!   each), the file offset (u32 each)
//! - the image is one patch, its last 4 bytes replaced by the firmware
//!   version
//!
//! "RTBTCore": see [`realtek_btnic::core_parts`]. The image is the payloads
//! of the chip's parts, joined by priority.
//!
//! Both end with records read backwards from the last 4 bytes
//! (51 04 FD 77): opcode, length, then the data below. Opcode 0 is the
//! project ID (which chip the file is for), 0xFF the end.
//!
//! A config file is 0x8723AB55, the length of its entries (u16), then the
//! entries: offset (u16), length (u8), data. It follows the image as it is.

use crate::realtek_btnic::{self, Part};

const REALTECH: &[u8; 8] = b"Realtech";
const CORE: &[u8; 8] = b"RTBTCore";
const TAIL: [u8; 4] = [0x51, 0x04, 0xFD, 0x77];

const RECORD_PROJECT: u8 = 0x00;
const RECORD_END: u8 = 0xFF;

const VERSION_AT: usize = 8;
const VERSION_LEN: usize = 4;
const COUNT_AT: usize = 12;
const LISTS_AT: usize = 14;

/// The section of an RTBTCore file with the signed headers
const SECTION_SIGNED: u32 = 3;

const CONFIG_MAGIC: [u8; 4] = [0x55, 0xAB, 0x23, 0x87];
const CONFIG_HEADER: usize = 6;

const CUT_SHORT: &str = "cut short";
const NO_PATCH: &str = "no patch for this chip's ROM version";

fn u16_at(data: &[u8], at: usize) -> Result<u16, &'static str> {
    match data.get(at..).unwrap_or_default() {
        [a, b, ..] => Ok(u16::from_le_bytes([*a, *b])),
        _ => Err(CUT_SHORT),
    }
}

fn u32_at(data: &[u8], at: usize) -> Result<u32, &'static str> {
    match data.get(at..).unwrap_or_default() {
        [a, b, c, d, ..] => Ok(u32::from_le_bytes([*a, *b, *c, *d])),
        _ => Err(CUT_SHORT),
    }
}

/// The project ID in the records at the end of a firmware file
pub fn project_id(file: &[u8]) -> Result<u8, &'static str> {
    let mut rest = file.strip_suffix(&TAIL).ok_or("its end is missing")?;
    loop {
        let [below @ .., len, opcode] = rest else { return Err("no project ID") };
        let len = usize::from(*len);
        match *opcode {
            RECORD_END => return Err("no project ID"),
            _ if len == 0 => return Err("a broken record at its end"),
            RECORD_PROJECT if len == 1 => return below.last().copied().ok_or("no project ID"),
            _ => rest = below.len().checked_sub(len).map(|n| &below[..n]).ok_or("a broken record at its end")?,
        }
    }
}

/// Whether a firmware file is for the chip of this project
pub fn check_project(file: &[u8], project: u8) -> Result<(), &'static str> {
    if project_id(file)? == project { Ok(()) } else { Err("another chip's firmware (project ID)") }
}

/// A patch of a "Realtech" file
#[derive(Debug, PartialEq, Eq)]
struct Patch<'a> {
    /// The ROM version + 1
    eco: u16,
    data: &'a [u8],
}

fn patches(file: &[u8]) -> Result<Vec<Patch<'_>>, &'static str> {
    let count = usize::from(u16_at(file, COUNT_AT)?);
    let (lengths, offsets) = (LISTS_AT + 2 * count, LISTS_AT + 4 * count);
    let mut found = Vec::new();
    for i in 0..count {
        let eco = u16_at(file, LISTS_AT + 2 * i)?;
        let len = usize::from(u16_at(file, lengths + 2 * i)?);
        let offset = usize::try_from(u32_at(file, offsets + 4 * i)?).map_err(|_| CUT_SHORT)?;
        if len < VERSION_LEN || offset == 0 {
            return Err("a broken patch entry");
        }
        let end = offset.checked_add(len).ok_or(CUT_SHORT)?;
        found.push(Patch { eco, data: file.get(offset..end).ok_or(CUT_SHORT)? });
    }
    if found.is_empty() { Err("no patch in it") } else { Ok(found) }
}

/// The parts for this chip in the order they are sent: ascending priority,
/// and of equal ones the later in the file first
fn select(parts: &[Part], rom_version: u8, key_id: u8) -> Result<Vec<&Part>, &'static str> {
    let eco = rom_version.checked_add(1).ok_or(NO_PATCH)?;
    let signed = |p: &Part| p.section == SECTION_SIGNED;
    let mut chosen: Vec<&Part> =
        parts.iter().rev().filter(|p| p.eco == eco && (!signed(p) || (key_id != 0 && p.key_id == key_id))).collect();
    if chosen.is_empty() {
        return Err(NO_PATCH);
    }
    if key_id != 0 && !chosen.iter().any(|p| signed(p)) {
        return Err("not signed for this chip's key");
    }
    chosen.sort_by_key(|p| p.priority);
    Ok(chosen)
}

/// The image in a firmware file for the chip of this project, ROM version
/// and key ID (0: a chip that takes unsigned images)
pub fn image(file: &[u8], project: u8, rom_version: u8, key_id: u8) -> Result<Vec<u8>, &'static str> {
    check_project(file, project)?;
    let image = if file.starts_with(REALTECH) {
        if key_id != 0 {
            return Err("not signed, and this chip takes signed firmware only");
        }
        let eco = u16::from(rom_version) + 1;
        let patch = patches(file)?.into_iter().find(|p| p.eco == eco).ok_or(NO_PATCH)?;
        let version = file.get(VERSION_AT..VERSION_AT + VERSION_LEN).ok_or(CUT_SHORT)?;
        let code = patch.data.len().checked_sub(VERSION_LEN).ok_or(CUT_SHORT)?;
        [&patch.data[..code], version].concat()
    } else if file.starts_with(CORE) {
        let parts = realtek_btnic::core_parts(file)?;
        let mut image = Vec::new();
        for p in select(&parts, rom_version, key_id)? {
            image.extend_from_slice(file.get(p.payload.clone()).ok_or(CUT_SHORT)?);
        }
        image
    } else {
        return Err("not Realtek firmware");
    };
    if image.is_empty() { Err("an empty patch") } else { Ok(image) }
}

/// A firmware file of either container, whatever its chip
pub fn check_firmware(file: &[u8]) -> Result<(), &'static str> {
    if file.starts_with(REALTECH) {
        patches(file)?;
    } else if file.starts_with(CORE) {
        realtek_btnic::core_parts(file)?;
    } else {
        return Err("not Realtek firmware");
    }
    project_id(file).map(|_| ())
}

/// A config file. One without entries is valid.
pub fn check_config(file: &[u8]) -> Result<(), &'static str> {
    if !file.starts_with(&CONFIG_MAGIC) {
        return Err("not a Realtek config file");
    }
    let len = usize::from(u16_at(file, CONFIG_MAGIC.len())?);
    let mut entries = &file[CONFIG_HEADER..];
    if entries.len() != len {
        return Err("a config file of the wrong length");
    }
    while let [_, _, len, rest @ ..] = entries {
        entries = rest.get(usize::from(*len)..).ok_or("a broken config entry")?;
    }
    if entries.is_empty() { Ok(()) } else { Err("a broken config entry") }
}

/// Test files
#[cfg(test)]
pub(crate) mod build {
    use super::*;

    pub fn tail(file: &mut Vec<u8>, project: u8) {
        file.extend([RECORD_END, project, 1, RECORD_PROJECT]);
        file.extend(TAIL);
    }

    pub const VERSION: [u8; 4] = [0x22, 0xD9, 0xC6, 0xDF];

    /// A "Realtech" file with these patches (ROM version, code)
    pub fn realtech(project: u8, patches: &[(u8, &[u8])]) -> Vec<u8> {
        let mut f = [&REALTECH[..], &VERSION, &(patches.len() as u16).to_le_bytes()].concat();
        patches.iter().for_each(|p| f.extend((u16::from(p.0) + 1).to_le_bytes()));
        patches.iter().for_each(|p| f.extend((p.1.len() as u16).to_le_bytes()));
        let mut at = LISTS_AT + 8 * patches.len();
        for p in patches {
            f.extend((at as u32).to_le_bytes());
            at += p.1.len();
        }
        patches.iter().for_each(|p| f.extend(p.1));
        tail(&mut f, project);
        f
    }

    /// A part: ROM version, priority, key ID, payload
    pub type PartOf<'a> = (u8, u8, u8, &'a [u8]);

    /// An "RTBTCore" file with these sections (type, parts)
    pub fn core(project: u8, sections: &[(u32, &[PartOf])]) -> Vec<u8> {
        let mut f = [&CORE[..], &[7; 8], &(sections.len() as u32).to_le_bytes()].concat();
        for (kind, parts) in sections {
            let mut body = (parts.len() as u16).to_le_bytes().to_vec();
            body.extend([0, 0]);
            for (rom, priority, key, payload) in *parts {
                body.extend([rom + 1, *priority, *key, 0]);
                body.extend((payload.len() as u32).to_le_bytes());
                body.extend(*payload);
            }
            f.extend(kind.to_le_bytes());
            f.extend((body.len() as u32).to_le_bytes());
            f.extend(body);
        }
        tail(&mut f, project);
        f
    }

    pub fn config(entries: &[(u16, &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        for (offset, data) in entries {
            body.extend(offset.to_le_bytes());
            body.push(data.len() as u8);
            body.extend(*data);
        }
        [&CONFIG_MAGIC[..], &(body.len() as u16).to_le_bytes(), &body].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::build::*;
    use super::*;

    #[test]
    fn the_older_container_gives_the_roms_patch_with_the_version_at_its_end() {
        let f = realtech(14, &[(0, &[1; 20]), (1, &[2; 12]), (4, &[3; 4])]);
        assert_eq!(check_firmware(&f), Ok(()));
        assert_eq!(image(&f, 14, 0, 0).unwrap(), [&[1; 16][..], &VERSION].concat());
        assert_eq!(image(&f, 14, 1, 0).unwrap(), [&[2; 8][..], &VERSION].concat());
        // A patch of nothing but the version
        assert_eq!(image(&f, 14, 4, 0).unwrap(), VERSION);
        assert_eq!(image(&f, 14, 2, 0), Err(NO_PATCH));
        assert_eq!(image(&f, 14, 255, 0), Err(NO_PATCH));
        assert_eq!(image(&f, 3, 1, 0), Err("another chip's firmware (project ID)"));
        assert_eq!(image(&f, 14, 1, 2), Err("not signed, and this chip takes signed firmware only"));
    }

    #[test]
    fn a_broken_patch_entry_is_refused() {
        let good = realtech(14, &[(0, &[1; 20]), (1, &[2; 12])]);
        let with = |at: usize, bytes: &[u8]| {
            let mut f = good.clone();
            f[at..at + bytes.len()].copy_from_slice(bytes);
            (check_firmware(&f), image(&f, 14, 0, 0))
        };
        let refused = |why| (Err(why), Err(why));
        assert_eq!(with(COUNT_AT, &[0, 0]), refused("no patch in it"));
        assert_eq!(with(COUNT_AT, &[0xFF, 0xFF]), refused(CUT_SHORT));
        // The first patch's length and offset
        assert_eq!(with(LISTS_AT + 4, &[3, 0]), refused("a broken patch entry"));
        assert_eq!(with(LISTS_AT + 4, &[0xFF, 0xFF]), refused(CUT_SHORT));
        assert_eq!(with(LISTS_AT + 8, &[0; 4]), refused("a broken patch entry"));
        assert_eq!(with(LISTS_AT + 8, &[0xFF; 4]), refused(CUT_SHORT));
    }

    #[test]
    fn the_newer_container_joins_the_parts_by_priority() {
        let f = core(
            25,
            &[
                (1, &[(0, 5, 0, b"wrong rom"), (1, 3, 0, b"code3"), (1, 1, 0, b"code1")]),
                (2, &[(1, 2, 0, b"plain2")]),
                (3, &[(1, 0, 7, b"signed7"), (1, 0, 8, b"signed8")]),
                (4, &[(1, 0, 0, b"never sent")]),
                (9, &[]),
            ],
        );
        assert_eq!(check_firmware(&f), Ok(()));
        // No version is written into it
        assert_eq!(image(&f, 25, 1, 0).unwrap(), b"code1plain2code3");
        assert_eq!(image(&f, 25, 1, 7).unwrap(), b"signed7code1plain2code3");
        assert_eq!(image(&f, 25, 1, 8).unwrap(), b"signed8code1plain2code3");
        assert_eq!(image(&f, 25, 1, 9), Err("not signed for this chip's key"));
        assert_eq!(image(&f, 25, 0, 7), Err("not signed for this chip's key"));
        assert_eq!(image(&f, 25, 3, 0), Err(NO_PATCH));
        assert_eq!(image(&f, 25, 255, 0), Err(NO_PATCH));
        assert_eq!(image(&f, 20, 1, 0), Err("another chip's firmware (project ID)"));
    }

    #[test]
    fn of_equal_priorities_the_later_part_goes_first() {
        let f = core(25, &[(1, &[(0, 1, 0, b"a"), (0, 1, 0, b"b"), (0, 0, 0, b"c")]), (2, &[(0, 1, 0, b"d")])]);
        assert_eq!(image(&f, 25, 0, 0).unwrap(), b"cdba");
        let empty = core(25, &[(1, &[(0, 1, 0, b"")])]);
        assert_eq!(image(&empty, 25, 0, 0), Err("an empty patch"));
    }

    #[test]
    fn the_project_id_is_found_behind_other_records() {
        let records = |r: &[u8]| project_id(&[r, &TAIL].concat());
        assert_eq!(records(&[14, 1, 0]), Ok(14));
        // Read first: a record of 2 bytes, one of the project's opcode that
        // is not one byte long
        assert_eq!(records(&[14, 1, 0, 9, 9, 2, 5]), Ok(14));
        assert_eq!(records(&[14, 1, 0, 9, 9, 2, 0]), Ok(14));
        assert_eq!(records(&[14, 1, 0, 0, 0xFF]), Err("no project ID"));
        assert_eq!(records(&[14, 1, 0, 0, 5]), Err("a broken record at its end"));
        assert_eq!(records(&[14, 1, 0, 9, 200, 5]), Err("a broken record at its end"));
        assert_eq!(records(&[1, 0]), Err("no project ID"));
        assert_eq!(records(&[]), Err("no project ID"));
        assert_eq!(project_id(b"Realtech"), Err("its end is missing"));
    }

    /// Cut anywhere, or with any byte changed: an answer, never a panic
    #[test]
    fn broken_files_of_any_kind_are_answered() {
        let files = [
            realtech(14, &[(0, &[1; 20]), (1, &[2; 12])]),
            core(14, &[(1, &[(0, 1, 0, b"code"), (1, 1, 0, b"more")]), (3, &[(0, 0, 1, b"signed")])]),
            config(&[(0x3C, &[1, 2, 3]), (0xF7, &[4])]),
        ];
        let all = |f: &[u8]| {
            let _ = (check_firmware(f), check_config(f));
            for rom in [0, 1, 254, 255] {
                let _ = (image(f, 14, rom, 0), image(f, 14, rom, 1));
            }
        };
        for file in &files {
            for n in 0..file.len() {
                assert!(check_firmware(&file[..n]).is_err() && check_config(&file[..n]).is_err(), "{n}");
                all(&file[..n]);
                // Its end is there, the middle is not
                all(&[&file[..n], &TAIL].concat());
                all(&[&file[..n], &[14, 1, 0], &TAIL].concat());
                for value in [0, 1, 0x7F, 0x80, 0xFF] {
                    let mut f = file.clone();
                    f[n] = value;
                    all(&f);
                }
            }
        }
        assert_eq!(check_firmware(b"<html>"), Err("not Realtek firmware"));
        assert_eq!(image(&[&b"Whatever"[..], &[14, 1, 0], &TAIL].concat(), 14, 0, 0), Err("not Realtek firmware"));
    }

    #[test]
    fn config_files() {
        assert_eq!(check_config(&config(&[])), Ok(()));
        assert_eq!(check_config(&config(&[(0x3C, &[1, 2, 3]), (0xF7, &[])])), Ok(()));
        let mut long = config(&[(0x3C, &[1])]);
        long.push(0);
        assert_eq!(check_config(&long), Err("a config file of the wrong length"));
        let body = |b: &[u8]| check_config(&[&CONFIG_MAGIC[..], &(b.len() as u16).to_le_bytes(), b].concat());
        assert_eq!(body(&[0x3C, 0, 2, 1]), Err("a broken config entry"));
        assert_eq!(body(&[0x3C, 0]), Err("a broken config entry"));
        assert_eq!(check_config(b""), Err("not a Realtek config file"));
        assert_eq!(check_config(&CONFIG_MAGIC), Err(CUT_SHORT));
    }
}
