//! Keyboard shortcuts, registered with Tauri's global-shortcut plugin.

mod handler;
mod tauri_impl;

use log::{error, warn};
use serde::Serialize;
use specta::Type;
use std::collections::HashMap;
use std::sync::Arc;
use tauri::{AppHandle, State};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_global_shortcut::Shortcut;

use crate::managers::tts::TTSManager;
use crate::settings::{self, get_settings, ModelUnloadTimeout, OverlayPosition, ShortcutBinding};
use crate::tray;

use tauri_impl::{register_shortcut, unregister_shortcut, validate_shortcut};

/// Registers the saved shortcuts with Tauri's global-shortcut plugin.
pub fn init_shortcuts(app: &AppHandle) {
    let mut settings = settings::load_or_create_app_settings(app);
    if reset_incompatible_bindings(&mut settings.bindings) {
        settings::write_settings(app, settings);
    }
    tauri_impl::init_shortcuts(app);
}

/// Resets saved bindings Tauri can't register, such as modifier-only or fn
/// shortcuts recorded with the old handy-keys backend, to their defaults.
/// Returns whether any binding changed.
fn reset_incompatible_bindings(bindings: &mut HashMap<String, ShortcutBinding>) -> bool {
    let defaults = settings::get_default_settings().bindings;
    let mut changed = false;
    for (id, binding) in bindings.iter_mut() {
        let Some(default) = defaults.get(id) else {
            continue;
        };
        if binding.current_binding == default.current_binding {
            continue;
        }
        if let Err(e) = validate_shortcut(&binding.current_binding) {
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

/// Whether a binding other than `id` already uses `shortcut`. Two bindings on
/// one key both fire, and ending speech would release the shared key when it
/// unregisters play/pause.
fn shortcut_in_use(
    bindings: &HashMap<String, ShortcutBinding>,
    id: &str,
    shortcut: &Shortcut,
) -> bool {
    bindings.iter().any(|(other_id, other)| {
        other_id != id
            && other
                .current_binding
                .parse::<Shortcut>()
                .is_ok_and(|s| s == *shortcut)
    })
}

fn play_pause_disabled(settings: &settings::AppSettings) -> bool {
    settings
        .bindings
        .get(settings::PLAY_PAUSE_BINDING)
        .is_none_or(|binding| binding.current_binding.eq_ignore_ascii_case("disabled"))
}

/// Register the play/pause shortcut (called when speaking starts)
pub fn register_play_pause_shortcut(app: &AppHandle) {
    let settings = get_settings(app);
    if play_pause_disabled(&settings) {
        return;
    }
    tauri_impl::register_play_pause_shortcut(app);
}

/// Unregister the play/pause shortcut (called when speaking stops)
pub fn unregister_play_pause_shortcut(app: &AppHandle) {
    let settings = get_settings(app);
    if play_pause_disabled(&settings) {
        return;
    }
    tauri_impl::unregister_play_pause_shortcut(app);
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

    // Only play/pause can be turned off ("disabled"). Anything else must be a
    // registrable shortcut that no other binding uses. Checked before the old
    // shortcut is unregistered, so a rejected change leaves it working.
    if binding.eq_ignore_ascii_case("disabled") {
        if id != settings::PLAY_PAUSE_BINDING {
            return Err("This shortcut can't be turned off".to_string());
        }
    } else {
        validate_shortcut(&binding)?;
        let shortcut = binding.parse::<Shortcut>().map_err(|e| e.to_string())?;
        if shortcut_in_use(&settings.bindings, &id, &shortcut) {
            return Err(format!(
                "{binding} is already used by another Parrot shortcut"
            ));
        }
    }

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
    if id == settings::PLAY_PAUSE_BINDING {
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
    let binding = settings::get_bindings(&app)
        .remove(&id)
        .ok_or_else(|| format!("Unknown shortcut '{id}'"))?;
    change_binding(app, id, binding.default_binding)
}

/// Temporarily unregister a binding while the user is editing it in the UI.
/// This avoids firing the action while keys are being recorded.
#[tauri::command]
#[specta::specta]
pub fn suspend_binding(app: AppHandle, id: String) -> Result<(), String> {
    // Play/pause is registered only while speech plays (see tts.rs).
    if id == settings::PLAY_PAUSE_BINDING {
        return Ok(());
    }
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
    // Play/pause is registered only while speech plays (see tts.rs).
    if id == settings::PLAY_PAUSE_BINDING {
        return Ok(());
    }
    if let Some(b) = settings::get_bindings(&app).get(&id).cloned() {
        if let Err(e) = register_shortcut(&app, b) {
            error!("resume_binding error for id '{}': {}", id, e);
            return Err(e);
        }
    }
    Ok(())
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
pub fn change_selected_voices_setting(
    app: AppHandle,
    voices: HashMap<String, String>,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.selected_voices = voices;
    settings::write_settings(&app, settings);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_overlay_position_setting(app: AppHandle, position: String) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let parsed = match position.as_str() {
        "none" => OverlayPosition::None,
        "bottom" => OverlayPosition::Bottom,
        other => {
            warn!("Invalid overlay position '{}', defaulting to bottom", other);
            OverlayPosition::Bottom
        }
    };
    settings.overlay_position = parsed;
    settings::write_settings(&app, settings);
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
pub fn change_start_hidden_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.start_hidden = enabled;
    settings::write_settings(&app, settings);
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
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn change_update_checks_setting(app: AppHandle, enabled: bool) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    settings.update_checks_enabled = enabled;
    settings::write_settings(&app, settings);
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
pub fn change_tts_speed_setting(
    app: AppHandle,
    tts_manager: State<'_, Arc<TTSManager>>,
    speed: f32,
) -> Result<(), String> {
    let mut settings = settings::get_settings(&app);
    let speed = speed.clamp(0.5, 2.0);
    if settings.tts_speed == speed {
        return Ok(());
    }
    // A read in progress continues at the new speed from the sentence playing.
    tts_manager.restart_read(|| {
        settings.tts_speed = speed;
        settings::write_settings(&app, settings);
    });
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
    fn shortcut_in_use_finds_other_bindings_only() {
        let bindings = bindings_with_speak("option+space");
        let space = "option+space".parse::<Shortcut>().unwrap();
        // Another binding (play/pause) can't take speak's key...
        assert!(shortcut_in_use(
            &bindings,
            settings::PLAY_PAUSE_BINDING,
            &space
        ));
        // ...but speak keeping its own key isn't a conflict.
        assert!(!shortcut_in_use(&bindings, settings::SPEAK_BINDING, &space));
        // A free key, and a "disabled" binding, never conflict.
        let free = "ctrl+shift+k".parse::<Shortcut>().unwrap();
        assert!(!shortcut_in_use(
            &bindings,
            settings::PLAY_PAUSE_BINDING,
            &free
        ));
        assert_eq!(
            bindings[settings::PLAY_PAUSE_BINDING].current_binding,
            "disabled"
        );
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
            assert!(!reset_incompatible_bindings(&mut bindings), "{shortcut}");
            assert_eq!(bindings["speak"].current_binding, shortcut);
        }
    }

    #[test]
    fn incompatible_bindings_reset_to_default() {
        let default = settings::get_default_settings().bindings["speak"]
            .current_binding
            .clone();
        // Modifier-only and fn shortcuts the old handy-keys backend accepted.
        for shortcut in ["ctrl+shift", "fn+space", "fn"] {
            let mut bindings = bindings_with_speak(shortcut);
            assert!(reset_incompatible_bindings(&mut bindings), "{shortcut}");
            assert_eq!(bindings["speak"].current_binding, default);
            assert_eq!(bindings["play_pause"].current_binding, "disabled");
        }
    }
}
