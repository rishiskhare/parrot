use crate::managers::model::{ModelInfo, ModelManager};
use crate::managers::tts::TTSManager;
use crate::model_families::Voice;
use crate::settings::{get_settings, write_settings};
use std::sync::Arc;
use tauri::{AppHandle, State};

#[tauri::command]
#[specta::specta]
pub async fn get_available_models(
    model_manager: State<'_, Arc<ModelManager>>,
) -> Result<Vec<ModelInfo>, String> {
    Ok(model_manager.get_available_models())
}

#[tauri::command]
#[specta::specta]
pub async fn get_voices(tts_manager: State<'_, Arc<TTSManager>>) -> Result<Vec<Voice>, String> {
    tts_manager
        .get_available_voices()
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn download_model(
    model_manager: State<'_, Arc<ModelManager>>,
    model_id: String,
) -> Result<(), String> {
    model_manager
        .download_model(&model_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_model(
    model_manager: State<'_, Arc<ModelManager>>,
    tts_manager: State<'_, Arc<TTSManager>>,
    model_id: String,
) -> Result<(), String> {
    // Saved first: a load of this model already running checks the selection
    // when it finishes.
    model_manager.update_selected_model(Some(&model_id));

    // Unload TTS model from memory if it's the one being deleted
    if tts_manager.get_current_model().as_deref() == Some(model_id.as_str()) {
        tts_manager.unload_model();
    }

    model_manager
        .delete_model(&model_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn set_active_model(
    app_handle: AppHandle,
    model_manager: State<'_, Arc<ModelManager>>,
    tts_manager: State<'_, Arc<TTSManager>>,
    model_id: String,
) -> Result<(), String> {
    // Check if model exists and is available
    let model_info = model_manager
        .get_model_info(&model_id)
        .ok_or_else(|| format!("Model not found: {}", model_id))?;

    if !model_info.is_downloaded {
        return Err(format!("Model not downloaded: {}", model_id));
    }

    let mut settings = get_settings(&app_handle);
    if settings.selected_model == model_id {
        tts_manager.initiate_model_load();
        return Ok(());
    }

    // A read in progress stops before the old model unloads, then continues
    // with the new one.
    tts_manager.restart_read(|| {
        settings.selected_model = model_id;
        write_settings(&app_handle, settings);
        // Saved first: a load already running checks the selection when it finishes.
        tts_manager.initiate_model_load();
    });

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn get_current_model(
    app_handle: AppHandle,
    model_manager: State<'_, Arc<ModelManager>>,
    tts_manager: State<'_, Arc<TTSManager>>,
) -> Result<String, String> {
    if let Some(runtime_model) = tts_manager.get_current_model() {
        return Ok(runtime_model);
    }

    let settings = get_settings(&app_handle);
    let selected_model = settings.selected_model;
    if selected_model.is_empty() {
        return Ok(String::new());
    }

    let model_is_downloaded = model_manager
        .get_model_info(&selected_model)
        .map(|model| model.is_downloaded)
        .unwrap_or(false);
    if !model_is_downloaded {
        return Ok(String::new());
    }

    Ok(selected_model)
}

#[tauri::command]
#[specta::specta]
pub async fn get_tts_model_status(
    tts_manager: State<'_, Arc<TTSManager>>,
) -> Result<Option<String>, String> {
    Ok(tts_manager.get_current_model())
}

#[tauri::command]
#[specta::specta]
pub async fn has_any_models_available(
    model_manager: State<'_, Arc<ModelManager>>,
) -> Result<bool, String> {
    let models = model_manager.get_available_models();
    Ok(models.iter().any(|m| m.is_downloaded))
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_download(
    model_manager: State<'_, Arc<ModelManager>>,
    model_id: String,
) -> Result<(), String> {
    model_manager
        .cancel_download(&model_id)
        .map_err(|e| e.to_string())
}
