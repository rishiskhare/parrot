use std::path::Path;

use super::languages::LanguageResources;
use super::model::{KokoroError, KokoroModel, SAMPLE_RATE};
use super::phonemizer::EspeakConfig;
use super::voices::describe_voices;
use crate::model_families::japanese_reader::Reader;
use crate::model_families::time_stretch::time_stretch;
use crate::model_families::{SpeechEngine, SynthesisResult, Voice};

/// A loaded Kokoro model, ready to synthesize.
pub struct KokoroEngine {
    model: KokoroModel,
    resources: LanguageResources,
}

impl KokoroEngine {
    pub fn load(model_dir: &Path, espeak: EspeakConfig) -> Result<Self, KokoroError> {
        Ok(Self {
            model: KokoroModel::load(model_dir)?,
            resources: LanguageResources {
                espeak,
                japanese: Reader::new(model_dir),
            },
        })
    }
}

impl SpeechEngine for KokoroEngine {
    fn list_voices(&self) -> Vec<Voice> {
        describe_voices(self.model.list_voices())
    }

    fn synthesize(
        &mut self,
        text: &str,
        voice: &str,
        speed: f32,
    ) -> Result<SynthesisResult, String> {
        // Kokoro renders at 1.0 and other speeds are time-stretched, because
        // Kokoro's own speed control distorts phoneme timing.
        let samples = self
            .model
            .synthesize_text(text, voice, 1.0, &self.resources)
            .map_err(|e| e.to_string())?;
        Ok(SynthesisResult {
            samples: time_stretch(samples, SAMPLE_RATE, speed)?,
            sample_rate: SAMPLE_RATE,
        })
    }
}
