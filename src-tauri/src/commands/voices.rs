use crate::managers::model::ModelManager;
use crate::managers::tts::TTSManager;
use crate::managers::voices::VoiceManager;
use crate::model_families::Voice;
use std::sync::Arc;
use tauri::State;

/// Starts to record a voice for a model that can clone voices.
// Like the other commands for a recording, not async, so that they all run on
// the main thread in the order of the clicks. Otherwise the microphone could
// turn on after the command that should have turned it off.
#[tauri::command]
#[specta::specta]
pub fn start_voice_recording(
    voice_manager: State<'_, Arc<VoiceManager>>,
    model_manager: State<'_, Arc<ModelManager>>,
    tts_manager: State<'_, Arc<TTSManager>>,
    model_id: String,
) -> Result<(), String> {
    let model = model_manager
        .get_model_info(&model_id)
        .filter(|model| model.is_downloaded && model.supports_voice_cloning)
        .ok_or_else(|| format!("This model can't clone voices: {model_id}"))?;
    voice_manager.start_recording(model_manager.model_dir(&model));
    // The microphone would hear speech. No new speech starts while it is on.
    tts_manager.stop();
    Ok(())
}

/// Ends the recording early and keeps it.
#[tauri::command]
#[specta::specta]
pub fn stop_voice_recording(voice_manager: State<'_, Arc<VoiceManager>>) {
    voice_manager.stop_recording();
}

/// Returns when the recording has become a voice, or why it can't.
#[tauri::command]
#[specta::specta]
pub async fn wait_for_voice_recording(
    voice_manager: State<'_, Arc<VoiceManager>>,
) -> Result<(), String> {
    let voice_manager = Arc::clone(&voice_manager);
    tauri::async_runtime::spawn_blocking(move || voice_manager.wait_for_recording())
        .await
        .map_err(|e| e.to_string())?
}

/// Ends the recording and forgets it.
#[tauri::command]
#[specta::specta]
pub fn discard_voice_recording(voice_manager: State<'_, Arc<VoiceManager>>) {
    voice_manager.discard_recording();
}

/// Starts to speak a phrase with the recorded voice, like `preview_voice`.
#[tauri::command]
#[specta::specta]
pub fn preview_recorded_voice(
    voice_manager: State<'_, Arc<VoiceManager>>,
    tts_manager: State<'_, Arc<TTSManager>>,
    language: String,
) -> Result<(), String> {
    let voice = voice_manager
        .recorded_voice(language)
        .ok_or("No voice is recorded.")?;
    tts_manager.preview_voice(Some(voice));
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn save_recorded_voice(
    voice_manager: State<'_, Arc<VoiceManager>>,
    name: String,
    language: String,
) -> Result<Voice, String> {
    voice_manager
        .save_recorded(&name, language)
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
#[specta::specta]
pub fn delete_voice(voice_manager: State<'_, Arc<VoiceManager>>, id: String) -> Result<(), String> {
    voice_manager.delete(&id).map_err(|e| format!("{e:#}"))
}
