//! The vendor command a MediaTek controller needs before it sends LE Audio
//! ([`ISO_SETUP`]). The host stacks send it after each HCI init.
//!
//! Adapters > Developer: one HCI command typed in as hex, sent once after HCI
//! init in place of it (issue #86: trying a vendor command whose effect is
//! not documented); its answer is logged. Whether an HCI Reset undoes it is
//! not known: taking it out and a reboot (or replugging) is the way back.
//!
//! Set to go before reset, it is sent instead once the firmware loader is
//! done, before HCI init (crate::mtk_debug_steps), as is the register write
//! typed in here too ([`parse_register`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::bringup::{ControlData, ControlKind, ControlRecipient, ControlRequest};

/// MediaTek's Bluetooth SIG company ID, as Read Local Version tells it
pub const COMPANY_ID: u16 = 0x0046;

/// MediaTek vendor command 0xFD98 with the parameters 56 01, as a packet,
/// sent to every MediaTek controller after HCI init. Measured: an MT7922
/// (0489:E0D8, #674) and an MT7925 (LMP subversion 0x2608, #86) completed no
/// ISO packet without it and played LE Audio with it; another MT7925 played
/// either way (#86, 2026-11-10).
pub const ISO_SETUP: [u8; 5] = [0x98, 0xFD, 0x02, 0x56, 0x01];

/// The command to send after HCI init: the typed one (unless it goes before
/// reset), else [`ISO_SETUP`]; on MediaTek controllers only
pub fn after_init(mediatek: bool) -> Option<Vec<u8>> {
    if mediatek { choose(get(), before_reset()) } else { None }
}

fn choose(typed: Option<Vec<u8>>, before_reset: bool) -> Option<Vec<u8>> {
    match typed {
        Some(_) if before_reset => None,
        Some(typed) => Some(typed),
        None => Some(ISO_SETUP.to_vec()),
    }
}

static COMMAND: Mutex<Option<Vec<u8>>> = Mutex::new(None);
static BEFORE_RESET: AtomicBool = AtomicBool::new(false);
static REGISTER: Mutex<Option<ControlRequest>> = Mutex::new(None);

/// The command for the next sessions (None: none)
pub fn set(packet: Option<Vec<u8>>) {
    *COMMAND.lock().unwrap_or_else(|e| e.into_inner()) = packet;
}

/// The log line for the command typed in under Adapters > Developer: how
/// long it is, not what it says
pub fn sent(packet: &[u8]) -> String {
    format!("debug command of {} bytes sent (MediaTek controller)", packet.len())
}

/// Whether the command goes before HCI init instead of after it
pub fn set_before_reset(on: bool) {
    BEFORE_RESET.store(on, Ordering::Relaxed);
}

pub fn before_reset() -> bool {
    BEFORE_RESET.load(Ordering::Relaxed)
}

/// The register write for the next adapter starts (None: none)
pub fn set_register(request: Option<ControlRequest>) {
    *REGISTER.lock().unwrap_or_else(|e| e.into_inner()) = request;
}

pub fn register() -> Option<ControlRequest> {
    REGISTER.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// "40 02 12345678 9ABCDEF0": the request type and the request as two hex
/// digits each, then the register and the value as eight; a USB control
/// transfer to the device's default pipe with the register's upper half as
/// value, its lower half as index and the value's 4 bytes little-endian as
/// data (the layout the loader's register reads use). The request type must
/// be host-to-device and of the standard, class or vendor type; its
/// recipient bits go out as typed, also the ones USB reserves. Ok(None):
/// nothing entered.
pub fn parse_register(text: &str) -> Result<Option<ControlRequest>, String> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    if tokens.is_empty() {
        return Ok(None);
    }
    let [request_type, request, register, value] = tokens[..] else {
        return Err("four values: request type, request, register, value".into());
    };
    let byte = |t: &str| match t.len() {
        2 => u8::from_str_radix(t, 16).map_err(|_| "request type or request: not hex".to_string()),
        _ => Err("request type and request: two hex digits each".into()),
    };
    let word = |t: &str| match t.len() {
        8 => u32::from_str_radix(t, 16).map_err(|_| "register or value: not hex".to_string()),
        _ => Err("register and value: eight hex digits each".into()),
    };
    let (request_type, request, register, value) = (byte(request_type)?, byte(request)?, word(register)?, word(value)?);
    if request_type & 0x80 != 0 {
        return Err("request type: host to device only".into());
    }
    let kind = match request_type & 0x60 {
        0x00 => ControlKind::Standard,
        0x20 => ControlKind::Class,
        0x40 => ControlKind::Vendor,
        _ => return Err("request type: reserved type".into()),
    };
    let recipient = match request_type & 0x1F {
        0 => ControlRecipient::Device,
        1 => ControlRecipient::Interface,
        2 => ControlRecipient::Endpoint,
        3 => ControlRecipient::Other,
        // Reserved by USB: sent as they are (hci-transport over WinUSB)
        bits => ControlRecipient::Reserved(bits),
    };
    Ok(Some(ControlRequest {
        kind,
        recipient,
        request,
        value: (register >> 16) as u16,
        index: register as u16,
        data: ControlData::Out(value.to_le_bytes().to_vec()),
    }))
}

/// The typed command
pub fn get() -> Option<Vec<u8>> {
    COMMAND.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// "FD98 08 01": the opcode as four hex digits, then each parameter byte
/// as two, separated by spaces; the command packet (opcode little-endian,
/// parameter length, parameters). Ok(None): nothing entered.
pub fn parse(text: &str) -> Result<Option<Vec<u8>>, String> {
    let mut tokens = text.split_whitespace();
    let Some(op) = tokens.next() else { return Ok(None) };
    if op.len() != 4 {
        return Err("opcode: four hex digits".into());
    }
    let opcode = u16::from_str_radix(op, 16).map_err(|_| "opcode: not hex".to_string())?;
    let params = tokens
        .enumerate()
        .map(|(i, t)| match t.len() {
            2 => u8::from_str_radix(t, 16).map_err(|_| format!("parameter {}: not hex", i + 1)),
            _ => Err(format!("parameter {}: two hex digits", i + 1)),
        })
        .collect::<Result<Vec<u8>, String>>()?;
    let len = u8::try_from(params.len()).map_err(|_| "more than 255 parameter bytes".to_string())?;
    let mut packet = opcode.to_le_bytes().to_vec();
    packet.push(len);
    packet.extend(params);
    Ok(Some(packet))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_does_not_repeat_what_was_typed() {
        for text in ["BEEFY", "BEEZ", "FC12 BEEF", "FC12 01 ZQ", "BEEF7 \u{e9}"] {
            let e = parse(text).unwrap_err();
            assert!(text.split_whitespace().all(|t| !e.contains(t) || t == "01"), "{e}");
        }
        assert_eq!(parse("FC12 01 ZQ").unwrap_err(), "parameter 2: not hex");
        for text in ["4Z 07 12345678 0A0B0C0D", "40 077 12345678 0A0B0C0D", "40 07 1234567Z 0", "40 07 12345678 QQ"] {
            let e = parse_register(text).unwrap_err();
            assert!(text.split_whitespace().all(|t| t == "0" || !e.contains(t)), "{e}");
        }
    }

    #[test]
    fn the_log_has_the_length_of_a_typed_command_only() {
        let packet = parse("FD98 08 01").unwrap().unwrap();
        assert_eq!(sent(&packet), format!("debug command of {} bytes sent (MediaTek controller)", packet.len()));
        let secret = parse("FC12 DE AD BE EF").unwrap().unwrap();
        assert_eq!(sent(&secret), sent(&vec![0; secret.len()]));
    }

    #[test]
    fn parses_opcode_and_parameters() {
        assert_eq!(parse("FD98 08 01"), Ok(Some(vec![0x98, 0xFD, 0x02, 0x08, 0x01])));
        assert_eq!(parse("  0c03 "), Ok(Some(vec![0x03, 0x0C, 0x00])));
        assert_eq!(parse(""), Ok(None));
    }

    #[test]
    fn iso_setup_is_the_command_as_typed() {
        assert_eq!(parse("FD98 56 01"), Ok(Some(ISO_SETUP.to_vec())));
        assert_eq!(after_init(false), None);
    }

    #[test]
    fn a_typed_command_replaces_the_iso_setup() {
        let typed = || Some(vec![0x98, 0xFD, 0x02, 0x08, 0x01]);
        assert_eq!(choose(None, false), Some(ISO_SETUP.to_vec()));
        assert_eq!(choose(None, true), Some(ISO_SETUP.to_vec()));
        assert_eq!(choose(typed(), false), typed());
        // The loader sent it already
        assert_eq!(choose(typed(), true), None);
    }

    #[test]
    fn refuses_malformed_input() {
        assert!(parse("FD9 08").is_err());
        assert!(parse("FD98 8").is_err());
        assert!(parse("FD98 GG").is_err());
        assert!(parse(&format!("FD98{}", " 00".repeat(256))).is_err());
    }

    #[test]
    fn parses_a_register_write() {
        assert_eq!(parse_register("  "), Ok(None));
        assert_eq!(
            parse_register("41 07 12345678 0A0B0C0D"),
            Ok(Some(ControlRequest {
                kind: ControlKind::Vendor,
                recipient: ControlRecipient::Interface,
                request: 0x07,
                value: 0x1234,
                index: 0x5678,
                data: ControlData::Out(vec![0x0D, 0x0C, 0x0B, 0x0A]),
            }))
        );
    }

    #[test]
    fn refuses_register_writes_it_cannot_send() {
        assert!(parse_register("40 07 12345678").is_err());
        assert!(parse_register("40 07 1234567 0A0B0C0D").is_err());
        assert!(parse_register("C0 07 12345678 0A0B0C0D").is_err(), "device to host");
        assert!(parse_register("60 07 12345678 0A0B0C0D").is_err(), "reserved type");
        // A reserved recipient is kept as typed
        let r = parse_register("5F 07 12345678 0A0B0C0D").unwrap().unwrap();
        assert_eq!((r.kind, r.recipient), (ControlKind::Vendor, ControlRecipient::Reserved(0x1F)));
        assert_eq!(r.setup_packet()[0], 0x5F);
    }
}
