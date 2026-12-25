//! The audio gateway's side of a service level connection (HFP 1.9, 4.2):
//! answers what the headphones ask, and offers codecs. There are no calls:
//! what headphones ask about them gets the answer of a phone at rest.

use std::collections::VecDeque;

use bt_proto::hfp::{At, BATTERY_INDICATOR, Lines, ag_feature, codec, hf_feature, result};

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    Send(Vec<u8>),
    /// The service level connection is complete
    Up,
    /// In percent
    Battery(u8),
    /// From 0 to 9
    AppleBattery(u8),
    SpeakerGain(u8),
    MicrophoneGain(u8),
    /// The headphones want the audio connection
    OpenAudio,
    /// They take the codec offered
    Agreed(u8),
    /// They have other codecs than they said while one was offered
    CodecsChanged,
}

/// What is read of the headphones' indicators, in the order of +CIND. There
/// is service: some headphones say aloud when there is none.
const INDICATORS: &str = "+CIND: (\"service\",(0,1)),(\"call\",(0,1)),(\"callsetup\",(0-3)),(\"callheld\",(0-2)),\
                          (\"signal\",(0-5)),(\"roam\",(0,1)),(\"battchg\",(0-5))";
const INDICATOR_VALUES: &str = "+CIND: 1,0,0,0,5,0,5";

#[derive(Debug)]
pub struct Ag {
    /// Other codecs than CVSD may be offered
    negotiates: bool,
    lines: Lines,
    hf_features: u32,
    codecs: Vec<u8>,
    /// The headphones want to be told of indicators: the last step without
    /// the indicators of their own
    reports: bool,
    /// They read which of their indicators count here
    bound: bool,
    up: bool,
    /// +BCS was sent
    offered: Option<u8>,
    out: VecDeque<Output>,
}

impl Ag {
    pub fn new(negotiates: bool) -> Ag {
        Ag {
            negotiates,
            lines: Lines::default(),
            hf_features: 0,
            codecs: vec![codec::CVSD],
            reports: false,
            bound: false,
            up: false,
            offered: None,
            out: VecDeque::new(),
        }
    }

    pub fn next_output(&mut self) -> Option<Output> {
        self.out.pop_front()
    }

    /// The codecs of the headphones
    pub fn codecs(&self) -> &[u8] {
        &self.codecs
    }

    /// Both sides agree on a codec before each audio connection
    pub fn negotiates(&self) -> bool {
        self.negotiates && self.hf_features & hf_feature::CODEC_NEGOTIATION != 0
    }

    /// The headphones know the eSCO parameters S4
    pub fn has_s4(&self) -> bool {
        self.negotiates && self.hf_features & hf_feature::ESCO_S4 != 0
    }

    fn features(&self) -> u32 {
        let voice = if self.negotiates { ag_feature::CODEC_NEGOTIATION | ag_feature::ESCO_S4 } else { 0 };
        voice | ag_feature::HF_INDICATORS
    }

    fn send(&mut self, text: &str) {
        self.out.push_back(Output::Send(result(text)));
    }

    /// Offers a codec: [`Output::Agreed`] follows
    pub fn offer(&mut self, codec: u8) {
        self.offered = Some(codec);
        self.send(&format!("+BCS: {codec}"));
    }

    pub fn withdraw(&mut self) {
        self.offered = None;
    }

    pub fn set_speaker_gain(&mut self, gain: u8) {
        self.send(&format!("+VGS: {gain}"));
    }

    pub fn set_microphone_gain(&mut self, gain: u8) {
        self.send(&format!("+VGM: {gain}"));
    }

    /// Takes the connection as complete if only the headphones' own
    /// indicators are missing; else false
    pub fn give_up_waiting(&mut self) -> bool {
        self.bound |= self.reports;
        self.check_up();
        self.up
    }

    fn check_up(&mut self) {
        let binds = self.hf_features & hf_feature::HF_INDICATORS != 0;
        if !self.up && self.reports && (self.bound || !binds) {
            self.up = true;
            self.out.push_back(Output::Up);
        }
    }

    /// Takes data from the headphones; whether there was a command in it
    pub fn on_data(&mut self, data: &[u8]) -> bool {
        let commands = self.lines.push(data);
        let any = !commands.is_empty();
        for c in commands {
            self.on_command(c);
        }
        any
    }

    fn on_command(&mut self, command: At) {
        let mut tell = None;
        match command {
            At::Features(features) => {
                self.hf_features = features;
                self.send(&format!("+BRSF: {}", self.features()));
            }
            At::Codecs(mut codecs) => {
                // Every pair of headphones has it
                if !codecs.contains(&codec::CVSD) {
                    codecs.insert(0, codec::CVSD);
                }
                self.codecs = codecs;
                if self.offered.take().is_some() {
                    tell = Some(Output::CodecsChanged);
                }
            }
            At::ListIndicators => self.send(INDICATORS),
            At::ReadIndicators => self.send(INDICATOR_VALUES),
            At::ReportIndicators => self.reports = true,
            At::ListHold => self.send("+CHLD: (0)"),
            At::ListHfIndicators => self.send(&format!("+BIND: ({BATTERY_INDICATOR})")),
            At::ReadHfIndicators => {
                self.send(&format!("+BIND: {BATTERY_INDICATOR},1"));
                self.bound = true;
            }
            At::HfIndicator { id: BATTERY_INDICATOR, value } => {
                tell = Some(Output::Battery(value.min(100) as u8));
            }
            // The battery level is all that is wanted of an accessory
            At::Apple => self.send("+XAPL=iPhone,2"),
            At::AppleStatus { battery } => tell = battery.map(Output::AppleBattery),
            At::SpeakerGain(gain) => tell = Some(Output::SpeakerGain(gain)),
            At::MicrophoneGain(gain) => tell = Some(Output::MicrophoneGain(gain)),
            At::OpenAudio if self.negotiates() => tell = Some(Output::OpenAudio),
            At::CodecConfirmed(codec) if self.offered == Some(codec) => {
                self.offered = None;
                tell = Some(Output::Agreed(codec));
            }
            At::ReadOperator => self.send("+COPS: 0"),
            At::HfIndicators(_) | At::Setting => {}
            At::HfIndicator { .. } | At::OpenAudio | At::CodecConfirmed(_) | At::Unknown => {
                return self.send("ERROR");
            }
        }
        self.send("OK");
        self.out.extend(tell);
        self.check_up();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What was sent, without its line ends, and what was told
    fn out(ag: &mut Ag) -> (Vec<String>, Vec<Output>) {
        let (mut sent, mut told) = (Vec::new(), Vec::new());
        while let Some(o) = ag.next_output() {
            match o {
                Output::Send(b) => sent.push(String::from_utf8(b).unwrap().trim().to_owned()),
                o => told.push(o),
            }
        }
        (sent, told)
    }

    fn ask(ag: &mut Ag, line: &str) -> (Vec<String>, Vec<Output>) {
        assert!(ag.on_data(format!("{line}\r").as_bytes()));
        out(ag)
    }

    fn connected(negotiates: bool) -> Ag {
        let mut ag = Ag::new(negotiates);
        for line in ["AT+BRSF=128", "AT+BAC=1,2", "AT+CIND=?", "AT+CIND?"] {
            let (sent, told) = ask(&mut ag, line);
            assert_eq!((sent.last().unwrap().as_str(), told), ("OK", vec![]), "{line}");
        }
        assert_eq!(ask(&mut ag, "AT+CMER=3,0,0,1"), (vec!["OK".into()], vec![Output::Up]));
        ag
    }

    #[test]
    fn the_service_level_connection() {
        let ag = connected(true);
        assert_eq!(ag.codecs(), [1, 2]);
        assert!(ag.negotiates() && !ag.has_s4());
        assert!(!connected(false).negotiates());
        assert_eq!(ask(&mut Ag::new(true), "AT+BRSF=0").0, ["+BRSF: 3584", "OK"]);
        assert_eq!(ask(&mut Ag::new(false), "AT+BRSF=0").0, ["+BRSF: 1024", "OK"]);
    }

    #[test]
    fn headphones_with_indicators_have_one_more_step() {
        let mut ag = Ag::new(true);
        ask(&mut ag, "AT+BRSF=256");
        assert_eq!(ask(&mut ag, "AT+CMER=3,0,0,1").1, []);
        assert_eq!(ask(&mut ag, "AT+BIND=1,2"), (vec!["OK".into()], vec![]));
        assert_eq!(ask(&mut ag, "AT+BIND=?").0, ["+BIND: (2)", "OK"]);
        assert_eq!(ask(&mut ag, "AT+BIND?"), (vec!["+BIND: 2,1".into(), "OK".into()], vec![Output::Up]));
        assert_eq!(ask(&mut ag, "AT+BIEV=2,85").1, [Output::Battery(85)]);
        assert_eq!(ask(&mut ag, "AT+BIEV=2,4000").1, [Output::Battery(100)]);
        assert_eq!(ask(&mut ag, "AT+BIEV=1,1"), (vec!["ERROR".into()], vec![]));
    }

    #[test]
    fn a_missing_last_step_is_not_waited_for_without_end() {
        let mut ag = Ag::new(true);
        ask(&mut ag, "AT+BRSF=256");
        assert!(!ag.give_up_waiting());
        ask(&mut ag, "AT+CMER=3,0,0,1");
        assert!(ag.give_up_waiting());
        assert_eq!(out(&mut ag).1, [Output::Up]);
    }

    #[test]
    fn apple_commands_in_one_piece() {
        let mut ag = connected(true);
        let (sent, told) = ask(&mut ag, "AT+XAPL=0000-0000-0100,2\rAT+IPHONEACCEV=1,1,6");
        assert_eq!(sent, ["+XAPL=iPhone,2", "OK", "OK"]);
        assert_eq!(told, [Output::AppleBattery(6)]);
    }

    #[test]
    fn a_codec_is_offered_and_taken() {
        let mut ag = connected(true);
        assert_eq!(ask(&mut ag, "AT+BCS=2").0, ["ERROR"]);
        ag.offer(2);
        assert_eq!(out(&mut ag).0, ["+BCS: 2"]);
        assert_eq!(ask(&mut ag, "AT+BCS=1").0, ["ERROR"]);
        // Other commands in between
        assert_eq!(ask(&mut ag, "AT+VGS=9"), (vec!["OK".into()], vec![Output::SpeakerGain(9)]));
        assert_eq!(ask(&mut ag, "AT+BCS=2"), (vec!["OK".into()], vec![Output::Agreed(2)]));
        ag.offer(2);
        out(&mut ag);
        assert_eq!(ask(&mut ag, "AT+BAC=1").1, [Output::CodecsChanged]);
        assert_eq!(ask(&mut ag, "AT+BCS=2").0, ["ERROR"]);
        assert_eq!(ask(&mut ag, "AT+BAC=2").1, []);
        assert_eq!(ag.codecs(), [1, 2]);
    }

    #[test]
    fn who_may_ask_for_audio() {
        assert_eq!(ask(&mut connected(true), "AT+BCC").1, [Output::OpenAudio]);
        assert_eq!(ask(&mut connected(false), "AT+BCC"), (vec!["ERROR".into()], vec![]));
    }

    #[test]
    fn calls_and_nonsense_get_an_answer() {
        let mut ag = connected(true);
        for (line, answer) in [
            ("ATD123;", "ERROR"),
            ("AT+BLDN", "ERROR"),
            ("AT+CHUP", "ERROR"),
            ("\u{1}\u{2}", "ERROR"),
            ("AT+CLIP=1", "OK"),
            ("AT+NREC=0", "OK"),
            ("AT+CLCC", "OK"),
        ] {
            assert_eq!(ask(&mut ag, line), (vec![answer.into()], vec![]), "{line}");
        }
        assert!(!ag.on_data(b"\r\n\r"));
        assert!(!ag.on_data(&[0xFF; 4000]));
    }
}
