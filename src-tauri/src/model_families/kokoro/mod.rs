//! Kokoro-82M: an ONNX model phonemized with espeak-ng, with voices for
//! English (US and UK), Spanish, French, Hindi, Italian, Japanese, Brazilian
//! Portuguese and Mandarin. Mandarin has its own phoneme mapping
//! (`mandarin.rs`). The model's files are listed in the model catalog
//! (`managers/model.rs`).

mod engine;
mod mandarin;
mod mandarin_numbers;
mod model;
pub mod phonemizer;
mod vocab;
mod voices;

use super::{LoadContext, ModelFamily, SpeechEngine};
use crate::managers::model::EngineType;
use engine::KokoroEngine;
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
