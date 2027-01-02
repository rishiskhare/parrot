use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use super::languages::Language;
use super::model::KokoroError;
use crate::model_families::{Voice, VoiceGender};

/// Defaults of American and British English. Every other language defaults to
/// its first voice in alphabetical order.
const DEFAULT_VOICES: [&str; 2] = ["af_heart", "bm_lewis"];

/// Voices in the pack that Parrot doesn't offer. Xiaoni speaks many Mandarin
/// tones wrong, even with the phonemes from misaki, Kokoro's own library.
const HIDDEN_VOICES: [&str; 1] = ["zf_xiaoni"];

/// Describes the voices Parrot offers, named `<language><gender>_<name>` such as
/// "af_heart". They are grouped by language, American English first, with each
/// language's default first in its group.
pub fn describe_voices(mut ids: Vec<&str>) -> Vec<Voice> {
    ids.retain(|id| !HIDDEN_VOICES.contains(id));
    ids.sort_unstable_by_key(|id| (id.chars().next(), !DEFAULT_VOICES.contains(id), *id));
    ids.into_iter().filter_map(describe_voice).collect()
}

/// `None` for a voice of a language that Parrot can't read.
fn describe_voice(id: &str) -> Option<Voice> {
    let language = Language::of_voice(id)?;
    let name = id.split_once('_').map_or(id, |(_, name)| name);
    let mut letters = name.chars();
    let name = letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    });
    Some(Voice {
        id: id.to_string(),
        name,
        language: language.tag.to_string(),
        gender: Some(match id.chars().nth(1) {
            Some('m') => VoiceGender::Male,
            _ => VoiceGender::Female,
        }),
        is_cloned: false,
    })
}

/// Storage for all loaded voice style vectors.
///
/// Each voice is stored as a flat list of style vectors, where each vector
/// has 256 floats. The index into the list corresponds to the phoneme token
/// count, enabling prosody-consistent synthesis.
pub struct VoiceStore {
    voices: HashMap<String, Vec<[f32; 256]>>,
}

impl VoiceStore {
    /// Load all voices from a .npz (numpy zip) file.
    ///
    /// The file should be a standard .npz archive where each entry is a
    /// .npy file named after the voice (e.g., `af_heart.npy`).
    pub fn load(path: &Path) -> Result<Self, KokoroError> {
        let file = File::open(path)?;
        let mut zip = zip::ZipArchive::new(file)
            .map_err(|e| KokoroError::VoiceParse(format!("Failed to open zip archive: {e}")))?;

        let mut voices = HashMap::new();

        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(|e| {
                KokoroError::VoiceParse(format!("Failed to read zip entry {i}: {e}"))
            })?;

            let raw_name = entry
                .name()
                .map_err(|e| {
                    KokoroError::VoiceParse(format!("Failed to read zip entry {i} name: {e}"))
                })?
                .into_owned();
            // Voice name is the entry name without the .npy extension
            let voice_name = raw_name
                .trim_end_matches('/')
                .trim_end_matches(".npy")
                .to_string();

            if voice_name.is_empty() || raw_name.ends_with('/') {
                continue;
            }

            let mut data = Vec::new();
            entry
                .read_to_end(&mut data)
                .map_err(|e| KokoroError::VoiceParse(format!("Failed to read {raw_name}: {e}")))?;

            let style_vectors = parse_npy(&data, &raw_name)?;
            voices.insert(voice_name, style_vectors);
        }

        log::info!("Loaded {} voices", voices.len());
        Ok(Self { voices })
    }

    /// Get the style vector for a voice at the given index.
    ///
    /// The index is clamped to the valid range, so any index is safe.
    pub fn get_style(&self, voice: &str, idx: usize) -> Result<[f32; 256], KokoroError> {
        let styles = self
            .voices
            .get(voice)
            .ok_or_else(|| KokoroError::VoiceNotFound(voice.to_string()))?;

        let clamped = idx.min(styles.len().saturating_sub(1));
        Ok(styles[clamped])
    }

    /// List all available voice names in sorted order.
    pub fn list_voices(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.voices.keys().map(|s| s.as_str()).collect();
        names.sort_unstable();
        names
    }
}

/// Parse a numpy .npy file into a list of style vectors.
///
/// Expects a 2D float32 array of shape `[N, 256]` in little-endian format.
fn parse_npy(data: &[u8], name: &str) -> Result<Vec<[f32; 256]>, KokoroError> {
    // Verify numpy magic bytes: \x93NUMPY
    if data.len() < 10 {
        return Err(KokoroError::VoiceParse(format!(
            "{name}: file too short ({} bytes)",
            data.len()
        )));
    }

    if &data[0..6] != b"\x93NUMPY" {
        return Err(KokoroError::VoiceParse(format!(
            "{name}: invalid numpy magic bytes"
        )));
    }

    // major version at [6], minor at [7], header_len at [8..10] (little-endian u16)
    let header_len = u16::from_le_bytes([data[8], data[9]]) as usize;
    let data_offset = 10 + header_len;

    if data.len() < data_offset {
        return Err(KokoroError::VoiceParse(format!(
            "{name}: header truncated (need {data_offset} bytes, got {})",
            data.len()
        )));
    }

    let float_data = &data[data_offset..];
    if !float_data.len().is_multiple_of(4) {
        return Err(KokoroError::VoiceParse(format!(
            "{name}: float data length {} is not a multiple of 4",
            float_data.len()
        )));
    }

    let n_floats = float_data.len() / 4;
    if !n_floats.is_multiple_of(256) {
        return Err(KokoroError::VoiceParse(format!(
            "{name}: float count {n_floats} is not a multiple of 256 (style vector dim)"
        )));
    }

    let n_styles = n_floats / 256;
    let mut result = Vec::with_capacity(n_styles);

    for i in 0..n_styles {
        let mut vec = [0f32; 256];
        for (j, slot) in vec.iter_mut().enumerate() {
            let offset = (i * 256 + j) * 4;
            *slot = f32::from_le_bytes([
                float_data[offset],
                float_data[offset + 1],
                float_data[offset + 2],
                float_data[offset + 3],
            ]);
        }
        result.push(vec);
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_families::choose_voice;
    use crate::model_families::kokoro::supported_languages;

    /// Every voice in voices-v1.0.bin.
    const VOICE_PACK: &str = "af_alloy af_aoede af_bella af_heart af_jessica af_kore af_nicole \
        af_nova af_river af_sarah af_sky am_adam am_echo am_eric am_fenrir am_liam am_michael \
        am_onyx am_puck am_santa bf_alice bf_emma bf_isabella bf_lily bm_daniel bm_fable \
        bm_george bm_lewis ef_dora em_alex em_santa ff_siwis hf_alpha hf_beta hm_omega hm_psi \
        if_sara im_nicola jf_alpha jf_gongitsune jf_nezumi jf_tebukuro jm_kumo pf_dora pm_alex \
        pm_santa zf_xiaobei zf_xiaoni zf_xiaoxiao zf_xiaoyi zm_yunjian zm_yunxi zm_yunxia \
        zm_yunyang";

    fn voice_pack() -> Vec<Voice> {
        describe_voices(VOICE_PACK.split_whitespace().collect())
    }

    #[test]
    fn describes_voices_from_their_names() {
        let describe = |id| {
            let voice = describe_voice(id).unwrap();
            (voice.name, voice.language, voice.gender)
        };
        let expected = |name: &str, language: &str, gender| {
            (name.to_string(), language.to_string(), Some(gender))
        };

        assert_eq!(
            describe("af_heart"),
            expected("Heart", "en-US", VoiceGender::Female)
        );
        assert_eq!(
            describe("bm_lewis"),
            expected("Lewis", "en-GB", VoiceGender::Male)
        );
        assert_eq!(
            describe("pf_dora"),
            expected("Dora", "pt-BR", VoiceGender::Female)
        );
        assert_eq!(
            describe("zm_yunxi"),
            expected("Yunxi", "zh", VoiceGender::Male)
        );
    }

    #[test]
    fn leaves_out_only_hidden_voices() {
        let voices = voice_pack();
        assert!(voices.iter().all(|voice| voice.id != "zf_xiaoni"));
        assert_eq!(voices.len(), VOICE_PACK.split_whitespace().count() - 1);
    }

    #[test]
    fn auto_picks_the_default_voice_of_each_language() {
        let voices = voice_pack();
        let auto = |language: &str| {
            choose_voice(&voices, None, Some(language))
                .unwrap()
                .id
                .clone()
        };

        let defaults = [
            ("en", "af_heart"),
            ("en-gb", "bm_lewis"),
            ("es", "ef_dora"),
            ("fr", "ff_siwis"),
            ("hi", "hf_alpha"),
            ("it", "if_sara"),
            ("ja", "jf_alpha"),
            ("pt", "pf_dora"),
            ("zh-Hans", "zf_xiaobei"),
            ("zh-Hant", "zf_xiaobei"),
            ("yue", "zf_xiaobei"),
        ];
        assert_eq!(
            defaults.map(|(language, _)| language).to_vec(),
            supported_languages()
        );
        // Other tags the system can report.
        let system = [
            ("en-US", "af_heart"),
            ("en-GB", "bm_lewis"),
            ("en-AU", "af_heart"),
            ("es-AR", "ef_dora"),
            ("fr-CA", "ff_siwis"),
            ("pt-PT", "pf_dora"),
            ("zh-CN", "zf_xiaobei"),
            ("de-DE", "af_heart"),
        ];
        for (language, voice) in defaults.into_iter().chain(system) {
            assert_eq!(auto(language), voice, "{language}");
        }
    }

    #[test]
    fn a_missing_default_falls_back_within_its_language() {
        let voices = describe_voices(vec!["bf_alice", "af_bella", "af_alloy"]);
        let auto = |language| {
            choose_voice(&voices, None, Some(language))
                .unwrap()
                .id
                .as_str()
        };

        assert_eq!(auto("en-US"), "af_alloy");
        assert_eq!(auto("en-GB"), "bf_alice");
        assert_eq!(auto("de"), "af_alloy");
    }
}
