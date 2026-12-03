use std::path::{Path, PathBuf};

use crate::{SynthesisEngine, SynthesisResult};

use super::model::{KokoroError, KokoroModel, SAMPLE_RATE};
use super::phonemizer::EspeakConfig;

/// Parameters for configuring a Kokoro synthesis request.
#[derive(Debug, Clone)]
pub struct KokoroInferenceParams {
    /// Voice name (e.g. `"af_heart"`, `"bf_emma"`, `"jf_alpha"`).
    pub voice: String,
    /// Speech speed multiplier. Range: 0.5–2.0, default 1.0. Kokoro always
    /// renders at 1.0 and the audio is time-stretched to this speed, because
    /// Kokoro's own speed control distorts phoneme timing.
    pub speed: f32,
}

impl Default for KokoroInferenceParams {
    fn default() -> Self {
        Self {
            voice: "af_heart".to_string(),
            speed: 1.0,
        }
    }
}

/// Kokoro text-to-speech engine.
///
/// Uses the Kokoro-82M ONNX model for high-quality, fast TTS with support
/// for 9 languages. Requires espeak-ng for phonemization.
///
/// # Quick Start
///
/// ```rust,no_run
/// use tts_rs::{SynthesisEngine, engines::kokoro::KokoroEngine};
/// use std::path::PathBuf;
///
/// // Uses system espeak-ng from PATH
/// let mut engine = KokoroEngine::new();
/// engine.load_model(&PathBuf::from("models/kokoro"))?;
/// let result = engine.synthesize("Hello, world!", None)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Bundled espeak-ng
///
/// ```rust,no_run
/// use tts_rs::engines::kokoro::KokoroEngine;
/// use std::path::PathBuf;
///
/// // Point to a bundled espeak-ng binary and data directory
/// let engine = KokoroEngine::with_espeak(
///     Some(PathBuf::from("/app/resources/espeak-ng/espeak-ng")),
///     Some(PathBuf::from("/app/resources/espeak-ng-data")),
/// );
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct KokoroEngine {
    model: Option<KokoroModel>,
    model_path: Option<PathBuf>,
    espeak: EspeakConfig,
}

impl Default for KokoroEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl KokoroEngine {
    /// Create a new engine that uses `espeak-ng` from PATH.
    pub fn new() -> Self {
        Self {
            model: None,
            model_path: None,
            espeak: EspeakConfig::default(),
        }
    }

    /// Create a new engine with explicit espeak-ng binary and data paths.
    ///
    /// Use this when bundling espeak-ng with your application. Either path
    /// can be `None` to fall back to the system default.
    pub fn with_espeak(bin_path: Option<PathBuf>, data_path: Option<PathBuf>) -> Self {
        Self {
            model: None,
            model_path: None,
            espeak: EspeakConfig {
                bin_path,
                data_path,
            },
        }
    }

    /// List all available voice names (requires model to be loaded).
    pub fn list_voices(&self) -> Vec<&str> {
        self.model
            .as_ref()
            .map(|m| m.list_voices())
            .unwrap_or_default()
    }
}

impl Drop for KokoroEngine {
    fn drop(&mut self) {
        self.unload_model();
    }
}

impl SynthesisEngine for KokoroEngine {
    type SynthesisParams = KokoroInferenceParams;
    type ModelParams = ();

    fn load_model_with_params(
        &mut self,
        model_path: &Path,
        _params: Self::ModelParams,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let model = KokoroModel::load(model_path)?;
        self.model = Some(model);
        self.model_path = Some(model_path.to_path_buf());
        Ok(())
    }

    fn unload_model(&mut self) {
        self.model = None;
        self.model_path = None;
    }

    fn synthesize(
        &mut self,
        text: &str,
        params: Option<Self::SynthesisParams>,
    ) -> Result<SynthesisResult, Box<dyn std::error::Error>> {
        let model = self.model.as_mut().ok_or(KokoroError::ModelNotLoaded)?;

        let p = params.unwrap_or_default();
        let mut samples = model.synthesize_text(text, &p.voice, 1.0, &self.espeak)?;
        if p.speed != 1.0 {
            samples = time_stretch(samples, p.speed)?;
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
