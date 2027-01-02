//! Compressed firmware files. Linux distributions may ship /lib/firmware with
//! each file compressed on its own ("rtl8761bu_fw.bin.zst"): Zstandard or XZ,
//! the two that the kernel reads as well.
//!
//! The decoders are dependencies on Linux only, the one system with such a
//! folder ([`crate::firmware_pick::system_folder`]).

/// The extensions of the compressed files that are read
#[cfg(target_os = "linux")]
pub const EXTENSIONS: &[&str] = &["zst", "xz"];
#[cfg(not(target_os = "linux"))]
pub const EXTENSIONS: &[&str] = &[];

/// The most a file may hold, compressed or not. The largest Bluetooth
/// firmware in linux-firmware has 1.1 MB (Intel's ibt-00a0-01a1-pci.sfi).
pub const MAX_SIZE: usize = 4 << 20;

/// The most a file may ask to look back: what `xz -9` and `zstd -19` stay
/// within. Address space only, as [`MAX_SIZE`] ends the output before that.
#[cfg(target_os = "linux")]
const MAX_WINDOW: u32 = 64 << 20;

const TOO_LARGE: &str = "too large for a firmware file";
const DAMAGED: &str = "a damaged compressed file";

/// The content of a file with one of the [`EXTENSIONS`], or what is wrong
/// with it
pub fn decompress(extension: &str, data: &[u8]) -> Result<Vec<u8>, &'static str> {
    if data.len() > MAX_SIZE {
        return Err(TOO_LARGE);
    }
    match extension {
        #[cfg(target_os = "linux")]
        "zst" => zstd(data),
        #[cfg(target_os = "linux")]
        "xz" => xz(data),
        _ => Err(DAMAGED),
    }
}

/// Adds what `from` holds to `out`, which never grows past [`MAX_SIZE`]
#[cfg(target_os = "linux")]
fn read_limited(from: &mut impl std::io::Read, out: &mut Vec<u8>) -> Result<(), &'static str> {
    use std::io::Read;

    // One byte more tells a file that goes on from one that ends there
    let room = (MAX_SIZE - out.len()) as u64 + 1;
    from.by_ref().take(room).read_to_end(out).map_err(|_| DAMAGED)?;
    if out.len() > MAX_SIZE { Err(TOO_LARGE) } else { Ok(()) }
}

#[cfg(target_os = "linux")]
fn zstd(mut data: &[u8]) -> Result<Vec<u8>, &'static str> {
    use ruzstd::decoding::StreamingDecoder;

    let mut out = Vec::new();
    // `zstd` writes one frame, its parallel variants several
    loop {
        let mut frame =
            StreamingDecoder::new_with_max_window_size(&mut data, MAX_WINDOW.into()).map_err(|_| DAMAGED)?;
        read_limited(&mut frame, &mut out)?;
        // The decoder reads the checksum and leaves the comparison to us
        let decoder = frame.into_frame_decoder();
        if let Some(sum) = decoder.get_checksum_from_data()
            && decoder.get_calculated_checksum() != Some(sum)
        {
            return Err(DAMAGED);
        }
        if data.is_empty() {
            return Ok(out);
        }
    }
}

#[cfg(target_os = "linux")]
fn xz(data: &[u8]) -> Result<Vec<u8>, &'static str> {
    // In KiB; the decoder itself needs a little more than the window
    let memory = MAX_WINDOW / 1024 + 1024;
    let mut out = Vec::new();
    read_limited(&mut lzma_rust2::XzReader::new_mem_limit(data, true, memory), &mut out)?;
    Ok(out)
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) mod tests {
    use super::*;

    /// `data` as a file with this extension
    pub(crate) fn compress(extension: &str, data: &[u8]) -> Vec<u8> {
        if extension == "zst" {
            return ruzstd::encoding::compress_to_vec(data, ruzstd::encoding::CompressionLevel::Fastest);
        }
        let mut writer = lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(6)).unwrap();
        std::io::Write::write_all(&mut writer, data).unwrap();
        writer.finish().unwrap()
    }

    /// Not one repeated byte, and not random either
    fn sample(len: usize) -> Vec<u8> {
        (0..len).map(|i| ((i * i) >> 7) as u8).collect()
    }

    /// Written by `zstd`
    #[rustfmt::skip]
    const ZST: &[u8] = &[
        0x28, 0xB5, 0x2F, 0xFD, 0x24, 0x33, 0x0D, 0x01, 0x00, 0xD8, 0x42, 0x6C, 0x75, 0x65, 0x43, 0x61,
        0x73, 0x74, 0x65, 0x72, 0x20, 0x66, 0x69, 0x72, 0x6D, 0x77, 0x61, 0x72, 0x65, 0x20, 0x74, 0x65,
        0x73, 0x74, 0x2C, 0x20, 0x0A, 0x01, 0x00, 0x36, 0x38, 0xC7, 0x40, 0x2A, 0xFD, 0xF6,
    ];

    /// Written by `xz -C crc32`, as the kernel wants it
    #[rustfmt::skip]
    const XZ: &[u8] = &[
        0xFD, 0x37, 0x7A, 0x58, 0x5A, 0x00, 0x00, 0x01, 0x69, 0x22, 0xDE, 0x36, 0x02, 0x00, 0x21, 0x01,
        0x16, 0x00, 0x00, 0x00, 0x74, 0x2F, 0xE5, 0xA3, 0xE0, 0x00, 0x32, 0x00, 0x22, 0x5D, 0x00, 0x21,
        0x1B, 0x0A, 0xA6, 0x65, 0xC5, 0xF0, 0xF7, 0x2B, 0x33, 0x29, 0x89, 0x07, 0x01, 0x7A, 0x4B, 0x2E,
        0x8E, 0x2E, 0x24, 0x36, 0xA4, 0x14, 0xFA, 0x71, 0x23, 0xAE, 0xBE, 0x3E, 0x06, 0xA8, 0x31, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x19, 0x0A, 0x8B, 0xB5, 0x00, 0x01, 0x3A, 0x33, 0x44, 0x0A, 0xFF, 0xBA,
        0x90, 0x42, 0x99, 0x0D, 0x01, 0x00, 0x00, 0x00, 0x00, 0x01, 0x59, 0x5A,
    ];
    /// Where the content's checksum is in it
    const XZ_CHECKSUM: usize = 68;

    #[test]
    fn files_of_the_usual_programs_are_read() {
        let text = b"BlueCaster firmware test, BlueCaster firmware test\n";
        assert_eq!(decompress("zst", ZST).as_deref(), Ok(&text[..]));
        assert_eq!(decompress("xz", XZ).as_deref(), Ok(&text[..]));
        // Two in a row, as the parallel programs write them
        let twice = text.repeat(2);
        assert_eq!(decompress("zst", &[ZST, ZST].concat()), Ok(twice.clone()));
        assert_eq!(decompress("xz", &[XZ, XZ].concat()), Ok(twice));
    }

    #[test]
    fn a_cut_or_changed_file_is_refused() {
        let data = sample(300_000);
        for extension in EXTENSIONS {
            let whole = compress(extension, &data);
            assert_eq!(decompress(extension, &whole).as_ref(), Ok(&data), "{extension}");
            for len in [0, 1, 5, 20, whole.len() / 2, whole.len() - 1] {
                assert_eq!(decompress(extension, &whole[..len]), Err(DAMAGED), "{extension}, {len} bytes");
            }
            let mut changed = whole.clone();
            changed[whole.len() / 2] ^= 0x10;
            assert_eq!(decompress(extension, &changed), Err(DAMAGED), "{extension}");
            assert_eq!(decompress(extension, b"no compressed file at all"), Err(DAMAGED));
        }
        // A wrong checksum over content that reads well
        for (extension, file) in [("zst", ZST), ("xz", XZ)] {
            let mut changed = file.to_vec();
            let at = if extension == "zst" { file.len() - 1 } else { XZ_CHECKSUM };
            changed[at] ^= 1;
            assert_eq!(decompress(extension, &changed), Err(DAMAGED), "{extension}");
        }
    }

    #[test]
    fn a_file_may_hold_the_limit_and_no_more() {
        for extension in EXTENSIONS {
            let at_limit = decompress(extension, &compress(extension, &vec![0; MAX_SIZE]));
            assert_eq!(at_limit.map(|d| d.len()), Ok(MAX_SIZE), "{extension}");
            // Small as a file
            let over = compress(extension, &vec![0; MAX_SIZE + 1]);
            assert!(over.len() < MAX_SIZE / 100);
            assert_eq!(decompress(extension, &over), Err(TOO_LARGE), "{extension}");
            assert_eq!(decompress(extension, &vec![0; MAX_SIZE + 1]), Err(TOO_LARGE), "{extension}");
        }
    }
}
