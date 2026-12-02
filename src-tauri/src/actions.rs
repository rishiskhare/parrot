use crate::managers::tts::TTSManager;
use crate::utils::show_processing_overlay;
use log::{debug, info};
use once_cell::sync::Lazy;
use std::collections::HashMap;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_clipboard_manager::ClipboardExt;

const SHORTCUT_SETTLE_DELAY_MS: u64 = 40;

// Shortcut Action Trait
pub trait ShortcutAction: Send + Sync {
    fn start(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str);
    fn stop(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str);
}

// Play/Pause Action
struct PlayPauseAction;

impl ShortcutAction for PlayPauseAction {
    fn start(&self, app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        if let Some(speech) = app.try_state::<Arc<TTSManager>>() {
            if let Ok(is_paused) = speech.toggle_pause() {
                if let Some(overlay_window) = app.get_webview_window("speaking_overlay") {
                    let _ = overlay_window.emit("tts-pause-state", is_paused);
                }
            }
        }
    }

    fn stop(&self, _app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        // Nothing to do on key release
    }
}

// Test Action
struct TestAction;

impl ShortcutAction for TestAction {
    fn start(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str) {
        info!(
            "Shortcut ID '{}': Started - {} (App: {})",
            binding_id,
            shortcut_str,
            app.package_info().name
        );
    }

    fn stop(&self, app: &AppHandle, binding_id: &str, shortcut_str: &str) {
        info!(
            "Shortcut ID '{}': Stopped - {} (App: {})",
            binding_id,
            shortcut_str,
            app.package_info().name
        );
    }
}

// Speak Action — copies the selected text and speaks it with Kokoro TTS.
struct SpeakAction;

/// How long to wait for the app to put the copied selection on the clipboard.
#[cfg(any(target_os = "macos", windows))]
const COPY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(300);

/// The clipboard change count, which the OS increments on every clipboard write.
#[cfg(target_os = "macos")]
fn clipboard_change_count() -> i64 {
    objc2_app_kit::NSPasteboard::generalPasteboard().changeCount() as i64
}

#[cfg(windows)]
fn clipboard_change_count() -> i64 {
    // SAFETY: takes no arguments and only reads a counter.
    i64::from(unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() })
}

/// Calls `f` every 10 ms until it returns `Some`, or returns `None` after `timeout`.
#[cfg(any(target_os = "macos", windows))]
fn poll_until<T>(timeout: std::time::Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if let Some(value) = f() {
            return Some(value);
        }
        if std::time::Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn send_copy(app: &AppHandle) -> Option<()> {
    use crate::input::{send_copy_ctrl_c, EnigoState};
    let enigo_state = app.try_state::<EnigoState>()?;
    let mut enigo = enigo_state.0.lock().ok()?;
    send_copy_ctrl_c(&mut enigo).ok()
}

/// Copies the selection and reads it from the clipboard. Apps clear the
/// clipboard before writing, so this waits for text, not just a changed count.
/// If the copy changed the clipboard, the previous text is put back.
#[cfg(any(target_os = "macos", windows))]
fn copy_selection(app: &AppHandle) -> Option<String> {
    let clipboard = app.clipboard();
    let previous = clipboard.read_text().ok();
    let before = clipboard_change_count();

    send_copy(app)?;
    let copied = poll_until(COPY_TIMEOUT, || {
        if clipboard_change_count() == before {
            return None;
        }
        let text = clipboard.read_text().ok()?;
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_string())
    });

    if clipboard_change_count() != before {
        if let Some(previous) = previous {
            let _ = clipboard.write_text(previous);
        }
    }
    copied
}

/// Without a clipboard change count, a sentinel written before the copy shows
/// whether the copy replaced it.
#[cfg(not(any(target_os = "macos", windows)))]
fn copy_selection(app: &AppHandle) -> Option<String> {
    let clipboard = app.clipboard();
    let previous_clipboard = clipboard.read_text().ok();
    let restore_clipboard = |value: Option<String>| {
        let restore_value = value.unwrap_or_default();
        let _ = clipboard.write_text(restore_value);
    };

    let sentinel = format!(
        "__PARROT_SELECTION_PROBE_{}__",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_millis())
            .unwrap_or_default()
    );
    let _ = clipboard.write_text(&sentinel);

    if send_copy(app).is_none() {
        restore_clipboard(previous_clipboard);
        return None;
    }

    std::thread::sleep(std::time::Duration::from_millis(120));
    let copied_text = clipboard.read_text().ok();

    restore_clipboard(previous_clipboard);

    copied_text_from_probe(copied_text, &sentinel)
}

/// Returns the copied text, or `None` if the copy left the probe sentinel (or nothing) behind.
#[cfg(not(any(target_os = "macos", windows)))]
fn copied_text_from_probe(copied_text: Option<String>, sentinel: &str) -> Option<String> {
    let copied = copied_text?.trim().to_string();
    if copied.is_empty() || copied == sentinel {
        None
    } else {
        Some(copied)
    }
}

/// On Wayland, enigo's synthetic Ctrl+C only reaches XWayland windows, so native
/// Wayland apps never copy. Fall back to the PRIMARY selection, which Wayland apps
/// update whenever the user highlights text.
fn prefer_copied_then_primary(
    copied: Option<String>,
    read_primary: impl FnOnce() -> Option<String>,
) -> Option<String> {
    copied.or_else(|| {
        read_primary()
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
    })
}

/// PRIMARY keeps its last value after text is deselected, so it is only used where
/// Ctrl+C cannot work. On X11 a failed Ctrl+C really means nothing is selected.
#[cfg(target_os = "linux")]
fn is_wayland_session(wayland_display: Option<&str>, session_type: Option<&str>) -> bool {
    wayland_display.is_some_and(|display| !display.is_empty())
        || session_type.is_some_and(|kind| kind.eq_ignore_ascii_case("wayland"))
}

#[cfg(target_os = "linux")]
fn read_primary_selection() -> Option<String> {
    use arboard::{Clipboard, GetExtLinux, LinuxClipboardKind};

    let wayland_display = std::env::var("WAYLAND_DISPLAY").ok();
    let session_type = std::env::var("XDG_SESSION_TYPE").ok();
    if !is_wayland_session(wayland_display.as_deref(), session_type.as_deref()) {
        return None;
    }

    let mut clipboard = Clipboard::new().ok()?;
    clipboard
        .get()
        .clipboard(LinuxClipboardKind::Primary)
        .text()
        .ok()
}

#[cfg(not(target_os = "linux"))]
fn read_primary_selection() -> Option<String> {
    None
}

fn get_selected_text_with_fallback(app: &AppHandle) -> Option<String> {
    let copied = copy_selection(app);
    if copied.is_none() {
        debug!("Copy produced no text");
    }
    prefer_copied_then_primary(copied, read_primary_selection)
}

impl ShortcutAction for SpeakAction {
    fn start(&self, app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        let speech = Arc::clone(&app.state::<Arc<TTSManager>>());
        let Some(request_id) = speech.begin_request_or_toggle_stop() else {
            return;
        };

        speech.initiate_model_load();
        let app_handle = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(SHORTCUT_SETTLE_DELAY_MS));

            match get_selected_text_with_fallback(&app_handle) {
                Some(text) => {
                    if !speech.is_request_active(request_id) {
                        return;
                    }
                    // Show overlay only after grabbing text — showing it before
                    // the copy causes WM_ACTIVATE to steal focus from the source
                    // app on Windows, so the injected Ctrl+C lands in the overlay
                    // instead of the text the user had selected.
                    show_processing_overlay(&app_handle);
                    debug!("Speaking {} chars via TTS", text.len());
                    speech.speak(text, request_id);
                }
                None => {
                    if !speech.stop_if_request_active(request_id) {
                        return;
                    }
                    debug!("No selected text found for TTS hotkey");
                    let _ = app_handle.emit("tts-no-selection", ());
                }
            }
        });
    }

    fn stop(&self, _app: &AppHandle, _binding_id: &str, _shortcut_str: &str) {
        // Nothing to do on key release — playback continues until interrupted by another press or cancel.
    }
}

pub static ACTION_MAP: Lazy<HashMap<String, Arc<dyn ShortcutAction>>> = Lazy::new(|| {
    let mut map = HashMap::new();
    map.insert(
        "speak".to_string(),
        Arc::new(SpeakAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "play_pause".to_string(),
        Arc::new(PlayPauseAction) as Arc<dyn ShortcutAction>,
    );
    map.insert(
        "test".to_string(),
        Arc::new(TestAction) as Arc<dyn ShortcutAction>,
    );
    map
});

#[cfg(test)]
mod tests {
    use super::prefer_copied_then_primary;

    #[test]
    #[cfg(any(target_os = "macos", windows))]
    fn poll_until_returns_the_first_value() {
        use super::poll_until;
        use std::time::Duration;

        let mut calls = 0;
        let value = poll_until(Duration::from_millis(100), || {
            calls += 1;
            (calls == 3).then_some("text")
        });
        assert_eq!(value, Some("text"));
        assert_eq!(calls, 3);
    }

    #[test]
    #[cfg(any(target_os = "macos", windows))]
    fn poll_until_gives_up_after_the_timeout() {
        use super::poll_until;
        use std::time::Duration;

        assert_eq!(poll_until(Duration::from_millis(30), || None::<()>), None);
    }

    #[test]
    #[cfg(not(any(target_os = "macos", windows)))]
    fn probe_rejects_unchanged_sentinel_and_blank_text() {
        use super::copied_text_from_probe;

        assert_eq!(
            copied_text_from_probe(Some("__probe__".into()), "__probe__"),
            None
        );
        assert_eq!(
            copied_text_from_probe(Some("  \n ".into()), "__probe__"),
            None
        );
        assert_eq!(copied_text_from_probe(None, "__probe__"), None);
        assert_eq!(
            copied_text_from_probe(Some("  hello world \n".into()), "__probe__"),
            Some("hello world".into())
        );
    }

    #[test]
    fn copied_text_wins_without_reading_primary() {
        let selection = prefer_copied_then_primary(Some("copied".into()), || {
            panic!("PRIMARY must not be read when Ctrl+C worked")
        });
        assert_eq!(selection, Some("copied".into()));
    }

    #[test]
    fn falls_back_to_primary_selection_when_copy_fails() {
        let selection = prefer_copied_then_primary(None, || Some("  highlighted text \n".into()));
        assert_eq!(selection, Some("highlighted text".into()));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn primary_fallback_is_wayland_only() {
        use super::is_wayland_session;
        assert!(is_wayland_session(Some("wayland-1"), None));
        assert!(is_wayland_session(None, Some("wayland")));
        assert!(!is_wayland_session(None, Some("x11")));
        assert!(!is_wayland_session(Some(""), None));
        assert!(!is_wayland_session(None, None));
    }

    #[test]
    fn empty_primary_selection_is_no_selection() {
        assert_eq!(
            prefer_copied_then_primary(None, || Some("   ".into())),
            None
        );
        assert_eq!(prefer_copied_then_primary(None, || None), None);
    }
}
