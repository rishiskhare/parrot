//! Japanese text to Kokoro phonemes.
//!
//! espeak-ng can't read kanji. jpreprocess, a Rust version of Open JTalk's text
//! frontend, finds the words and their readings in katakana. This module writes
//! those readings the way misaki's `cutlet.py` does, which is how Kokoro learned
//! Japanese.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use jpreprocess::{
    kind::JPreprocessDictionaryKind, normalize_text_for_naist_jdic, DefaultTokenizer, JPreprocess,
    SystemDictionaryConfig,
};

use super::cjk_text::{is_latin_letter, map_punctuation, to_half_width};
use super::model::KokoroError;
use super::phonemizer::{phonemize_around_punctuation, phonemize_words, EspeakConfig};

/// The dictionary is part of the app, so only a broken build fails to load it.
static FRONTEND: LazyLock<Result<JPreprocess<DefaultTokenizer>, String>> = LazyLock::new(|| {
    let dictionary = SystemDictionaryConfig::Bundled(JPreprocessDictionaryKind::NaistJdic)
        .load()
        .map_err(|e| format!("Japanese dictionary: {e}"))?;
    Ok(JPreprocess::with_dictionaries(dictionary, None))
});

/// Converts Japanese text, which may contain English words, to Kokoro phonemes.
pub fn phoneme_string(text: &str, espeak: &EspeakConfig) -> Result<String, KokoroError> {
    let text = spell_out_ranges(&to_half_width(text)).replace('・', " ");
    phonemize_around_punctuation(&map_punctuation(&text), |segments| {
        let segments = segments
            .iter()
            .map(|segment| read_words(segment))
            .collect::<Result<Vec<_>, _>>()?;
        let english: Vec<&str> = segments
            .iter()
            .flatten()
            .filter_map(Word::english)
            .collect();
        let mut english = phonemize_words(&english, "en-us", espeak)?.into_iter();
        Ok(segments
            .iter()
            .map(|words| {
                let words: Vec<String> = words
                    .iter()
                    .map(|word| match word {
                        Word::Kana(kana) => kana_to_kokoro(kana),
                        Word::English(_) => english.next().unwrap_or_default(),
                    })
                    .filter(|phonemes| !phonemes.is_empty())
                    .collect();
                // A doubled consonant joins the words around it, as in 買っ|て.
                words.join(" ").replace("ʔ ", "ʔ").replace(" ʔ", "ʔ")
            })
            .collect())
    })
}

/// Writes the "〜" of a range such as "5〜10" as から, "from".
fn spell_out_ranges(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (idx, ch) in text.char_indices() {
        let after = &text[idx + ch.len_utf8()..];
        let is_range = matches!(ch, '〜' | '～' | '~')
            && !out.is_empty()
            && after.starts_with(|next: char| next.is_ascii_digit());
        if is_range {
            out.push_str("から");
        } else {
            out.push(ch);
        }
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
enum Word {
    /// A word's reading in katakana.
    Kana(String),
    /// A Latin word that the Japanese dictionary doesn't have.
    English(String),
}

impl Word {
    fn english(&self) -> Option<&str> {
        match self {
            Word::English(text) => Some(text),
            Word::Kana(_) => None,
        }
    }
}

/// Splits text without punctuation into words with their readings.
fn read_words(text: &str) -> Result<Vec<Word>, KokoroError> {
    let frontend = FRONTEND
        .as_ref()
        .map_err(|e| KokoroError::PhonemizerFailed(e.clone()))?;
    let mut words = frontend
        .text_to_njd(&normalize_text_for_naist_jdic(text))
        .map_err(|e| KokoroError::PhonemizerFailed(format!("Japanese text: {e}")))?;

    // `preprocess` reads numbers, and spells out the Latin words that have no
    // reading yet letter by letter. Those are read as English instead.
    let unknown: HashSet<String> = words
        .nodes
        .iter()
        .filter(|word| word.get_pron().is_empty())
        .map(|word| to_half_width(word.get_string()))
        .filter(|word| word.chars().all(is_latin_letter))
        .collect();
    words.preprocess();

    Ok(words
        .nodes
        .iter()
        .map(|word| {
            let text = to_half_width(word.get_string());
            if unknown.contains(&text) {
                Word::English(text)
            } else {
                Word::Kana(word.get_pron().to_pure_string())
            }
        })
        .collect())
}

/// misaki's `HEPBURN` table from `cutlet.py`, in katakana.
const KANA: &str = "
    ア=a イ=i ウ=ɯ エ=e オ=o ァ=a ィ=i ゥ=ɯ ェ=e ォ=o イェ=je ウィ=βi ウェ=βe ウォ=βo
    カ=ka キ=kʲi ク=kɯ ケ=ke コ=ko ヵ=ka ヶ=ke
    キェ=kʲe キャ=kʲa キュ=kʲɨ キョ=kʲo クァ=kᵝa クィ=kᵝi クェ=kᵝe クォ=kᵝo
    ガ=ɡa ギ=ɡʲi グ=ɡɯ ゲ=ɡe ゴ=ɡo
    ギャ=ɡʲa ギュ=ɡʲɨ ギョ=ɡʲo グァ=ɡᵝa グィ=ɡᵝi グェ=ɡᵝe グォ=ɡᵝo
    サ=sa シ=ɕi ス=sɨ セ=se ソ=so シェ=ɕe シャ=ɕa シュ=ɕɨ ショ=ɕo
    ザ=ʣa ジ=ʥi ズ=zɨ ゼ=ʣe ゾ=ʣo ジェ=ʥe ジャ=ʥa ジュ=ʥɨ ジョ=ʥo
    タ=ta チ=ʨi ツ=ʦɨ テ=te ト=to チェ=ʨe チャ=ʨa チュ=ʨɨ チョ=ʨo
    ツァ=ʦa ツィ=ʦʲi ツェ=ʦe ツォ=ʦo ティ=tʲi テュ=tʲɨ トゥ=tɯ
    ダ=da ヂ=ʥi ヅ=zɨ デ=de ド=do ヂャ=ʥa ヂュ=ʥɨ ヂョ=ʥo ディ=dʲi デュ=dʲɨ ドゥ=dɯ
    ナ=na ニ=ɲi ヌ=nɯ ネ=ne ノ=no ニェ=ɲe ニャ=ɲa ニュ=ɲɨ ニョ=ɲo
    ハ=ha ヒ=çi フ=ɸɯ ヘ=he ホ=ho ヒェ=çe ヒャ=ça ヒュ=çɨ ヒョ=ço
    ファ=ɸa フィ=ɸʲi フェ=ɸe フォ=ɸo フュ=ɸʲɨ フョ=ɸʲo
    バ=ba ビ=bʲi ブ=bɯ ベ=be ボ=bo ビャ=bʲa ビュ=bʲɨ ビョ=bʲo
    パ=pa ピ=pʲi プ=pɯ ペ=pe ポ=po ピャ=pʲa ピュ=pʲɨ ピョ=pʲo
    マ=ma ミ=mʲi ム=mɯ メ=me モ=mo ミャ=mʲa ミュ=mʲɨ ミョ=mʲo
    ヤ=ja ユ=jɯ ヨ=jo ャ=ja ュ=jɯ ョ=jo
    ラ=ɾa リ=ɾʲi ル=ɾɯ レ=ɾe ロ=ɾo リャ=ɾʲa リュ=ɾʲɨ リョ=ɾʲo
    ワ=βa ヰ=i ヱ=e ヲ=o ヮ=βa
    ヴ=vɯ ヴァ=va ヴィ=vʲi ヴェ=ve ヴォ=vo ヴュ=bʲɨ ヴョ=bʲo";

static SOUNDS: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
    KANA.split_whitespace()
        .filter_map(|entry| entry.split_once('='))
        .collect()
});

/// Writes a reading in katakana as Kokoro phonemes, as misaki's
/// `Cutlet._get_single_mapping` does. Marks without a sound are left out.
fn kana_to_kokoro(kana: &str) -> String {
    let mut out = String::new();
    let mut rest = kana;
    while let Some(first) = rest.chars().next() {
        let (sound, len) = match first {
            'ー' => ("ː".to_string(), first.len_utf8()),
            // The dictionary writes いい as イイ. Kokoro learned it as a long "i".
            'イ' if out.ends_with('i') => ("ː".to_string(), first.len_utf8()),
            'ッ' => ("ʔ".to_string(), first.len_utf8()),
            'ン' => {
                let after = &rest[first.len_utf8()..];
                (
                    n_before(&first_sound(after).0).to_string(),
                    first.len_utf8(),
                )
            }
            _ => first_sound(rest),
        };
        out.push_str(&sound);
        rest = &rest[len..];
    }
    out
}

/// The sound of the first kana, with the small kana after it, and their length.
fn first_sound(kana: &str) -> (String, usize) {
    let mut chars = kana.chars();
    let Some(first) = chars.next() else {
        return (String::new(), 0);
    };
    let first = &kana[..first.len_utf8()];
    let sound = SOUNDS.get(first).copied().unwrap_or_default();
    let Some(small) = chars
        .next()
        .filter(|next| matches!(next, 'ァ' | 'ィ' | 'ゥ' | 'ェ' | 'ォ' | 'ャ' | 'ュ' | 'ョ'))
    else {
        return (sound.to_string(), first.len());
    };
    let pair = &kana[..first.len() + small.len_utf8()];
    let sound = match SOUNDS.get(pair) {
        Some(sound) => sound.to_string(),
        // A pair without its own entry swaps the vowel, as in スィ.
        None => {
            let consonant = sound.strip_suffix(|_: char| true).unwrap_or_default();
            let vowel = SOUNDS
                .get(&pair[first.len()..])
                .copied()
                .unwrap_or_default();
            format!("{consonant}{vowel}")
        }
    };
    (sound, pair.len())
}

/// The sound of ン, which depends on the sound after it.
fn n_before(next: &str) -> &'static str {
    match next.chars().next() {
        Some('m' | 'p' | 'b') => "m",
        Some('k' | 'ɡ') => "ŋ",
        Some('ɲ' | 'ʨ' | 'ʥ') => "ɲ",
        Some('n' | 't' | 'd' | 'ɾ' | 'z') => "n",
        _ => "ɴ",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_families::kokoro::phonemizer::bundled_espeak;

    fn kana(text: &str) -> String {
        read_words(text)
            .unwrap()
            .into_iter()
            .map(|word| match word {
                Word::Kana(kana) => kana.replace('’', ""),
                Word::English(english) => format!("<{english}>"),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn reads_kanji_in_context() {
        assert_eq!(
            kana("今日は東京へ行きます"),
            "キョー ワ トーキョー エ イキ マス"
        );
        assert_eq!(kana("人々"), "ヒトビト");
    }

    #[test]
    fn reads_numbers_with_their_counters() {
        assert_eq!(kana("3人"), "サン ニン");
        assert_eq!(kana("1,234円"), "セン ニ ヒャク サン ジュー ヨ エン");
        assert_eq!(kana("5km"), "ゴ キロメートル");
    }

    #[test]
    fn reads_unknown_latin_words_as_english() {
        assert_eq!(kana("AIとGitHub"), "エーアイ ト <GitHub>");
    }

    #[test]
    fn spells_kana_like_misaki() {
        for (kana, phonemes) in [
            ("キョー", "kʲoː"),
            ("ガッコー", "ɡaʔkoː"),
            ("デス’", "desɨ"),
            ("タノシイ", "tanoɕiː"),
            ("スィ", "si"),
            ("、", ""),
        ] {
            assert_eq!(kana_to_kokoro(kana), phonemes, "{kana}");
        }
    }

    #[test]
    fn fits_n_to_the_sound_after_it() {
        for (kana, phonemes) in [
            ("シンブン", "ɕimbɯɴ"),
            ("テンキ", "teŋkʲi"),
            ("コンニチ", "koɲɲiʨi"),
            ("アンナイ", "annai"),
            ("ホンヤ", "hoɴja"),
        ] {
            assert_eq!(kana_to_kokoro(kana), phonemes, "{kana}");
        }
    }

    #[test]
    fn reads_ranges() {
        assert_eq!(spell_out_ranges("5〜10個"), "5から10個");
        assert_eq!(spell_out_ranges("東京〜大阪"), "東京〜大阪");
    }

    #[test]
    fn phonemizes_mixed_text_and_punctuation() {
        let Some(espeak) = bundled_espeak() else {
            return;
        };
        assert_eq!(
            phoneme_string("「hello」と言って、笑った！", &espeak).unwrap(),
            "“həlˈO” to iʔte, βaɾaʔta!"
        );
        assert_eq!(phoneme_string("", &espeak).unwrap(), "");
    }
}
