use std::path::Path;

use super::model::{KokoroError, KokoroModel, SAMPLE_RATE};
use super::phonemizer::EspeakConfig;
use crate::model_families::{SpeechEngine, SynthesisResult};

/// A loaded Kokoro model, ready to synthesize.
pub struct KokoroEngine {
    model: KokoroModel,
    espeak: EspeakConfig,
}

impl KokoroEngine {
    pub fn load(model_dir: &Path, espeak: EspeakConfig) -> Result<Self, KokoroError> {
        Ok(Self {
            model: KokoroModel::load(model_dir)?,
            espeak,
        })
    }
}

impl SpeechEngine for KokoroEngine {
    fn list_voices(&self) -> Vec<String> {
        self.model
            .list_voices()
            .into_iter()
            .map(String::from)
            .collect()
    }

    fn default_voice(&self) -> String {
        "af_heart".to_string()
    }

    fn synthesize(
        &mut self,
        text: &str,
        voice: &str,
        speed: f32,
    ) -> Result<SynthesisResult, String> {
        // Kokoro renders at 1.0 and other speeds are time-stretched, because
        // Kokoro's own speed control distorts phoneme timing.
        let mut samples = self
            .model
            .synthesize_text(text, voice, 1.0, &self.espeak)
            .map_err(|e| e.to_string())?;
        if speed != 1.0 {
            samples = time_stretch(samples, speed).map_err(|e| e.to_string())?;
        }
        Ok(SynthesisResult {
            samples,
            sample_rate: SAMPLE_RATE,
        })
    }
}

/// Change the tempo of mono audio by `tempo` without changing its pitch (WSOLA).
/// Audio too short for one analysis frame is returned unchanged.
fn time_stretch(samples: Vec<f32>, tempo: f32) -> Result<Vec<f32>, wsola::Error> {
    let mut stretcher = wsola::TimeStretch::new(
        std::num::NonZeroU32::new(SAMPLE_RATE).expect("sample rate is non-zero"),
        std::num::NonZeroU16::MIN,
    )?;
    stretcher.set_tempo(tempo);
    stretcher.push(&samples);
    stretcher.set_draining();
    let mut out = Vec::with_capacity((samples.len() as f32 / tempo) as usize);
    let mut buf = vec![0.0; stretcher.min_output_buff_size()];
    loop {
        match stretcher.pull(&mut buf) {
            Ok(0) | Err(wsola::Error::NotEnoughInput) => break,
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) => return Err(e),
        }
    }
    Ok(if out.is_empty() { samples } else { out })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(seconds: f32) -> Vec<f32> {
        let len = (SAMPLE_RATE as f32 * seconds) as usize;
        (0..len)
            .map(|i| (i as f32 * 220.0 * std::f32::consts::TAU / SAMPLE_RATE as f32).sin())
            .collect()
    }

    #[test]
    fn time_stretch_halves_duration_at_2x() {
        let out = time_stretch(sine(1.0), 2.0).unwrap();
        let seconds = out.len() as f32 / SAMPLE_RATE as f32;
        assert!((seconds - 0.5).abs() <= 0.01, "got {seconds}s");
    }

    #[test]
    fn time_stretch_doubles_duration_at_half_speed() {
        let out = time_stretch(sine(1.0), 0.5).unwrap();
        let seconds = out.len() as f32 / SAMPLE_RATE as f32;
        assert!((seconds - 2.0).abs() <= 0.02, "got {seconds}s");
    }

    #[test]
    fn time_stretch_keeps_audio_too_short_to_stretch() {
        let input = sine(0.01);
        assert_eq!(time_stretch(input.clone(), 2.0).unwrap(), input);
    }
}
