//! Japanese text to Pokka's tokens.
//!
//! Pokka learned Japanese as katakana with pitch accents, which its own library
//! leaves to the app. This module writes them as Pokka's Python frontend does
//! (`pokka/frontend/cjk.py`).

use crate::model_families::japanese_reader::Reader;

/// The katakana for each consonant followed by a, i, u, e and o.
const KATAKANA: &[(&str, [&str; 5])] = &[
    ("", ["ア", "イ", "ウ", "エ", "オ"]),
    ("k", ["カ", "キ", "ク", "ケ", "コ"]),
    ("g", ["ガ", "ギ", "グ", "ゲ", "ゴ"]),
    ("s", ["サ", "スィ", "ス", "セ", "ソ"]),
    ("z", ["ザ", "ズィ", "ズ", "ゼ", "ゾ"]),
    ("t", ["タ", "ティ", "トゥ", "テ", "ト"]),
    ("d", ["ダ", "ディ", "ドゥ", "デ", "ド"]),
    ("n", ["ナ", "ニ", "ヌ", "ネ", "ノ"]),
    ("h", ["ハ", "ヒ", "フ", "ヘ", "ホ"]),
    ("b", ["バ", "ビ", "ブ", "ベ", "ボ"]),
    ("p", ["パ", "ピ", "プ", "ペ", "ポ"]),
    ("m", ["マ", "ミ", "ム", "メ", "モ"]),
    ("r", ["ラ", "リ", "ル", "レ", "ロ"]),
    ("y", ["ヤ", "イ", "ユ", "イェ", "ヨ"]),
    ("w", ["ワ", "ウィ", "ウ", "ウェ", "ウォ"]),
    ("f", ["ファ", "フィ", "フ", "フェ", "フォ"]),
    ("v", ["ヴァ", "ヴィ", "ヴ", "ヴェ", "ヴォ"]),
    ("ts", ["ツァ", "ツィ", "ツ", "ツェ", "ツォ"]),
    ("sh", ["シャ", "シ", "シュ", "シェ", "ショ"]),
    ("ch", ["チャ", "チ", "チュ", "チェ", "チョ"]),
    ("j", ["ジャ", "ジ", "ジュ", "ジェ", "ジョ"]),
    ("kw", ["クヮ", "クィ", "ク", "クェ", "クォ"]),
    ("gw", ["グヮ", "グィ", "グ", "グェ", "グォ"]),
    ("ky", ["キャ", "キ", "キュ", "キェ", "キョ"]),
    ("gy", ["ギャ", "ギ", "ギュ", "ギェ", "ギョ"]),
    ("ty", ["テャ", "テ", "テュ", "テェ", "テョ"]),
    ("dy", ["デャ", "デ", "デュ", "デェ", "デョ"]),
    ("ny", ["ニャ", "ニ", "ニュ", "ニェ", "ニョ"]),
    ("hy", ["ヒャ", "ヒ", "ヒュ", "ヒェ", "ヒョ"]),
    ("by", ["ビャ", "ビ", "ビュ", "ビェ", "ビョ"]),
    ("py", ["ピャ", "ピ", "ピュ", "ピェ", "ピョ"]),
    ("my", ["ミャ", "ミ", "ミュ", "ミェ", "ミョ"]),
    ("ry", ["リャ", "リ", "リュ", "リェ", "リョ"]),
];

/// The tokens that say `text`, or none if it has no reading.
pub fn read(text: &str, reader: &Reader) -> Result<Vec<String>, String> {
    let labels = reader
        .frontend()
        .map_err(|e| e.to_string())?
        .extract_fullcontext(text)
        .map_err(|e| format!("Couldn't read the Japanese text: {e}"))?;

    let mut tokens = Vec::new();
    let mut consonant = "";
    for label in &labels {
        // Silence has no mora.
        let (Some(phoneme), Some(mora), Some(phrase)) = (
            label.phoneme.c.as_deref(),
            &label.mora,
            &label.accent_phrase_curr,
        ) else {
            continue;
        };
        let Some(kana) = katakana(consonant, phoneme) else {
            consonant = phoneme;
            continue;
        };
        consonant = "";
        tokens.extend(kana.chars().map(|kana| format!("<ja:{kana}>")));
        if mora.position_backward == 1 {
            tokens.push("<ja:/>".to_string()); // The accent phrase ends.
        } else if mora.position_forward == phrase.accent_position {
            tokens.push("<ja:↓>".to_string()); // The pitch drops.
        }
    }
    Ok(tokens)
}

/// The katakana that `phoneme` completes, or `None` if it's a consonant, which
/// needs the vowel after it.
fn katakana(consonant: &str, phoneme: &str) -> Option<&'static str> {
    let vowel = match phoneme {
        "N" => return Some("ン"),
        "cl" => return Some("ッ"),
        // A capital is a vowel said without voice.
        "a" | "A" => 0,
        "i" | "I" => 1,
        "u" | "U" => 2,
        "e" | "E" => 3,
        "o" | "O" => 4,
        _ => return None,
    };
    let (_, row) = KATAKANA.iter().find(|(key, _)| *key == consonant)?;
    Some(row[vowel])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn kana(text: &str) -> String {
        read(text, &Reader::built_in())
            .unwrap()
            .iter()
            .map(|token| token.trim_start_matches("<ja:").trim_end_matches('>'))
            .collect()
    }

    /// From Pokka's own tests (`tests/fixtures/frontend_v5.json`).
    #[test]
    fn reads_like_pokkas_python_frontend() {
        assert_eq!(
            kana("朝の柔らかな光が静かな路地に差し込み"),
            "ア↓サノ/ヤワ↓ラカナ/ヒカリ↓ガ/シ↓ズカナ/ロ↓ジニ/サシコミ/"
        );
        // Pokka's Python library uses a variant of Open JTalk that changes some
        // accents, so compare only the sounds here.
        assert_eq!(
            kana("遠くの喫茶店から淹れたての珈琲の香りが漂ってきます").replace(['↓', '/'], ""),
            "トオクノキッサテンカライレタテノコオヒイノカオリガタダヨッテキマス"
        );
    }

    #[test]
    fn reads_palatal_and_loanword_sounds() {
        assert_eq!(kana("東京"), "トオキョオ/");
        assert_eq!(kana("ファイル"), "ファ↓イル/");
    }

    #[test]
    fn has_katakana_for_every_sound_of_the_dictionary() {
        let every_kana = "アイウエオカキクケコガギグゲゴサシスセソザジズゼゾタチツテトダヂヅデド\
            ナニヌネノハヒフヘホバビブベボパピプペポマミムメモヤユヨラリルレロワヲンッヴ\
            キャキュキョギャギュギョシャシュショジャジュジョチャチュチョニャニュニョ\
            ヒャヒュヒョビャビュビョピャピュピョミャミュミョリャリュリョ\
            ファフィフェフォフュヴァヴィヴェヴォウィウェウォイェシェジェチェ\
            ティトゥテュディドゥデュツァツィツェツォスィズィグヮクヮグヮ";
        let labels = Reader::built_in()
            .frontend()
            .unwrap()
            .extract_fullcontext(every_kana)
            .unwrap();
        let consonants: BTreeSet<&str> = labels
            .iter()
            .filter(|label| label.mora.is_some())
            .filter_map(|label| label.phoneme.c.as_deref())
            .filter(|phoneme| katakana("", phoneme).is_none())
            .collect();
        let known = KATAKANA.iter().map(|(consonant, _)| *consonant);
        assert_eq!(consonants, known.filter(|c| !c.is_empty()).collect());
    }
}
