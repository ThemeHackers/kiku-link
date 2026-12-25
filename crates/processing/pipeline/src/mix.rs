//! The matrix mixer (crate spatial-matrix) under the name it has here, and
//! which outputs it has for the channels of an LE Audio stream.

use le_stream::plan::ChannelSource;

pub use spatial_matrix::*;

/// The mixer's outputs for the channels a stream sends (`speakers`: it
/// mixes the four lanes, else only the fronts)
pub fn outputs_for(sources: impl Iterator<Item = ChannelSource>, speakers: bool) -> Outputs {
    if !speakers {
        return Outputs::Front;
    }
    let (mut center, mut mono_sub, mut sub, mut rear) = (false, false, false, false);
    for s in sources {
        center |= s == ChannelSource::Center;
        mono_sub |= s == ChannelSource::SubMono;
        sub |= s.is_sub();
        rear |= s.is_rear();
    }
    match (center, mono_sub, sub) {
        (true, _, _) if rear => Outputs::Surround,
        // A half of 5.1 on two adapters: its front (no subwoofer), or its
        // rear and subwoofer
        (true, false, _) => Outputs::Surround,
        (false, true, _) if rear => Outputs::Surround,
        (true, _, _) => Outputs::Center,
        (_, true, _) => Outputs::SubMono,
        (_, _, true) => Outputs::Sub,
        _ => Outputs::Rear,
    }
}

/// The outputs of the mixer of `handle` for `sources`: 5.1's for a half of
/// 5.1 ([`MixHandle::set_half`]), else [`outputs_for`]
pub fn stream_outputs(handle: &MixHandle, sources: impl Iterator<Item = ChannelSource>, speakers: bool) -> Outputs {
    if speakers && handle.is_half() { Outputs::Surround } else { outputs_for(sources, speakers) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::le::LANES;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 2e-3
    }

    #[test]
    fn auto_matches_the_downmix_and_the_speaker_matrix() {
        let s = MixSettings::default();
        // 5.1 to stereo: as the downmix (centre -3 dB, LFE -6 dB, back -3 dB)
        let m = effective_matrix(6, 0x3F, Outputs::Front, &s);
        let f = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6];
        let lanes = |m: &Matrix, f: &[f32], cols: &[usize]| -> [f32; LANES] {
            std::array::from_fn(|l| f.iter().zip(cols).map(|(x, &c)| x * m[l][c]).sum())
        };
        let cols = [0, 1, 2, 3, 4, 5];
        let (dl, dr) = crate::le::downmix(&f);
        let out = lanes(&m, &f, &cols);
        assert!(close(out[0], dl) && close(out[1], dr), "{out:?} vs {dl} {dr}");
        assert_eq!((out[2], out[3]), (0.0, 0.0));
        // 5.1 to four outputs: as speaker_matrix (its centre and LFE lanes
        // are not outputs of four)
        let m = effective_matrix(6, 0x3F, Outputs::Rear, &s);
        let (sm, _) = crate::le::speaker_matrix(6, 0x3F);
        for l in 0..4 {
            for i in 0..6 {
                assert!(close(m[l][cols[i]], sm[l][i]), "lane {l} input {i}");
            }
        }
        // Stereo source, rear outputs: the rear plays the front
        let m = effective_matrix(2, 0x3, Outputs::Rear, &s);
        assert_eq!((m[2], m[3]), (m[0], m[1]));
        // Mono: everywhere
        let m = effective_matrix(1, 0x4, Outputs::Rear, &s);
        assert!(m.iter().all(|row| row[2] == 1.0));
    }

    /// Each half of 5.1 on two adapters mixes the six outputs (it sends
    /// its own three)
    #[test]
    fn a_half_of_surround_mixes_six_outputs() {
        use ChannelSource::*;
        let of = |s: &[ChannelSource]| outputs_for(s.iter().copied(), true);
        assert_eq!(of(&[Left, Right, Center]), Outputs::Surround);
        assert_eq!(of(&[SubMono, RearLeft, RearRight]), Outputs::Surround);
        assert_eq!(of(&[SubMono, Left, Right, Center]), Outputs::Center);
        assert_eq!(of(&[SubMono, Left, Right]), Outputs::SubMono);
    }

    /// A half of 5.1 on two adapters mixes 5.1's outputs, whatever few it
    /// sends
    #[test]
    fn a_half_of_surround_on_its_handle_has_six_outputs() {
        use ChannelSource::*;
        let h = MixHandle::default();
        assert_eq!(stream_outputs(&h, [SubMono, Center].into_iter(), true), Outputs::Center);
        h.set_half(true);
        assert_eq!(stream_outputs(&h, [SubMono, Center].into_iter(), true), Outputs::Surround);
        assert_eq!(stream_outputs(&h, [Left, Right, RearLeft, RearRight].into_iter(), true), Outputs::Surround);
    }
}
