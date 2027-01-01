//! Kokoro-82M: an ONNX model that speaks phonemes. `languages.rs` lists its
//! languages and how each one's text becomes phonemes: most use espeak-ng
//! (`phonemizer.rs`), while Japanese and Mandarin have their own modules. The
//! model's files are listed in the model catalog (`managers/model.rs`).

mod cjk_text;
mod engine;
mod japanese;
mod languages;
mod mandarin;
mod mandarin_numbers;
mod model;
mod phonemizer;
mod vocab;
mod voices;

use super::{LoadContext, ModelFamily, SpeechEngine};
use crate::managers::model::EngineType;
use engine::KokoroEngine;
pub use japanese::DICTIONARY as JAPANESE_DICTIONARY;
pub use languages::supported_languages;
use phonemizer::EspeakConfig;

pub struct Kokoro;

impl ModelFamily for Kokoro {
    fn engine_type(&self) -> EngineType {
        EngineType::Kokoro
    }

    fn load(&self, ctx: &LoadContext) -> Result<Box<dyn SpeechEngine>, String> {
        let espeak = EspeakConfig {
            bin_path: ctx.espeak_bin.clone(),
            data_path: ctx.espeak_data.clone(),
        };
        let engine = KokoroEngine::load(ctx.model_dir, espeak).map_err(|e| e.to_string())?;
        Ok(Box::new(engine))
    }
}
