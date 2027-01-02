pub mod audio;
pub mod history;
pub mod models;
pub mod voices;

use crate::managers::history::HistoryManager;
use crate::managers::playback::SentenceSkip;
use crate::managers::tts::TTSManager;
use crate::settings::{get_settings, write_settings, AppSettings, LogLevel};
use crate::utils::cancel_current_operation;
use std::fs;
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

#[tauri::command]
#[specta::specta]
pub fn cancel_operation(app: AppHandle) {
    cancel_current_operation(&app);
}

#[tauri::command]
#[specta::specta]
pub fn get_app_dir_path(app: AppHandle) -> Result<String, String> {
    let app_data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to get app data directory: {}", e))?;

    Ok(app_data_dir.to_string_lossy().to_string())
}

#[tauri::command]
#[specta::specta]
pub fn get_app_settings(app: AppHandle) -> Result<AppSettings, String> {
    Ok(get_settings(&app))
}

#[tauri::command]
#[specta::specta]
pub fn get_default_settings() -> Result<AppSettings, String> {
    Ok(crate::settings::get_default_settings())
}

#[tauri::command]
#[specta::specta]
pub fn get_log_dir_path(app: AppHandle) -> Result<String, String> {
    let log_dir = app
        .path()
        .app_log_dir()
        .map_err(|e| format!("Failed to get log directory: {}", e))?;

    Ok(log_dir.to_string_lossy().to_string())
}

#[specta::specta]
#[tauri::command]
pub fn set_log_level(app: AppHandle, level: LogLevel) -> Result<(), String> {
    let tauri_log_level: tauri_plugin_log::LogLevel = level.into();
    let log_level: log::Level = tauri_log_level.into();
    // Update the file log level atomic so the filter picks up the new level
    crate::FILE_LOG_LEVEL.store(
        log_level.to_level_filter() as u8,
        std::sync::atomic::Ordering::Relaxed,
    );

    let mut settings = get_settings(&app);
    settings.log_level = level;
    write_settings(&app, settings);

    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn open_history_folder(
    app: AppHandle,
    history_manager: State<'_, Arc<HistoryManager>>,
) -> Result<(), String> {
    let audio_dir = history_manager.get_audio_dir_path();
    if !audio_dir.exists() {
        fs::create_dir_all(&audio_dir)
            .map_err(|e| format!("Failed to create audio directory: {}", e))?;
    }

    let path = audio_dir.to_string_lossy().as_ref().to_string();
    app.opener()
        .open_path(path, None::<String>)
        .map_err(|e| format!("Failed to open history folder: {}", e))?;

    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn open_log_dir(app: AppHandle) -> Result<(), String> {
    let log_dir = app
        .path()
        .app_log_dir()
        .map_err(|e| format!("Failed to get log directory: {}", e))?;

    let path = log_dir.to_string_lossy().as_ref().to_string();
    app.opener()
        .open_path(path, None::<String>)
        .map_err(|e| format!("Failed to open log directory: {}", e))?;

    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn open_app_data_dir(app: AppHandle) -> Result<(), String> {
    let app_data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to get app data directory: {}", e))?;

    let path = app_data_dir.to_string_lossy().as_ref().to_string();
    app.opener()
        .open_path(path, None::<String>)
        .map_err(|e| format!("Failed to open app data directory: {}", e))?;

    Ok(())
}

/// Try to initialize Enigo (keyboard/mouse simulation).
/// On macOS, this will return an error if accessibility permissions are not granted.
#[specta::specta]
#[tauri::command]
pub fn initialize_enigo(app: AppHandle) -> Result<(), String> {
    use crate::input::EnigoState;

    // Check if already initialized
    if app.try_state::<EnigoState>().is_some() {
        log::debug!("Enigo already initialized");
        return Ok(());
    }

    // Try to initialize
    match EnigoState::new() {
        Ok(enigo_state) => {
            app.manage(enigo_state);
            log::info!("Enigo initialized successfully after permission grant");
            Ok(())
        }
        Err(e) => {
            if cfg!(target_os = "macos") {
                log::warn!(
                    "Failed to initialize Enigo: {} (accessibility permissions may not be granted)",
                    e
                );
            } else {
                log::warn!("Failed to initialize Enigo: {}", e);
            }
            Err(format!("Failed to initialize input system: {}", e))
        }
    }
}

/// Marker state to track if shortcuts have been initialized.
pub struct ShortcutsInitialized;

/// Initialize keyboard shortcuts.
/// On macOS, this should be called after accessibility permissions are granted.
/// This is idempotent - calling it multiple times is safe.
#[specta::specta]
#[tauri::command]
pub fn initialize_shortcuts(app: AppHandle) -> Result<(), String> {
    // Check if already initialized
    if app.try_state::<ShortcutsInitialized>().is_some() {
        log::debug!("Shortcuts already initialized");
        return Ok(());
    }

    // Initialize shortcuts
    crate::shortcut::init_shortcuts(&app);

    // Mark as initialized
    app.manage(ShortcutsInitialized);

    log::info!("Shortcuts initialized successfully");
    Ok(())
}

#[specta::specta]
#[tauri::command]
pub fn preload_tts_model(tts_manager: State<'_, Arc<TTSManager>>) {
    tts_manager.initiate_model_load();
}

#[specta::specta]
#[tauri::command]
pub fn toggle_tts_pause(tts_manager: State<'_, Arc<TTSManager>>) -> Result<bool, String> {
    tts_manager
        .toggle_pause()
        .map_err(|e| format!("Failed to toggle TTS pause: {}", e))
}

#[specta::specta]
#[tauri::command]
pub fn skip_sentence(tts_manager: State<'_, Arc<TTSManager>>, skip: SentenceSkip) {
    tts_manager.skip_sentence(skip);
}

/// Starts to speak a phrase with the selected voice. An error reaches the user
/// as a `tts-error` event, as for a read.
#[specta::specta]
#[tauri::command]
pub fn preview_voice(tts_manager: State<'_, Arc<TTSManager>>) {
    // Not async, so that it runs on the main thread like `stop_voice_preview`.
    // An async command can start late, after the stop that should have ended it.
    tts_manager.preview_voice(None);
}

/// Returns when the latest voice preview ends.
#[specta::specta]
#[tauri::command]
pub async fn wait_for_voice_preview(tts_manager: State<'_, Arc<TTSManager>>) -> Result<(), String> {
    let tts_manager = Arc::clone(&tts_manager);
    tauri::async_runtime::spawn_blocking(move || tts_manager.wait_for_voice_preview())
        .await
        .map_err(|e| e.to_string())
}

#[specta::specta]
#[tauri::command]
pub fn stop_voice_preview(tts_manager: State<'_, Arc<TTSManager>>) {
    if tts_manager.stop_voice_preview() {
        tts_manager.maybe_unload_immediately("the voice preview");
    }
}

/// Moves the overlay with the mouse until the button is released.
#[specta::specta]
#[tauri::command]
pub fn drag_overlay(app: AppHandle) {
    crate::overlay::start_dragging(&app);
}
