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
}

/// A single file that must be downloaded as part of a multi-file model.
#[derive(Debug, Clone, Serialize, Type)]
pub struct ModelComponent {
    /// Download URL for this file.
    pub url: String,
    /// Filename within the model directory once downloaded.
    pub filename: String,
    /// Approximate file size in MB (used for progress display).
    pub size_mb: u64,
    /// Lowercase hex SHA-256 of the file, checked after each download when set.
    pub sha256: Option<String>,
    /// Older files this one supersedes. The model stays usable while they're
    /// present, and they're deleted once this file is downloaded.
    pub replaces: Vec<String>,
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
    pub accuracy_score: f32,  // 0.0 to 1.0, higher is more accurate
    pub speed_score: f32,     // 0.0 to 1.0, higher is faster
    pub is_recommended: bool, // Whether this is the recommended model for new users
    pub supported_languages: Vec<String>, // Languages this model supports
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
            // Ready when every component, or an older file it replaces, is on disk.
            let model_dir = self.models_dir.join(&model.filename);
            model.is_downloaded = !model.components.is_empty()
                && model
                    .components
                    .iter()
                    .all(|c| component_present(&model_dir, c));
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
        fs::create_dir_all(&model_dir)?;

        let client = reqwest::Client::new();
        // Estimate total bytes from declared sizes; used for progress display.
        let total_size_estimate: u64 = model_info
            .components
            .iter()
            .map(|c| c.size_mb * 1024 * 1024)
            .sum();
        // Accumulates bytes from already-completed components.
        let mut prior_bytes: u64 = 0;

        for component in &model_info.components {
            let final_path = model_dir.join(&component.filename);
            let partial_path = model_dir.join(format!("{}.partial", component.filename));

            // Skip components that are already fully downloaded.
            if final_path.exists() {
                prior_bytes += final_path
                    .metadata()
                    .map(|m| m.len())
                    .unwrap_or(component.size_mb * 1024 * 1024);
                continue;
            }

            // Resume from partial file if one exists.
            let mut component_resume: u64 = if partial_path.exists() {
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

            let mut request = client.get(&component.url);
            if component_resume > 0 {
                request = request.header("Range", format!("bytes={}-", component_resume));
            }
            let mut response = request.send().await?;

            // If server ignored our Range request and returned 200, restart fresh.
            if component_resume > 0 && response.status() == reqwest::StatusCode::OK {
                warn!(
                    "Server doesn't support range requests for {}, restarting",
                    component.filename
                );
                drop(response);
                let _ = fs::remove_file(&partial_path);
                component_resume = 0;
                response = client.get(&component.url).send().await?;
            }

            if !response.status().is_success()
                && response.status() != reqwest::StatusCode::PARTIAL_CONTENT
            {
                return Err(anyhow::anyhow!(
                    "Failed to download {}: HTTP {}",
                    component.filename,
                    response.status()
                ));
            }

            // Expected total bytes for this component (partial content + already downloaded).
            let component_total: u64 = component_resume
                + response
                    .content_length()
                    .unwrap_or(component.size_mb * 1024 * 1024);
            let mut component_downloaded: u64 = component_resume;
            let mut stream = response.bytes_stream();

            let mut file = if component_resume > 0 {
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&partial_path)?
            } else {
                std::fs::File::create(&partial_path)?
            };

            // Emit initial progress for this component
            let _ = self.app_handle.emit(
                "model-download-progress",
                &DownloadProgress {
                    model_id: model_id.to_string(),
                    downloaded: prior_bytes + component_downloaded,
                    total: total_size_estimate,
                    percentage: if total_size_estimate > 0 {
                        ((prior_bytes + component_downloaded) as f64 / total_size_estimate as f64)
                            * 100.0
                    } else {
                        0.0
                    },
                },
            );

            let mut last_emit = Instant::now();
            let throttle_duration = Duration::from_millis(100);

            while let Some(chunk) = stream.next().await {
                if cancel_flag.load(Ordering::Relaxed) {
                    drop(file);
                    info!("Download cancelled for: {}", model_id);
                    return Ok(());
                }

                let chunk = chunk?;
                file.write_all(&chunk)?;
                component_downloaded += chunk.len() as u64;

                if last_emit.elapsed() >= throttle_duration {
                    let global_downloaded = prior_bytes + component_downloaded;
                    let _ = self.app_handle.emit(
                        "model-download-progress",
                        &DownloadProgress {
                            model_id: model_id.to_string(),
                            downloaded: global_downloaded,
                            total: total_size_estimate,
                            percentage: if total_size_estimate > 0 {
                                (global_downloaded as f64 / total_size_estimate as f64) * 100.0
                            } else {
                                0.0
                            },
                        },
                    );
                    last_emit = Instant::now();
                }
            }

            file.flush()?;
            drop(file);

            // Verify the file is complete.
            if component_total > 0 {
                let actual = partial_path.metadata()?.len();
                if actual != component_total {
                    let _ = fs::remove_file(&partial_path);
                    return Err(anyhow::anyhow!(
                        "Download of {} incomplete: expected {} bytes, got {}",
                        component.filename,
                        component_total,
                        actual
                    ));
                }
            }

            if let Some(expected) = &component.sha256 {
                let path = partial_path.clone();
                let actual =
                    tauri::async_runtime::spawn_blocking(move || file_sha256(&path)).await??;
                if !actual.eq_ignore_ascii_case(expected) {
                    let _ = fs::remove_file(&partial_path);
                    return Err(anyhow::anyhow!(
                        "Checksum mismatch for {}: expected sha256 {}, got {}",
                        component.filename,
                        expected,
                        actual
                    ));
                }
                info!("Verified {} (sha256 {})", component.filename, actual);
            }

            // Atomically promote the partial file to its final name.
            fs::rename(&partial_path, &final_path)?;
            prior_bytes += component_downloaded;
            info!("Downloaded component: {}", component.filename);
        }

        // Emit 100% progress
        let _ = self.app_handle.emit(
            "model-download-progress",
            &DownloadProgress {
                model_id: model_id.to_string(),
                downloaded: prior_bytes,
                total: prior_bytes,
                percentage: 100.0,
            },
        );

        // Mark as complete
        {
            let mut models = self.available_models.lock().unwrap();
            if let Some(model) = models.iter_mut().find(|model| model.id == model_id) {
                model.is_downloaded = true;
                model.partial_size = 0;
            }
        }
        drop(download);

        let _ = self.app_handle.emit("model-download-complete", model_id);
        info!(
            "Successfully downloaded all components for model: {}",
            model_id
        );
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

    /// Downloads newer files for installed models that only have the older
    /// files they replace, then deletes the older files. Models keep working
    /// on the older files until then.
    pub async fn download_replacements(&self) {
        let pending: Vec<ModelInfo> = self
            .get_available_models()
            .into_iter()
            .filter(|model| {
                let dir = self.model_dir(model);
                model.components.iter().any(|c| {
                    !dir.join(&c.filename).exists()
                        && c.replaces.iter().any(|old| dir.join(old).exists())
                })
            })
            .collect();

        for model in pending {
            info!("Downloading a newer version of {}", model.id);
            if let Err(e) = self.download_model(&model.id).await {
                warn!("Couldn't download a newer version of {}: {}", model.id, e);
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
    vec![kokoro_model()]
}

/// The selected model if it's downloaded, or else the first downloaded one.
fn choose_model<'a>(models: &'a [ModelInfo], selected: &str) -> Option<&'a ModelInfo> {
    let mut downloaded = models.iter().filter(|model| model.is_downloaded);
    downloaded
        .clone()
        .find(|model| model.id == selected)
        .or_else(|| downloaded.next())
}

/// Kokoro-82M v1.0: onnx-community's 8-bit weight export, and the voice
/// pack from thewh1teagle/kokoro-onnx.
fn kokoro_model() -> ModelInfo {
    ModelInfo {
        id: "kokoro".to_string(),
        name: "Kokoro-82M".to_string(),
        description: "Fast and accurate".to_string(),
        filename: "kokoro".to_string(),
        size_mb: 197,
        is_downloaded: false,
        is_downloading: false,
        partial_size: 0,
        engine_type: EngineType::Kokoro,
        accuracy_score: 0.80,
        speed_score: 0.85,
        is_recommended: true,
        supported_languages: kokoro_languages(),
        components: vec![
            ModelComponent {
                url: "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231/onnx/model_uint8.onnx".to_string(),
                filename: "kokoro-v1.0.uint8.onnx".to_string(),
                size_mb: 170,
                sha256: Some(
                    "6607a397d77b8514065420b7c1e7320117f7aabfdb45ce15f0050c5b0fe75aea".to_string(),
                ),
                replaces: vec!["kokoro-quant-convinteger.onnx".to_string()],
            },
            ModelComponent {
                url: "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/voices-v1.0.bin".to_string(),
                filename: "voices-v1.0.bin".to_string(),
                size_mb: 27,
                sha256: Some(
                    "bca610b8308e8d99f32e6fe4197e7ec01679264efed0cac9140fe9c29f1fbf7d".to_string(),
                ),
                replaces: Vec::new(),
            },
        ],
    }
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

/// Lowercase hex SHA-256 of a file.
fn file_sha256(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    std::io::copy(&mut File::open(path)?, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

pub(crate) fn kokoro_languages() -> Vec<String> {
    [
        "en", "en-gb", "es", "fr", "hi", "it", "ja", "pt", "zh-Hans", "zh-Hant", "yue",
    ]
    .iter()
    .map(|l| l.to_string())
    .collect()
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
        }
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
