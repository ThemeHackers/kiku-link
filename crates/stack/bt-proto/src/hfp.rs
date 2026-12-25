//! The Hands-Free Profile (HFP 1.9) as the audio gateway sees it: what
//! headphones ask with AT commands (4.34), and the answers' form

/// Service classes of the two sides
pub const HANDS_FREE: crate::sdp::Uuid = crate::sdp::Uuid::short(0x111E);
pub const AUDIO_GATEWAY: crate::sdp::Uuid = crate::sdp::Uuid::short(0x111F);
pub const GENERIC_AUDIO: crate::sdp::Uuid = crate::sdp::Uuid::short(0x1203);

/// Codec IDs of a voice link
pub mod codec {
    pub const CVSD: u8 = 1;
    pub const MSBC: u8 = 2;
    pub const LC3_SWB: u8 = 3;
}

/// Bits of AT+BRSF, what the headphones can do
pub mod hf_feature {
    pub const CODEC_NEGOTIATION: u32 = 1 << 7;
    pub const HF_INDICATORS: u32 = 1 << 8;
    pub const ESCO_S4: u32 = 1 << 9;
}

/// Bits of +BRSF, what the gateway can do
pub mod ag_feature {
    pub const CODEC_NEGOTIATION: u32 = 1 << 9;
    pub const HF_INDICATORS: u32 = 1 << 10;
    pub const ESCO_S4: u32 = 1 << 11;
}

/// The assigned number of the headphones' battery level in percent
pub const BATTERY_INDICATOR: u16 = 2;
/// The key of the battery level in AT+IPHONEACCEV
const APPLE_BATTERY: u32 = 1;
/// Volumes go up to this
pub const MAX_GAIN: u8 = 15;

/// A line longer than any command is dropped
const MAX_LINE: usize = 512;

/// An AT command
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum At {
    /// AT+BRSF: [`hf_feature`] bits
    Features(u32),
    /// AT+BAC: the codecs the headphones have
    Codecs(Vec<u8>),
    /// AT+CIND=?
    ListIndicators,
    /// AT+CIND?
    ReadIndicators,
    /// AT+CMER: the gateway tells changes from now on
    ReportIndicators,
    /// AT+CHLD=?
    ListHold,
    /// AT+BIND=: indicators the headphones can tell
    HfIndicators(Vec<u16>),
    /// AT+BIND=?
    ListHfIndicators,
    /// AT+BIND?
    ReadHfIndicators,
    /// AT+BIEV
    HfIndicator {
        id: u16,
        value: u32,
    },
    /// AT+XAPL: Apple's commands follow
    Apple,
    /// AT+IPHONEACCEV: the battery level from 0 to 9, if it is told
    AppleStatus {
        battery: Option<u8>,
    },
    /// AT+VGS and AT+VGM, 0 to [`MAX_GAIN`]
    SpeakerGain(u8),
    MicrophoneGain(u8),
    /// AT+BCC: the gateway shall open the audio connection
    OpenAudio,
    /// AT+BCS: takes the codec the gateway chose
    CodecConfirmed(u8),
    /// AT+COPS?
    ReadOperator,
    /// Asks for nothing this side would do differently
    Setting,
    /// Not known, or not readable
    Unknown,
}

impl At {
    /// Reads a command without its end of line
    pub fn parse(line: &str) -> At {
        let line = line.trim().to_ascii_uppercase();
        let Some(body) = line.strip_prefix("AT") else { return At::Unknown };
        let numbers = |v: &str| -> Option<Vec<u32>> { v.split(',').map(|n| n.trim().parse().ok()).collect() };
        let list = |v: &str| numbers(v).map(|l| l.into_iter().filter_map(|n| u8::try_from(n).ok()).collect());
        let gain = |v: &str| v.trim().parse().ok().filter(|g| *g <= MAX_GAIN);
        let read = match body.split_once('=') {
            Some(("+BRSF", v)) => v.trim().parse().ok().map(At::Features),
            Some(("+BAC", v)) => list(v).map(At::Codecs),
            Some(("+CIND", "?")) => Some(At::ListIndicators),
            Some(("+CHLD", "?")) => Some(At::ListHold),
            Some(("+BIND", "?")) => Some(At::ListHfIndicators),
            Some(("+BIND", v)) => {
                numbers(v).map(|l| At::HfIndicators(l.into_iter().filter_map(|n| u16::try_from(n).ok()).collect()))
            }
            Some(("+BIEV", v)) => match numbers(v).as_deref() {
                Some([id, value]) => u16::try_from(*id).ok().map(|id| At::HfIndicator { id, value: *value }),
                _ => None,
            },
            Some(("+CMER", _)) => Some(At::ReportIndicators),
            Some(("+XAPL", _)) => Some(At::Apple),
            Some(("+IPHONEACCEV", v)) => numbers(v).map(|l| At::AppleStatus { battery: apple_battery(&l) }),
            Some(("+VGS", v)) => gain(v).map(At::SpeakerGain),
            Some(("+VGM", v)) => gain(v).map(At::MicrophoneGain),
            Some(("+BCS", v)) => v.trim().parse().ok().map(At::CodecConfirmed),
            // The operator's form, caller ID, call waiting, error codes,
            // which indicators are told, echo cancelling
            Some(("+COPS" | "+CLIP" | "+CCWA" | "+CMEE" | "+BIA" | "+NREC", _)) => Some(At::Setting),
            Some(_) => None,
            None => match body {
                "+CIND?" => Some(At::ReadIndicators),
                "+BIND?" => Some(At::ReadHfIndicators),
                "+COPS?" => Some(At::ReadOperator),
                "+BCC" => Some(At::OpenAudio),
                // No calls, no number: nothing to list
                "" | "+CLCC" | "+CNUM" => Some(At::Setting),
                _ => None,
            },
        };
        read.unwrap_or(At::Unknown)
    }
}

/// The count of the pairs, then key and value of each
fn apple_battery(numbers: &[u32]) -> Option<u8> {
    let (_, pairs) = numbers.split_first()?;
    let level = pairs.as_chunks::<2>().0.iter().find(|p| p[0] == APPLE_BATTERY)?[1];
    u8::try_from(level).ok().filter(|l| *l <= 9)
}

/// Puts received data together to lines
#[derive(Debug, Default)]
pub struct Lines {
    line: Vec<u8>,
    /// The line is too long: dropped up to its end
    skipping: bool,
}

impl Lines {
    /// The commands `data` completes
    pub fn push(&mut self, data: &[u8]) -> Vec<At> {
        let mut commands = Vec::new();
        for &b in data {
            if b == b'\r' || b == b'\n' {
                let line = std::mem::take(&mut self.line);
                if std::mem::take(&mut self.skipping) {
                    commands.push(At::Unknown);
                } else if !line.is_empty() {
                    commands.push(At::parse(&String::from_utf8_lossy(&line)));
                }
            } else if self.line.len() >= MAX_LINE {
                self.line.clear();
                self.skipping = true;
            } else if !self.skipping {
                self.line.push(b);
            }
        }
        commands
    }
}

/// A result code as it is sent
pub fn result(text: &str) -> Vec<u8> {
    format!("\r\n{text}\r\n").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_of_a_service_level_connection() {
        for (line, at) in [
            ("AT+BRSF=896", At::Features(896)),
            ("AT+BAC=1,2,3", At::Codecs(vec![1, 2, 3])),
            ("AT+CIND=?", At::ListIndicators),
            ("AT+CIND?", At::ReadIndicators),
            ("AT+CMER=3,0,0,1", At::ReportIndicators),
            ("AT+CHLD=?", At::ListHold),
            ("AT+BIND=1,2", At::HfIndicators(vec![1, 2])),
            ("AT+BIND=?", At::ListHfIndicators),
            ("AT+BIND?", At::ReadHfIndicators),
            ("AT+BIEV=2,85", At::HfIndicator { id: 2, value: 85 }),
            ("at+vgs=7", At::SpeakerGain(7)),
            ("AT+VGM=15", At::MicrophoneGain(15)),
            ("AT+BCC", At::OpenAudio),
            ("AT+BCS=2", At::CodecConfirmed(2)),
            ("AT+COPS=3,0", At::Setting),
            ("AT+XAPL=054C-0D58-0100,2", At::Apple),
            ("AT+IPHONEACCEV=2,2,0,1,6", At::AppleStatus { battery: Some(6) }),
            ("AT+IPHONEACCEV=1,2,0", At::AppleStatus { battery: None }),
        ] {
            assert_eq!(At::parse(line), at, "{line}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_unknown() {
        for line in [
            "",
            "A",
            "BRSF=1",
            "AT+BRSF=",
            "AT+BRSF=x",
            "AT+BRSF=99999999999",
            "AT+BAC=",
            "AT+BAC=1,,2",
            "AT+VGS=16",
            "AT+VGS=-1",
            "AT+BIEV=2",
            "AT+BIEV=99999,1",
            "AT+BCS=300",
            "AT+IPHONEACCEV=",
            "ATD123;",
            "AT+CHUP",
            "AT=\u{FFFD}",
        ] {
            assert_eq!(At::parse(line), At::Unknown, "{line}");
        }
        assert_eq!(At::parse("AT+IPHONEACCEV=1,1"), At::AppleStatus { battery: None });
        assert_eq!(At::parse("AT+IPHONEACCEV=1,1,10"), At::AppleStatus { battery: None });
        assert_eq!(At::parse("AT+BAC=1,300"), At::Codecs(vec![1]));
    }

    #[test]
    fn lines_come_in_any_pieces() {
        let mut l = Lines::default();
        assert_eq!(l.push(b"AT+BC"), []);
        assert_eq!(l.push(b"C\rAT+VGS=3\r\nAT+V"), [At::OpenAudio, At::SpeakerGain(3)]);
        assert_eq!(l.push(b"GM=4\r\r\n"), [At::MicrophoneGain(4)]);
    }

    #[test]
    fn an_endless_line_is_dropped() {
        let mut l = Lines::default();
        for _ in 0..100 {
            assert_eq!(l.push(&[b'A'; 100]), []);
            assert!(l.line.len() <= MAX_LINE);
        }
        assert_eq!(l.push(b"\rAT+BCC\r\xFF\xFE\r"), [At::Unknown, At::OpenAudio, At::Unknown]);
    }

    #[test]
    fn a_result_stands_between_line_ends() {
        assert_eq!(result("OK"), b"\r\nOK\r\n");
    }
}
