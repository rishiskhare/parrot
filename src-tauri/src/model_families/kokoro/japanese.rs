//! Japanese text to Kokoro phonemes.
//!
//! espeak-ng can't read kanji. jpreprocess, a Rust version of Open JTalk's text
//! frontend, finds the words and their readings in katakana. This module writes
//! those readings the way misaki's `cutlet.py` does, which is how Kokoro learned
//! Japanese.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, OnceLock};

use flate2::read::GzDecoder;
use jpreprocess::{normalize_text_for_naist_jdic, DefaultTokenizer, JPreprocess};
use lindera_dictionary::dictionary::{
    character_definition::CharacterDefinition, connection_cost_matrix::ConnectionCostMatrix,
    metadata::Metadata, prefix_dictionary::PrefixDictionary, unknown_dictionary::UnknownDictionary,
    Dictionary,
};

use super::cjk_text::{is_latin_letter, map_punctuation, to_half_width};
use super::model::KokoroError;
use super::phonemizer::{phonemize_around_punctuation, phonemize_words, EspeakConfig};

/// The dictionary in the model's folder, as jpreprocess releases it. jpreprocess
/// can only read the dictionary of its own version, so update both together.
pub const DICTIONARY: &str = "naist-jdic-jpreprocess-0.17.0.tar.gz";

/// Finds the words in Japanese text and how they're read.
pub struct Reader {
    dictionary: PathBuf,
    /// Loaded for the first Japanese text, and kept while the model is loaded.
    frontend: OnceLock<JPreprocess<DefaultTokenizer>>,
}

impl Reader {
    pub fn new(model_dir: &Path) -> Self {
        Self {
            dictionary: model_dir.join(DICTIONARY),
            frontend: OnceLock::new(),
        }
    }

    /// A failure isn't kept, because the dictionary may still be downloading.
    fn frontend(&self) -> Result<&JPreprocess<DefaultTokenizer>, KokoroError> {
        if let Some(frontend) = self.frontend.get() {
            return Ok(frontend);
        }
        let dictionary = load_dictionary(&self.dictionary)?;
        Ok(self
            .frontend
            .get_or_init(|| JPreprocess::with_dictionaries(dictionary, None)))
    }
}

fn load_dictionary(path: &Path) -> Result<Dictionary, KokoroError> {
    let archive = File::open(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => KokoroError::JapaneseDictionaryMissing,
        _ => KokoroError::Io(e),
    })?;
    read_archive(archive)
        .map_err(Into::into)
        .and_then(build_dictionary)
        .map_err(|e| KokoroError::JapaneseDictionaryDamaged(e.to_string()))
}

/// The contents of a `.tar.gz` by file name, without folders.
fn read_archive(archive: impl Read) -> io::Result<HashMap<String, Vec<u8>>> {
    let mut files = HashMap::new();
    for entry in tar::Archive::new(GzDecoder::new(archive)).entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        let Some(name) = path.file_name() else {
            continue;
        };
        let name = name.to_string_lossy().into_owned();
        let mut contents = Vec::new();
        entry.read_to_end(&mut contents)?;
        files.insert(name, contents);
    }
    Ok(files)
}

/// Builds the dictionary from its files, as jpreprocess does for the one it can
/// build into a program.
fn build_dictionary(
    mut files: HashMap<String, Vec<u8>>,
) -> Result<Dictionary, Box<dyn std::error::Error>> {
    let mut take = |name: &str| {
        files
            .remove(name)
            .ok_or_else(|| format!("{name} is missing"))
    };
    Ok(Dictionary {
        metadata: Arc::new(Metadata::load(&take("metadata.json")?)?),
        prefix_dictionary: Arc::new(PrefixDictionary::load(
            take("dict.trie")?,
            take("dict.valsidx")?,
            take("dict.vals")?,
            take("dict.wordsidx")?,
            take("dict.words")?,
        )?),
        connection_cost_matrix: Arc::new(ConnectionCostMatrix::load(take("matrix.mtx")?)?),
        character_definition: Arc::new(CharacterDefinition::load(&take("char_def.bin")?)?),
        unknown_dictionary: Arc::new(UnknownDictionary::load(&take("unk.bin")?)?),
    })
}

/// Converts Japanese text, which may contain English words, to Kokoro phonemes.
pub fn phoneme_string(
    text: &str,
    reader: &Reader,
    espeak: &EspeakConfig,
) -> Result<String, KokoroError> {
    let text = spell_out_ranges(&to_half_width(text)).replace('・', " ");
    phonemize_around_punctuation(&map_punctuation(&text), |segments| {
        let segments = segments
            .iter()
            .map(|segment| read_words(segment, reader))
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
fn read_words(text: &str, reader: &Reader) -> Result<Vec<Word>, KokoroError> {
    let mut words = reader
        .frontend()?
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
impl Reader {
    /// Uses the dictionary that only the tests have built in.
    pub fn built_in() -> Self {
        use jpreprocess::{kind::JPreprocessDictionaryKind, SystemDictionaryConfig};

        let dictionary = SystemDictionaryConfig::Bundled(JPreprocessDictionaryKind::NaistJdic)
            .load()
            .unwrap();
        Self {
            dictionary: PathBuf::new(),
            frontend: OnceLock::from(JPreprocess::with_dictionaries(dictionary, None)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_families::kokoro::phonemizer::bundled_espeak;

    /// A `.tar.gz` like the dictionary's, with one file in a folder.
    fn archive(name: &str, contents: &[u8]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_cksum();
        tar.append_data(&mut header, format!("naist-jdic/{name}"), contents)
            .unwrap();
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn reads_the_files_of_an_archive() {
        let files = read_archive(archive("unk.bin", b"words").as_slice()).unwrap();
        assert_eq!(files["unk.bin"], b"words");
    }

    #[test]
    fn says_why_the_dictionary_cannot_load_and_tries_again() {
        let dir = std::env::temp_dir().join(format!("parrot-japanese-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let reader = Reader::new(&dir);
        let missing = reader.frontend().err();
        std::fs::write(dir.join(DICTIONARY), b"not an archive").unwrap();
        let damaged = reader.frontend().err();
        std::fs::write(dir.join(DICTIONARY), archive("unk.bin", b"words")).unwrap();
        let incomplete = reader.frontend().err();
        std::fs::remove_dir_all(&dir).unwrap();

        assert!(matches!(
            missing,
            Some(KokoroError::JapaneseDictionaryMissing)
        ));
        for error in [damaged, incomplete] {
            assert!(matches!(
                error,
                Some(KokoroError::JapaneseDictionaryDamaged(_))
            ));
        }
    }

    fn kana(text: &str) -> String {
        read_words(text, &Reader::built_in())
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
            phoneme_string("「hello」と言って、笑った！", &Reader::built_in(), &espeak).unwrap(),
            "“həlˈO” to iʔte, βaɾaʔta!"
        );
        assert_eq!(
            phoneme_string("", &Reader::built_in(), &espeak).unwrap(),
            ""
        );
    }
}
