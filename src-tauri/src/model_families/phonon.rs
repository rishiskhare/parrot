//! Phonon-31M: Gradium's English model, run by its `ptts` library on the CPU
//! with q8 weights. Its files are listed in the model catalog
//! (`managers/model.rs`).

use std::path::Path;

use ptts::checkpoint::{Checkpoint, ResolveOptions};
use ptts::preprocess::Lang;
use ptts::synth::{DeviceKind, Quant, SpeechOptions, Synth};

use super::time_stretch::time_stretch;
use super::{LoadContext, ModelFamily, SpeechEngine, SynthesisResult, Voice, VoiceGender};
use crate::managers::model::EngineType;

/// The weights file, in the model directory.
pub const WEIGHTS: &str = "model.q8.gguf";

/// A voice from gradium/phonon-voices.
pub struct PhononVoice {
    /// What Parrot calls it, also in its file name.
    pub id: &'static str,
    pub name: &'static str,
    /// BCP 47 tag of its accent.
    pub language: &'static str,
    pub gender: VoiceGender,
    /// Its ID in gradium/phonon-voices.
    pub hub_id: &'static str,
    pub sha256: &'static str,
}

impl PhononVoice {
    /// Its file in the model directory.
    pub fn filename(&self) -> String {
        format!("voice-{}.safetensors", self.id)
    }
}

/// The voices Parrot offers, each accent's default first. Harper is the first
/// voice Gradium lists for this model.
pub const VOICES: [PhononVoice; 4] = [
    PhononVoice {
        id: "harper",
        name: "Harper",
        language: "en-US",
        gender: VoiceGender::Female,
        hub_id: "4SZHfMpw-p46Ywgs",
        sha256: "6b3da6e2d796a20c51af892c482bd6509fb88267a221aff83c870843dee2a123",
    },
    PhononVoice {
        id: "easton",
        name: "Easton",
        language: "en-US",
        gender: VoiceGender::Male,
        hub_id: "LMDIYE0Oa377Qh6Z",
        sha256: "45c582673cb20edb04ddcca2b5a8865ddfb0a82599efadb269021e87d20fbdd4",
    },
    PhononVoice {
        id: "pippa",
        name: "Pippa",
        language: "en-GB",
        gender: VoiceGender::Female,
        hub_id: "uem82D50GRv2Dwma",
        sha256: "d41a8f01d6e33450f1ce062d332914da10beee99e585dab531750706f187c48a",
    },
    PhononVoice {
        id: "hugh",
        name: "Hugh",
        language: "en-GB",
        gender: VoiceGender::Male,
        hub_id: "YyKcxPG7iIgS3jsK",
        sha256: "3169d74b47a54d1eb15e4c243f56393abe9fe90c7e1c308ecf96ee67618b152a",
    },
];

pub struct Phonon;

impl ModelFamily for Phonon {
    fn engine_type(&self) -> EngineType {
        EngineType::Phonon
    }

    fn load(&self, ctx: &LoadContext) -> Result<Box<dyn SpeechEngine>, String> {
        let engine = PhononEngine::load(ctx.model_dir).map_err(|e| e.to_string())?;
        Ok(Box::new(engine))
    }
}

/// A loaded Phonon model, ready to synthesize.
struct PhononEngine {
    tts: Synth,
}

impl PhononEngine {
    fn load(model_dir: &Path) -> ptts::Result<Self> {
        let options = ResolveOptions {
            quant: Quant::Q80,
            weights: Some(WEIGHTS),
        };
        let checkpoint = Checkpoint::resolve(model_dir, options)?;
        let mut builder = checkpoint.builder(Lang::En).device(DeviceKind::Cpu);
        for voice in &VOICES {
            builder = builder.add_voice(voice.id, model_dir.join(voice.filename()));
        }
        Ok(Self {
            tts: builder.build()?,
        })
    }
}

impl SpeechEngine for PhononEngine {
    fn list_voices(&self) -> Vec<Voice> {
        describe_voices()
    }

    fn synthesize(
        &mut self,
        text: &str,
        voice: &str,
        speed: f32,
    ) -> Result<SynthesisResult, String> {
        let options = SpeechOptions::default().voice(voice);
        let samples = self
            .tts
            .say_with(text, &options)
            .map_err(|e| e.to_string())?;
        let sample_rate = self.tts.sample_rate();
        Ok(SynthesisResult {
            samples: time_stretch(samples, sample_rate, speed)?,
            sample_rate,
        })
    }
}

fn describe_voices() -> Vec<Voice> {
    VOICES
        .iter()
        .map(|voice| Voice {
            id: voice.id.to_string(),
            name: voice.name.to_string(),
            language: voice.language.to_string(),
            gender: Some(voice.gender),
            is_cloned: false,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_families::choose_voice;

    #[test]
    fn auto_picks_harper_or_pippa_by_accent() {
        let voices = describe_voices();
        let auto = |language| {
            choose_voice(&voices, None, Some(language))
                .unwrap()
                .id
                .as_str()
        };

        assert_eq!(auto("en-US"), "harper");
        assert_eq!(auto("en-GB"), "pippa");
        assert_eq!(auto("en-AU"), "harper");
        assert_eq!(auto("fr-FR"), "harper");
    }

    #[test]
    fn voices_have_their_own_files() {
        let mut files: Vec<String> = VOICES.iter().map(PhononVoice::filename).collect();
        files.push(WEIGHTS.to_string());
        files.sort();
        files.dedup();
        assert_eq!(files.len(), VOICES.len() + 1);
    }
}
