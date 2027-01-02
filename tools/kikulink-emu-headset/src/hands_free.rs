//! The commands of the headphones' hands-free service (HFP 1.9): the service
//! level connection, the battery level and the choice of the voice codec. No
//! Bluetooth here: text in, commands and lines out. [`crate::voice`] has what
//! goes over the voice link.

use std::collections::VecDeque;

use crate::description::VoiceCodec;

/// Remote volume control, HF indicators, S4 settings
const FEATURES: u32 = 1 << 4 | 1 << 8 | 1 << 9;
const CODEC_NEGOTIATION: u32 = 1 << 7;
/// Of the other side
const AG_CODEC_NEGOTIATION: u32 = 1 << 9;
const AG_HF_INDICATORS: u32 = 1 << 10;
/// Of 0 to 9
const BATTERY: u8 = 6;

/// What a command is for
#[derive(Debug, Clone, PartialEq, Eq)]
enum Purpose {
    /// The service level connection
    Connect,
    /// Two commands at once: the answers so far
    Battery(Vec<String>),
    /// The PC chose a codec
    Codec(VoiceCodec),
    /// It chose one that they do not have
    OtherCodec,
}

/// The first command. `best`: the last codec they list
pub fn first(best: VoiceCodec) -> String {
    // One that has only CVSD does not negotiate
    let negotiates = if best == VoiceCodec::Cvsd { 0 } else { CODEC_NEGOTIATION };
    format!("AT+BRSF={}\r", FEATURES | negotiates)
}

/// The numbers of the codecs up to `best`
fn codecs(best: VoiceCodec) -> String {
    let numbers: Vec<String> = (1..=best.number()).map(|n| n.to_string()).collect();
    format!("AT+BAC={}\r", numbers.join(","))
}

#[derive(Debug)]
pub struct HandsFree {
    best: VoiceCodec,
    /// It has no answer yet
    under_way: Option<Purpose>,
    waiting: VecDeque<(String, Purpose)>,
    /// The connection is up, or it failed
    connected: bool,
    failed: bool,
    /// Received, without its end so far
    partial: String,
}

/// What they do, in this order
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Out {
    pub send: Option<String>,
    /// The codec both sides agreed on for the next voice link
    pub codec: Option<VoiceCodec>,
    pub lines: Vec<String>,
}

impl HandsFree {
    /// The first command is on its way
    pub fn new(best: VoiceCodec) -> HandsFree {
        HandsFree {
            best,
            under_way: Some(Purpose::Connect),
            waiting: VecDeque::new(),
            connected: false,
            failed: false,
            partial: String::new(),
        }
    }

    pub fn data(&mut self, bytes: &[u8]) -> Out {
        self.partial.push_str(&String::from_utf8_lossy(bytes));
        let mut out = Out::default();
        while let Some(end) = self.partial.find('\r') {
            let line = self.partial[..end].trim().to_string();
            self.partial.drain(..=end);
            if !line.is_empty() && !self.failed {
                self.line(&line, &mut out);
            }
        }
        out
    }

    fn ask(&mut self, command: impl Into<String>, purpose: Purpose) {
        self.waiting.push_back((command.into(), purpose));
    }

    fn line(&mut self, line: &str, out: &mut Out) {
        if let Some(features) = line.strip_prefix("+BRSF:") {
            self.plan(features.trim().parse().unwrap_or_default());
        } else if let Some(number) = line.strip_prefix("+BCS:") {
            let number = number.trim();
            match VoiceCodec::of(number).filter(|codec| codec.number() <= self.best.number()) {
                Some(codec) => self.ask(format!("AT+BCS={number}\r"), Purpose::Codec(codec)),
                None => self.ask(codecs(self.best), Purpose::OtherCodec),
            }
        } else if line == "OK" || line == "ERROR" || line.starts_with("+CME ERROR") {
            self.answered(line, out);
        }
        if self.under_way.is_none()
            && let Some((command, purpose)) = self.waiting.pop_front()
        {
            out.send.get_or_insert_default().push_str(&command);
            self.under_way = Some(purpose);
        }
    }

    /// The rest of the service level connection (4.2.1), by what the other
    /// side can do
    fn plan(&mut self, features: u32) {
        let has = |feature: u32| features & feature != 0;
        if self.best != VoiceCodec::Cvsd && has(AG_CODEC_NEGOTIATION) {
            self.ask(codecs(self.best), Purpose::Connect);
        }
        let indicators = ["AT+CIND=?\r", "AT+CIND?\r", "AT+CMER=3,,,1\r"];
        indicators.into_iter().for_each(|command| self.ask(command, Purpose::Connect));
        if has(AG_HF_INDICATORS) {
            let indicators = ["AT+BIND=2\r", "AT+BIND=?\r", "AT+BIND?\r"];
            indicators.into_iter().for_each(|command| self.ask(command, Purpose::Connect));
        }
    }

    fn answered(&mut self, answer: &str, out: &mut Out) {
        let Some(purpose) = self.under_way.take() else { return };
        let ok = answer == "OK";
        match purpose {
            Purpose::Connect | Purpose::Codec(_) | Purpose::OtherCodec if !ok => {
                self.failed = true;
                self.waiting.clear();
                out.lines.push("HFP-HF protocol failed".into());
            }
            Purpose::Connect => {
                let more = self.waiting.iter().any(|(_, purpose)| *purpose == Purpose::Connect);
                if !more && !std::mem::replace(&mut self.connected, true) {
                    // As an Apple accessory does: both at once
                    let commands = format!("AT+XAPL=054C-0D58-0100,2\rAT+IPHONEACCEV=1,1,{BATTERY}\r");
                    self.waiting.push_front((commands, Purpose::Battery(Vec::new())));
                }
            }
            Purpose::Battery(mut answers) => {
                answers.push(answer.to_string());
                if answers.len() < 2 {
                    self.under_way = Some(Purpose::Battery(answers));
                } else {
                    out.lines.push(format!("HFP: battery sent with AT+XAPL: {}", answers.join(" ")));
                }
            }
            Purpose::Codec(codec) => {
                out.codec = Some(codec);
                out.lines.push(format!("HFP: codec negotiated {}", codec.name()));
            }
            Purpose::OtherCodec => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(out: Out) -> String {
        out.send.unwrap_or_default()
    }

    /// Up to the battery, which waits for two answers
    fn connected(best: VoiceCodec) -> HandsFree {
        let mut hf = HandsFree::new(best);
        hf.data(b"\r\n+BRSF: 512\r\n");
        while !sent(hf.data(b"\r\nOK\r\n")).starts_with("AT+XAPL=") {}
        hf
    }

    #[test]
    fn a_connection_and_the_battery() {
        assert_eq!(first(VoiceCodec::Cvsd), "AT+BRSF=784\r");
        let mut hf = HandsFree::new(VoiceCodec::Cvsd);
        assert_eq!(hf.data(b"\r\n+BRSF: 1536\r\n"), Out::default());
        assert_eq!(sent(hf.data(b"\r\nOK\r\n")), "AT+CIND=?\r");
        assert_eq!(sent(hf.data(b"\r\n+CIND: (\"service\",(0,1))\r\n\r\nO")), "");
        assert_eq!(sent(hf.data(b"K\r\n")), "AT+CIND?\r");
        for next in ["AT+CMER=3,,,1\r", "AT+BIND=2\r", "AT+BIND=?\r", "AT+BIND?\r"] {
            assert_eq!(sent(hf.data(b"\r\nOK\r\n")), next);
        }
        assert!(sent(hf.data(b"\r\nOK\r\n")).starts_with("AT+XAPL="));
        assert_eq!(hf.data(b"\r\n+XAPL=iPhone,2\r\n\r\nOK\r\n").lines, [""; 0]);
        assert_eq!(hf.data(b"\r\nOK\r\n").lines, ["HFP: battery sent with AT+XAPL: OK OK"]);
        assert_eq!(hf.data(b"\r\nOK\r\n"), Out::default());
    }

    #[test]
    fn an_error_ends_it() {
        let mut hf = HandsFree::new(VoiceCodec::Cvsd);
        assert_eq!(hf.data(b"\r\nERROR\r\n").lines, ["HFP-HF protocol failed"]);
        assert_eq!(hf.data(b"\r\nOK\r\n"), Out::default());
    }

    #[test]
    fn codecs_are_listed_if_both_sides_negotiate() {
        assert_eq!(first(VoiceCodec::Msbc), "AT+BRSF=912\r");
        let second = |features: &str| {
            let mut hf = HandsFree::new(VoiceCodec::Lc3Swb);
            sent(hf.data(format!("\r\n+BRSF: {features}\r\n\r\nOK\r\n").as_bytes()))
        };
        assert_eq!(second("512"), "AT+BAC=1,2,3\r");
        assert_eq!(second("0"), "AT+CIND=?\r");
    }

    #[test]
    fn the_pc_chooses_the_codec() {
        let mut hf = connected(VoiceCodec::Msbc);
        // It may do so while another command has no answer yet
        assert_eq!(hf.data(b"\r\n+BCS: 2\r\n"), Out::default());
        let out = hf.data(b"\r\nOK\r\n\r\nOK\r\n");
        assert_eq!((out.send.as_deref(), out.codec), (Some("AT+BCS=2\r"), None));
        let out = hf.data(b"\r\nOK\r\n");
        assert_eq!(
            (out.codec, &out.lines[..]),
            (Some(VoiceCodec::Msbc), &["HFP: codec negotiated msbc".to_string()][..])
        );
        // One that they do not have: they tell again what they have
        assert_eq!(sent(hf.data(b"\r\n+BCS: 3\r\n")), "AT+BAC=1,2\r");
        assert_eq!(hf.data(b"\r\nOK\r\n"), Out::default());
    }
}
