//! Pluggable TTS model families.
//!
//! To support a new kind of model, add a module implementing [`ModelFamily`]
//! (loading into a [`SpeechEngine`]), add its [`EngineType`] variant, list it
//! in [`FAMILIES`], and add its catalog entry to the model manager. Download,
//! playback, history and the Models UI work unchanged.

pub mod kokoro;

use std::path::{Path, PathBuf};

use crate::managers::model::EngineType;

/// Audio from one synthesis call: mono samples at `sample_rate` Hz.
pub struct SynthesisResult {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

/// A loaded model that can turn text into audio.
pub trait SpeechEngine: Send {
    fn list_voices(&self) -> Vec<String>;

    /// Voice used for warmup and when the configured voice is unavailable.
    fn default_voice(&self) -> String {
        self.list_voices().into_iter().next().unwrap_or_default()
    }

    fn synthesize(
        &mut self,
        text: &str,
        voice: &str,
        speed: f32,
    ) -> Result<SynthesisResult, String>;
}

pub struct LoadContext<'a> {
    pub model_dir: &'a Path,
    pub espeak_bin: Option<PathBuf>,
    pub espeak_data: Option<PathBuf>,
}

pub trait ModelFamily: Sync {
    fn engine_type(&self) -> EngineType;

    fn load(&self, ctx: &LoadContext) -> Result<Box<dyn SpeechEngine>, String>;
}

/// Registered families.
pub static FAMILIES: &[&dyn ModelFamily] = &[&kokoro::Kokoro];

pub fn family_for(engine_type: &EngineType) -> &'static dyn ModelFamily {
    *FAMILIES
        .iter()
        .find(|f| &f.engine_type() == engine_type)
        .expect("every EngineType has a registered ModelFamily")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_engine_type_has_a_family() {
        assert_eq!(
            family_for(&EngineType::Kokoro).engine_type(),
            EngineType::Kokoro
        );
    }
}
