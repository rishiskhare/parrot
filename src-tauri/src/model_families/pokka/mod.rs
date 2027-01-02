//! Pokka and Pokka Mini: multilingual models, run by their own Rust library,
//! `pokka-core`, on the CPU. Both use this engine, and differ in their weights
//! and voices. Their files are listed in the model catalog (`managers/model.rs`).

pub mod cloning;
mod japanese;
mod voices;

use std::path::Path;

use pokka_core::{
    apply_edge_fade, chunking, default_chunk_max_steps, pause_samples, short_chunk_silence_samples,
    trim_chunk_silence, GenParams, PokkaFrontend, Runtime, DEFAULT_FADE_SAMPLES, SAMPLE_RATE,
};

use super::japanese_reader::Reader;
use super::time_stretch::time_stretch;
use super::{ClonedVoice, LoadContext, ModelFamily, SpeechEngine, SynthesisResult, Voice};
use crate::managers::model::EngineType;
pub use voices::{PokkaVoice, FULL_MODEL_VOICES, VOICES};

/// The weights file, in the model directory.
pub const WEIGHTS: &str = "model.safetensors";

/// Shorter sentences join the one before them, as in Pokka's own frontend,
/// because Pokka may repeat very short text.
const MIN_PART_TOKENS: usize = 25;

pub struct Pokka;

impl ModelFamily for Pokka {
    fn engine_type(&self) -> EngineType {
        EngineType::Pokka
    }

    fn load(&self, ctx: &LoadContext) -> Result<Box<dyn SpeechEngine>, String> {
        Ok(Box::new(PokkaEngine::load(ctx.model_dir)?))
    }

    /// Pokka may make up words around shorter text. The larger model does so for
    /// Japanese and Korean sentences of up to 10 characters.
    fn min_chunk_chars(&self) -> usize {
        12
    }
}

/// A loaded Pokka model, ready to synthesize.
struct PokkaEngine {
    runtime: Runtime,
    frontend: PokkaFrontend,
    japanese: Reader,
}

impl PokkaEngine {
    fn load(model_dir: &Path) -> Result<Self, String> {
        Ok(Self {
            // 8-bit flow weights, as Pokka's Python library uses on the CPU.
            runtime: Runtime::new(model_dir, true, "cpu")?,
            frontend: PokkaFrontend::from_bundle_dir(model_dir)?,
            japanese: Reader::new(model_dir),
        })
    }

    /// The voices in the model's folder.
    fn voices(&self) -> impl Iterator<Item = &'static PokkaVoice> + '_ {
        VOICES
            .iter()
            .chain(FULL_MODEL_VOICES)
            .filter(|voice| self.runtime.resolve_voice(voice.id, None).is_ok())
    }

    /// Converts text to the tokens that Pokka speaks.
    fn encode(&self, text: &str, tag: &str) -> Result<Vec<u32>, String> {
        if tag == "ja" {
            return self.frontend.encode_japanese(text, |span| {
                Ok(vec![(
                    span.to_string(),
                    japanese::read(span, &self.japanese)?,
                )])
            });
        }
        let (language, accent) = split_tag(tag);
        Ok(self.frontend.encode(language, text, accent))
    }

    /// Speaks `text` in the language of `tag` with the voice that `latents`
    /// describe. Follows `generate_text` in Pokka's Python library.
    fn speak(
        &self,
        text: &str,
        latents: &[f32],
        tag: &str,
        speed: f32,
    ) -> Result<SynthesisResult, String> {
        let (language, _) = split_tag(tag);

        let max_tokens = chunking::default_max_tokens(language);
        let parts = chunking::split(text, max_tokens, true, MIN_PART_TOKENS, |part| {
            Ok::<_, String>(self.encode(part, tag)?.len())
        })?;
        let mut samples = Vec::new();
        for (part, paragraph_end) in parts {
            // Pokka makes up sounds for text without words, such as "...".
            if !part.contains(char::is_alphanumeric) {
                continue;
            }
            let tokens = self.encode(&part, tag)?;
            let params = GenParams {
                max_steps: default_chunk_max_steps(tokens.len()),
                ..GenParams::default()
            };
            let max_silence = short_chunk_silence_samples(&part, tokens.len());
            let (audio, _) = self
                .runtime
                .synthesize(&tokens, latents, &params, max_silence)?;
            let mut audio = trim_chunk_silence(&audio);
            apply_edge_fade(&mut audio, DEFAULT_FADE_SAMPLES);
            samples.append(&mut audio);
            // Also after the last part, because Parrot plays another one next.
            samples.resize(samples.len() + pause_samples(paragraph_end), 0.0);
        }

        let sample_rate = SAMPLE_RATE as u32;
        Ok(SynthesisResult {
            samples: time_stretch(samples, sample_rate, speed)?,
            sample_rate,
        })
    }
}

impl SpeechEngine for PokkaEngine {
    fn list_voices(&self) -> Vec<Voice> {
        self.voices().map(describe_voice).collect()
    }

    fn synthesize(
        &mut self,
        text: &str,
        voice: &str,
        speed: f32,
    ) -> Result<SynthesisResult, String> {
        let voice = self
            .voices()
            .find(|known| known.id == voice)
            .ok_or_else(|| format!("Pokka has no voice '{voice}'"))?;
        let (_, latents) = self.runtime.resolve_voice(voice.id, None)?;
        self.speak(text, latents, voice.language, speed)
    }

    fn synthesize_cloned(
        &mut self,
        text: &str,
        voice: &ClonedVoice,
        speed: f32,
    ) -> Result<SynthesisResult, String> {
        self.speak(text, &voice.latents, &voice.language, speed)
    }
}

fn describe_voice(voice: &PokkaVoice) -> Voice {
    Voice {
        id: voice.id.to_string(),
        name: voice.name.to_string(),
        language: voice.language.to_string(),
        gender: Some(voice.gender),
        is_cloned: false,
    }
}

/// A voice's tag as Pokka's language and accent, e.g. "en-GB" -> "en" and
/// "en-GB".
fn split_tag(tag: &str) -> (&str, Option<&str>) {
    match tag.split_once('-') {
        Some((language, _)) => (language, Some(tag)),
        None => (tag, None),
    }
}

/// The languages and accents of `voices`, to offer in the settings.
pub fn languages(voices: &[&PokkaVoice]) -> Vec<String> {
    let mut languages: Vec<String> = Vec::new();
    for voice in voices {
        if !languages.iter().any(|language| language == voice.language) {
            languages.push(voice.language.to_string());
        }
    }
    languages
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_families::choose_voice;

    #[test]
    fn auto_picks_each_languages_default_voice() {
        let mini: Vec<Voice> = VOICES.iter().map(describe_voice).collect();
        let full: Vec<Voice> = VOICES
            .iter()
            .chain(FULL_MODEL_VOICES)
            .map(describe_voice)
            .collect();
        for (language, in_full, in_mini) in [
            ("en", "en-us-f", "en-us-f"),
            ("en-GB", "en-gb-m", "en-gb-m"),
            ("en-AU", "en-au-m", "en-au-m"),
            ("pt-BR", "pt", "pt"),
            ("zh-Hant-TW", "zh", "zh"),
            ("yue", "yue", "zh"),
            ("sv-SE", "sv", "en-us-f"),
        ] {
            let auto = |voices| {
                choose_voice(voices, None, Some(language))
                    .unwrap()
                    .id
                    .clone()
            };
            assert_eq!(auto(&full), in_full, "{language}");
            assert_eq!(auto(&mini), in_mini, "{language}");
        }
    }

    #[test]
    fn splits_a_tag_into_language_and_accent() {
        assert_eq!(split_tag("en-GB"), ("en", Some("en-GB")));
        assert_eq!(split_tag("yue"), ("yue", None));
    }

    #[test]
    fn lists_each_language_and_accent_once() {
        let mini: Vec<_> = VOICES.iter().collect();
        let languages = languages(&mini);
        assert_eq!(languages[..4], ["en-US", "en-GB", "en-AU", "fr"]);
        // 15 languages, with three accents of English.
        assert_eq!(languages.len(), 17);
        assert_eq!(FULL_MODEL_VOICES.len(), 10);
    }
}
