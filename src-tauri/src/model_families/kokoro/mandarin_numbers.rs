//! Writes the numbers in Mandarin text out in Chinese characters. espeak-ng
//! counts large numbers in thousands instead of 万, and skips decimal points,
//! minus signs, "%", "℃" and currency signs.

/// Spells out every number in `text`, along with the signs around it.
pub fn spell_out_numbers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(ch) = rest.chars().next() {
        let before = &text[..text.len() - rest.len()];
        if let Some((spoken, after)) = read_quantity(before, rest) {
            out.push_str(&spoken);
            rest = after;
            continue;
        }
        rest = &rest[ch.len_utf8()..];
        // A pause keeps "5-10" from being read as 五十, "50".
        let joins_numbers = matches!(ch, '-' | '−' | '–' | '~' | '～')
            && rest.starts_with(|next: char| next.is_ascii_digit())
            && ends_in_quantity(before);
        out.push(if joins_numbers { '，' } else { ch });
    }
    out
}

/// Reads the number `text` starts with, along with its minus sign, currency and
/// unit. Returns how it's spoken and the text after it.
fn read_quantity<'a>(before: &str, text: &'a str) -> Option<(String, &'a str)> {
    let mut spoken = String::new();
    let mut rest = text;
    if let Some(after) = rest.strip_prefix(['-', '−']) {
        if ends_in_quantity(before) {
            return None;
        }
        spoken.push('负');
        rest = after;
    }
    let mut currency = None;
    if let Some(after) = rest.strip_prefix(['￥', '¥']) {
        currency = Some("元");
        rest = after;
    } else if let Some(after) = rest.strip_prefix('$') {
        currency = Some("美元");
        rest = after;
    }

    let number = &rest[..number_len(rest)];
    if number.is_empty() {
        return None;
    }
    rest = &rest[number.len()..];

    if let Some(after) = rest.strip_prefix('%') {
        spoken.push_str("百分之");
        rest = after;
    }
    spoken.push_str(&chinese_number(number, rest));
    if let Some(after) = rest.strip_prefix('℃').or(rest.strip_prefix("°C")) {
        spoken.push_str("摄氏度");
        rest = after;
    }
    if let Some(currency) = currency {
        // "￥3万" is "三万元".
        if let Some(scale) = rest.chars().next().filter(|ch| matches!(ch, '万' | '亿')) {
            spoken.push(scale);
            rest = &rest[scale.len_utf8()..];
        }
        if !rest.starts_with(currency) {
            spoken.push_str(currency);
        }
    }
    Some((spoken, rest))
}

/// Whether `text` ends in a number, a word, or a number and a short unit such as
/// "5元". A "-" after one joins two parts, as in "5元-10元"; elsewhere it's a
/// minus sign.
fn ends_in_quantity(text: &str) -> bool {
    let unit_len = text
        .chars()
        .rev()
        .take_while(|ch| !ch.is_ascii() && ch.is_alphabetic())
        .count();
    let before_unit = text.chars().rev().nth(unit_len);
    match unit_len {
        0 => before_unit.is_some_and(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '%' | '℃')),
        1 | 2 => before_unit.is_some_and(|ch| ch.is_ascii_digit()),
        _ => false,
    }
}

/// Length of the number `text` starts with, including decimal points between
/// digits and commas between groups of three digits.
fn number_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let digits_from = |start: usize| {
        bytes[start..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    let mut len = digits_from(0);
    if len == 0 {
        return 0;
    }
    while bytes.get(len) == Some(&b',') && digits_from(len + 1) == 3 {
        len += 4;
    }
    while bytes.get(len) == Some(&b'.') && digits_from(len + 1) > 0 {
        len += 1 + digits_from(len + 1);
    }
    len
}

/// Spells a number such as "1,234.5" in Chinese characters. `after` is the text
/// that follows it.
fn chinese_number(number: &str, after: &str) -> String {
    let mut groups = number.split('.');
    let integer = groups.next().unwrap_or_default();
    let digits = integer.replace(',', "");

    // Codes, phone numbers and years are read digit by digit.
    let is_code = digits.len() > 1 && digits.starts_with('0');
    // A long round number, such as 10000000000, is an amount.
    let is_phone_number = digits.len() >= 11 && digits == integer && !digits.ends_with("00000");
    let is_year = integer.len() == 4 && !digits.ends_with("000") && after.starts_with('年');
    let too_large = digits.len() > 12;

    let mut spoken = if is_code || is_phone_number || is_year || too_large {
        digits.chars().map(chinese_digit).collect()
    } else {
        chinese_integer(&digits)
    };
    for decimals in groups {
        spoken.push('点');
        spoken.extend(decimals.chars().map(chinese_digit));
    }
    spoken
}

/// Spells an integer of at most 12 digits, counting in 万 (10^4) and 亿 (10^8).
fn chinese_integer(digits: &str) -> String {
    const PLACES: [&str; 4] = ["", "十", "百", "千"];
    const GROUPS: [&str; 3] = ["", "万", "亿"];

    let mut out = String::new();
    let mut skipped_zero = false;
    let mut group_has_digits = false;
    for (idx, digit) in digits.chars().enumerate() {
        let place = digits.len() - 1 - idx;
        if digit == '0' {
            skipped_zero = true;
        } else {
            // Any run of zeros between two digits is read as one 零.
            if skipped_zero && !out.is_empty() {
                out.push('零');
            }
            skipped_zero = false;
            group_has_digits = true;
            out.push(chinese_digit(digit));
            out.push_str(PLACES[place % 4]);
        }
        if place.is_multiple_of(4) && group_has_digits {
            out.push_str(GROUPS[place / 4]);
            group_has_digits = false;
            // Zeros that end a group are silent: 100,5000 is 一百万五千.
            skipped_zero = false;
        }
    }
    if out.is_empty() {
        out.push('零');
    }
    // "10" is 十, though "110" is 一百一十.
    match out.strip_prefix("一十") {
        Some(rest) => format!("十{rest}"),
        None => out,
    }
}

fn chinese_digit(ch: char) -> char {
    match ch {
        '0' => '零',
        '1' => '一',
        '2' => '二',
        '3' => '三',
        '4' => '四',
        '5' => '五',
        '6' => '六',
        '7' => '七',
        '8' => '八',
        '9' => '九',
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::spell_out_numbers;

    fn assert_spoken(cases: &[(&str, &str)]) {
        for (text, spoken) in cases {
            assert_eq!(&spell_out_numbers(text), spoken, "{text}");
        }
    }

    #[test]
    fn counts_the_way_chinese_does() {
        assert_spoken(&[
            ("0", "零"),
            ("10", "十"),
            ("15", "十五"),
            ("20", "二十"),
            ("105", "一百零五"),
            ("110", "一百一十"),
            ("1005", "一千零五"),
            ("1050", "一千零五十"),
            ("12345", "一万二千三百四十五"),
            ("10500", "一万零五百"),
            ("100,000", "十万"),
            ("1,000,000", "一百万"),
            ("1005000", "一百万五千"),
            ("100000001", "一亿零一"),
            ("10000000000元", "一百亿元"),
            (
                "123,456,789,012",
                "一千二百三十四亿五千六百七十八万九千零一十二",
            ),
        ]);
    }

    #[test]
    fn reads_codes_and_years_digit_by_digit() {
        assert_spoken(&[
            ("007", "零零七"),
            ("13800138000", "一三八零零一三八零零零"),
            ("2024年", "二零二四年"),
            ("1000年", "一千年"),
        ]);
    }

    #[test]
    fn spells_out_decimals_and_signs() {
        assert_spoken(&[
            ("3.14公斤", "三点一四公斤"),
            ("涨了50%。", "涨了百分之五十。"),
            ("1,234.05%", "百分之一千二百三十四点零五"),
            ("气温是-5℃", "气温是负五摄氏度"),
            ("20°C", "二十摄氏度"),
            ("-3.5%", "负百分之三点五"),
            ("￥99", "九十九元"),
            ("¥99元", "九十九元"),
            ("$1.5万", "一点五万美元"),
        ]);
    }

    #[test]
    fn keeps_joined_numbers_apart() {
        assert_spoken(&[
            ("第5-10页", "第五，十页"),
            ("第5–10页", "第五，十页"),
            ("5元-10元", "五元，十元"),
            ("5%～10%", "百分之五，百分之十"),
            ("2024-12-27", "二千零二十四，十二，二十七"),
        ]);
    }

    #[test]
    fn leaves_text_without_numbers_alone() {
        assert_spoken(&[
            ("", ""),
            ("Wi-Fi很好。", "Wi-Fi很好。"),
            ("- 好～", "- 好～"),
            ("$和%", "$和%"),
            ("3, 4.", "三, 四."),
            ("3,4", "三,四"),
        ]);
    }
}
