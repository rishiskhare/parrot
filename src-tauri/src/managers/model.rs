use crate::model_families::pokka::{self, PokkaVoice};
use crate::model_families::{japanese_reader, kokoro};
use crate::settings::{get_settings, write_settings};
use anyhow::Result;
use futures_util::StreamExt;
use log::{debug, info, warn};
use serde::Serialize;
use specta::Type;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Debug, Clone, Serialize, Type, PartialEq, Eq)]
pub enum EngineType {
    Kokoro,
    Phonon,
    Pokka,
}

/// A single file that must be downloaded as part of a multi-file model.
#[derive(Debug, Clone, Serialize, Type)]
pub struct ModelComponent {
    /// Download URL for this file.
    pub url: String,
    /// Path within the model directory once downloaded, with "/" between folders.
    pub filename: String,
    /// Approximate file size in MB (used for progress display).
    pub size_mb: u64,
    /// Lowercase hex SHA-256 of the file, checked after each download when set.
    pub sha256: Option<String>,
    /// Older files this one supersedes. The model stays usable while they're
    /// present, and they're deleted once this file is downloaded.
    pub replaces: Vec<String>,
    /// The model works without this file, except for the feature that needs it.
    /// An installed model that lacks it gets it the next time Parrot starts.
    #[serde(skip)]
    pub optional: bool,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Directory name under the models directory.
    pub filename: String,
    pub size_mb: u64,
    pub is_downloaded: bool,
    pub is_downloading: bool,
    pub partial_size: u64,
    pub engine_type: EngineType,
    pub naturalness_score: f32, // 0.0 to 1.0, higher sounds more natural
    pub speed_score: f32,       // 0.0 to 1.0, higher is faster
    pub is_recommended: bool,   // Whether this is the recommended model for new users
    pub supported_languages: Vec<String>, // Languages this model supports
    pub supports_voice_cloning: bool,
    /// The files that make up the model, each downloaded into the model directory.
    pub components: Vec<ModelComponent>,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct DownloadProgress {
    pub model_id: String,
    pub downloaded: u64,
    pub total: u64,
    pub percentage: f64,
}

pub struct ModelManager {
    app_handle: AppHandle,
    models_dir: PathBuf,
    /// In the order of [`model_catalog`].
    available_models: Mutex<Vec<ModelInfo>>,
    cancel_flags: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
}

impl ModelManager {
    pub fn new(app_handle: &AppHandle) -> Result<Self> {
        // Create models directory in app data
        let models_dir = app_handle
            .path()
            .app_data_dir()
            .map_err(|e| anyhow::anyhow!("Failed to get app data dir: {}", e))?
            .join("models");

        if !models_dir.exists() {
            fs::create_dir_all(&models_dir)?;
        }

        let manager = Self {
            app_handle: app_handle.clone(),
            models_dir,
            available_models: Mutex::new(model_catalog()),
            cancel_flags: Arc::new(Mutex::new(HashMap::new())),
        };

        // Runs before anything loads a model, so no file here is in use.
        remove_graph_caches(&manager.models_dir);
        for model in manager.get_available_models() {
            remove_superseded_files(&manager.model_dir(&model), &model.components);
        }

        // Check which models are already downloaded
        manager.update_download_status()?;

        manager.update_selected_model(None);

        Ok(manager)
    }

    pub fn get_available_models(&self) -> Vec<ModelInfo> {
        self.available_models.lock().unwrap().clone()
    }

    pub fn model_dir(&self, model: &ModelInfo) -> PathBuf {
        self.models_dir.join(&model.filename)
    }

    pub fn get_model_info(&self, model_id: &str) -> Option<ModelInfo> {
        let models = self.available_models.lock().unwrap();
        models.iter().find(|model| model.id == model_id).cloned()
    }

    fn update_download_status(&self) -> Result<()> {
        // A model is downloading while its download holds a cancel flag that
        // hasn't been set.
        let downloading: HashSet<String> = self
            .cancel_flags
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, cancel)| !cancel.load(Ordering::Relaxed))
            .map(|(id, _)| id.clone())
            .collect();
        let mut models = self.available_models.lock().unwrap();

        for model in models.iter_mut() {
            model.is_downloading = downloading.contains(&model.id);
            let model_dir = self.models_dir.join(&model.filename);
            model.is_downloaded = is_installed(&model_dir, &model.components);
            // Combined size of any in-progress component downloads.
            model.partial_size = model
                .components
                .iter()
                .map(|c| {
                    model_dir
                        .join(format!("{}.partial", c.filename))
                        .metadata()
                        .map(|m| m.len())
                        .unwrap_or(0)
                })
                .sum();
        }

        Ok(())
    }

    /// Selects another downloaded model if the selected one isn't downloaded, or
    /// none if there isn't one. A model about to be deleted counts as not
    /// downloaded.
    pub fn update_selected_model(&self, deleting: Option<&str>) {
        let mut models = self.get_available_models();
        models.retain(|model| Some(model.id.as_str()) != deleting);

        let mut settings = get_settings(&self.app_handle);
        let chosen = choose_model(&models, &settings.selected_model)
            .map(|model| model.id.clone())
            .unwrap_or_default();
        if chosen != settings.selected_model {
            info!(
                "Selected model changed from '{}' to '{}'",
                settings.selected_model, chosen
            );
            settings.selected_model = chosen;
            write_settings(&self.app_handle, settings);
        }
    }

    pub async fn download_model(&self, model_id: &str) -> Result<()> {
        let model_info = self
            .get_model_info(model_id)
            .ok_or_else(|| anyhow::anyhow!("Model not found: {}", model_id))?;

        if model_info.components.is_empty() {
            anyhow::bail!("{model_id} has no files to download");
        }

        let model_dir = self.models_dir.join(&model_info.filename);
        // Single cancellation flag shared across all component downloads
        let (download, cancel_flag) = self.begin_download(model_id)?;

        // Estimate total bytes from declared sizes; used for progress display.
        let total_size_estimate: u64 = model_info
            .components
            .iter()
            .map(|c| c.size_mb * 1024 * 1024)
            .sum();
        let emit_progress = |downloaded: u64, total: u64| {
            let percentage = if total > 0 {
                (downloaded as f64 / total as f64) * 100.0
            } else {
                0.0
            };
            let _ = self.app_handle.emit(
                "model-download-progress",
                &DownloadProgress {
                    model_id: model_id.to_string(),
                    downloaded,
                    total,
                    percentage,
                },
            );
        };

        let downloaded =
            download_components(&model_dir, &model_info.components, &cancel_flag, |bytes| {
                emit_progress(bytes, total_size_estimate)
            })
            .await?;
        let Some(downloaded) = downloaded else {
            info!("Download cancelled for: {}", model_id);
            return Ok(());
        };
        emit_progress(downloaded, downloaded);

        // Mark as complete
        {
            let mut models = self.available_models.lock().unwrap();
            if let Some(model) = models.iter_mut().find(|model| model.id == model_id) {
                model.is_downloaded = is_installed(&model_dir, &model.components);
                model.partial_size = 0;
            }
        }
        drop(download);

        let _ = self.app_handle.emit("model-download-complete", model_id);
        info!("Finished downloading model: {}", model_id);
        Ok(())
    }

    /// Claims the model's download slot. Fails if the model is already
    /// downloading; the slot is released when the returned guard is dropped.
    fn begin_download(&self, model_id: &str) -> Result<(DownloadSlot<'_>, Arc<AtomicBool>)> {
        let cancel_flag = Arc::new(AtomicBool::new(false));
        {
            let mut flags = self.cancel_flags.lock().unwrap();
            if flags.contains_key(model_id) {
                anyhow::bail!("{model_id} is already downloading");
            }
            flags.insert(model_id.to_string(), cancel_flag.clone());
        }
        let mut models = self.available_models.lock().unwrap();
        if let Some(model) = models.iter_mut().find(|model| model.id == model_id) {
            model.is_downloading = true;
        }
        let slot = DownloadSlot {
            manager: self,
            model_id: model_id.to_string(),
        };
        Ok((slot, cancel_flag))
    }

    /// Downloads the files that installed models lack: newer versions of files
    /// they have, and optional files. Then deletes the older versions. Models
    /// keep working with the files they have until then.
    pub async fn download_missing_files(&self) {
        let pending: Vec<ModelInfo> = self
            .get_available_models()
            .into_iter()
            .filter(|model| lacks_files(&self.model_dir(model), &model.components))
            .collect();

        for model in pending {
            info!("Downloading missing files for {}", model.id);
            if let Err(e) = self.download_model(&model.id).await {
                warn!("Couldn't download missing files for {}: {}", model.id, e);
                // The window didn't start this download, so it can't tell.
                let _ = self.app_handle.emit("model-download-failed", &model.id);
                continue;
            }
            remove_superseded_files(&self.model_dir(&model), &model.components);
        }
    }

    pub fn delete_model(&self, model_id: &str) -> Result<()> {
        debug!("ModelManager: delete_model called for: {}", model_id);

        let model_info = self
            .get_model_info(model_id)
            .ok_or_else(|| anyhow::anyhow!("Model not found: {}", model_id))?;

        debug!("ModelManager: Found model info: {:?}", model_info);

        // Component files, and any in-progress `.partial` files, live in the
        // model's directory.
        let model_dir = self.models_dir.join(&model_info.filename);
        if !model_dir.is_dir() {
            return Err(anyhow::anyhow!("No model files found to delete"));
        }
        info!("Deleting model directory at: {:?}", model_dir);
        fs::remove_dir_all(&model_dir)?;

        self.update_download_status()?;

        // Emit event to notify UI
        let _ = self.app_handle.emit("model-deleted", model_id);

        Ok(())
    }

    pub fn cancel_download(&self, model_id: &str) -> Result<()> {
        debug!("ModelManager: cancel_download called for: {}", model_id);

        // Set the cancellation flag to stop the download loop
        {
            let flags = self.cancel_flags.lock().unwrap();
            if let Some(flag) = flags.get(model_id) {
                flag.store(true, Ordering::Relaxed);
                info!("Cancellation flag set for: {}", model_id);
            } else {
                warn!("No active download found for: {}", model_id);
            }
        }

        // Update state immediately for UI responsiveness
        {
            let mut models = self.available_models.lock().unwrap();
            if let Some(model) = models.iter_mut().find(|model| model.id == model_id) {
                model.is_downloading = false;
            }
        }

        // Update download status to reflect current state
        self.update_download_status()?;

        // Emit cancellation event so all UI components can clear their state
        let _ = self.app_handle.emit("model-download-cancelled", model_id);

        info!("Download cancellation initiated for: {}", model_id);
        Ok(())
    }
}

/// Marks a model as downloading until dropped, however the download ends.
struct DownloadSlot<'a> {
    manager: &'a ModelManager,
    model_id: String,
}

impl Drop for DownloadSlot<'_> {
    fn drop(&mut self) {
        self.manager
            .cancel_flags
            .lock()
            .unwrap()
            .remove(&self.model_id);
        let mut models = self.manager.available_models.lock().unwrap();
        if let Some(model) = models.iter_mut().find(|model| model.id == self.model_id) {
            model.is_downloading = false;
        }
    }
}

/// Every model Parrot offers, in the order the app lists them. The first
/// downloaded one is used when the selected model isn't available.
fn model_catalog() -> Vec<ModelInfo> {
    vec![
        kokoro_model(),
        phonon_model(),
        pokka_model(),
        pokka_mini_model(),
    ]
}

/// A file that a model can't work without.
fn required_file(url: String, filename: &str, size_mb: u64, sha256: &str) -> ModelComponent {
    ModelComponent {
        url,
        filename: filename.to_string(),
        size_mb,
        sha256: Some(sha256.to_string()),
        replaces: Vec::new(),
        optional: false,
    }
}

/// jpreprocess's Japanese dictionary.
fn japanese_dictionary() -> ModelComponent {
    required_file(
        "https://github.com/jpreprocess/jpreprocess/releases/download/v0.17.0/naist-jdic-jpreprocess.tar.gz".to_string(),
        japanese_reader::DICTIONARY,
        16,
        "d4eeca55d17830325c8d837f12dd003c60d9ccc2ed89dabbbe6fb02c1e275a74",
    )
}

/// gradium/phonon-31m-en at a pinned revision.
const PHONON_MODEL_URL: &str =
    "https://huggingface.co/gradium/phonon-31m-en/resolve/0a1604157a6c659480e779361a61f809451d0d49";
/// The voices folder of gradium/phonon-voices at a pinned revision.
const PHONON_VOICES_URL: &str = "https://huggingface.co/gradium/phonon-voices/resolve/48cc4f312168a83651a71485b58640f09ad4bc36/voices";

/// Phonon-31M, and four of its voices.
fn phonon_model() -> ModelInfo {
    use crate::model_families::phonon;

    let model_file = |path: &str, size_mb, sha256: &str| {
        required_file(format!("{PHONON_MODEL_URL}/{path}"), path, size_mb, sha256)
    };
    let mut components = vec![
        model_file(
            phonon::WEIGHTS,
            62,
            "a7d9aad2cd6dc66473f24a08bc6d2939030ef4d751ef82349361fbef3272dbae",
        ),
        model_file(
            "config.json",
            0,
            "b5d0f88353638370d94035b7d73d7d6577c0554d78f8d7ecfd40490aae39ae85",
        ),
        model_file(
            "tokenizer.json",
            1,
            "691a00068fa7b989f2f3e5ae5daa2d1a5bb319f2d5360deafcfb19a8bb6e7936",
        ),
    ];
    components.extend(phonon::VOICES.iter().map(|voice| {
        let url = format!("{PHONON_VOICES_URL}/{}.safetensors", voice.hub_id);
        required_file(url, &voice.filename(), 1, voice.sha256)
    }));

    ModelInfo {
        id: "phonon".to_string(),
        name: "Phonon-31M".to_string(),
        description: "Small and fast, English only".to_string(),
        filename: "phonon".to_string(),
        size_mb: components.iter().map(|c| c.size_mb).sum(),
        is_downloaded: false,
        is_downloading: false,
        partial_size: 0,
        engine_type: EngineType::Phonon,
        naturalness_score: 0.85,
        speed_score: 0.90,
        is_recommended: false,
        supported_languages: vec!["en".to_string()],
        supports_voice_cloning: false,
        components,
    }
}

/// bgub/pokka at a pinned revision.
const POKKA_URL: &str =
    "https://huggingface.co/bgub/pokka/resolve/1d01f1defb43f71f35869675f0dd00be3a366ed1";

/// The files of a Pokka model: those in `folder` of bgub/pokka, and the Japanese
/// dictionary.
fn pokka_components(
    folder: &str,
    weights: (u64, &str),
    config_sha256: &str,
    voices: &[&PokkaVoice],
) -> Vec<ModelComponent> {
    let file = |path: &str, size_mb, sha256: &str| {
        required_file(
            format!("{POKKA_URL}/{folder}/{path}"),
            path,
            size_mb,
            sha256,
        )
    };
    let (weights_size_mb, weights_sha256) = weights;
    let mut components = vec![
        file(pokka::WEIGHTS, weights_size_mb, weights_sha256),
        file("config.json", 0, config_sha256),
        file(
            "tokenizer-v5.json",
            1,
            "631b948cc618319785a833f1d210b2d4c4278e7a2690cc0d559578e771036b46",
        ),
        file(
            "assets/en_gb.json.gz",
            1,
            "d428710d59953a0025471750112ba8c60f2e9c355d6127cc3341d49097242a55",
        ),
        file(
            "assets/en_pos.bin.gz",
            1,
            "bc01b62dbef62ebc5620f0b43671598dd4b2543bba663fc7e4ff4c46a21f5327",
        ),
        file(
            "assets/en_us.json.gz",
            1,
            "321b89f9cb51f374bee52c06d29a12af8bace6319266568d37c61185163f99b0",
        ),
        file(
            "assets/fr_ipa.json.gz",
            1,
            "48d90776a0cbcf27e947a4a48f24c73117ae3a2aba37d53ea1568740a9e3dae9",
        ),
        file(
            "assets/ru_stress.json.gz",
            2,
            "c90d5eb5144d828b1ba92b423ead39d18c765eef3060e3345f5afb5688539901",
        ),
        file(
            "assets/zh_phrases.json.gz",
            2,
            "b96fcd897a3e9c58260b51afbac017f6c9994fb1e1851205fc45f6a199a97837",
        ),
        japanese_dictionary(),
    ];
    components.extend(
        voices
            .iter()
            .map(|voice| file(&voice.filename(), 0, voice.sha256)),
    );
    components
}

fn pokka_model() -> ModelInfo {
    let voices: Vec<&PokkaVoice> = pokka::VOICES
        .iter()
        .chain(pokka::FULL_MODEL_VOICES)
        .collect();
    let components = pokka_components(
        "pokka-q8",
        (
            464,
            "6283fb01fecf1e36088b493928cdfebee317fa2e717dec37798f9823c4264e90",
        ),
        "183e9f4f1f28b9685738e921cbb7b7d7678fb9758fb85e503b3e94f42cc7807d",
        &voices,
    );
    ModelInfo {
        id: "pokka".to_string(),
        name: "Pokka".to_string(),
        description: "Supports 25 languages".to_string(),
        filename: "pokka".to_string(),
        size_mb: components.iter().map(|c| c.size_mb).sum(),
        is_downloaded: false,
        is_downloading: false,
        partial_size: 0,
        engine_type: EngineType::Pokka,
        naturalness_score: 0.75,
        speed_score: 0.60,
        is_recommended: false,
        supported_languages: pokka::languages(&voices),
        supports_voice_cloning: true,
        components,
    }
}

fn pokka_mini_model() -> ModelInfo {
    let voices: Vec<&PokkaVoice> = pokka::VOICES.iter().collect();
    let components = pokka_components(
        "pokka-mini-q8",
        (
            144,
            "67bc4bab4f51d418e4252bb4cdacfe4f68e52df6de38977519cc12731d7d869c",
        ),
        "315296e750449ce832c087687698a7d61ffd7b29407d9e45d9b91c1812931cdf",
        &voices,
    );
    ModelInfo {
        id: "pokka-mini".to_string(),
        name: "Pokka Mini".to_string(),
        description: "Fast and supports 15 languages".to_string(),
        filename: "pokka-mini".to_string(),
        size_mb: components.iter().map(|c| c.size_mb).sum(),
        is_downloaded: false,
        is_downloading: false,
        partial_size: 0,
        engine_type: EngineType::Pokka,
        naturalness_score: 0.70,
        speed_score: 0.90,
        is_recommended: false,
        supported_languages: pokka::languages(&voices),
        supports_voice_cloning: true,
        components,
    }
}

/// The selected model if it's downloaded, or else the first downloaded one.
fn choose_model<'a>(models: &'a [ModelInfo], selected: &str) -> Option<&'a ModelInfo> {
    let mut downloaded = models.iter().filter(|model| model.is_downloaded);
    downloaded
        .clone()
        .find(|model| model.id == selected)
        .or_else(|| downloaded.next())
}

/// Kokoro-82M v1.0: onnx-community's 8-bit weight export, the voice pack from
/// thewh1teagle/kokoro-onnx, and jpreprocess's Japanese dictionary.
fn kokoro_model() -> ModelInfo {
    ModelInfo {
        id: "kokoro".to_string(),
        name: "Kokoro-82M".to_string(),
        description: "Fast and supports 8 languages".to_string(),
        filename: "kokoro".to_string(),
        size_mb: 213,
        is_downloaded: false,
        is_downloading: false,
        partial_size: 0,
        engine_type: EngineType::Kokoro,
        naturalness_score: 0.80,
        speed_score: 0.80,
        is_recommended: true,
        supported_languages: kokoro::supported_languages(),
        supports_voice_cloning: false,
        components: vec![
            ModelComponent {
                url: "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231/onnx/model_uint8.onnx".to_string(),
                filename: "kokoro-v1.0.uint8.onnx".to_string(),
                size_mb: 170,
                sha256: Some(
                    "6607a397d77b8514065420b7c1e7320117f7aabfdb45ce15f0050c5b0fe75aea".to_string(),
                ),
                replaces: vec!["kokoro-quant-convinteger.onnx".to_string()],
                optional: false,
            },
            ModelComponent {
                url: "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/voices-v1.0.bin".to_string(),
                filename: "voices-v1.0.bin".to_string(),
                size_mb: 27,
                sha256: Some(
                    "bca610b8308e8d99f32e6fe4197e7ec01679264efed0cac9140fe9c29f1fbf7d".to_string(),
                ),
                replaces: Vec::new(),
                optional: false,
            },
            ModelComponent {
                optional: true,
                ..japanese_dictionary()
            },
        ],
    }
}

/// True when the model can be used: every component it can't work without is
/// present.
fn is_installed(model_dir: &Path, components: &[ModelComponent]) -> bool {
    !components.is_empty()
        && components
            .iter()
            .all(|c| c.optional || component_present(model_dir, c))
}

/// True for an installed model without the current version of all its files.
fn lacks_files(model_dir: &Path, components: &[ModelComponent]) -> bool {
    is_installed(model_dir, components)
        && components
            .iter()
            .any(|c| !model_dir.join(&c.filename).exists())
}

/// True when the component's file, or an older file it replaces, is on disk.
fn component_present(model_dir: &Path, component: &ModelComponent) -> bool {
    model_dir.join(&component.filename).exists()
        || component
            .replaces
            .iter()
            .any(|old| model_dir.join(old).exists())
}

/// Deletes the older files a component replaces once the component itself is
/// on disk. A file that can't be deleted is retried on the next start.
fn remove_superseded_files(model_dir: &Path, components: &[ModelComponent]) {
    for component in components {
        if !model_dir.join(&component.filename).exists() {
            continue;
        }
        for old in &component.replaces {
            let path = model_dir.join(old);
            if !path.exists() {
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) => info!("Removed {:?}, replaced by {}", path, component.filename),
                Err(e) => warn!("Couldn't remove {:?}: {}", path, e),
            }
        }
    }
}

/// Deletes `*-optimized.onnx` graph caches that earlier versions wrote into
/// model directories.
fn remove_graph_caches(models_dir: &Path) {
    let Ok(dirs) = fs::read_dir(models_dir) else {
        return;
    };
    for dir in dirs.flatten().map(|entry| entry.path()) {
        let Ok(files) = fs::read_dir(&dir) else {
            continue;
        };
        for path in files.flatten().map(|entry| entry.path()) {
            let is_cache = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with("-optimized.onnx"));
            if !is_cache {
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) => info!("Removed unused graph cache {:?}", path),
                Err(e) => warn!("Couldn't remove graph cache {:?}: {}", path, e),
            }
        }
    }
}

/// How long a download waits to connect, or for more data, before it fails. The
/// next attempt continues from the data it has.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30);

fn download_client(timeout: Duration) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(timeout)
        .read_timeout(timeout)
        .build()
}

/// Downloads the components that `model_dir` lacks, and returns the size of them
/// all, or `None` if the download was cancelled. `on_progress` gets the bytes
/// present so far.
async fn download_components(
    model_dir: &Path,
    components: &[ModelComponent],
    cancel_flag: &AtomicBool,
    on_progress: impl Fn(u64),
) -> Result<Option<u64>> {
    let client = download_client(DOWNLOAD_TIMEOUT)?;
    let mut total = 0;
    for component in components {
        let download = download_component(&client, model_dir, component, cancel_flag, |bytes| {
            on_progress(total + bytes)
        });
        match download.await {
            Ok(Some(bytes)) => total += bytes,
            Ok(None) => return Ok(None),
            // A download can stall, be cancelled, and then time out.
            Err(_) if cancel_flag.load(Ordering::Relaxed) => return Ok(None),
            // The next start tries again.
            Err(e) if component.optional => {
                warn!("Continuing without {}: {}", component.filename, e);
            }
            Err(e) => return Err(e),
        }
    }
    Ok(Some(total))
}

/// Downloads one component unless it's already on disk, and returns its size, or
/// `None` if the download was cancelled.
async fn download_component(
    client: &reqwest::Client,
    model_dir: &Path,
    component: &ModelComponent,
    cancel_flag: &AtomicBool,
    on_progress: impl Fn(u64),
) -> Result<Option<u64>> {
    let final_path = model_dir.join(&component.filename);
    let partial_path = model_dir.join(format!("{}.partial", component.filename));

    if let Ok(metadata) = final_path.metadata() {
        return Ok(Some(metadata.len()));
    }

    // Resume from partial file if one exists.
    let mut resume_from: u64 = if partial_path.exists() {
        let size = partial_path.metadata()?.len();
        info!(
            "Resuming component {} from byte {}",
            component.filename, size
        );
        size
    } else {
        info!(
            "Downloading component {} from {}",
            component.filename, component.url
        );
        0
    };
    if let Some(folder) = partial_path.parent() {
        fs::create_dir_all(folder)?;
    }

    let mut request = client.get(&component.url);
    if resume_from > 0 {
        request = request.header("Range", format!("bytes={}-", resume_from));
    }
    let mut response = request.send().await?;

    // If server ignored our Range request and returned 200, restart fresh.
    if resume_from > 0 && response.status() == reqwest::StatusCode::OK {
        warn!(
            "Server doesn't support range requests for {}, restarting",
            component.filename
        );
        drop(response);
        let _ = fs::remove_file(&partial_path);
        resume_from = 0;
        response = client.get(&component.url).send().await?;
    }

    if !response.status().is_success() {
        anyhow::bail!(
            "Failed to download {}: HTTP {}",
            component.filename,
            response.status()
        );
    }

    // Expected size of the whole file (partial content + already downloaded).
    let expected_size: u64 = resume_from
        + response
            .content_length()
            .unwrap_or(component.size_mb * 1024 * 1024);
    let mut downloaded: u64 = resume_from;
    let mut stream = response.bytes_stream();

    let mut file = if resume_from > 0 {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&partial_path)?
    } else {
        std::fs::File::create(&partial_path)?
    };

    on_progress(downloaded);
    let mut last_progress = Instant::now();
    let throttle_duration = Duration::from_millis(100);

    while let Some(chunk) = stream.next().await {
        if cancel_flag.load(Ordering::Relaxed) {
            return Ok(None);
        }

        let chunk = chunk?;
        file.write_all(&chunk)?;
        downloaded += chunk.len() as u64;

        if last_progress.elapsed() >= throttle_duration {
            on_progress(downloaded);
            last_progress = Instant::now();
        }
    }

    file.flush()?;
    drop(file);

    // Verify the file is complete.
    if expected_size > 0 {
        let actual = partial_path.metadata()?.len();
        if actual != expected_size {
            let _ = fs::remove_file(&partial_path);
            anyhow::bail!(
                "Download of {} incomplete: expected {} bytes, got {}",
                component.filename,
                expected_size,
                actual
            );
        }
    }

    if let Some(expected) = &component.sha256 {
        let path = partial_path.clone();
        let actual = tauri::async_runtime::spawn_blocking(move || file_sha256(&path)).await??;
        if !actual.eq_ignore_ascii_case(expected) {
            let _ = fs::remove_file(&partial_path);
            anyhow::bail!(
                "Checksum mismatch for {}: expected sha256 {}, got {}",
                component.filename,
                expected,
                actual
            );
        }
        info!("Verified {} (sha256 {})", component.filename, actual);
    }

    // Atomically promote the partial file to its final name.
    fs::rename(&partial_path, &final_path)?;
    info!("Downloaded component: {}", component.filename);
    Ok(Some(downloaded))
}

/// Lowercase hex SHA-256 of a file.
fn file_sha256(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    std::io::copy(&mut File::open(path)?, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(test)]
mod catalog_tests {
    use super::*;

    #[test]
    fn models_have_unique_ids_and_folders() {
        let catalog = model_catalog();
        let mut ids: Vec<_> = catalog.iter().map(|m| m.id.as_str()).collect();
        let mut folders: Vec<_> = catalog.iter().map(|m| m.filename.as_str()).collect();
        ids.sort();
        ids.dedup();
        folders.sort();
        folders.dedup();
        assert_eq!(ids.len(), catalog.len());
        assert_eq!(folders.len(), catalog.len());
    }

    #[test]
    fn every_file_is_pinned_and_checked() {
        for model in model_catalog() {
            let mut files: Vec<_> = model.components.iter().map(|c| &c.filename).collect();
            files.sort();
            files.dedup();
            assert_eq!(files.len(), model.components.len(), "{}", model.id);
            for component in &model.components {
                let sha256 = component.sha256.as_deref().unwrap_or_default();
                assert_eq!(sha256.len(), 64, "{}", component.filename);
                assert!(component.url.starts_with("https://"), "{}", component.url);
            }
        }
    }

    #[test]
    fn phonon_downloads_its_weights_and_every_voice() {
        use crate::model_families::phonon;

        let model = phonon_model();
        let files: Vec<_> = model
            .components
            .iter()
            .map(|c| c.filename.clone())
            .collect();
        assert!(files.contains(&phonon::WEIGHTS.to_string()));
        assert!(files.contains(&"config.json".to_string()));
        assert!(files.contains(&"tokenizer.json".to_string()));
        for voice in &phonon::VOICES {
            assert!(files.contains(&voice.filename()), "{}", voice.id);
        }
    }

    /// Pokka skips a missing dictionary without an error, then misreads words,
    /// so the model must not count as installed without each of these files.
    #[test]
    fn pokka_requires_every_dictionary_and_voice() {
        for (model, languages, voices) in [(pokka_model(), 27, 40), (pokka_mini_model(), 17, 30)] {
            assert_eq!(model.supported_languages.len(), languages);
            let required: Vec<_> = model
                .components
                .iter()
                .filter(|c| !c.optional)
                .map(|c| c.filename.as_str())
                .collect();
            for file in [
                "model.safetensors",
                "config.json",
                "tokenizer-v5.json",
                "assets/en_gb.json.gz",
                "assets/en_pos.bin.gz",
                "assets/en_us.json.gz",
                "assets/fr_ipa.json.gz",
                "assets/ru_stress.json.gz",
                "assets/zh_phrases.json.gz",
                japanese_reader::DICTIONARY,
            ] {
                assert!(required.contains(&file), "{file}");
            }
            let presets = required.iter().filter(|f| f.starts_with("voices/presets/"));
            assert_eq!(presets.count(), voices);
        }
    }
}

#[cfg(test)]
mod download_tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;
    use std::thread;

    /// Whether a download times out when the server sends `reply`, then nothing
    /// more for 5 seconds.
    fn times_out_after(reply: &'static str) -> bool {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        thread::spawn(move || {
            let (mut connection, _) = server.accept().unwrap();
            let _ = connection.read(&mut [0; 1024]);
            connection.write_all(reply.as_bytes()).unwrap();
            thread::sleep(Duration::from_secs(5));
        });
        tauri::async_runtime::block_on(async {
            let client = download_client(Duration::from_millis(200)).unwrap();
            let result = match client.get(url).send().await {
                Ok(response) => response.bytes().await,
                Err(e) => Err(e),
            };
            result.unwrap_err().is_timeout()
        })
    }

    #[test]
    fn a_download_fails_when_the_server_stops_sending() {
        assert!(times_out_after(""), "no reply");
        assert!(
            times_out_after("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n12345"),
            "half a file"
        );
    }

    /// Downloads a required and an optional file from a server that refuses
    /// `refused`. Returns the size it reports, and whether the model is installed.
    fn install_without(refused: &'static str) -> (Option<u64>, bool) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        thread::spawn(move || {
            for connection in server.incoming() {
                let mut connection = connection.unwrap();
                let mut request = [0; 1024];
                let length = connection.read(&mut request).unwrap();
                let request = String::from_utf8_lossy(&request[..length]);
                let reply = if request.starts_with(&format!("GET /{refused} ")) {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\n12345"
                };
                connection.write_all(reply.as_bytes()).unwrap();
            }
        });
        let component = |filename: &str, optional| ModelComponent {
            url: format!("http://{address}/{filename}"),
            filename: filename.to_string(),
            size_mb: 0,
            sha256: None,
            replaces: Vec::new(),
            optional,
        };
        let components = [
            component("optional", true),
            component("folder/required", false),
        ];
        let dir = std::env::temp_dir().join(format!(
            "parrot-no-{}-{}",
            refused.replace('/', "-"),
            std::process::id()
        ));
        let cancel = AtomicBool::new(false);
        let size =
            tauri::async_runtime::block_on(download_components(&dir, &components, &cancel, |_| {}));
        let installed = is_installed(&dir, &components);
        fs::remove_dir_all(&dir).unwrap();
        (size.ok().flatten(), installed)
    }

    #[test]
    fn a_model_installs_without_an_optional_file() {
        assert_eq!(install_without("optional"), (Some(5), true));
    }

    #[test]
    fn a_model_does_not_install_without_a_required_file() {
        assert_eq!(install_without("folder/required"), (None, false));
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    fn model(id: &str, is_downloaded: bool) -> ModelInfo {
        ModelInfo {
            id: id.to_string(),
            is_downloaded,
            ..kokoro_model()
        }
    }

    fn chosen<'a>(models: &'a [ModelInfo], selected: &str) -> Option<&'a str> {
        choose_model(models, selected).map(|model| model.id.as_str())
    }

    #[test]
    fn keeps_the_selected_model_while_it_is_downloaded() {
        let models = [model("a", true), model("b", true)];
        assert_eq!(chosen(&models, "b"), Some("b"));
    }

    #[test]
    fn falls_back_to_the_first_downloaded_model() {
        let models = [
            model("a", false),
            model("b", true),
            model("c", true),
            model("d", false),
        ];
        assert_eq!(chosen(&models, "d"), Some("b"));
        assert_eq!(chosen(&models, "unknown"), Some("b"));
        assert_eq!(chosen(&models, ""), Some("b"));
    }

    #[test]
    fn chooses_nothing_when_no_model_is_downloaded() {
        assert_eq!(chosen(&[model("a", false)], "a"), None);
        assert_eq!(chosen(&[], "a"), None);
    }
}

#[cfg(test)]
mod file_tests {
    use super::*;

    /// A fresh, empty directory for one test.
    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("parrot-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn component(filename: &str, replaces: &[&str]) -> ModelComponent {
        ModelComponent {
            url: String::new(),
            filename: filename.to_string(),
            size_mb: 0,
            sha256: None,
            replaces: replaces.iter().map(|s| s.to_string()).collect(),
            optional: false,
        }
    }

    /// Whether Kokoro is installed, and lacks files, with these files on disk.
    fn kokoro_with(test: &str, files: &[&str]) -> (bool, bool) {
        let dir = test_dir(test);
        for file in files {
            fs::write(dir.join(file), b"").unwrap();
        }
        let components = kokoro_model().components;
        let result = (
            is_installed(&dir, &components),
            lacks_files(&dir, &components),
        );
        fs::remove_dir_all(&dir).unwrap();
        result
    }

    #[test]
    fn kokoro_works_while_the_japanese_dictionary_is_missing() {
        let mut files = vec!["kokoro-v1.0.uint8.onnx", "voices-v1.0.bin"];
        assert_eq!(kokoro_with("no-dictionary", &files), (true, true));
        files.push(japanese_reader::DICTIONARY);
        assert_eq!(kokoro_with("all-files", &files), (true, false));
    }

    #[test]
    fn startup_downloads_nothing_for_a_model_that_is_not_installed() {
        assert_eq!(kokoro_with("no-files", &[]), (false, false));
        assert_eq!(
            kokoro_with("no-voices", &["kokoro-v1.0.uint8.onnx"]),
            (false, false)
        );
    }

    #[test]
    fn startup_updates_an_installed_model_with_an_older_file() {
        let files = [
            "kokoro-quant-convinteger.onnx",
            "voices-v1.0.bin",
            japanese_reader::DICTIONARY,
        ];
        assert_eq!(kokoro_with("older-file", &files), (true, true));
    }

    #[test]
    fn hashes_files_with_sha256() {
        let dir = test_dir("sha256");
        let path = dir.join("abc.txt");
        fs::write(&path, b"abc").unwrap();
        let hash = file_sha256(&path).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            hash,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn every_kokoro_file_has_a_sha256() {
        for c in kokoro_model().components {
            let hash = c.sha256.expect("built-in files are pinned by hash");
            assert_eq!(hash.len(), 64, "{}", c.filename);
            assert!(hash.chars().all(|ch| ch.is_ascii_hexdigit()));
        }
    }

    #[test]
    fn a_replaced_file_keeps_its_component_present() {
        let dir = test_dir("present");
        let new = component("new.onnx", &["old.onnx"]);
        let missing = !component_present(&dir, &new);
        fs::write(dir.join("old.onnx"), b"").unwrap();
        let via_old = component_present(&dir, &new);
        fs::remove_dir_all(&dir).unwrap();
        assert!(missing);
        assert!(via_old);
    }

    #[test]
    fn superseded_files_go_only_once_the_new_file_exists() {
        let dir = test_dir("superseded");
        let components = [component("new.onnx", &["old.onnx"])];
        fs::write(dir.join("old.onnx"), b"").unwrap();
        remove_superseded_files(&dir, &components);
        let kept_without_new = dir.join("old.onnx").exists();
        fs::write(dir.join("new.onnx"), b"").unwrap();
        remove_superseded_files(&dir, &components);
        let removed_with_new = !dir.join("old.onnx").exists();
        fs::remove_dir_all(&dir).unwrap();
        assert!(kept_without_new);
        assert!(removed_with_new);
    }

    #[test]
    fn removes_graph_caches_and_keeps_models() {
        let models_dir = test_dir("graph-caches");
        let kokoro = models_dir.join("kokoro");
        fs::create_dir_all(&kokoro).unwrap();
        for name in ["kokoro-optimized.onnx", "model.onnx", "voices-v1.0.bin"] {
            fs::write(kokoro.join(name), b"").unwrap();
        }
        fs::write(models_dir.join("piper-voices.json"), b"{}").unwrap();
        remove_graph_caches(&models_dir);
        let mut left: Vec<_> = fs::read_dir(&kokoro)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        fs::remove_dir_all(&models_dir).unwrap();
        assert_eq!(left, ["model.onnx", "voices-v1.0.bin"]);
    }
}
