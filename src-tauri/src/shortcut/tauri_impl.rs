//! Registers shortcuts with Tauri's global-shortcut plugin.

use log::{error, warn};
#[cfg(not(target_os = "linux"))]
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

#[cfg(not(target_os = "linux"))]
use crate::settings::get_settings;
use crate::settings::{self, ShortcutBinding};

use super::handler::handle_shortcut_event;

/// Initialize shortcuts using Tauri's global-shortcut plugin
pub fn init_shortcuts(app: &AppHandle) {
    let default_bindings = settings::get_default_settings().bindings;
    let user_settings = settings::load_or_create_app_settings(app);

    // Register all default shortcuts, applying user customizations
    for (id, default_binding) in default_bindings {
        if id == settings::PLAY_PAUSE_BINDING {
            continue; // Skip dynamically-managed shortcuts
        }
        let binding = user_settings
            .bindings
            .get(&id)
            .cloned()
            .unwrap_or(default_binding);

        if let Err(e) = register_shortcut(app, binding) {
            error!("Failed to register shortcut {} during init: {}", id, e);
        }
    }
}

/// Checks that Tauri's global-shortcut plugin can register `raw`: modifiers
/// plus exactly one main key, which rules out modifier-only and fn shortcuts.
pub fn validate_shortcut(raw: &str) -> Result<(), String> {
    if raw.trim().is_empty() {
        return Err("Shortcut cannot be empty".into());
    }
    raw.parse::<Shortcut>()
        .map(|_| ())
        .map_err(|e| format!("Couldn't read shortcut '{raw}': {e}"))
}

/// Register a shortcut using Tauri's global-shortcut plugin
pub fn register_shortcut(app: &AppHandle, binding: ShortcutBinding) -> Result<(), String> {
    let shortcut = match binding.current_binding.parse::<Shortcut>() {
        Ok(s) => s,
        Err(e) => {
            let error_msg = format!(
                "Failed to parse shortcut '{}': {}",
                binding.current_binding, e
            );
            error!("register_tauri_shortcut parse error: {}", error_msg);
            return Err(error_msg);
        }
    };

    // Prevent duplicate registrations that would silently shadow one another
    if app.global_shortcut().is_registered(shortcut) {
        let error_msg = format!("Shortcut '{}' is already in use", binding.current_binding);
        warn!("register_tauri_shortcut duplicate error: {}", error_msg);
        return Err(error_msg);
    }

    // Clone binding.id for use in the closure
    let binding_id_for_closure = binding.id.clone();

    app.global_shortcut()
        .on_shortcut(shortcut, move |app_handle, scut, event| {
            if scut == &shortcut {
                let is_pressed = event.state == ShortcutState::Pressed;
                handle_shortcut_event(app_handle, &binding_id_for_closure, is_pressed);
            }
        })
        .map_err(|e| {
            let error_msg = format!(
                "Couldn't register shortcut '{}': {}",
                binding.current_binding, e
            );
            error!("register_tauri_shortcut registration error: {}", error_msg);
            error_msg
        })?;

    Ok(())
}

/// Unregister a shortcut from Tauri's global-shortcut plugin
pub fn unregister_shortcut(app: &AppHandle, binding: ShortcutBinding) -> Result<(), String> {
    let shortcut = match binding.current_binding.parse::<Shortcut>() {
        Ok(s) => s,
        Err(e) => {
            let error_msg = format!(
                "Failed to parse shortcut '{}' for unregistration: {}",
                binding.current_binding, e
            );
            error!("unregister_tauri_shortcut parse error: {}", error_msg);
            return Err(error_msg);
        }
    };

    app.global_shortcut().unregister(shortcut).map_err(|e| {
        let error_msg = format!(
            "Failed to unregister shortcut '{}': {}",
            binding.current_binding, e
        );
        error!("unregister_tauri_shortcut error: {}", error_msg);
        error_msg
    })?;

    Ok(())
}

/// Whether play/pause should be registered: true while speech plays.
#[cfg(not(target_os = "linux"))]
static PLAY_PAUSE_WANTED: AtomicBool = AtomicBool::new(false);
/// Serializes applying `PLAY_PAUSE_WANTED`, so the latest request wins even
/// when the background tasks run out of order.
#[cfg(not(target_os = "linux"))]
static PLAY_PAUSE_LOCK: Mutex<()> = Mutex::new(());

/// Registers or unregisters play/pause to match `wanted`. Runs on a background
/// task, because callers include the main thread, which the plugin needs.
#[cfg(not(target_os = "linux"))]
fn sync_play_pause_shortcut(app: &AppHandle, wanted: bool) {
    PLAY_PAUSE_WANTED.store(wanted, Ordering::SeqCst);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _guard = PLAY_PAUSE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let wanted = PLAY_PAUSE_WANTED.load(Ordering::SeqCst);
        let Some(binding) = get_settings(&app)
            .bindings
            .get(settings::PLAY_PAUSE_BINDING)
            .cloned()
        else {
            return;
        };
        let Ok(shortcut) = binding.current_binding.parse::<Shortcut>() else {
            return;
        };
        let registered = app.global_shortcut().is_registered(shortcut);
        if wanted && !registered {
            let _ = register_shortcut(&app, binding);
        } else if !wanted && registered {
            let _ = unregister_shortcut(&app, binding);
        }
    });
}

/// Register the play/pause shortcut (called when speaking starts). Not
/// supported on Linux.
pub fn register_play_pause_shortcut(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    let _ = app;
    #[cfg(not(target_os = "linux"))]
    sync_play_pause_shortcut(app, true);
}

/// Unregister the play/pause shortcut (called when speaking stops). Not
/// supported on Linux.
pub fn unregister_play_pause_shortcut(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    let _ = app;
    #[cfg(not(target_os = "linux"))]
    sync_play_pause_shortcut(app, false);
}
