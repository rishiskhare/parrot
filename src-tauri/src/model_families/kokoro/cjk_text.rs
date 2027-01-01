//! Text handling that Mandarin and Japanese share.

/// Basic Latin letters and accented ones, such as the "é" in "café".
pub fn is_latin_letter(ch: char) -> bool {
    ch.is_alphabetic() && ch < '\u{0250}'
}

/// Replaces full-width letters, digits and number signs, such as "Ａ" and "１",
/// with their ASCII forms. Other full-width marks are left for `map_punctuation`.
pub fn to_half_width(text: &str) -> String {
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

/// Replaces full-width punctuation with the marks Kokoro knows, as misaki's
/// `ZHG2P.map_punctuation` does.
pub fn map_punctuation(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        out.push_str(match ch {
            '、' | '，' => ", ",
            '。' => ". ",
            '！' => "! ",
            '：' => ": ",
            '；' => "; ",
            '？' => "? ",
            '«' | '《' | '「' | '『' | '【' => " “",
            '»' | '》' | '」' | '』' | '】' => "” ",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_full_width_text_like_ascii() {
        assert_eq!(to_half_width("１２．５％，ＡＢｃ－＄。"), "12.5%，ABc-$。");
    }

    #[test]
    fn maps_full_width_punctuation() {
        assert_eq!(map_punctuation("『はい』、え？"), " “はい” , え? ");
    }
}
