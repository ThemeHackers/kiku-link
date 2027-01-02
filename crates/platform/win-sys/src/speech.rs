//! Text spoken by Windows' own voices (Windows.Media.SpeechSynthesis), as a
//! WAVE file: an Auracast receiver says the channel it plays.

use windows::Media::SpeechSynthesis::SpeechSynthesizer;
use windows::Storage::Streams::DataReader;
use windows::core::HSTRING;

/// `text` spoken by a voice of `lang` ("ru", "pt-BR"; the first voice of
/// its language, else Windows' default voice). Err: why not (no voices).
pub fn speak(text: &str, lang: &str) -> Result<Vec<u8>, String> {
    crate::com::keep_mta();
    let e = |what: &str, err: windows::core::Error| format!("{what}: {err}");
    let synth = SpeechSynthesizer::new().map_err(|err| e("no speech synthesis", err))?;
    let prefix = lang.split('-').next().unwrap_or(lang).to_ascii_lowercase();
    if let Ok(voices) = SpeechSynthesizer::AllVoices() {
        let voices: Vec<_> =
            voices.into_iter().map(|v| (v.Language().map(|l| l.to_string()).unwrap_or_default(), v)).collect();
        let voice = voices
            .iter()
            .find(|(l, _)| l.eq_ignore_ascii_case(lang))
            .or_else(|| voices.iter().find(|(l, _)| l.to_ascii_lowercase().starts_with(&prefix)))
            .map(|(_, v)| v);
        if let Some(v) = voice {
            let _ = synth.SetVoice(v);
        }
    }
    let stream = synth
        .SynthesizeTextToStreamAsync(&HSTRING::from(text))
        .and_then(|op| op.join())
        .map_err(|err| e("speech not made", err))?;
    let size = u32::try_from(stream.Size().map_err(|err| e("speech size", err))?).map_err(|_| "speech too long")?;
    let input = stream.GetInputStreamAt(0).map_err(|err| e("speech stream", err))?;
    let reader = DataReader::CreateDataReader(&input).map_err(|err| e("speech reader", err))?;
    reader.LoadAsync(size).and_then(|op| op.join()).map_err(|err| e("speech not read", err))?;
    let mut wav = vec![0u8; size as usize];
    reader.ReadBytes(&mut wav).map_err(|err| e("speech not read", err))?;
    Ok(wav)
}
