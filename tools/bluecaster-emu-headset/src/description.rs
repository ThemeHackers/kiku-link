//! What a pair of emulated headphones is and does, as data. In a file it is
//! JSON; what is left out has its default.

use serde::{Deserialize, Serialize};

use crate::codecs::Codec;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Description {
    pub name: String,
    /// The codecs they list, in the order of [`Codec`]. None: all but aptX
    /// Adaptive and SSC
    pub codecs: Option<Vec<Codec>>,
    pub sbc: Sbc,
    pub aptx_ll_extended: bool,
    pub aptx_adaptive: AptxAdaptive,
    /// SSC's flags: 0x20 44.1 kHz, 0x10 48 kHz, 0x08 no limit of 128 kbps,
    /// 0x04 HiFi, 0x02 UHQ
    pub ssc_flags: u8,
    /// Endpoints of a codec nobody knows, before the others
    pub unknown_endpoints: u8,
    /// Listed as in use, as if another device streamed to them
    pub in_use: Vec<Codec>,
    /// They report this delay once a stream is open, in milliseconds
    pub delay_report: Option<f32>,
    /// None: the one of `maker`, if there is one
    pub device_id: Option<DeviceId>,
    /// They have no Device ID record at all
    pub no_device_id: bool,
    /// The record does not name its protocols, so that a search for L2CAP
    /// misses it
    pub device_id_without_protocols: bool,
    pub maker: Option<Maker>,
    /// None: they do not list the channel LE keys are made on
    pub le_keys: Option<LeKeys>,
    pub low_energy: Option<LowEnergy>,
    /// What a pairing over LE leaves for BR/EDR. None: nothing, and nothing
    /// is said about it
    pub le_pairing: Option<LePairing>,
    /// The PC's first LE link ends with this reason while it is being
    /// encrypted
    pub drops_first_le_link: Option<u8>,
    /// Inquiries are not told the name: it has to be asked for
    pub hides_name: bool,
    /// They advertise LE Audio from the start
    pub advertises_le_audio: bool,
    pub links: Links,
    pub buttons: Option<Buttons>,
    pub hands_free: Option<HandsFree>,
    /// A service that sends back what it gets
    pub echo: bool,
    pub pc: Pc,
}

impl Default for Description {
    fn default() -> Description {
        Description {
            name: "BlueCaster Test Sink".into(),
            codecs: None,
            sbc: Sbc::default(),
            aptx_ll_extended: false,
            aptx_adaptive: AptxAdaptive::default(),
            ssc_flags: 0x3E,
            unknown_endpoints: 0,
            in_use: Vec::new(),
            delay_report: None,
            device_id: None,
            no_device_id: false,
            device_id_without_protocols: false,
            maker: None,
            le_keys: None,
            low_energy: None,
            le_pairing: None,
            drops_first_le_link: None,
            hides_name: false,
            advertises_le_audio: false,
            links: Links::default(),
            buttons: None,
            hands_free: None,
            echo: false,
            pc: Pc::default(),
        }
    }
}

/// What they do with links and channels by themselves, or otherwise than most.
/// Times are in seconds
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Links {
    /// They are switched off this long after the first link, and on again two
    /// seconds later: then they connect to the PC
    pub turns_off_after: Option<f32>,
    /// They connect to the PC this long after the start, and try until it
    /// answers
    pub pages_first: Option<f32>,
    /// They connect again this long after the first link ended, and open A2DP
    pub pages_after_disconnect: Option<f32>,
    /// Switched on again, they open A2DP...
    pub opens_a2dp: bool,
    /// ...and set up the stream the PC had last
    pub opens_stream: bool,
    /// Switched on again, they set up the stream the PC had last once the PC
    /// asks for their endpoints, and answer it only then
    pub opens_stream_on_discover: bool,
    /// They open A2DP after the PC's first SDP request. They confirm that the
    /// PC closes that SDP channel this long after they told their first
    /// capabilities
    pub opens_a2dp_during_sdp: Option<f32>,
    /// They refuse the PC's A2DP connections, and open A2DP themselves this
    /// long after the first
    pub refuses_a2dp_then_opens: Option<f32>,
    pub ends_link: Option<EndsLink>,
    /// They accept the first SUSPEND, then answer nothing for this long: the
    /// link times out. Then they connect to the PC
    pub hangs_after_suspend: Option<f32>,
    /// They open RFCOMM's channel the moment a link is encrypted
    pub opens_rfcomm_on_encryption: bool,
    /// Requests for a channel get no answer before the link is encrypted
    pub ignores_channels_until_encrypted: bool,
    /// The first channel is accepted, but they never configure it
    pub leaves_first_channel_unconfigured: bool,
    /// They forget the PC, and the key of its pairing, once a link ended
    pub forgets_the_pc: bool,
    /// Before they accept OPEN they reject a DISCOVER nobody sent
    pub stray_reject: bool,
}

/// When the PC does this, they end the link
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndsLink {
    /// It closed the A2DP connection they opened, and opens its own
    Replaced,
    /// It asks for A2DP on a link on which it had closed it
    Reopening,
    /// The same, but once that connection is open
    Reopened,
}

/// Their buttons (AVRCP), pressed three seconds after the PC connects to
/// them
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Buttons {
    pub button: Button,
    pub presses: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Play,
    FastForward,
}

/// The hands-free service. Voice needs an adapter that has it
/// (`--sco-buffers` of `bluecaster-emu`)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HandsFree {
    /// The first command comes in one frame with the first credits, whether
    /// or not the PC gave any
    pub early: bool,
    /// The best codec they have, with all before it. With CVSD alone they do
    /// not negotiate one
    pub codec: VoiceCodec,
    /// The microphone has speech and a steady noise (crate::speech), not a
    /// tone. Over CVSD alone
    pub speech: bool,
}

/// The codecs of the Hands-Free Profile
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceCodec {
    #[default]
    Cvsd,
    Msbc,
    Lc3Swb,
}

impl VoiceCodec {
    const ALL: [VoiceCodec; 3] = [VoiceCodec::Cvsd, VoiceCodec::Msbc, VoiceCodec::Lc3Swb];

    /// In commands (HFP 1.9, Appendix B)
    pub fn number(self) -> u8 {
        match self {
            VoiceCodec::Cvsd => 1,
            VoiceCodec::Msbc => 2,
            VoiceCodec::Lc3Swb => 3,
        }
    }

    pub fn of(number: &str) -> Option<VoiceCodec> {
        VoiceCodec::ALL.into_iter().find(|codec| codec.number().to_string() == number)
    }

    pub fn name(self) -> &'static str {
        match self {
            VoiceCodec::Cvsd => "cvsd",
            VoiceCodec::Msbc => "msbc",
            VoiceCodec::Lc3Swb => "lc3swb",
        }
    }
}

/// The PC they know, and what its adapter does wrong or meets with while it
/// is tested with them. Times are in seconds
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Pc {
    pub address: String,
    /// On the link that they open once switched on again, authentication
    /// collides with theirs
    pub authentication_collides: bool,
    /// On the link that they open, the PC's encryption collides with theirs;
    /// they encrypt the link this much later
    pub encryption_collides: Option<f32>,
    /// A role switch is accepted and never happens
    pub role_switch_silent: bool,
    /// Read Remote Version Information gets no answer
    pub remote_version_silent: bool,
    /// Read Failed Contact Counter is refused as unknown
    pub no_contact_counter: bool,
    /// A link goes down this much after the PC ends it
    pub disconnects_late: Option<f32>,
    /// The PC is told this late that a link is encrypted
    pub encryption_told_late: Option<f32>,
    /// Write Link Policy Settings is answered this late, and until then the
    /// adapter takes no other command
    pub link_policy_late: Option<f32>,
    /// The PC's first page is refused, as they page it at the same time
    pub pages_cross: bool,
}

impl Default for Pc {
    fn default() -> Pc {
        Pc {
            address: "00:A2:D0:00:00:01".into(),
            authentication_collides: false,
            encryption_collides: None,
            role_switch_silent: false,
            remote_version_silent: false,
            no_contact_counter: false,
            disconnects_late: None,
            encryption_told_late: None,
            link_policy_late: None,
            pages_cross: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sbc {
    /// Whether it lists dual channel
    pub dual_channel: bool,
    /// It lists dual channel and refuses a configuration with it
    pub refuses_dual_channel: bool,
    pub max_bitpool: u8,
}

impl Default for Sbc {
    fn default() -> Sbc {
        Sbc { dual_channel: true, refuses_dual_channel: false, max_bitpool: 53 }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AptxAdaptive {
    /// The second generation (R2)
    pub second: bool,
    /// The sample rates in place of its own: bits 3 to 7
    pub rates: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceId {
    /// Who gave the vendor its number: 1 Bluetooth SIG, 2 USB
    pub source: u16,
    pub vendor: u16,
    pub product: u16,
}

/// LE keys made while pairing over BR/EDR
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LeKeys {
    /// Offered from this connection on, the first is 1
    pub from_connection: u32,
    pub answer: LeKeyAnswer,
    /// The identity is the classic address, not a random one
    pub public_identity: bool,
}

impl Default for LeKeys {
    fn default() -> LeKeys {
        LeKeys { from_connection: 1, answer: LeKeyAnswer::Give, public_identity: false }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeKeyAnswer {
    Give,
    Refuse,
    /// No answer at all
    Ignore,
}

/// Pairing over LE by headphones that also have BR/EDR
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LePairing {
    /// Both sides make a link key from the LE one
    pub link_key: bool,
    /// With the function h7 (CT2)
    pub h7: bool,
    /// The link key they go on using all the same, 32 hex digits in the order
    /// of HCI
    pub keeps_link_key: Option<String>,
}

/// The GATT services at the classic address
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LowEnergy {
    /// LE Audio, which the advertisements do not mention
    LeAudio,
    /// Only the battery
    Battery,
    /// The control service of TOZO's earbuds
    Tozo,
}

/// The service of a maker's app, with its state at the start
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Maker {
    Huawei(Huawei),
    Oppo(Oppo),
    Vivo(Vivo),
    Sony(Sony),
    Nothing(Nothing),
    Soundcore(Soundcore),
    Earfun(Earfun),
    Airpods(Airpods),
}

impl Maker {
    /// The Device ID its earbuds have
    pub fn device_id(&self) -> DeviceId {
        let (vendor, product) = match self {
            Maker::Huawei(_) => (0x027D, 0x0001),
            Maker::Oppo(_) => (0x079A, 0x0001),
            Maker::Vivo(_) => (0x0837, 0x0001),
            Maker::Sony(_) => (0x012D, 0x0001),
            Maker::Nothing(_) => (0x0CCB, 0x0001),
            Maker::Soundcore(_) => (0x0CC2, 0x0001),
            Maker::Earfun(_) => (0x0D72, 0x0001),
            Maker::Airpods(_) => (0x004C, 0x2014),
        };
        DeviceId { source: 1, vendor, product }
    }
}

/// LDAC is listed from the connection after "sound quality first" was written
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Huawei {
    /// "Sound quality first" is on already
    pub quality: bool,
    /// The link ends at the write
    pub drops_link: bool,
    pub silent: bool,
    /// The write is taken, but LDAC is never listed
    pub no_ldac: bool,
    /// The service is on this RFCOMM channel and has no SDP record
    pub unlisted_channel: Option<u8>,
    /// Battery, noise control, equalizer and dual connection are served, too
    pub all_settings: bool,
}

/// LHDC V5 is listed with a limit of 400 kbps until Hi-Res is asked for
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Oppo {
    /// Hi-Res is on already
    pub hi_res: bool,
    pub drops_link: bool,
    pub product: u32,
    /// Writes are taken, but the limit stays
    pub keeps_limit: bool,
    pub spatial_audio: bool,
    /// The codec can be written, too
    pub codec_write: bool,
    /// No setting can be written
    pub no_write: bool,
    /// Battery, noise control and equalizer can be read
    pub all_settings: bool,
}

impl Default for Oppo {
    fn default() -> Oppo {
        Oppo {
            hi_res: false,
            drops_link: false,
            product: 0x068C10,
            keeps_limit: false,
            spatial_audio: false,
            codec_write: false,
            no_write: false,
            all_settings: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Vivo {
    pub game_mode: bool,
    pub drops_link: bool,
    /// Game mode goes off with the classic link
    pub forgets_game_mode: bool,
    /// Game mode on: they advertise LE Audio
    pub advertises_le_audio: bool,
}

/// LDAC is listed while the connection mode is "sound quality"
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sony {
    /// The protocol of older models
    pub first_generation: bool,
    /// The connection mode is "sound quality" already
    pub quality: bool,
    pub silent: bool,
    pub no_ldac: bool,
    /// A new mode has to be confirmed, and they restart for it
    pub restarts: bool,
    /// Noise control is served, too (second generation)
    pub noise_control: bool,
    /// Equalizer and multipoint are served, too (second generation)
    pub equalizer: bool,
}

/// LDAC and LHDC V5 are listed while the codec setting has them
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Nothing {
    /// 0 neither, 1 LHDC V5, 2 LDAC
    pub setting: u8,
    pub model: u16,
    pub silent: bool,
    pub no_codec: bool,
    pub restarts: bool,
}

impl Default for Nothing {
    fn default() -> Nothing {
        Nothing { setting: 0, model: 0xB171, silent: false, no_codec: false, restarts: false }
    }
}

/// LDAC is listed while its setting is on
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Soundcore {
    pub ldac: bool,
    pub model: SoundcoreModel,
    pub silent: bool,
    /// Reading the setting itself is refused
    pub refuses_read: bool,
    pub no_ldac: bool,
    pub restarts: bool,
}

impl Default for Soundcore {
    fn default() -> Soundcore {
        let model = SoundcoreModel::B3947;
        Soundcore { ldac: false, model, silent: false, refuses_read: false, no_ldac: false, restarts: false }
    }
}

/// The models differ in where they tell the LDAC setting
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SoundcoreModel {
    /// Answers a read of the setting itself
    B3947,
    /// Only in the state of everything
    B3035,
    /// Has no LDAC
    B3959,
    /// Nowhere
    B3999,
}

/// The codec setting alone decides which of LDAC, aptX, aptX HD and aptX
/// Adaptive are listed
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Earfun {
    /// 0x00 stable, 0x01 aptX, 0x03 aptX Adaptive, 0x08 LDAC
    pub setting: u8,
    pub silent: bool,
    pub no_ldac: bool,
    pub restarts: bool,
    /// Firmware version, noise control and multipoint can be read
    pub noise_control: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Airpods {
    pub model: AirpodsModel,
    /// They open the channel themselves and take none
    pub opens_channel: bool,
    /// A connect gets no answer
    pub silent_connect: bool,
    pub refuses_adaptive: bool,
}

impl Default for Airpods {
    fn default() -> Airpods {
        let model = AirpodsModel::Pro2;
        Airpods { model, opens_channel: false, silent_connect: false, refuses_adaptive: false }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AirpodsModel {
    /// Off, noise cancellation, transparency and adaptive
    Pro2,
    /// Without adaptive
    Pro,
    /// Without listening modes
    Plain,
    /// Like `Pro`, with a model number nobody knows yet
    New,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_names_only_what_differs() {
        let read = |text| serde_json::from_str::<Description>(text);
        assert_eq!(read("{}").unwrap(), Description::default());
        let sony = read(r#"{"codecs": ["sbc", "aptxhd"], "maker": {"sony": {"restarts": true}}}"#).unwrap();
        let maker = Maker::Sony(Sony { restarts: true, ..Sony::default() });
        assert_eq!(sony.codecs, Some(vec![Codec::Sbc, Codec::AptxHd]));
        assert_eq!(sony.maker, Some(maker));
        let again = serde_json::to_string(&sony).unwrap();
        assert_eq!(read(&again).unwrap(), sony);
        for wrong in [r#"{"codec": ["sbc"]}"#, r#"{"maker": {"sony": {"restart": true}}}"#, r#"{"codecs": ["mp3"]}"#] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
    }
}
