//! The languages Kokoro speaks. To add one, add it to `LANGUAGES` with a sample
//! sentence in the tests. If espeak-ng can't read it, write a module for it, as
//! `japanese.rs` and `mandarin.rs` do.

use super::model::KokoroError;
use super::phonemizer::{self, EspeakConfig};
use super::{japanese, mandarin};

pub struct Language {
    /// The first letter of its voices' names, such as the "a" in "af_heart".
    voice_prefix: char,
    /// The BCP 47 tag of its voices.
    pub tag: &'static str,
    /// The language settings it's the best match for.
    settings: &'static [&'static str],
    /// Converts text to the phonemes Kokoro learned this language with.
    pub phonemize: fn(&str, &EspeakConfig) -> Result<String, KokoroError>,
}

const LANGUAGES: &[Language] = &[
    Language {
        voice_prefix: 'a',
        tag: "en-US",
        settings: &["en"],
        phonemize: |text, espeak| phonemizer::phoneme_string(text, "en-us", espeak),
    },
    Language {
        voice_prefix: 'b',
        tag: "en-GB",
        settings: &["en-gb"],
        phonemize: |text, espeak| phonemizer::phoneme_string(text, "en-gb", espeak),
    },
    Language {
        voice_prefix: 'e',
        tag: "es",
        settings: &["es"],
        phonemize: |text, espeak| phonemizer::phoneme_string(text, "es", espeak),
    },
    Language {
        voice_prefix: 'f',
        tag: "fr",
        settings: &["fr"],
        phonemize: |text, espeak| phonemizer::phoneme_string(text, "fr", espeak),
    },
    Language {
        voice_prefix: 'h',
        tag: "hi",
        settings: &["hi"],
        phonemize: |text, espeak| phonemizer::phoneme_string(text, "hi", espeak),
    },
    Language {
        voice_prefix: 'i',
        tag: "it",
        settings: &["it"],
        phonemize: |text, espeak| phonemizer::phoneme_string(text, "it", espeak),
    },
    Language {
        voice_prefix: 'j',
        tag: "ja",
        settings: &["ja"],
        phonemize: japanese::phoneme_string,
    },
    Language {
        voice_prefix: 'p',
        tag: "pt-BR",
        settings: &["pt"],
        phonemize: |text, espeak| phonemizer::phoneme_string(text, "pt-br", espeak),
    },
    Language {
        voice_prefix: 'z',
        tag: "zh",
        settings: &["zh-Hans", "zh-Hant", "yue"],
        phonemize: mandarin::phoneme_string,
    },
];

impl Language {
    /// The language of a voice, or `None` if Parrot can't read it.
    pub fn of_voice(voice: &str) -> Option<&'static Language> {
        LANGUAGES
            .iter()
            .find(|language| voice.starts_with(language.voice_prefix))
    }
}

/// The languages to offer in the settings.
pub fn supported_languages() -> Vec<String> {
    LANGUAGES
        .iter()
        .flat_map(|language| language.settings)
        .map(|tag| tag.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_families::kokoro::phonemizer::bundled_espeak;
    use crate::model_families::kokoro::vocab::hardcoded_vocab;

    /// A sentence in each language's usual script, and how Kokoro should read it.
    const SAMPLES: &[(&str, &str, &str)] = &[
        ("en-US", "Hello, nine.", "həlˈO, nˈIn."),
        ("en-GB", "Hello, nine.", "həlˈQ, nˈIn."),
        ("es", "Hoy hace buen tiempo.", "ˈoɪ ˈaθe βwˈen tjˈempo."),
        ("fr", "Il fait beau aujourd'hui.", "il fˈɛ bˈo oʒuʁdyˈi."),
        ("hi", "आज मौसम अच्छा है।", "ˈaːɟ mˈɔːsəm ˈʌcʰcʰaː hɛː"),
        ("it", "Oggi il tempo è bello.", "ˈɔʤːɪ il tˈɛmpo e bˈɛllo."),
        (
            "ja",
            "今日は天気がいいですね。",
            "kʲoː βa teŋkʲi ɡa iː desɨ ne.",
        ),
        (
            "pt-BR",
            "Hoje o tempo está bom.",
            "ˈoʒj ʊ tˈAmpw estˌa bˈoŋ.",
        ),
        ("zh", "今天天气很好。", "ʨi→n tʰjɛ→n tʰjɛ→n ʨʰi↘ xə↗nxau↓."),
    ];

    #[test]
    fn reads_every_language() {
        let tags: Vec<&str> = LANGUAGES.iter().map(|language| language.tag).collect();
        let sampled: Vec<&str> = SAMPLES.iter().map(|(tag, ..)| *tag).collect();
        assert_eq!(sampled, tags, "every language needs a sample");

        let Some(espeak) = bundled_espeak() else {
            return;
        };
        let vocab = hardcoded_vocab();
        for (language, (tag, text, expected)) in LANGUAGES.iter().zip(SAMPLES) {
            let phonemes = (language.phonemize)(text, &espeak).unwrap();
            assert_eq!(phonemes, *expected, "{tag}");
            for symbol in phonemes.chars() {
                assert!(vocab.contains_key(&symbol), "{tag}: {symbol:?}");
            }
        }
    }

    #[test]
    fn finds_the_language_of_a_voice() {
        let tag = |voice| Language::of_voice(voice).map(|language| language.tag);
        assert_eq!(tag("af_heart"), Some("en-US"));
        assert_eq!(tag("jm_kumo"), Some("ja"));
        assert_eq!(tag("xf_unknown"), None);
    }
}
