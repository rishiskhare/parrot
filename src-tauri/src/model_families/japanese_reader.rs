//! Finds the words in Japanese text and how they're read, for the models that
//! speak Japanese. It runs jpreprocess, a Rust version of Open JTalk's text
//! frontend, with a dictionary that each of these models downloads.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use flate2::read::GzDecoder;
use jpreprocess::{DefaultTokenizer, JPreprocess};
use lindera_dictionary::dictionary::{
    character_definition::CharacterDefinition, connection_cost_matrix::ConnectionCostMatrix,
    metadata::Metadata, prefix_dictionary::PrefixDictionary, unknown_dictionary::UnknownDictionary,
    Dictionary,
};

/// The dictionary in the model's folder, as jpreprocess releases it. jpreprocess
/// can only read the dictionary of its own version, so update both together.
pub const DICTIONARY: &str = "naist-jdic-jpreprocess-0.17.0.tar.gz";

#[derive(Debug, thiserror::Error)]
pub enum DictionaryError {
    #[error(
        "The Japanese dictionary hasn't downloaded yet. Try again in a minute. If it still \
         fails, check your internet connection and restart Parrot."
    )]
    Missing,
    #[error("Couldn't open the Japanese dictionary: {0}")]
    Io(io::Error),
    #[error(
        "The Japanese dictionary is damaged ({0}). Delete this model in Settings → Models, then \
         download it again."
    )]
    Damaged(String),
}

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
    pub fn frontend(&self) -> Result<&JPreprocess<DefaultTokenizer>, DictionaryError> {
        if let Some(frontend) = self.frontend.get() {
            return Ok(frontend);
        }
        let dictionary = load_dictionary(&self.dictionary)?;
        Ok(self
            .frontend
            .get_or_init(|| JPreprocess::with_dictionaries(dictionary, None)))
    }
}

fn load_dictionary(path: &Path) -> Result<Dictionary, DictionaryError> {
    let archive = File::open(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => DictionaryError::Missing,
        _ => DictionaryError::Io(e),
    })?;
    read_archive(archive)
        .map_err(Into::into)
        .and_then(build_dictionary)
        .map_err(|e| DictionaryError::Damaged(e.to_string()))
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

        assert!(matches!(missing, Some(DictionaryError::Missing)));
        for error in [damaged, incomplete] {
            assert!(matches!(error, Some(DictionaryError::Damaged(_))));
        }
    }
}
