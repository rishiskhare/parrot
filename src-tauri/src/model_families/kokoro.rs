use tts_rs::{
    engines::kokoro::{KokoroEngine, KokoroInferenceParams},
    SynthesisEngine, SynthesisResult,
};

use super::{LoadContext, ModelFamily, SpeechEngine};
use crate::managers::model::EngineType;

pub struct Kokoro;

impl ModelFamily for Kokoro {
    fn engine_type(&self) -> EngineType {
        EngineType::Kokoro
    }

    fn load(&self, ctx: &LoadContext) -> Result<Box<dyn SpeechEngine>, String> {
        let mut engine = KokoroEngine::with_espeak(ctx.espeak_bin.clone(), ctx.espeak_data.clone());
        engine
            .load_model(ctx.model_dir)
            .map_err(|e| e.to_string())?;
        Ok(Box::new(engine))
    }
}

impl SpeechEngine for KokoroEngine {
    fn list_voices(&self) -> Vec<String> {
        KokoroEngine::list_voices(self)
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
        SynthesisEngine::synthesize(
            self,
            text,
            Some(KokoroInferenceParams {
                voice: voice.to_string(),
                speed,
            }),
        )
        .map_err(|e| e.to_string())
    }
}
