//! Mandarin text to Kokoro phonemes.
//!
//! Kokoro learned Mandarin from misaki's `zh.py`, which writes each syllable in
//! its own IPA with an arrow for the tone. espeak-ng's IPA output can't be mapped
//! to that, because it writes tones 1 and 4 the same way. Its phoneme names keep
//! every tone, so this module translates those names instead.

use super::mandarin_numbers::spell_out_numbers;
use super::model::KokoroError;
use super::phonemizer::{
    self, phonemize_segments_batch, split_text_parts, EspeakConfig, EspeakOutput, TextPart,
};

/// Converts Mandarin text, which may contain English words, to Kokoro phonemes.
pub fn phoneme_string(text: &str, espeak: &EspeakConfig) -> Result<String, KokoroError> {
    // espeak-ng can't read a traditional "兒" on its own.
    let text = to_half_width(text).replace('兒', "儿");
    let text = map_punctuation(&spell_out_numbers(&text));
    let parts = split_text_parts(&text);
    let runs: Vec<Run> = parts
        .iter()
        .flat_map(|part| match part {
            TextPart::Text(text) => split_by_language(text),
            TextPart::Punct(punct) => vec![Run::Punct(punct)],
        })
        .collect();

    let mandarin: Vec<&str> = runs.iter().filter_map(Run::mandarin).collect();
    let mandarin = phonemize_segments_batch(&mandarin, "cmn", EspeakOutput::PhonemeNames, espeak)?;
    let mut mandarin = mandarin.iter().map(|names| names_to_kokoro(names));

    let english: Vec<&str> = runs.iter().filter_map(Run::english).collect();
    let english = phonemizer::phonemize_words(&english, "en-us", espeak)?;
    let mut english = english.into_iter();

    let phonemes: String = runs
        .iter()
        .map(|run| match run {
            Run::Mandarin(_) => mandarin.next().unwrap_or_default(),
            Run::English(_) => english.next().unwrap_or_default(),
            Run::Punct(punct) => punct.to_string(),
        })
        .collect();
    Ok(phonemes.trim().to_string())
}

/// Text that is phonemized one way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run<'a> {
    Mandarin(&'a str),
    English(&'a str),
    /// Punctuation and spaces, kept as written.
    Punct(&'a str),
}

impl<'a> Run<'a> {
    fn mandarin(&self) -> Option<&'a str> {
        match self {
            Run::Mandarin(text) => Some(text),
            _ => None,
        }
    }

    fn english(&self) -> Option<&'a str> {
        match self {
            Run::English(text) => Some(text),
            _ => None,
        }
    }
}

/// Splits text without punctuation into English words and everything else, with
/// a space between them. Digits count as Mandarin, so "GPT4" ends in "sì".
///
/// A Mandarin run also ends before "儿". espeak-ng's dictionary spells words
/// such as 哪儿 with "r5", which it can't read, so it must not see them whole.
fn split_by_language(text: &str) -> Vec<Run<'_>> {
    let mut runs = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        let is_english = is_latin_letter(first);
        let end = rest
            .char_indices()
            .find(|&(idx, ch)| {
                if is_english {
                    !is_latin_letter(ch) && !matches!(ch, ' ' | '-' | '\'' | '’')
                } else {
                    is_latin_letter(ch) || (ch == '儿' && idx > 0)
                }
            })
            .map_or(rest.len(), |(idx, _)| idx);
        let run = rest[..end].trim_end();
        if !runs.is_empty() {
            runs.push(Run::Punct(" "));
        }
        runs.push(if is_english {
            Run::English(run)
        } else {
            Run::Mandarin(run)
        });
        rest = rest[end..].trim_start();
    }
    runs
}

/// Basic Latin letters and accented ones, such as the "é" in "café".
fn is_latin_letter(ch: char) -> bool {
    ch.is_alphabetic() && ch < '\u{0250}'
}

/// Replaces full-width letters, digits and number signs, such as "Ａ" and "１",
/// with their ASCII forms. Other full-width marks are left for `map_punctuation`.
fn to_half_width(text: &str) -> String {
    const OFFSET: u32 = 'Ａ' as u32 - 'A' as u32;
    text.chars()
        .map(|ch| match ch {
            '０'..='９' | 'Ａ'..='Ｚ' | 'ａ'..='ｚ' | '％' | '－' | '．' | '＄' => {
                char::from_u32(ch as u32 - OFFSET).unwrap_or(ch)
            }
            _ => ch,
        })
        .collect()
}

/// Replaces Chinese punctuation with the marks Kokoro knows, as misaki's
/// `ZHG2P.map_punctuation` does.
fn map_punctuation(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        out.push_str(match ch {
            '、' | '，' => ", ",
            '。' => ". ",
            '！' => "! ",
            '：' => ": ",
            '；' => "; ",
            '？' => "? ",
            '«' | '《' | '「' | '【' => " “",
            '»' | '》' | '」' | '】' => "” ",
            '（' => " (",
            '）' => ") ",
            _ => {
                out.push(ch);
                continue;
            }
        });
    }
    out
}

/// Translates espeak-ng's output for one segment, where `_` separates phonemes
/// and spaces separate words.
fn names_to_kokoro(names: &str) -> String {
    let mut words = Vec::new();
    // espeak-ng switches to English for characters it can't read, and says
    // "Chinese letter" or the symbol's English name. Those are left out.
    let mut in_english = false;
    for word in names.split_whitespace() {
        let mut phonemes = Vec::new();
        for name in word.split(['_', '|']) {
            match name {
                "(en)" => in_english = true,
                "(cmn)" => in_english = false,
                // `!` and `:` are pause marks.
                "" | "!" | ":" => {}
                _ if in_english => {}
                _ => match parse_phoneme(name) {
                    Some(phoneme) => phonemes.push(phoneme),
                    None => log::warn!("Unknown Mandarin phoneme from espeak-ng: {name:?}"),
                },
            }
        }
        if !phonemes.is_empty() {
            words.push(join_phonemes(&phonemes));
        }
    }
    words.join(" ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phoneme<'a> {
    Consonant(&'static str),
    /// A vowel, by its espeak-ng name, and Kokoro's symbol for its tone.
    Vowel {
        name: &'a str,
        tone: &'static str,
    },
}

/// Reads one espeak-ng phoneme name: a consonant such as `tS;h`, or a vowel
/// followed by its tone, such as `iE55`. A leading `'` or `,` marks stress.
fn parse_phoneme(name: &str) -> Option<Phoneme<'_>> {
    let name = name.trim_start_matches(['\'', ',']);
    let vowel = name.trim_end_matches(|ch: char| ch.is_ascii_digit());
    if vowel.len() == name.len() {
        return consonant(name).map(Phoneme::Consonant);
    }
    vowel_sound(vowel, false, false)?;
    Some(Phoneme::Vowel {
        name: vowel,
        tone: tone(&name[vowel.len()..])?,
    })
}

/// Joins the phonemes of a word the way misaki spells syllables: the tone goes
/// right after the vowel, before a final "n" or "ng".
fn join_phonemes(phonemes: &[Phoneme]) -> String {
    let mut out = String::new();
    for (idx, phoneme) in phonemes.iter().enumerate() {
        let following = &phonemes[idx + 1..];
        match *phoneme {
            Phoneme::Consonant(glide @ ("j" | "w")) => {
                // espeak-ng writes a glide before vowels that already have one.
                let vowel_has_glide = matches!(following.first(), Some(Phoneme::Vowel { name, .. })
                    if vowel_sound(name, true, false)
                        .is_some_and(|sound| sound.starts_with(['j', 'w', 'ɥ', 'i', 'u', 'y'])));
                if !vowel_has_glide {
                    out.push_str(glide);
                }
            }
            Phoneme::Consonant(sound) => out.push_str(sound),
            Phoneme::Vowel { name, tone } => {
                let has_initial = idx > 0;
                let has_nasal = starts_with_final_nasal(following);
                out.push_str(vowel_sound(name, has_initial, has_nasal).unwrap_or_default());
                out.push_str(tone);
                if name == "ong" {
                    out.push('ŋ');
                }
            }
        }
    }
    out
}

/// Whether the phonemes after a vowel start with its own "n" or "ng", rather
/// than with an "n" that begins the next syllable, as in 热闹. An "n" before a
/// glide ends its syllable, as in 认为.
fn starts_with_final_nasal(following: &[Phoneme]) -> bool {
    match following {
        [Phoneme::Consonant("n"), Phoneme::Vowel { .. }, ..] => false,
        [Phoneme::Consonant("n" | "ŋ"), ..] => true,
        _ => false,
    }
}

/// misaki's `INITIAL_MAPPING`, by espeak-ng name. "n" and "N" also end syllables.
fn consonant(name: &str) -> Option<&'static str> {
    Some(match name {
        "p" => "p",
        "ph" => "pʰ",
        "m" => "m",
        "f" => "f",
        "t" => "t",
        "th" => "tʰ",
        "n" => "n",
        "l" => "l",
        "k" => "k",
        "kh" => "kʰ",
        "X" => "x",
        "tS;" => "ʨ",
        "tS;h" => "ʨʰ",
        "S;" => "ɕ",
        "ts." => "ꭧ",
        "ts.h" => "ꭧʰ",
        "s." => "ʂ",
        "z." => "ɻ",
        "ts" => "ʦ",
        "tsh" => "ʦʰ",
        "s" => "s",
        "N" => "ŋ",
        "j" => "j",
        "w" => "w",
        _ => return None,
    })
}

/// misaki's `FINAL_MAPPING`, by espeak-ng name. A few vowels depend on whether a
/// consonant comes before them and whether "n" or "ng" ends their syllable.
fn vowel_sound(name: &str, has_initial: bool, has_nasal: bool) -> Option<&'static str> {
    Some(match name {
        "A" | "a" => "a",
        "ai" => "ai",
        "Au" => "au",
        "ei" => "ei",
        "ou" => "ou",
        // "en", "eng" and the "un" in 顺, but "e" in 了 and 个.
        "@" | "o-" if has_nasal => "ə",
        "@" | "@:" | "o-" => "ɤ",
        "@r" => "ɚ",
        "i" => "i",
        // The vowel of "zi", "ci", "si" and of "zhi", "chi", "shi", "ri".
        "i[" | "i." => "ɨ",
        "iA" => "ja",
        "iE" if has_nasal => "jɛ",
        "iE" => "je",
        "io" => "jɔ",
        "iou" => "jou",
        // The interjection 哦, but "uo" in 波 and 我.
        "o" if !has_initial => "ɔ",
        "o" => "wo",
        "ong" => "ʊ",
        "u" => "u",
        "ua" => "wa",
        "uai" => "wai",
        "u@" => "wə",
        "uei" => "wei",
        "uo" => "wo",
        "y" | "y@" | "yi" => "y",
        "y&" => "ɥɛ",
        "yE" => "ɥe",
        // The syllable "ng", as in 嗯.
        "N-" => "ŋ",
        _ => return None,
    })
}

/// misaki's `ZHG2P.retone`, by espeak-ng's pitch digits.
fn tone(pitch: &str) -> Option<&'static str> {
    Some(match pitch {
        "55" => "→",
        "35" => "↗",
        "214" | "21" => "↓",
        // espeak-ng shortens the first of two fourth tones to 53, as in 放假.
        "51" | "53" => "↘",
        // Neutral tone, at the pitch the syllable before it sets.
        "11" | "22" | "33" | "44" => "",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_families::kokoro::phonemizer::espeak_available;
    use crate::model_families::kokoro::vocab::hardcoded_vocab;
    use std::path::Path;

    /// The bundled espeak-ng data, which defines the phoneme names.
    fn bundled_espeak() -> Option<EspeakConfig> {
        if !espeak_available() {
            return None;
        }
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/espeak-ng-data");
        Some(EspeakConfig {
            bin_path: None,
            data_path: Some(data),
        })
    }

    #[test]
    fn reads_full_width_text_like_ascii() {
        assert_eq!(to_half_width("１２．５％，ＡＢｃ－＄。"), "12.5%，ABc-$。");
    }

    #[test]
    fn separates_english_words_from_mandarin() {
        assert_eq!(
            split_by_language("用Visual Studio写GPT4"),
            [
                Run::Mandarin("用"),
                Run::Punct(" "),
                Run::English("Visual Studio"),
                Run::Punct(" "),
                Run::Mandarin("写"),
                Run::Punct(" "),
                Run::English("GPT"),
                Run::Punct(" "),
                Run::Mandarin("4"),
            ]
        );
    }

    #[test]
    fn keeps_every_tone() {
        // 妈麻马骂吗
        assert_eq!(
            names_to_kokoro("m_'A55__| m_'A35__| m_'A21__| m_'A51__| m_A11__|"),
            "ma→ ma↗ ma↓ ma↘ ma"
        );
    }

    #[test]
    fn spells_syllables_like_misaki() {
        // 我用, 天, 学, 公园, 了
        assert_eq!(names_to_kokoro("w_'o21__| j_'ong51__|"), "wo↓ jʊ↘ŋ");
        assert_eq!(names_to_kokoro("th_'iE55_n__| S;_'yE35__|"), "tʰjɛ→n ɕɥe↗");
        assert_eq!(
            names_to_kokoro("k_'ong55__| j_'y&35_n__| l_@11__|"),
            "kʊ→ŋ ɥɛ↗n lɤ"
        );
        // 水果, 票, 文, 哦
        assert_eq!(names_to_kokoro("s._w_ei35_k_'uo21__|"), "ʂwei↗kwo↓");
        assert_eq!(names_to_kokoro("ph_j_'Au51__|"), "pʰjau↘");
        assert_eq!(names_to_kokoro("w_'u@35_n__| 'o35__|"), "wə↗n ɔ↗");
    }

    #[test]
    fn tells_a_final_n_from_the_start_of_the_next_syllable() {
        // 顺, 热闹, 认为, 电影
        assert_eq!(names_to_kokoro("s._w_'o-51_n__|"), "ʂwə↘n");
        assert_eq!(names_to_kokoro("z._'o-51_n_Au11__|"), "ɻɤ↘nau");
        assert_eq!(names_to_kokoro("z._@51_n_w_'ei35__|"), "ɻə↘nwei↗");
        assert_eq!(names_to_kokoro("t_iE51_n_j_'i21_N__|"), "tjɛ↘ni↓ŋ");
    }

    #[test]
    fn keeps_the_vowel_when_two_fourth_tones_meet() {
        // 放假
        assert_eq!(names_to_kokoro("f_A53_N_tS;_'iA51__|"), "fa↘ŋʨja↘");
    }

    #[test]
    fn leaves_out_english_names_of_unreadable_characters() {
        assert_eq!(
            names_to_kokoro("X_'Au21__| (en)_t_I44_l_d_@11_(cmn)__| t_@11__|"),
            "xau↓ tɤ"
        );
    }

    #[test]
    fn phonemizes_the_sentence_from_issue_21() {
        let Some(espeak) = bundled_espeak() else {
            return;
        };
        assert_eq!(
            phoneme_string("今天天气很好，我们去公园散步吧。", &espeak).unwrap(),
            "ʨi→n tʰjɛ→n tʰjɛ→n ʨʰi↘ xə↗nxau↓, wo↓ mən ʨʰy↘ kʊ→ŋ ɥɛ↗n sa↘n pu↘ pa."
        );
    }

    #[test]
    fn keeps_the_syllables_before_er() {
        let Some(espeak) = bundled_espeak() else {
            return;
        };
        for (text, phonemes) in [
            ("哪儿", "na↓ ɚ↗"),
            ("一点儿", "i↘tjɛ↓n ɚ↗"),
            ("花兒", "xwa→ ɚ↗"),
            ("儿子", "ɚ↗ ʦɨ"),
        ] {
            assert_eq!(phoneme_string(text, &espeak).unwrap(), phonemes, "{text}");
        }
    }

    #[test]
    fn phonemizes_mixed_english_and_punctuation() {
        let Some(espeak) = bundled_espeak() else {
            return;
        };
        assert_eq!(
            phoneme_string("他说：“hello”，你好！", &espeak).unwrap(),
            "tʰa→ ʂwo→: “həlˈO”, ni↗xau↓!"
        );
        assert_eq!(phoneme_string("", &espeak).unwrap(), "");
        assert_eq!(phoneme_string("hello", &espeak).unwrap(), "həlˈO");
    }

    #[test]
    fn knows_every_phoneme_of_the_main_character_block() {
        let Some(espeak) = bundled_espeak() else {
            return;
        };
        let characters: Vec<String> = ('\u{4E00}'..='\u{9FFF}').map(String::from).collect();
        let characters: Vec<&str> = characters.iter().map(String::as_str).collect();
        let names =
            phonemize_segments_batch(&characters, "cmn", EspeakOutput::PhonemeNames, &espeak)
                .unwrap();

        let vocab = hardcoded_vocab();
        for (character, names) in characters.iter().zip(&names) {
            // Characters without a Mandarin reading are named in English.
            if names.contains("(en)") {
                continue;
            }
            for name in names.split(['_', '|', ' ']).filter(|name| !name.is_empty()) {
                assert!(parse_phoneme(name).is_some(), "{character}: {name}");
            }
            let phonemes = names_to_kokoro(names);
            assert!(!phonemes.is_empty(), "{character}: {names}");
            for symbol in phonemes.chars() {
                assert!(vocab.contains_key(&symbol), "{character}: {symbol}");
            }
        }
    }
}
