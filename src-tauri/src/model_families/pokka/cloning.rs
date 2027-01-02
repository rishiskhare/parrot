//! Cloning a voice from a recording.

use std::path::Path;

use pokka_core::{mimi::MimiEncoder, vad_pack_voice, SAMPLE_RATE};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

/// The most speech that Pokka learns a voice from.
pub const MAX_SPEECH_SECONDS: f32 = 10.0;
/// The least speech that Pokka recommends.
pub const MIN_SPEECH_SECONDS: f32 = 5.0;
/// The sample rate of the audio that Pokka learns a voice from.
pub const SPEECH_SAMPLE_RATE: u32 = SAMPLE_RATE as u32;

/// The level that speech is brought to. Pokka copies the loudness of a
/// recording, and takes the quiet parts of a quiet one for silence.
const SPEECH_LEVEL: f32 = 0.15;
/// Below this level (-60 dB), a recording is silent.
const SILENCE_LEVEL: f32 = 0.001;
/// How many times louder speech is than the pauses between words (20 dB). Noise
/// alone varies less, and speech in more noise than this gives a bad voice.
const MIN_CONTRAST: f32 = 10.0;

/// The speech in a mono recording, up to [`MAX_SPEECH_SECONDS`], at an even
/// level and without long pauses. Empty if there is no clear speech.
pub fn extract_speech(recording: &[f32], sample_rate: u32) -> Result<Vec<f32>, String> {
    // Some microphones send zeros until they're on, which aren't a pause.
    let start = recording.iter().position(|sample| *sample != 0.0);
    let mut samples = resample(&recording[start.unwrap_or(recording.len())..], sample_rate)?;

    // The level of each 10 ms, from quiet to loud.
    let mut levels: Vec<f32> = samples
        .as_chunks::<{ SAMPLE_RATE / 100 }>()
        .0
        .iter()
        .map(|part| (part.iter().map(|s| s * s).sum::<f32>() / part.len() as f32).sqrt())
        .collect();
    if levels.is_empty() {
        return Ok(Vec::new());
    }
    levels.sort_by(f32::total_cmp);
    let pauses = levels[levels.len() / 10];
    let speech = levels[levels.len() * 95 / 100];
    if speech < SILENCE_LEVEL || speech < pauses * MIN_CONTRAST {
        return Ok(Vec::new());
    }

    for sample in &mut samples {
        *sample = (*sample * SPEECH_LEVEL / speech).clamp(-1.0, 1.0);
    }
    let max_samples = (MAX_SPEECH_SECONDS * SAMPLE_RATE as f32) as usize;
    Ok(vad_pack_voice(&samples, max_samples))
}

fn resample(samples: &[f32], sample_rate: u32) -> Result<Vec<f32>, String> {
    if sample_rate == SPEECH_SAMPLE_RATE || samples.is_empty() {
        return Ok(samples.to_vec());
    }
    let input = InterleavedSlice::new(samples, 1, samples.len()).map_err(|e| e.to_string())?;
    Fft::<f32>::new(sample_rate as usize, SAMPLE_RATE, 1024, 1, FixedSync::Both)
        .map_err(|e| e.to_string())?
        .process_all(&input, samples.len(), None)
        .map(|output| output.take_data())
        .map_err(|e| e.to_string())
}

/// Turns speech from [`extract_speech`] into a voice. Every Pokka model has the
/// same voice encoder, so the voice works with all of them. The encoder takes
/// about 100 MB of memory, which is free again afterwards.
pub fn encode_voice(model_dir: &Path, speech: &[f32]) -> Result<Vec<f32>, String> {
    MimiEncoder::from_file(model_dir.join(super::WEIGHTS))?.encode(speech)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Half-second words with half-second pauses, in some noise.
    fn words(seconds: usize, sample_rate: u32, level: f32, noise: f32) -> Vec<f32> {
        let mut random = 1_u32;
        (0..seconds * sample_rate as usize)
            .map(|i| {
                random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (random as f32 / u32::MAX as f32 - 0.5) * noise;
                let time = i as f32 / sample_rate as f32;
                let tone = (time * 200.0 * std::f32::consts::TAU).sin() * level;
                noise + if time.fract() < 0.5 { tone } else { 0.0 }
            })
            .collect()
    }

    fn seconds(speech: &[f32]) -> f32 {
        speech.len() as f32 / SAMPLE_RATE as f32
    }

    fn peak(speech: &[f32]) -> f32 {
        speech.iter().fold(0.0, |peak, s| s.abs().max(peak))
    }

    #[test]
    fn finds_the_same_speech_at_every_level_and_sample_rate() {
        for (sample_rate, level) in [(24_000, 0.3), (48_000, 0.01), (44_100, 0.9), (16_000, 0.3)] {
            let recording = words(8, sample_rate, level, level / 100.0);
            let speech = extract_speech(&recording, sample_rate).unwrap();
            let case = format!("{sample_rate} Hz, level {level}");
            // Each half-second word keeps 120 ms of the pause on each side.
            let found = seconds(&speech);
            assert!((5.0..6.5).contains(&found), "{case}: {found} s");
            // A sine's peak is 1.41 times its level.
            let peak = peak(&speech);
            assert!((0.18..0.25).contains(&peak), "{case}: peak {peak}");
        }
    }

    #[test]
    fn keeps_at_most_ten_seconds() {
        let speech = extract_speech(&words(25, 24_000, 0.3, 0.001), 24_000).unwrap();
        assert_eq!(seconds(&speech), MAX_SPEECH_SECONDS);
    }

    #[test]
    fn finds_no_speech_in_silence_or_noise() {
        let silence = vec![0.0; 48_000];
        let noise = words(5, 48_000, 0.0, 0.1);
        // As from a microphone that takes a second to start.
        let late_noise = [silence.clone(), noise.clone()].concat();
        let noisy_speech = words(5, 48_000, 0.1, 0.2);
        for recording in [Vec::new(), silence, noise, late_noise, noisy_speech] {
            assert!(extract_speech(&recording, 48_000).unwrap().is_empty());
        }
    }
}
