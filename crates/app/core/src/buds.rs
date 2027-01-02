//! What the headphone makers' protocols report ([`crate::vendor::status`])
//! as the types the window gets, and the modes it asks for as theirs.

use crate::vendor::status;

/// The earbuds' state for the window
pub(crate) fn to_ipc(b: status::BudsStatus) -> ipc::BudsStatus {
    // Every field named: a new one does not compile until it is passed on
    let status::BudsStatus {
        left,
        right,
        case,
        noise,
        noise_modes,
        read_only,
        multipoint,
        eq,
        ear,
        low_latency,
        firmware,
        ldac,
        wear_detection,
        sleep_mode,
        eq_preset,
        noise_raw,
        source,
        le_quality,
    } = b;
    ipc::BudsStatus {
        left: left.map(battery),
        right: right.map(battery),
        case: case.map(battery),
        noise: noise.map(mode_to_ipc),
        noise_modes: noise_modes.into_iter().map(mode_to_ipc).collect(),
        read_only,
        multipoint,
        eq: eq.map(equalizer),
        ear: ear.into_iter().map(ear_state).collect(),
        low_latency,
        firmware,
        ldac,
        wear_detection,
        sleep_mode,
        eq_preset,
        noise_raw,
        source,
        le_quality: le_quality.map(|status::LeQualityStatus { mode, modes }| ipc::LeQualityStatus {
            mode: quality_to_ipc(mode),
            modes: modes.into_iter().map(quality_to_ipc).collect(),
        }),
    }
}

fn quality_to_ipc(q: status::LeQuality) -> ipc::LeQuality {
    match q {
        status::LeQuality::HighReliability => ipc::LeQuality::HighReliability,
        status::LeQuality::LowLatency => ipc::LeQuality::LowLatency,
        status::LeQuality::LowLatencyLimitedEq => ipc::LeQuality::LowLatencyLimitedEq,
    }
}

pub(crate) fn quality_from_ipc(q: ipc::LeQuality) -> status::LeQuality {
    match q {
        ipc::LeQuality::HighReliability => status::LeQuality::HighReliability,
        ipc::LeQuality::LowLatency => status::LeQuality::LowLatency,
        ipc::LeQuality::LowLatencyLimitedEq => status::LeQuality::LowLatencyLimitedEq,
    }
}

fn battery(status::BudBattery { percent, charging }: status::BudBattery) -> ipc::BudBattery {
    ipc::BudBattery { percent, charging }
}

fn equalizer(status::EqStatus { presets, preset, bands, gains }: status::EqStatus) -> ipc::EqStatus {
    let bands =
        bands.into_iter().map(|status::EqBand { hz, min, max, step }| ipc::EqBand { hz, min, max, step }).collect();
    ipc::EqStatus { presets, preset, bands, gains }
}

fn ear_state(e: status::EarState) -> ipc::EarState {
    match e {
        status::EarState::InEar => ipc::EarState::InEar,
        status::EarState::OutOfEar => ipc::EarState::OutOfEar,
        status::EarState::InCase => ipc::EarState::InCase,
    }
}

pub(crate) fn mode_to_ipc(m: status::NoiseMode) -> ipc::NoiseMode {
    match m {
        status::NoiseMode::Off => ipc::NoiseMode::Off,
        status::NoiseMode::NoiseCancellation => ipc::NoiseMode::NoiseCancellation,
        status::NoiseMode::Transparency => ipc::NoiseMode::Transparency,
        status::NoiseMode::Adaptive => ipc::NoiseMode::Adaptive,
    }
}

pub(crate) fn mode_from_ipc(m: ipc::NoiseMode) -> status::NoiseMode {
    match m {
        ipc::NoiseMode::Off => status::NoiseMode::Off,
        ipc::NoiseMode::NoiseCancellation => status::NoiseMode::NoiseCancellation,
        ipc::NoiseMode::Transparency => status::NoiseMode::Transparency,
        ipc::NoiseMode::Adaptive => status::NoiseMode::Adaptive,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_crosses_whole() {
        let b = status::BudsStatus {
            left: Some(status::BudBattery { percent: 70, charging: false }),
            right: Some(status::BudBattery { percent: 80, charging: true }),
            case: None,
            noise: Some(status::NoiseMode::Adaptive),
            noise_modes: vec![status::NoiseMode::Off, status::NoiseMode::Adaptive],
            read_only: true,
            multipoint: Some(false),
            eq: Some(status::EqStatus {
                presets: vec!["Flat".into()],
                preset: Some(0),
                bands: vec![status::EqBand { hz: 100, min: -60, max: 50, step: 10 }],
                gains: vec![20],
            }),
            ear: vec![status::EarState::InEar, status::EarState::InCase],
            low_latency: Some(true),
            firmware: Some("1.0".into()),
            ldac: Some(true),
            wear_detection: Some(false),
            sleep_mode: Some(false),
            eq_preset: Some(2),
            noise_raw: Some([1, 2, 3]),
            source: Some("gatt".into()),
            le_quality: Some(status::LeQualityStatus {
                mode: status::LeQuality::HighReliability,
                modes: vec![status::LeQuality::HighReliability, status::LeQuality::LowLatencyLimitedEq],
            }),
        };
        // The same names and values on both sides
        assert_eq!(format!("{:?}", to_ipc(b.clone())), format!("{b:?}"));
    }

    #[test]
    fn a_mode_comes_back_as_it_went() {
        use ipc::NoiseMode::*;
        for m in [Off, NoiseCancellation, Transparency, Adaptive] {
            assert_eq!(mode_to_ipc(mode_from_ipc(m)), m);
        }
        for q in [ipc::LeQuality::HighReliability, ipc::LeQuality::LowLatency, ipc::LeQuality::LowLatencyLimitedEq] {
            assert_eq!(quality_to_ipc(quality_from_ipc(q)), q);
        }
    }
}
