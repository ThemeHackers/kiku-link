//! The audio formats both ends of a cable offer, and the kernel streaming GUIDs.

use core::mem::size_of;

use audio_driver_proto::cable::RATES;
use wdk_sys::GUID;

use crate::acx::{
    KSDATAFORMAT, KSDATAFORMAT__bindgen_ty_1, KSDATAFORMAT_WAVEFORMATEXTENSIBLE, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    WAVEFORMATEXTENSIBLE__bindgen_ty_1,
};

/// The last eight bytes most kernel streaming GUIDs share
const KS_NODE: [u8; 8] = [0xA3, 0xCC, 0x00, 0xA0, 0xC9, 0x22, 0x31, 0x96];
const KS_DIRECTION: [u8; 8] = [0xA3, 0xB9, 0x00, 0xA0, 0xC9, 0x22, 0x31, 0x96];
const MEDIA_SUBTYPE: [u8; 8] = [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71];

const fn guid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> GUID {
    GUID { Data1: data1, Data2: data2, Data3: data3, Data4: data4 }
}

// The headers define these with DEFINE_GUIDSTRUCT, which bindgen does not
// turn into values (ksmedia.h)
pub static KSCATEGORY_AUDIO: GUID = guid(0x6994_AD04, 0x93EF, 0x11D0, KS_NODE);
pub static KSCATEGORY_RENDER: GUID = guid(0x65E8_773E, 0x8F56, 0x11D0, KS_DIRECTION);
pub static KSCATEGORY_CAPTURE: GUID = guid(0x65E8_773D, 0x8F56, 0x11D0, KS_DIRECTION);
pub static KSCATEGORY_REALTIME: GUID =
    guid(0xEB11_5FFC, 0x10C8, 0x4964, [0x83, 0x1D, 0x6D, 0xCB, 0x02, 0xE6, 0xF2, 0x3F]);
pub static KSNODETYPE_SPEAKER: GUID =
    guid(0xDFF2_1CE1, 0xF70F, 0x11D0, [0xB9, 0x17, 0x00, 0xA0, 0xC9, 0x22, 0x31, 0x96]);
pub static KSNODETYPE_MICROPHONE: GUID =
    guid(0xDFF2_1BE1, 0xF70F, 0x11D0, [0xB9, 0x17, 0x00, 0xA0, 0xC9, 0x22, 0x31, 0x96]);
const KSDATAFORMAT_TYPE_AUDIO: GUID = guid(0x7364_7561, 0x0000, 0x0010, MEDIA_SUBTYPE);
const KSDATAFORMAT_SUBTYPE_PCM: GUID = guid(0x0000_0001, 0x0000, 0x0010, MEDIA_SUBTYPE);
const KSDATAFORMAT_SPECIFIER_WAVEFORMATEX: GUID =
    guid(0x0558_9F81, 0xC356, 0x11CE, [0xBF, 0x01, 0x00, 0xAA, 0x00, 0x55, 0x59, 0x5A]);

/// mmreg.h
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
/// SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT
const SPEAKER_STEREO: u32 = 0x3;

/// An integer PCM format, stereo
#[derive(Clone, Copy)]
struct Pcm {
    rate: u32,
    /// Bits that carry audio, at the top of the container
    valid_bits: u16,
    container_bits: u16,
}

/// Valid and container bits; the default first. 24 bits in 32-bit samples, so
/// that a 24-bit source keeps all of its bits.
const SAMPLES: [(u16, u16); 3] = [(24, 32), (16, 16), (32, 32)];

/// What a cable offers. The first format of a rate is the default.
static FORMATS: [KSDATAFORMAT_WAVEFORMATEXTENSIBLE; RATES.len() * SAMPLES.len()] = {
    let mut formats =
        [Pcm { rate: RATES[0], valid_bits: 24, container_bits: 32 }.ks_format(); RATES.len() * SAMPLES.len()];
    let mut i = 0;
    while i < formats.len() {
        let (valid_bits, container_bits) = SAMPLES[i % SAMPLES.len()];
        formats[i] = Pcm { rate: RATES[i / SAMPLES.len()], valid_bits, container_bits }.ks_format();
        i += 1;
    }
    formats
};

const CHANNELS: u16 = 2;

/// The formats of a cable that is limited to `rate`, or all of them. A rate
/// the driver does not know is no limit, so that a wrong value in the
/// registry does not leave a cable without formats.
pub fn offered(rate: Option<u32>) -> impl Iterator<Item = &'static KSDATAFORMAT_WAVEFORMATEXTENSIBLE> {
    let rate = rate.filter(|&rate| audio_driver_proto::cable::offers(rate));
    FORMATS.iter().filter(move |f| {
        // Copied out: the structure is packed
        let offered = f.WaveFormatExt.Format.nSamplesPerSec;
        rate.is_none_or(|rate| rate == offered)
    })
}

impl Pcm {
    const fn ks_format(self) -> KSDATAFORMAT_WAVEFORMATEXTENSIBLE {
        let block = CHANNELS * (self.container_bits / 8);
        KSDATAFORMAT_WAVEFORMATEXTENSIBLE {
            DataFormat: KSDATAFORMAT {
                __bindgen_anon_1: KSDATAFORMAT__bindgen_ty_1 {
                    FormatSize: size_of::<KSDATAFORMAT_WAVEFORMATEXTENSIBLE>() as u32,
                    Flags: 0,
                    SampleSize: 0,
                    Reserved: 0,
                    MajorFormat: KSDATAFORMAT_TYPE_AUDIO,
                    SubFormat: KSDATAFORMAT_SUBTYPE_PCM,
                    Specifier: KSDATAFORMAT_SPECIFIER_WAVEFORMATEX,
                },
            },
            WaveFormatExt: WAVEFORMATEXTENSIBLE {
                Format: WAVEFORMATEX {
                    wFormatTag: WAVE_FORMAT_EXTENSIBLE,
                    nChannels: CHANNELS,
                    nSamplesPerSec: self.rate,
                    nAvgBytesPerSec: self.rate * block as u32,
                    nBlockAlign: block,
                    wBitsPerSample: self.container_bits,
                    cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
                },
                Samples: WAVEFORMATEXTENSIBLE__bindgen_ty_1 { wValidBitsPerSample: self.valid_bits },
                dwChannelMask: SPEAKER_STEREO,
                SubFormat: KSDATAFORMAT_SUBTYPE_PCM,
            },
        }
    }
}
