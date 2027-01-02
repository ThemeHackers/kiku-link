//! What a source wrote to the control point, in words.

use crate::ascs::{Codec, Operation, Wrong, operations};
use crate::log::hex;

/// The types of a codec's configuration and of metadata (Assigned Numbers,
/// 6.12.5 and 6.12.6)
const CONFIGURATION: &[(u8, &str)] = &[
    (1, "Sampling_Frequency"),
    (2, "Frame_Duration"),
    (3, "Audio_Channel_Allocation"),
    (4, "Octets_Per_Codec_Frame"),
    (5, "Codec_Frame_Blocks_Per_SDU"),
];
const METADATA: &[(u8, &str)] = &[
    (1, "Preferred_Audio_Contexts"),
    (2, "Streaming_Audio_Contexts"),
    (3, "Program_Info"),
    (4, "Language"),
    (5, "CCID_List"),
    (6, "Parental_Rating"),
    (7, "Program_Info_URI"),
    (8, "Extended_Metadata"),
    (9, "Audio_Active_State"),
    (0xFE, "Extended"),
    (0xFF, "Vendor_Specific"),
];
/// By their number in HCI
const CODING_FORMATS: [&str; 8] =
    ["U_LAW_LOG", "A_LAW_LOG", "CVSD", "TRANSPARENT", "LINEAR_PCM", "MSBC", "LC3", "G729A"];

/// The value of a field of length, type and value
pub fn field(fields: &[u8], wanted: u8) -> Option<&[u8]> {
    let mut left = fields;
    while let [length, rest @ ..] = left {
        let (field, after) = rest.split_at_checked(usize::from(*length))?;
        match field {
            [kind, value @ ..] if *kind == wanted => return Some(value),
            _ => left = after,
        }
    }
    None
}

fn or_dash(bytes: &[u8]) -> String {
    if bytes.is_empty() { "-".into() } else { hex(bytes) }
}

fn fields(bytes: &[u8], names: &[(u8, &str)]) -> String {
    let (mut left, mut list) = (bytes, Vec::new());
    while let [length, rest @ ..] = left {
        let Some(([kind, value @ ..], after)) = rest.split_at_checked(usize::from(*length)) else {
            list.push(format!("<bad LTV at {}: {}>", bytes.len() - left.len(), hex(left)));
            break;
        };
        let name = names.iter().find(|(k, _)| k == kind).map(|(_, name)| (*name).to_string());
        list.push(format!("{}={}", name.unwrap_or_else(|| format!("0x{kind:02X}")), or_dash(value)));
        left = after;
    }
    if list.is_empty() { "(none)".into() } else { list.join(", ") }
}

pub fn codec(codec: Codec) -> String {
    const VENDOR: u8 = 0xFF;
    match codec.format {
        VENDOR => format!("vendor company 0x{:04X} codec 0x{:04X}", codec.company, codec.number),
        format => CODING_FORMATS.get(usize::from(format)).map_or(format!("0x{format:02X}"), |f| (*f).into()),
    }
}

/// A line for each endpoint
pub fn write(write: &[u8]) -> Vec<String> {
    let operations = match operations(write) {
        Ok(operations) => operations,
        Err(Wrong::Opcode) => return vec!["(not decoded: unknown operation)".into()],
        Err(Wrong::Length) => return vec!["(not decoded: wrong length)".into()],
    };
    operations.iter().map(|(number, operation)| format!("ASE {number}: {}", self::operation(operation))).collect()
}

fn operation(operation: &Operation) -> String {
    let metadata =
        |name: &str, bytes: &[u8]| format!("{name} metadata {} -> {}", or_dash(bytes), fields(bytes, METADATA));
    match operation {
        Operation::ConfigCodec { latency, phy, codec, configuration } => format!(
            "Config Codec target latency {latency} PHY {phy} {}; config ({} bytes) {} -> {}",
            self::codec(*codec),
            configuration.len(),
            hex(configuration),
            fields(configuration, CONFIGURATION)
        ),
        Operation::ConfigQos(q) => format!(
            "Config QoS CIG {} CIS {} SDU interval {} us framing {} PHY {} max SDU {} RTN {} max latency {} ms presentation delay {} us",
            q.group,
            q.stream,
            q.sdu_interval,
            q.framing,
            q.phy,
            q.max_sdu,
            q.retransmissions,
            q.latency,
            q.presentation_delay
        ),
        Operation::Enable(bytes) => metadata("ENABLE", bytes),
        Operation::UpdateMetadata(bytes) => metadata("UPDATE_METADATA", bytes),
        Operation::ReceiverStartReady => "RECEIVER_START_READY".into(),
        Operation::Disable => "DISABLE".into(),
        Operation::ReceiverStopReady => "RECEIVER_STOP_READY".into(),
        Operation::Release => "RELEASE".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(text: &str) -> Vec<u8> {
        text.split(' ').map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    /// Lines the first version of the probe, a Python script, wrote for the
    /// same writes of BlueCaster
    #[test]
    fn writes_read_as_they_always_did() {
        let cases = [
            (
                "01 01 01 03 02 06 00 00 00 00 13 02 01 08 02 02 01 05 03 01 00 00 00 03 04 9b 00 02 05 01",
                "ASE 1: Config Codec target latency 3 PHY 2 LC3; config (19 bytes) 02 01 08 02 02 01 05 03 01 00 00 00 03 04 9b 00 02 05 01 -> Sampling_Frequency=08, Frame_Duration=01, Audio_Channel_Allocation=01 00 00 00, Octets_Per_Codec_Frame=9b 00, Codec_Frame_Blocks_Per_SDU=01",
            ),
            (
                "01 01 02 01 02 ff 0a 00 02 00 0d 02 81 08 05 83 02 00 00 00 03 04 6c 00",
                "ASE 2: Config Codec target latency 1 PHY 2 vendor company 0x000A codec 0x0002; config (13 bytes) 02 81 08 05 83 02 00 00 00 03 04 6c 00 -> 0x81=08, 0x83=02 00 00 00, Octets_Per_Codec_Frame=6c 00",
            ),
            (
                "02 01 01 01 40 6a 18 00 00 02 6c 00 02 07 00 c8 32 00",
                "ASE 1: Config QoS CIG 1 CIS 64 SDU interval 6250 us framing 0 PHY 2 max SDU 108 RTN 2 max latency 7 ms presentation delay 13000 us",
            ),
            (
                "03 01 01 07 03 02 04 00 02 05 01",
                "ASE 1: ENABLE metadata 03 02 04 00 02 05 01 -> Streaming_Audio_Contexts=04 00, CCID_List=01",
            ),
            ("04 01 05", "ASE 5: RECEIVER_START_READY"),
        ];
        for (sent, expected) in cases {
            assert_eq!(write(&bytes(sent)), [expected]);
        }
        assert_eq!(write(&bytes("08 02 01 02")), ["ASE 1: RELEASE", "ASE 2: RELEASE"]);
    }

    #[test]
    fn what_makes_no_sense_is_shown_as_it_is() {
        assert_eq!(write(&[9, 1, 1]), ["(not decoded: unknown operation)"]);
        assert_eq!(write(&[8, 2, 1]), ["(not decoded: wrong length)"]);
        assert_eq!(write(&[7, 1, 1, 0]), ["ASE 1: UPDATE_METADATA metadata - -> (none)"]);
        assert_eq!(fields(&[1, 6, 3, 2, 4], METADATA), "Parental_Rating=-, <bad LTV at 2: 03 02 04>");
        assert_eq!(fields(&[0, 1], METADATA), "<bad LTV at 0: 00 01>");
        assert_eq!(codec(Codec { format: 0x30, ..Codec::default() }), "0x30");
    }

    #[test]
    fn fields_are_found() {
        assert_eq!(field(&[2, 1, 8, 3, 4, 0x9B, 0], 4), Some(&[0x9B, 0][..]));
        assert_eq!(field(&[2, 1, 8, 9, 4], 4), None);
    }
}
