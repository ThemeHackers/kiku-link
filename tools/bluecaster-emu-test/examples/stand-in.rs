//! Stands in for the programs of a case in tests/broken_cases.rs, which check
//! that the runner notices what goes wrong. It takes each program's own
//! command line as far as needed, then does what the rest says:
//!
//! - `say TEXT`: prints a line
//! - `capture FILE PACKETS HZ`: writes a capture with that many media packets
//!   of 10 ms, holding a tone of HZ on the left
//! - `wav FILE HZ`: writes 2 s of sound with a tone of HZ on the left
//! - `leave`: starts another process that goes on
//! - `sleep SECONDS`, `exit CODE`
//!
//! As the decoder it reports on such a capture.

use std::f64::consts::PI;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use bluecaster_emu_test::pklg;

const RATE: u32 = 48000;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match &words[..] {
        ["--controller", ..] => {
            println!("READY 127.0.0.1:1 127.0.0.1:2");
            sleep(60);
        }
        // Headphones: the script is beside their description
        ["--transport", _, "--control", _, "--description", description, ..] => {
            let path = Path::new(description).with_file_name("headphones.txt");
            let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            script(&text.lines().collect::<Vec<_>>());
            println!("READY");
            sleep(60);
        }
        [capture, "-o", output, ..] if capture.ends_with(".pklg") => decode(Path::new(capture), output),
        rest => script(rest),
    }
}

fn sleep(seconds: u64) {
    std::thread::sleep(Duration::from_secs(seconds));
}

fn number(word: &str) -> u32 {
    word.parse().unwrap_or_else(|_| panic!("{word}: not a number"))
}

fn write(path: &str, bytes: Vec<u8>) {
    std::fs::write(path, bytes).unwrap_or_else(|e| panic!("{path}: {e}"));
}

// What `leave` starts is meant to stay
#[allow(clippy::zombie_processes)]
fn script(mut words: &[&str]) {
    loop {
        words = match words {
            [] => return,
            ["say", text, rest @ ..] => {
                println!("{text}");
                rest
            }
            ["capture", path, packets, hz, rest @ ..] => {
                write(path, capture(number(packets), number(hz)));
                rest
            }
            ["wav", path, hz, rest @ ..] => {
                write(path, wav(number(hz), 2 * RATE));
                rest
            }
            ["leave", rest @ ..] => {
                let own = std::env::current_exe().expect("this program");
                let quiet = || Stdio::null();
                Command::new(own).args(["sleep", "60"]).stdout(quiet()).stderr(quiet()).spawn().expect("a process");
                rest
            }
            ["sleep", seconds, rest @ ..] => {
                sleep(number(seconds).into());
                rest
            }
            ["exit", code, ..] => std::process::exit(number(code) as i32),
            other => panic!("unknown: {other:?}"),
        }
    }
}

fn capture(packets: u32, hz: u32) -> Vec<u8> {
    let record = |number: u32| {
        let packet = hz.to_be_bytes();
        let mut record = (9 + packet.len() as u32).to_be_bytes().to_vec();
        record.extend(number.to_be_bytes());
        record.extend(0u32.to_be_bytes());
        record.push(pklg::ACL_SENT);
        record.extend(packet);
        record
    };
    (0..packets).flat_map(record).collect()
}

fn decode(capture: &Path, output: &str) {
    let bytes = std::fs::read(capture).expect("a capture");
    let packets: Vec<_> = pklg::records(&bytes).into_iter().filter(|r| r.kind == pklg::ACL_SENT).collect();
    let hz = packets.first().map_or(0, |r| u32::from_be_bytes(r.packet.try_into().expect("a tone")));
    let count = packets.len() as u32;
    let path = format!("{output}.wav");
    write(&path, wav(hz, count * RATE / 100));
    println!("=== Stream 1 ===");
    println!("  Configuration : SBC 48000 Hz, joint stereo, 16 blocks, 8 subbands, loudness, bitpool 2-53");
    println!("  Media packets : {count}\n  Frames        : {count}\n  Audio         : {} s", f64::from(count) / 100.0);
    println!("  WAV           : {path}");
    // The time stamps count the packets: a gap is a lost one
    let gaps = packets.windows(2).filter(|p| p[1].time - p[0].time > 1.5).count();
    if gaps > 0 {
        println!("  Problems:\n    - sequence gap: {gaps} time(s)\nRESULT: PROBLEMS FOUND");
    } else {
        println!("RESULT: OK");
    }
}

/// Stereo, 16 bits: `left` Hz and 1.5 kHz, amplitude 0.5
fn wav(left: u32, frames: u32) -> Vec<u8> {
    let sample = |hz: f64, i: u32| (16384.0 * (2.0 * PI * hz * f64::from(i) / f64::from(RATE)).sin()) as i16;
    let data = (0..frames).flat_map(|i| [sample(left.into(), i), sample(1500.0, i)]).flat_map(i16::to_le_bytes);
    let mut out = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 4).to_le_bytes());
    out.extend(b"\x04\0\x10\0data");
    out.extend((frames * 4).to_le_bytes());
    out.extend(data);
    out
}
