//! Text handling that Mandarin and Japanese share.

/// Basic Latin letters and accented ones, such as the "é" in "café".
pub fn is_latin_letter(ch: char) -> bool {
    ch.is_alphabetic() && ch < '\u{0250}'
}

/// Replaces full-width letters, digits and number signs, such as "Ａ" and "１",
/// with their ASCII forms, and the commas inside numbers such as "１，２３４".
/// Other full-width marks are left for `map_punctuation`.
pub fn to_half_width(text: &str) -> String {
    const OFFSET: u32 = 'Ａ' as u32 - 'A' as u32;
    text.char_indices()
        .map(|(idx, ch)| match ch {
            '０'..='９' | 'Ａ'..='Ｚ' | 'ａ'..='ｚ' | '％' | '－' | '．' | '＄' => {
                char::from_u32(ch as u32 - OFFSET).unwrap_or(ch)
            }
            '，' if separates_thousands(&text[..idx], &text[idx + ch.len_utf8()..]) => ',',
            _ => ch,
        })
        .collect()
}

/// Whether a full-width comma belongs to the number around it. Three full-width
/// digits follow it, while the commas of a list usually follow other digits.
fn separates_thousands(before: &str, after: &str) -> bool {
    let is_digit = |ch: &char| matches!(ch, '０'..='９');
    let digits_before = before.chars().rev().take_while(is_digit).count();
    let digits_after = after.chars().take_while(is_digit).count();
    (1..=3).contains(&digits_before) && digits_after == 3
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
    fn keeps_full_width_numbers_whole_and_lists_apart() {
        assert_eq!(to_half_width("１２，３４５，６７８円"), "12,345,678円");
        for list in ["1，2，3", "100，200"] {
            assert_eq!(to_half_width(list), list);
        }
        assert_eq!(to_half_width("１，２，３"), "1，2，3");
        assert_eq!(to_half_width("１，２３４５"), "1，2345");
        assert_eq!(to_half_width("２０２７，１２３"), "2027，123");
        assert_eq!(to_half_width("はい，１２３"), "はい，123");
    }

    #[test]
    fn maps_full_width_punctuation() {
        assert_eq!(map_punctuation("『はい』、え？"), " “はい” , え? ");
    }
}
