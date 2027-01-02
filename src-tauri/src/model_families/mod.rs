//! Pluggable TTS model families.
//!
//! To support a new kind of model, add a module implementing [`ModelFamily`]
//! (loading into a [`SpeechEngine`]), add its [`EngineType`] variant, list it
//! in [`FAMILIES`], and add its catalog entry to the model manager. Download,
//! playback, history, the voice picker and the Models UI work unchanged.

pub mod japanese_reader;
pub mod kokoro;
pub mod phonon;
pub mod pokka;
mod time_stretch;

use std::path::{Path, PathBuf};

use serde::Serialize;
use specta::Type;

use crate::managers::model::EngineType;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub enum VoiceGender {
    Female,
    Male,
}

/// A voice a model can speak with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct Voice {
    /// What the engine and the settings call it.
    pub id: String,
    /// What the user sees.
    pub name: String,
    /// BCP 47 tag of the language it speaks, e.g. "en-US".
    pub language: String,
    /// `None` for a cloned voice, whose gender Parrot doesn't know.
    pub gender: Option<VoiceGender>,
    /// The user made it, and can delete it.
    pub is_cloned: bool,
}

/// A voice made from a recording.
#[derive(Debug, Clone, PartialEq)]
pub struct ClonedVoice {
    pub id: String,
    pub name: String,
    /// BCP 47 tag of the language it speaks, one of the model's languages.
    pub language: String,
    /// What the model knows about the voice.
    pub latents: Vec<f32>,
}

impl ClonedVoice {
    pub fn describe(&self) -> Voice {
        Voice {
            id: self.id.clone(),
            name: self.name.clone(),
            language: self.language.clone(),
            gender: None,
            is_cloned: true,
        }
    }
}

/// The saved voice if the model has it. Otherwise the model's first voice for
/// `language`, matching the region first and then only the language, or else
/// its first voice. `None` only for a model without voices.
pub fn choose_voice<'a>(
    voices: &'a [Voice],
    saved: Option<&str>,
    language: Option<&str>,
) -> Option<&'a Voice> {
    let saved = saved.map(str::trim).unwrap_or_default();
    let language = language.map(str::trim).unwrap_or_default();
    let find = |matches: &dyn Fn(&Voice) -> bool| voices.iter().find(|v| matches(v));

    find(&|v| v.id.eq_ignore_ascii_case(saved))
        .or_else(|| find(&|v| v.language.eq_ignore_ascii_case(language)))
        .or_else(|| find(&|v| primary_language(&v.language) == primary_language(language)))
        .or(voices.first())
}

/// The language of a BCP 47 tag without its region or script, e.g. "en-US" ->
/// "en". Mandarin and Cantonese tags count as Chinese.
pub fn primary_language(tag: &str) -> String {
    let primary = tag.split(['-', '_']).next().unwrap_or_default();
    match primary.to_ascii_lowercase().as_str() {
        "cmn" | "yue" => "zh".to_string(),
        other => other.to_string(),
    }
}

/// Audio from one synthesis call: mono samples at `sample_rate` Hz.
pub struct SynthesisResult {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

/// A loaded model that can turn text into audio.
pub trait SpeechEngine: Send {
    /// The model's voices, each language's default before its other voices. The
    /// first one is the model's default.
    fn list_voices(&self) -> Vec<Voice>;

    /// Speaks `text` with the voice whose [`Voice::id`] is `voice`.
    fn synthesize(
        &mut self,
        text: &str,
        voice: &str,
        speed: f32,
    ) -> Result<SynthesisResult, String>;

    /// Speaks `text` with a cloned voice. Only for the models that the catalog
    /// lists with `supports_voice_cloning`.
    fn synthesize_cloned(
        &mut self,
        _text: &str,
        _voice: &ClonedVoice,
        _speed: f32,
    ) -> Result<SynthesisResult, String> {
        Err("this model can't speak with a cloned voice".to_string())
    }
}

pub struct LoadContext<'a> {
    pub model_dir: &'a Path,
    pub espeak_bin: Option<PathBuf>,
    pub espeak_data: Option<PathBuf>,
}

pub trait ModelFamily: Sync {
    fn engine_type(&self) -> EngineType;

    fn load(&self, ctx: &LoadContext) -> Result<Box<dyn SpeechEngine>, String>;

    /// The shortest text to synthesize on its own, for a model that reads
    /// shorter text badly.
    fn min_chunk_chars(&self) -> usize {
        0
    }
}

/// Registered families.
pub static FAMILIES: &[&dyn ModelFamily] = &[&kokoro::Kokoro, &phonon::Phonon, &pokka::Pokka];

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
        for engine_type in [EngineType::Kokoro, EngineType::Phonon, EngineType::Pokka] {
            assert_eq!(family_for(&engine_type).engine_type(), engine_type);
        }
    }

    fn voice(id: &str, language: &str) -> Voice {
        Voice {
            id: id.to_string(),
            name: id.to_string(),
            language: language.to_string(),
            gender: Some(VoiceGender::Female),
            is_cloned: false,
        }
    }

    #[test]
    fn chooses_the_saved_voice_then_the_region_then_the_language() {
        let voices = [
            voice("harper", "en-US"),
            voice("pippa", "en-GB"),
            voice("siwis", "fr"),
        ];
        let chosen = |saved, language| choose_voice(&voices, saved, language).unwrap().id.as_str();

        assert_eq!(chosen(Some("siwis"), Some("en-GB")), "siwis");
        assert_eq!(chosen(Some(" Pippa "), Some("fr")), "pippa");
        assert_eq!(chosen(None, Some("en-GB")), "pippa");
        assert_eq!(chosen(None, Some("en-AU")), "harper");
        assert_eq!(chosen(None, Some("fr-CA")), "siwis");
    }

    #[test]
    fn falls_back_to_the_models_first_voice() {
        let voices = [voice("harper", "en-US"), voice("pippa", "en-GB")];
        let chosen = |saved, language| choose_voice(&voices, saved, language).unwrap().id.as_str();

        assert_eq!(chosen(None, Some("de")), "harper");
        assert_eq!(chosen(None, None), "harper");
        assert_eq!(chosen(Some(""), Some("")), "harper");
        // Saved for another model.
        assert_eq!(chosen(Some("af_heart"), Some("en-GB")), "pippa");
        assert_eq!(choose_voice(&[], Some("harper"), Some("en")), None);
    }

    #[test]
    fn primary_language_drops_region_and_script() {
        assert_eq!(primary_language("en-US"), "en");
        assert_eq!(primary_language("pt_BR"), "pt");
        assert_eq!(primary_language("zh-Hant"), "zh");
        assert_eq!(primary_language("yue"), "zh");
        assert_eq!(primary_language("cmn-Hans"), "zh");
    }
}
