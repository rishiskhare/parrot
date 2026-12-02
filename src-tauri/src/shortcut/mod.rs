//! Keyboard shortcut management module
//!
//! Two backends register global shortcuts:
//!
//! - `tauri`: Tauri's global-shortcut plugin
//! - `handy_keys`: the handy-keys library (low-level keyboard hooks)
//!
//! The backend is chosen once at startup: HandyKeys on macOS and Windows,
//! Tauri on Linux, falling back to Tauri for the session if HandyKeys fails
//! to start.

mod handler;
pub mod handy_keys;
mod tauri_impl;

use log::{error, warn};
use serde::Serialize;
use specta::Type;
use std::collections::HashMap;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_autostart::ManagerExt;

use crate::settings::{self, get_settings, ModelUnloadTimeout, OverlayPosition, ShortcutBinding};
use crate::tray;

// Note: Commands are accessed via shortcut::handy_keys:: in lib.rs

/// A global shortcut backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardImplementation {
    Tauri,
    HandyKeys,
}

impl Default for KeyboardImplementation {
    fn default() -> Self {
        // HandyKeys is disabled on Linux due to Wayland instability.
        #[cfg(target_os = "linux")]
        return KeyboardImplementation::Tauri;
        #[cfg(not(target_os = "linux"))]
        return KeyboardImplementation::HandyKeys;
    }
}

/// The backend `init_shortcuts` started.
struct ActiveImplementation(KeyboardImplementation);

/// The backend in use, or the platform default before shortcuts are initialized.
pub fn active_implementation(app: &AppHandle) -> KeyboardImplementation {
    app.try_state::<ActiveImplementation>()
        .map(|active| active.0)
        .unwrap_or_default()
}

/// Initialize shortcuts with the platform's backend, falling back to Tauri
/// for this session if HandyKeys fails to start.
pub fn init_shortcuts(app: &AppHandle) {
    let mut implementation = KeyboardImplementation::default();

    let mut settings = settings::load_or_create_app_settings(app);
    if reset_incompatible_bindings(&mut settings.bindings, implementation) {
        settings::write_settings(app, settings);
    }

    if implementation == KeyboardImplementation::HandyKeys {
        if let Err(e) = handy_keys::init_shortcuts(app) {
            error!("Failed to initialize handy-keys shortcuts: {}", e);
            warn!("Falling back to Tauri global shortcuts for this session");
            implementation = KeyboardImplementation::Tauri;
        }
    }
    if implementation == KeyboardImplementation::Tauri {
        tauri_impl::init_shortcuts(app);
    }

    app.manage(ActiveImplementation(implementation));
}

/// Resets bindings the backend can't parse to their defaults, so a shortcut
/// recorded with the other backend doesn't silently stop working. Returns
/// whether any binding changed.
fn reset_incompatible_bindings(
    bindings: &mut HashMap<String, ShortcutBinding>,
    implementation: KeyboardImplementation,
) -> bool {
    let defaults = settings::get_default_settings().bindings;
    let mut changed = false;
    for (id, binding) in bindings.iter_mut() {
        let Some(default) = defaults.get(id) else {
            continue;
        };
        if binding.current_binding == default.current_binding {
            continue;
        }
        if let Err(e) =
            validate_shortcut_for_implementation(&binding.current_binding, implementation)
        {
            warn!(
                "Resetting shortcut '{}' ({}) to its default: {}",
                id, binding.current_binding, e
            );
            binding.current_binding = default.current_binding.clone();
            changed = true;
        }
    }
    changed
}

fn play_pause_disabled(settings: &settings::AppSettings) -> bool {
    settings
        .bindings
        .get("play_pause")
        .is_none_or(|binding| binding.current_binding.eq_ignore_ascii_case("disabled"))
}

/// Register the play/pause shortcut (called when speaking starts)
pub fn register_play_pause_shortcut(app: &AppHandle) {
    let settings = get_settings(app);
    if play_pause_disabled(&settings) {
        return;
    }
    match active_implementation(app) {
        KeyboardImplementation::Tauri => tauri_impl::register_play_pause_shortcut(app),
        KeyboardImplementation::HandyKeys => handy_keys::register_play_pause_shortcut(app),
    }
}

/// Unregister the play/pause shortcut (called when speaking stops)
pub fn unregister_play_pause_shortcut(app: &AppHandle) {
    let settings = get_settings(app);
    if play_pause_disabled(&settings) {
        return;
    }
    match active_implementation(app) {
        KeyboardImplementation::Tauri => tauri_impl::unregister_play_pause_shortcut(app),
        KeyboardImplementation::HandyKeys => handy_keys::unregister_play_pause_shortcut(app),
    }
}

/// Register a shortcut using the appropriate implementation
pub fn register_shortcut(app: &AppHandle, binding: ShortcutBinding) -> Result<(), String> {
    match active_implementation(app) {
        KeyboardImplementation::Tauri => tauri_impl::register_shortcut(app, binding),
        KeyboardImplementation::HandyKeys => handy_keys::register_shortcut(app, binding),
    }
}

/// Unregister a shortcut using the appropriate implementation
pub fn unregister_shortcut(app: &AppHandle, binding: ShortcutBinding) -> Result<(), String> {
    match active_implementation(app) {
        KeyboardImplementation::Tauri => tauri_impl::unregister_shortcut(app, binding),
        KeyboardImplementation::HandyKeys => handy_keys::unregister_shortcut(app, binding),
    }
}

// ============================================================================
// Binding Management Commands
// ============================================================================

#[derive(Serialize, Type)]
pub struct BindingResponse {
    success: bool,
    binding: Option<ShortcutBinding>,
    error: Option<String>,
}

#[tauri::command]
#[specta::specta]
pub fn change_binding(
    app: AppHandle,
    id: String,
    binding: String,
) -> Result<BindingResponse, String> {
    // Reject empty bindings — every shortcut should have a value
    if binding.trim().is_empty() {
        return Err("Binding cannot be empty".to_string());
    }

    let mut settings = settings::get_settings(&app);

    // Get the binding to modify, or create it from defaults if it doesn't exist
    let binding_to_modify = match settings.bindings.get(&id) {
        Some(binding) => binding.clone(),
        None => {
            // Try to get the default binding for this id
            let default_settings = settings::get_default_settings();
            match default_settings.bindings.get(&id) {
                Some(default_binding) => {
                    warn!(
                        "Binding '{}' not found in settings, creating from defaults",
                        id
                    );
                    default_binding.clone()
                }
                None => {
                    let error_msg = format!("Binding with id '{}' not found in defaults", id);
                    warn!("change_binding error: {}", error_msg);
                    return Ok(BindingResponse {
                        success: false,
                        binding: None,
                        error: Some(error_msg),
                    });
                }
            }
        }
    };

    // Dynamically-managed shortcuts: just update settings without re-registering.
    // They are registered/unregistered based on TTS lifecycle state.
    if id == "play_pause" {
        if let Some(mut b) = settings.bindings.get(&id).cloned() {
            b.current_binding = binding;
            settings.bindings.insert(id.clone(), b.clone());
            settings::write_settings(&app, settings);
            return Ok(BindingResponse {
                success: true,
                binding: Some(b.clone()),
                error: None,
            });
        }
    }

    // Unregister the existing binding
    if let Err(e) = unregister_shortcut(&app, binding_to_modify.clone()) {
        let error_msg = format!("Failed to unregister shortcut: {}", e);
        error!("change_binding error: {}", error_msg);
    }

    // Validate the new shortcut for the current keyboard implementation
    if let Err(e) = validate_shortcut_for_implementation(&binding, active_implementation(&app)) {
        warn!("change_binding validation error: {}", e);
        return Err(e);
    }

    // Create an updated binding
    let mut updated_binding = binding_to_modify;
    updated_binding.current_binding = binding;

    // Register the new binding
    if let Err(e) = register_shortcut(&app, updated_binding.clone()) {
        let error_msg = format!("Failed to register shortcut: {}", e);
        error!("change_binding error: {}", error_msg);
        return Ok(BindingResponse {
            success: false,
            binding: None,
            error: Some(error_msg),
        });
    }

    // Update the binding in the settings
    settings.bindings.insert(id, updated_binding.clone());

    // Save the settings
    settings::write_settings(&app, settings);

    // Return the updated binding
    Ok(BindingResponse {
        success: true,
        binding: Some(updated_binding),
        error: None,
    })
}

#[tauri::command]
#[specta::specta]
pub fn reset_binding(app: AppHandle, id: String) -> Result<BindingResponse, String> {
    let binding = settings::get_stored_binding(&app, &id);
    change_binding(app, id, binding.default_binding)
}

/// Temporarily unregister a binding while the user is editing it in the UI.
/// This avoids firing the action while keys are being recorded.
#[tauri::command]
#[specta::specta]
pub fn suspend_binding(app: AppHandle, id: String) -> Result<(), String> {
    if let Some(b) = settings::get_bindings(&app).get(&id).cloned() {
        if let Err(e) = unregister_shortcut(&app, b) {
            error!("suspend_binding error for id '{}': {}", id, e);
            return Err(e);
        }
    }
    Ok(())
}

/// Re-register the binding after the user has finished editing.
#[tauri::command]
#[specta::specta]
pub fn resume_binding(app: AppHandle, id: String) -> Result<(), String> {
    if let Some(b) = settings::get_bindings(&app).get(&id).cloned() {
        if let Err(e) = register_shortcut(&app, b) {
            error!("resume_binding error for id '{}': {}", id, e);
            return Err(e);
        }
    }
    Ok(())
}

/// Get the active keyboard implementation
#[tauri::command]
#[specta::specta]
pub fn get_keyboard_implementation(app: AppHandle) -> String {
    match active_implementation(&app) {
        KeyboardImplementation::Tauri => "tauri".to_string(),
        KeyboardImplementation::HandyKeys => "handy_keys".to_string(),
    }
}

// ============================================================================
// Validation Helpers
// ============================================================================

/// Validate a shortcut for a specific implementation
fn validate_shortcut_for_implementation(
    raw: &str,
    implementation: KeyboardImplementation,
) -> Result<(), String> {
    match implementation {
        KeyboardImplementation::Tauri => tauri_impl::validate_shortcut(raw),
        KeyboardImplementation::HandyKeys => handy_keys::validate_shortcut(raw),
    }
}

// ============================================================================
// General Settings Commands
// ============================================================================

#[tauri::command]
#[specta::specta]
pub fn change_selected_language_setting(app: AppHandle, language: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.selected_language = language;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_kokoro_voice_setting(app: AppHandle, voice: Option<String>) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.selected_kokoro_voice = voice
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_overlay_position_setting(app: AppHandle, position: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let parsed = match position.as_str() {
        "none" => OverlayPosition::None,
        "top" => OverlayPosition::Top,
        "bottom" => OverlayPosition::Bottom,
        other => {
            warn!("Invalid overlay position '{}', defaulting to bottom", other);
            OverlayPosition::Bottom
        }
    };
    settings.overlay_position = parsed;
    settings::write_settings(&app, settings);

    // Update overlay position without recreating window
    crate::utils::update_overlay_position(&app);

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_model_unload_timeout_setting(app: AppHandle, timeout: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.model_unload_timeout = ModelUnloadTimeout::from_setting_value(&timeout)?;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_debug_mode_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.debug_mode = enabled;
    settings::write_settings(&app, settings);

    // Emit event to notify frontend of debug mode change
    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "debug_mode",
            "value": enabled
        }),
    );

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_start_hidden_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.start_hidden = enabled;
    settings::write_settings(&app, settings);

    // Notify frontend
    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "start_hidden",
            "value": enabled
        }),
    );

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_autostart_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.autostart_enabled = enabled;
    settings::write_settings(&app, settings);

    // Apply the autostart setting immediately
    let autostart_manager = app.autolaunch();
    if enabled {
        let _ = autostart_manager.enable();
    } else {
        let _ = autostart_manager.disable();
    }

    // Notify frontend
    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "autostart_enabled",
            "value": enabled
        }),
    );

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_update_checks_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.update_checks_enabled = enabled;
    settings::write_settings(&app, settings);

    let _ = app.emit(
        "settings-changed",
        serde_json::json!({
            "setting": "update_checks_enabled",
            "value": enabled
        }),
    );

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_show_tray_icon_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.show_tray_icon = enabled;
    settings::write_settings(&app, settings);

    // Apply change immediately
    tray::set_tray_visibility(&app, enabled);

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_tts_speed_setting(app: AppHandle, speed: f32) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.tts_speed = speed.clamp(0.5, 2.0);
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_tts_shorten_first_chunk_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.tts_shorten_first_chunk = enabled;
    settings::write_settings(&app, settings);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bindings_with_speak(shortcut: &str) -> HashMap<String, ShortcutBinding> {
        let mut bindings = settings::get_default_settings().bindings;
        bindings.get_mut("speak").unwrap().current_binding = shortcut.to_string();
        bindings
    }

    #[test]
    fn compatible_bindings_are_kept() {
        for shortcut in [
            "ctrl+shift+k",
            "command+shift+1",
            "super+f5",
            "ctrl+alt+;",
            "shift+up",
            "ctrl+esc",
            "alt+p",
            "option+space",
        ] {
            let mut bindings = bindings_with_speak(shortcut);
            assert!(
                !reset_incompatible_bindings(&mut bindings, KeyboardImplementation::HandyKeys),
                "{shortcut}"
            );
            assert_eq!(bindings["speak"].current_binding, shortcut);
        }
    }

    #[test]
    fn incompatible_bindings_reset_to_default() {
        let default = settings::get_default_settings().bindings["speak"]
            .current_binding
            .clone();
        for (shortcut, implementation) in [
            ("ctrl+numpad 1", KeyboardImplementation::HandyKeys),
            ("ctrl+shift", KeyboardImplementation::Tauri),
        ] {
            let mut bindings = bindings_with_speak(shortcut);
            assert!(
                reset_incompatible_bindings(&mut bindings, implementation),
                "{shortcut}"
            );
            assert_eq!(bindings["speak"].current_binding, default);
            assert_eq!(bindings["play_pause"].current_binding, "disabled");
        }
    }
}
