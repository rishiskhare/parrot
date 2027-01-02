//! The languages Kokoro speaks. To add one, add it to `LANGUAGES` with a sample
//! sentence in the tests. If espeak-ng can't read it, write a module for it, as
//! `japanese.rs` and `mandarin.rs` do.

use super::model::KokoroError;
use super::phonemizer::{self, EspeakConfig};
use super::{japanese, mandarin};
use crate::model_families::japanese_reader::Reader;

pub struct Language {
    /// The first letter of its voices' names, such as the "a" in "af_heart".
    voice_prefix: char,
    /// The BCP 47 tag of its voices.
    pub tag: &'static str,
    /// The language settings it's the best match for.
    settings: &'static [&'static str],
    /// Converts text to the phonemes Kokoro learned this language with.
    pub phonemize: fn(&str, &LanguageResources) -> Result<String, KokoroError>,
}

/// What the languages need to read text, kept while the model is loaded.
pub struct LanguageResources {
    pub espeak: EspeakConfig,
    pub japanese: Reader,
}

const LANGUAGES: &[Language] = &[
    Language {
        voice_prefix: 'a',
        tag: "en-US",
        settings: &["en"],
        phonemize: |text, with| phonemizer::phoneme_string(text, "en-us", &with.espeak),
    },
    Language {
        voice_prefix: 'b',
        tag: "en-GB",
        settings: &["en-gb"],
        phonemize: |text, with| phonemizer::phoneme_string(text, "en-gb", &with.espeak),
    },
    Language {
        voice_prefix: 'e',
        tag: "es",
        settings: &["es"],
        phonemize: |text, with| phonemizer::phoneme_string(text, "es", &with.espeak),
    },
    Language {
        voice_prefix: 'f',
        tag: "fr",
        settings: &["fr"],
        phonemize: |text, with| phonemizer::phoneme_string(text, "fr", &with.espeak),
    },
    Language {
        voice_prefix: 'h',
        tag: "hi",
        settings: &["hi"],
        phonemize: |text, with| phonemizer::phoneme_string(text, "hi", &with.espeak),
    },
    Language {
        voice_prefix: 'i',
        tag: "it",
        settings: &["it"],
        phonemize: |text, with| phonemizer::phoneme_string(text, "it", &with.espeak),
    },
    Language {
        voice_prefix: 'j',
        tag: "ja",
        settings: &["ja"],
        phonemize: |text, with| japanese::phoneme_string(text, &with.japanese, &with.espeak),
    },
    Language {
        voice_prefix: 'p',
        tag: "pt-BR",
        settings: &["pt"],
        phonemize: |text, with| phonemizer::phoneme_string(text, "pt-br", &with.espeak),
    },
    Language {
        voice_prefix: 'z',
        tag: "zh",
        settings: &["zh-Hans", "zh-Hant", "yue"],
        phonemize: |text, with| mandarin::phoneme_string(text, &with.espeak),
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
        let resources = LanguageResources {
            espeak,
            japanese: Reader::built_in(),
        };
        let vocab = hardcoded_vocab();
        for (language, (tag, text, expected)) in LANGUAGES.iter().zip(SAMPLES) {
            let phonemes = (language.phonemize)(text, &resources).unwrap();
            assert_eq!(phonemes, *expected, "{tag}");
            for symbol in phonemes.chars() {
                assert!(vocab.contains_key(&symbol), "{tag}: {symbol:?}");
            }
        }
    }

    #[test]
    fn reads_full_width_numbers_like_ascii_ones() {
        let Some(espeak) = bundled_espeak() else {
            return;
        };
        let resources = LanguageResources {
            espeak,
            japanese: Reader::built_in(),
        };
        for (voice, full_width, ascii) in [
            ("jf_alpha", "１，２３４円です。", "1,234円です。"),
            ("zf_xiaoxiao", "价格是１，２３４元。", "价格是1,234元。"),
        ] {
            let phonemize = Language::of_voice(voice).unwrap().phonemize;
            assert_eq!(
                phonemize(full_width, &resources).unwrap(),
                phonemize(ascii, &resources).unwrap(),
                "{voice}"
            );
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
