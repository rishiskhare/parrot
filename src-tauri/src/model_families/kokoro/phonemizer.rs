use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::mandarin;
use super::model::KokoroError;

/// Configuration for locating the espeak-ng binary and its data directory.
///
/// When paths are `None`, falls back to `"espeak-ng"` on PATH with its
/// compiled-in default data directory.
#[derive(Debug, Clone, Default)]
pub struct EspeakConfig {
    /// Path to the espeak-ng binary. Falls back to `"espeak-ng"` on PATH.
    pub bin_path: Option<PathBuf>,
    /// Path to the espeak-ng-data directory. When set, passed via `--path`.
    pub data_path: Option<PathBuf>,
}

/// Map a voice name prefix to an espeak-ng language code.
///
/// Voice names follow the pattern `{prefix}_{name}` where the two-character
/// prefix encodes the language.
pub fn voice_lang(voice: &str) -> &'static str {
    let prefix = &voice[..voice.len().min(2)];
    match prefix {
        "af" | "am" => "en-us",
        "bf" | "bm" => "en-gb",
        "ef" | "em" => "es",
        "ff" => "fr",
        "hf" | "hm" => "hi",
        "if" | "im" => "it",
        "jf" | "jm" => "ja",
        "pf" | "pm" => "pt-br",
        "zf" | "zm" => "cmn",
        _ => "en-us",
    }
}

/// Convert text to Kokoro phoneme token IDs via espeak-ng.
///
/// # Arguments
/// - `text`: The input text to phonemize
/// - `lang`: espeak-ng language code (e.g. `"en-us"`, `"fr"`, `"ja"`, `"cmn"`)
/// - `vocab`: Mapping from IPA characters to token IDs
///
/// # Returns
/// A `Vec<i64>` of token IDs. Characters not in the vocab are silently dropped,
/// matching the behavior of the Python reference implementation.
pub fn phonemize(
    text: &str,
    lang: &str,
    vocab: &HashMap<char, i64>,
    espeak: &EspeakConfig,
) -> Result<Vec<i64>, KokoroError> {
    let phonemes = match lang {
        "cmn" => mandarin::phoneme_string(text, espeak)?,
        _ => phoneme_string(text, lang, espeak)?,
    };
    Ok(phonemes
        .chars()
        .filter_map(|ch| vocab.get(&ch).copied())
        .collect())
}

/// Converts text to Kokoro phonemes the way misaki's `espeak.py` does: espeak-ng
/// with tied multi-letter phonemes, punctuation kept as written, and espeak's
/// symbols mapped to the ones Kokoro was trained on.
fn phoneme_string(text: &str, lang: &str, espeak: &EspeakConfig) -> Result<String, KokoroError> {
    let parts = split_text_parts(text);
    let segments: Vec<&str> = parts
        .iter()
        .filter_map(|part| match part {
            TextPart::Text(segment) => Some(segment.as_str()),
            TextPart::Punct(_) => None,
        })
        .collect();
    let segment_phonemes = phonemize_words(&segments, lang, espeak)?;

    let mut phonemes = String::new();
    let mut segment_phonemes = segment_phonemes.iter();
    for part in &parts {
        match part {
            TextPart::Text(_) => {
                if let Some(segment) = segment_phonemes.next() {
                    phonemes.push_str(segment);
                }
            }
            TextPart::Punct(punct) => phonemes.push_str(punct),
        }
    }
    Ok(phonemes.trim().to_string())
}

/// Converts segments without punctuation to Kokoro phonemes, for the languages
/// misaki phonemizes with espeak-ng.
pub(super) fn phonemize_words(
    segments: &[&str],
    lang: &str,
    espeak: &EspeakConfig,
) -> Result<Vec<String>, KokoroError> {
    let ipa = phonemize_segments_batch(segments, lang, EspeakOutput::Ipa, espeak)?;
    Ok(ipa
        .iter()
        .map(|ipa| map_espeak_to_kokoro(&clean_espeak_output(ipa), lang))
        .collect())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TextPart {
    Text(String),
    /// Punctuation with the whitespace around it, as written.
    Punct(String),
}

/// Punctuation that misaki keeps as written instead of sending it to espeak.
const PUNCTUATION: &str = ";:,.!?¡¿—…\"«»“”()";

/// Splits text into words for espeak and runs of punctuation. A run of
/// punctuation keeps its surrounding whitespace, as kokoro.js's
/// `(\s*[punctuation]+\s*)+` does.
pub(super) fn split_text_parts(text: &str) -> Vec<TextPart> {
    let mut parts = Vec::new();
    let mut words = String::new();
    let mut run = String::new();
    let mut run_has_punct = false;

    for (idx, ch) in text.char_indices() {
        if ch == '\r' {
            continue;
        }
        // A newline ends a sentence, unless punctuation in the run already does.
        if ch == '\n' && !run_has_punct {
            run.push('.');
            run_has_punct = true;
        } else if let Some(punct) = boundary_punctuation(text, idx, ch) {
            run.push(punct);
            run_has_punct = true;
        } else if ch.is_whitespace() {
            if !run.ends_with(' ') {
                run.push(' ');
            }
        } else {
            flush_run(&mut parts, &mut words, &mut run, &mut run_has_punct);
            words.push(ch);
        }
    }
    flush_run(&mut parts, &mut words, &mut run, &mut run_has_punct);
    if !words.trim().is_empty() {
        parts.push(TextPart::Text(words.trim().to_string()));
    }
    parts
}

/// Ends a run of whitespace and punctuation. A run with punctuation becomes its
/// own part; plain whitespace stays between the words.
fn flush_run(
    parts: &mut Vec<TextPart>,
    words: &mut String,
    run: &mut String,
    has_punct: &mut bool,
) {
    if *has_punct {
        if !words.trim().is_empty() {
            parts.push(TextPart::Text(words.trim().to_string()));
        }
        words.clear();
        parts.push(TextPart::Punct(std::mem::take(run)));
    } else {
        words.push_str(run);
        run.clear();
    }
    *has_punct = false;
}

/// The punctuation `ch` stands for, if it splits the text. A `.` or `,` between
/// digits stays inside the number. Full-width marks become the ASCII ones that
/// Kokoro knows.
fn boundary_punctuation(text: &str, idx: usize, ch: char) -> Option<char> {
    match ch {
        '.' | ',' if is_between_digits(text, idx, ch) => None,
        '。' => Some('.'),
        '！' => Some('!'),
        '？' => Some('?'),
        '：' => Some(':'),
        '；' => Some(';'),
        _ if PUNCTUATION.contains(ch) => Some(ch),
        _ => None,
    }
}

fn is_between_digits(text: &str, idx: usize, ch: char) -> bool {
    text[..idx].ends_with(|c: char| c.is_ascii_digit())
        && text[idx + ch.len_utf8()..].starts_with(|c: char| c.is_ascii_digit())
}

/// misaki's `EspeakFallback.E2M`, in its order: longest key first.
const ENGLISH_E2M: &[(&str, &str)] = &[
    ("ʔˌn\u{0329}", "ʔn"),
    ("ʔn\u{0329}", "ʔn"),
    ("a^ɪ", "I"),
    ("a^ʊ", "W"),
    ("d^ʒ", "ʤ"),
    ("e^ɪ", "A"),
    ("t^ʃ", "ʧ"),
    ("ɔ^ɪ", "Y"),
    ("ə^l", "ᵊl"),
    ("ʲo", "jo"),
    ("ʲə", "jə"),
    ("e", "A"),
    ("ʲ", ""),
    ("ɚ", "əɹ"),
    ("r", "ɹ"),
    ("x", "k"),
    ("ç", "k"),
    ("ɐ", "ə"),
    ("ɬ", "l"),
    ("\u{0303}", ""),
];

/// misaki's `EspeakG2P.e2m`, in its order: sorted by key.
const OTHER_E2M: &[(&str, &str)] = &[
    ("a^ɪ", "I"),
    ("a^ʊ", "W"),
    ("d^z", "ʣ"),
    ("d^ʒ", "ʤ"),
    ("e^ɪ", "A"),
    ("o^ʊ", "O"),
    ("s^s", "S"),
    ("t^s", "ʦ"),
    ("t^ʃ", "ʧ"),
    ("ɔ^ɪ", "Y"),
    ("ə^ʊ", "Q"),
];

/// Maps espeak-ng's tied IPA to Kokoro's phonemes, as misaki's `espeak.py` does:
/// `EspeakFallback` for English and `EspeakG2P` for other languages.
fn map_espeak_to_kokoro(ipa: &str, lang: &str) -> String {
    if !lang.starts_with("en") {
        let mut ps = replace_all(ipa, OTHER_E2M);
        ps = ps.replace('^', "");
        return ps.replace('-', "");
    }

    let mut ps = move_syllabic_marks(&replace_all(ipa, ENGLISH_E2M));
    if lang == "en-gb" {
        ps = ps
            .replace("e^ə", "ɛː")
            .replace("iə", "ɪə")
            .replace("ə^ʊ", "Q");
    } else {
        ps = ps
            .replace("o^ʊ", "O")
            .replace("ɜːɹ", "ɜɹ")
            .replace("ɜː", "ɜɹ")
            .replace("ɪə", "iə")
            .replace('ː', "");
    }
    ps.replace('o', "ɔ")
        .replace('ɾ', "T")
        .replace('ʔ', "t")
        .replace('^', "")
}

fn replace_all(text: &str, table: &[(&str, &str)]) -> String {
    table
        .iter()
        .fold(text.to_string(), |text, (old, new)| text.replace(old, new))
}

/// misaki's `re.sub(r'(\S)̩', r'ᵊ\1', ps).replace(chr(809), '')`: a syllabic
/// consonant becomes a schwa before it.
fn move_syllabic_marks(ps: &str) -> String {
    let mut out: Vec<char> = Vec::with_capacity(ps.len());
    for ch in ps.chars() {
        if ch != '\u{0329}' {
            out.push(ch);
            continue;
        }
        if let Some(prev) = out.pop() {
            if !prev.is_whitespace() {
                out.push('ᵊ');
            }
            out.push(prev);
        }
    }
    out.into_iter().collect()
}

const ESPEAK_SEGMENT_SEPARATOR: &str = "\n\n";

/// How espeak-ng writes phonemes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EspeakOutput {
    /// IPA, with multi-letter phonemes joined by `^` (`a^ɪ`) as misaki expects.
    Ipa,
    /// espeak-ng's own phoneme names, separated by `_`.
    PhonemeNames,
}

impl EspeakOutput {
    fn args(self) -> [&'static str; 2] {
        match self {
            Self::Ipa => ["--ipa", "--tie=^"],
            Self::PhonemeNames => ["-x", "--sep=_"],
        }
    }
}

/// Runs espeak-ng once for all segments and returns its output for each one.
pub(super) fn phonemize_segments_batch(
    segments: &[&str],
    lang: &str,
    format: EspeakOutput,
    espeak: &EspeakConfig,
) -> Result<Vec<String>, KokoroError> {
    if segments.is_empty() {
        return Ok(Vec::new());
    }

    // espeak-ng joins consecutive stdin lines into one clause unless they are
    // separated by a blank line, so blank lines give one output line per segment.
    let batched_input = segments.join(ESPEAK_SEGMENT_SEPARATOR);
    let output = run_espeak(&batched_input, lang, format, espeak)?;
    let lines: Vec<String> = output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect();

    // If the one-line-per-segment assumption breaks, fall back to per-segment invocation.
    if lines.len() != segments.len() {
        return segments
            .iter()
            .map(|segment| run_espeak(segment, lang, format, espeak))
            .collect();
    }

    Ok(lines)
}

/// Joins espeak-ng's output lines with spaces and removes its pause marks (`_`)
/// and language-switch flags such as `(^e^n)`, as misaki's
/// `language_switch='remove-flags'` does.
fn clean_espeak_output(output: &str) -> String {
    let joined = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut cleaned = String::with_capacity(joined.len());
    let mut in_flag = false;
    for ch in joined.chars() {
        match ch {
            '(' => in_flag = true,
            ')' => in_flag = false,
            '_' => {}
            _ if !in_flag => cleaned.push(ch),
            _ => {}
        }
    }
    cleaned
}

/// espeak-ng keeps its data path in a 160-byte buffer on macOS and Linux and
/// silently falls back to its compiled-in default when the path is longer
/// (e.g. macOS App Translocation paths). Run it from the data directory's
/// parent and pass the short directory name instead.
fn espeak_data_path_arg(data_path: &Path) -> (Option<&Path>, OsString) {
    match (data_path.parent(), data_path.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
            (Some(parent), name.to_owned())
        }
        _ => (None, data_path.as_os_str().to_owned()),
    }
}

fn run_espeak(
    input: &str,
    lang: &str,
    format: EspeakOutput,
    espeak: &EspeakConfig,
) -> Result<String, KokoroError> {
    let bin = espeak
        .bin_path
        .as_deref()
        .map(|p| p.as_os_str().to_owned())
        .unwrap_or_else(|| std::ffi::OsString::from("espeak-ng"));
    let mut cmd = Command::new(&bin);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.args(format.args());
    cmd.args(["--stdin", "-q", "-v", lang]);
    if let Some(data_path) = espeak.data_path.as_deref() {
        let (dir, arg) = espeak_data_path_arg(data_path);
        if let Some(dir) = dir {
            cmd.current_dir(dir);
        }
        cmd.arg("--path").arg(arg);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                KokoroError::EspeakNotFound
            } else {
                KokoroError::Io(e)
            }
        })?;

    if let Some(mut stdin) = child.stdin.take() {
        // espeak-ng treats stdin as line-oriented input. Without a final line terminator,
        // the last token can be under-processed. Enforce a canonical, newline-terminated
        // payload as part of this I/O contract.
        let stdin_payload = canonicalize_espeak_stdin_payload(input);
        stdin
            .write_all(stdin_payload.as_bytes())
            .map_err(KokoroError::Io)?;
    }

    let output = child.wait_with_output().map_err(KokoroError::Io)?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(KokoroError::PhonemizerFailed(format!(
            "espeak-ng exited with code {:?}: {stderr}",
            output.status.code()
        )));
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn canonicalize_espeak_stdin_payload(input: &str) -> Cow<'_, str> {
    if input.ends_with('\n') {
        Cow::Borrowed(input)
    } else {
        Cow::Owned(format!("{input}\n"))
    }
}

/// Whether espeak-ng is on the PATH. Tests that need it skip themselves
/// without it, except in CI, where a skipped test would look like a pass.
#[cfg(test)]
pub(super) fn espeak_available() -> bool {
    let available = Command::new("espeak-ng").arg("--version").output().is_ok();
    assert!(
        available || std::env::var_os("CI").is_none(),
        "espeak-ng must be on the PATH in CI"
    );
    available
}

#[cfg(test)]
mod tests {
    use super::{
        canonicalize_espeak_stdin_payload, clean_espeak_output, espeak_available,
        espeak_data_path_arg, map_espeak_to_kokoro, phoneme_string, phonemize, phonemize_words,
        run_espeak, split_text_parts, EspeakConfig, EspeakOutput, TextPart,
        ESPEAK_SEGMENT_SEPARATOR,
    };
    use crate::model_families::kokoro::vocab::hardcoded_vocab;

    #[test]
    fn reads_full_width_punctuation_as_its_ascii_form() {
        let text = |text: &str| TextPart::Text(text.to_string());
        let punct = |punct: &str| TextPart::Punct(punct.to_string());
        assert_eq!(
            split_text_parts("はい。え？わあ！つぎ：あ；"),
            [
                text("はい"),
                punct("."),
                text("え"),
                punct("?"),
                text("わあ"),
                punct("!"),
                text("つぎ"),
                punct(":"),
                text("あ"),
                punct(";"),
            ]
        );
    }

    #[test]
    fn passes_long_espeak_data_paths_relative_to_their_parent() {
        let long = std::path::PathBuf::from(format!(
            "/private/var/folders/{}/AppTranslocation/Parrot.app/Contents/Resources/resources/espeak-ng-data",
            "x".repeat(120)
        ));
        let (dir, arg) = espeak_data_path_arg(&long);
        assert_eq!(dir, long.parent());
        assert_eq!(arg, "espeak-ng-data");

        let (dir, arg) = espeak_data_path_arg(std::path::Path::new("espeak-ng-data"));
        assert_eq!((dir, arg.to_str()), (None, Some("espeak-ng-data")));
    }

    // Builds the long path with a symlink, which needs Unix.
    #[cfg(unix)]
    #[test]
    fn uses_bundled_data_from_a_path_longer_than_espeak_allows() {
        if !espeak_available() {
            return;
        }
        let bundled = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources/espeak-ng-data")
            .canonicalize()
            .unwrap();
        let long_dir = std::env::temp_dir()
            .join("x".repeat(80))
            .join("y".repeat(80));
        std::fs::create_dir_all(&long_dir).unwrap();
        let data = long_dir.join("espeak-ng-data");
        let _ = std::fs::remove_file(&data);
        std::os::unix::fs::symlink(&bundled, &data).unwrap();
        assert!(data.as_os_str().len() > 160);
        let espeak = EspeakConfig {
            bin_path: None,
            data_path: Some(data),
        };
        let ipa = run_espeak("hello", "en-us", EspeakOutput::Ipa, &espeak).unwrap();
        assert!(ipa.contains("həl"), "{ipa}");
    }

    fn punct(text: &str) -> TextPart {
        TextPart::Punct(text.to_string())
    }

    fn text(text: &str) -> TextPart {
        TextPart::Text(text.to_string())
    }

    #[test]
    fn punctuation_keeps_its_surrounding_spaces() {
        assert_eq!(
            split_text_parts("Hello, world. Testing!"),
            vec![
                text("Hello"),
                punct(", "),
                text("world"),
                punct(". "),
                text("Testing"),
                punct("!"),
            ]
        );
        assert_eq!(
            split_text_parts("Wait —\"really\"?"),
            vec![text("Wait"), punct(" —\""), text("really"), punct("\"?")]
        );
    }

    #[test]
    fn newlines_end_a_sentence() {
        assert_eq!(
            split_text_parts("First line\nsecond line"),
            vec![text("First line"), punct("."), text("second line")]
        );
        assert_eq!(
            split_text_parts("Done.\n\nNext"),
            vec![text("Done"), punct(". "), text("Next")]
        );
        assert_eq!(
            split_text_parts("a\r\nb"),
            vec![text("a"), punct("."), text("b")]
        );
    }

    #[test]
    fn keeps_decimal_and_thousands_separators_inside_text() {
        assert_eq!(
            split_text_parts("Version 2.0 reached 1,000 users."),
            vec![text("Version 2.0 reached 1,000 users"), punct(".")]
        );
        assert_eq!(
            split_text_parts("Value 2, next"),
            vec![text("Value 2"), punct(", "), text("next")]
        );
    }

    #[test]
    fn maps_english_espeak_phonemes_like_misaki() {
        assert_eq!(
            map_espeak_to_kokoro("nˈa^ɪn ðˈo^ʊ kˈæɹiɚ flˈuː ɹˈɛd", "en-us"),
            "nˈIn ðˈO kˈæɹiəɹ flˈu ɹˈɛd"
        );
        assert_eq!(
            map_espeak_to_kokoro("t^ʃˈe^ɪn bˈɒtl\u{0329}", "en-us"),
            "ʧˈAn bˈɒtᵊl"
        );
        assert_eq!(map_espeak_to_kokoro("ɡˈə^ʊ flˈuː", "en-gb"), "ɡˈQ flˈuː");
        assert_eq!(map_espeak_to_kokoro("rˈe^ɪn", "en-gb"), "ɹˈAn");
    }

    #[test]
    fn maps_other_espeak_phonemes_like_misaki() {
        assert_eq!(
            map_espeak_to_kokoro("t^ʃˈa^ɪ lə- d^zˈo^ʊ", "fr"),
            "ʧˈI lə ʣˈO"
        );
        assert_eq!(map_espeak_to_kokoro("ɾˈe", "es"), "ɾˈe");
    }

    #[test]
    fn removes_language_switch_flags_and_joins_lines() {
        assert_eq!(
            clean_espeak_output("mɔ̃ (^e^n)kəmpjˈuːtə(^f^r) e"),
            "mɔ̃ kəmpjˈuːtə e"
        );
        assert_eq!(clean_espeak_output("fˈɜːst\nsˈɛkənd\n"), "fˈɜːst sˈɛkənd");
    }

    #[test]
    fn phonemizes_english_with_spaces_after_punctuation() {
        if !espeak_available() {
            return;
        }
        let cfg = EspeakConfig::default();
        assert_eq!(
            phoneme_string("Hello, nine.", "en-us", &cfg).unwrap(),
            "həlˈO, nˈIn."
        );
    }

    #[test]
    fn appends_trailing_newline_for_espeak_stdin() {
        assert_eq!(canonicalize_espeak_stdin_payload("America"), "America\n");
    }

    #[test]
    fn keeps_single_trailing_newline_for_espeak_stdin() {
        assert_eq!(canonicalize_espeak_stdin_payload("America\n"), "America\n");
    }

    #[test]
    fn espeak_output_is_stable_with_or_without_trailing_newline() {
        if !espeak_available() {
            return;
        }

        let cfg = EspeakConfig::default();
        let without_newline =
            run_espeak("America", "en-us", EspeakOutput::Ipa, &cfg).expect("espeak should succeed");
        let with_newline = run_espeak("America\n", "en-us", EspeakOutput::Ipa, &cfg)
            .expect("espeak should succeed");
        assert_eq!(
            without_newline.trim(),
            with_newline.trim(),
            "stdin canonicalization must prevent final-token truncation"
        );
    }

    #[test]
    fn phonemize_keeps_terminal_schwa_for_america() {
        if !espeak_available() {
            return;
        }

        let vocab = hardcoded_vocab();
        let cfg = EspeakConfig::default();
        let ids = phonemize("America", "en-us", &vocab, &cfg).expect("phonemize should succeed");
        let schwa_id = *vocab
            .get(&'ə')
            .expect("hardcoded vocab should include schwa");
        assert_eq!(
            ids.last(),
            Some(&schwa_id),
            "terminal schwa should be preserved for 'America'"
        );
    }

    const MULTI_SEGMENT_SEGMENTS: [&str; 5] = [
        "Parrot multi paragraph test",
        "The first paragraph is short",
        "but it has commas",
        "and a question",
        "It also ends with a period",
    ];

    #[test]
    fn batched_espeak_emits_one_line_per_segment() {
        if !espeak_available() {
            return;
        }

        let cfg = EspeakConfig::default();
        let output = run_espeak(
            &MULTI_SEGMENT_SEGMENTS.join(ESPEAK_SEGMENT_SEPARATOR),
            "en-us",
            EspeakOutput::Ipa,
            &cfg,
        )
        .expect("espeak should succeed");
        let lines = output
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count();
        assert_eq!(
            lines,
            MULTI_SEGMENT_SEGMENTS.len(),
            "a single espeak-ng call must phonemize every segment (no per-segment fallback)"
        );
    }

    #[test]
    fn batched_phonemization_matches_per_segment_phonemization() {
        if !espeak_available() {
            return;
        }

        let cfg = EspeakConfig::default();
        let batched = phonemize_words(&MULTI_SEGMENT_SEGMENTS, "en-us", &cfg)
            .expect("batched phonemize should succeed");
        let individual: Vec<String> = MULTI_SEGMENT_SEGMENTS
            .iter()
            .flat_map(|segment| {
                phonemize_words(&[segment], "en-us", &cfg).expect("phonemize should succeed")
            })
            .collect();
        assert_eq!(batched, individual);
    }
}
