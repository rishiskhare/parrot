//! The speaking overlay: a small always-on-top window that shows the text
//! being read. The window has one fixed size, so it is positioned only when
//! it appears, and all animation happens in CSS (SpeakingOverlay.css).

use crate::input;
use crate::settings::{self, OverlayPosition};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
};

#[cfg(not(target_os = "macos"))]
use log::debug;

#[cfg(not(target_os = "macos"))]
use tauri::WebviewWindowBuilder;

#[cfg(target_os = "macos")]
use tauri_nspanel::{tauri_panel, CollectionBehavior, PanelBuilder, PanelLevel, StyleMask};

#[cfg(target_os = "linux")]
use gtk_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
#[cfg(target_os = "linux")]
use std::env;

#[cfg(target_os = "macos")]
tauri_panel! {
    panel!(SpeakingOverlayPanel {
        config: {
            can_become_key_window: false,
            is_floating_panel: true
        }
    })
}

const OVERLAY_LABEL: &str = "speaking_overlay";
const OVERLAY_URL: &str = "src/overlay/index.html";

/// Window size in logical pixels: the 520 x 56 pill in SpeakingOverlay.css
/// plus the 16px transparent margin around it (index.html), which leaves room
/// for the pill's shadow.
const OVERLAY_WIDTH: f64 = 552.0;
const OVERLAY_HEIGHT: f64 = 88.0;

// Distance from the top edge (below the menu bar on macOS) to the window. The
// pill sits 16px further in.
#[cfg(target_os = "macos")]
const OVERLAY_TOP_OFFSET: f64 = 40.0;
#[cfg(not(target_os = "macos"))]
const OVERLAY_TOP_OFFSET: f64 = 0.0;

// Distance from the bottom edge to the window: the screen edge on macOS (the
// panel sits above the dock), the work area (above the taskbar or dock)
// elsewhere. The window's 16px margin is the visible gap.
const OVERLAY_BOTTOM_OFFSET: f64 = 0.0;

/// How long the fade-out in SpeakingOverlay.css takes.
const FADE_OUT: Duration = Duration::from_millis(150);

/// Incremented by every show and hide. A queued show or a delayed hide runs
/// only if no later show or hide was requested in the meantime.
static OVERLAY_GENERATION: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Clone)]
struct ShowPayload {
    state: &'static str,
    text: Option<String>,
}

#[cfg(target_os = "linux")]
fn update_gtk_layer_shell_anchors(overlay_window: &WebviewWindow) {
    let window_clone = overlay_window.clone();
    let _ = overlay_window.run_on_main_thread(move || {
        // Try to get the GTK window from the Tauri webview
        if let Ok(gtk_window) = window_clone.gtk_window() {
            if !gtk_window.is_layer_window() {
                return;
            }
            let settings = settings::get_settings(window_clone.app_handle());
            match settings.overlay_position {
                OverlayPosition::Top => {
                    gtk_window.set_anchor(Edge::Top, true);
                    gtk_window.set_anchor(Edge::Bottom, false);
                    gtk_window.set_layer_shell_margin(Edge::Top, OVERLAY_TOP_OFFSET as i32);
                    gtk_window.set_layer_shell_margin(Edge::Bottom, 0);
                }
                OverlayPosition::Bottom | OverlayPosition::None => {
                    gtk_window.set_anchor(Edge::Bottom, true);
                    gtk_window.set_anchor(Edge::Top, false);
                    gtk_window.set_layer_shell_margin(Edge::Bottom, OVERLAY_BOTTOM_OFFSET as i32);
                    gtk_window.set_layer_shell_margin(Edge::Top, 0);
                }
            }
        }
    });
}

/// Initializes GTK layer shell for Linux overlay window
/// Returns true if layer shell was successfully initialized, false otherwise
#[cfg(target_os = "linux")]
fn init_gtk_layer_shell(overlay_window: &WebviewWindow) -> bool {
    // On KDE Wayland, layer-shell init has shown protocol instability.
    // Fall back to regular always-on-top overlay behavior (as in v0.7.1).
    let is_wayland = env::var("WAYLAND_DISPLAY").is_ok()
        || env::var("XDG_SESSION_TYPE")
            .map(|v| v.eq_ignore_ascii_case("wayland"))
            .unwrap_or(false);
    let is_kde = env::var("XDG_CURRENT_DESKTOP")
        .map(|v| v.to_uppercase().contains("KDE"))
        .unwrap_or(false)
        || env::var("KDE_SESSION_VERSION").is_ok();
    if is_wayland && is_kde {
        debug!("Skipping GTK layer shell init on KDE Wayland");
        return false;
    }

    if !gtk_layer_shell::is_supported() {
        return false;
    }

    // Try to get the GTK window from the Tauri webview
    if let Ok(gtk_window) = overlay_window.gtk_window() {
        // Initialize layer shell
        gtk_window.init_layer_shell();
        gtk_window.set_layer(Layer::Overlay);
        gtk_window.set_keyboard_mode(KeyboardMode::None);
        gtk_window.set_exclusive_zone(0);

        update_gtk_layer_shell_anchors(overlay_window);

        return true;
    }
    false
}

/// Forces a window to be topmost using Win32 API (Windows only)
/// This is more reliable than Tauri's set_always_on_top which can be overridden
#[cfg(target_os = "windows")]
fn force_overlay_topmost(overlay_window: &WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    };

    // Clone because run_on_main_thread takes 'static
    let overlay_clone = overlay_window.clone();

    // Make sure the Win32 call happens on the UI thread
    let _ = overlay_clone.clone().run_on_main_thread(move || {
        if let Ok(hwnd) = overlay_clone.hwnd() {
            unsafe {
                // Force Z-order: make this window topmost without changing size/pos or stealing focus
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    });
}

fn get_monitor_with_cursor(app_handle: &AppHandle) -> Option<tauri::Monitor> {
    if let Some(mouse_location) = input::get_cursor_position(app_handle) {
        if let Ok(monitors) = app_handle.available_monitors() {
            for monitor in monitors {
                let is_within =
                    is_mouse_within_monitor(mouse_location, monitor.position(), monitor.size());
                if is_within {
                    return Some(monitor);
                }
            }
        }
    }

    app_handle.primary_monitor().ok().flatten()
}

fn is_mouse_within_monitor(
    mouse_pos: (i32, i32),
    monitor_pos: &PhysicalPosition<i32>,
    monitor_size: &PhysicalSize<u32>,
) -> bool {
    let (mouse_x, mouse_y) = mouse_pos;
    let PhysicalPosition {
        x: monitor_x,
        y: monitor_y,
    } = *monitor_pos;
    let PhysicalSize {
        width: monitor_width,
        height: monitor_height,
    } = *monitor_size;

    mouse_x >= monitor_x
        && mouse_x < (monitor_x + monitor_width as i32)
        && mouse_y >= monitor_y
        && mouse_y < (monitor_y + monitor_height as i32)
}

/// Top-left corner, in logical pixels, that centers the overlay on the
/// monitor under the cursor at the configured edge.
fn calculate_overlay_position(app_handle: &AppHandle) -> Option<(f64, f64)> {
    let monitor = get_monitor_with_cursor(app_handle)?;
    let scale = monitor.scale_factor();
    let settings = settings::get_settings(app_handle);

    // Use work area for horizontal centering (respects side docks).
    let work_area = monitor.work_area();
    let work_area_width = work_area.size.width as f64 / scale;
    let work_area_x = work_area.position.x as f64 / scale;
    let x = work_area_x + (work_area_width - OVERLAY_WIDTH) / 2.0;

    let y = match settings.overlay_position {
        OverlayPosition::Top => work_area.position.y as f64 / scale + OVERLAY_TOP_OFFSET,
        OverlayPosition::Bottom | OverlayPosition::None => {
            // macOS: the NSPanel renders above the dock at
            // PanelLevel::Status, so float just above the screen bottom.
            // Elsewhere, float above the taskbar/dock via the work area.
            #[cfg(target_os = "macos")]
            let (bottom_y, bottom_height) = (monitor.position().y, monitor.size().height);
            #[cfg(not(target_os = "macos"))]
            let (bottom_y, bottom_height) = (work_area.position.y, work_area.size.height);
            bottom_y as f64 / scale + bottom_height as f64 / scale
                - OVERLAY_HEIGHT
                - OVERLAY_BOTTOM_OFFSET
        }
    };

    Some((x, y))
}

fn position_overlay(app_handle: &AppHandle, overlay_window: &WebviewWindow) {
    #[cfg(target_os = "linux")]
    update_gtk_layer_shell_anchors(overlay_window);

    if let Some((x, y)) = calculate_overlay_position(app_handle) {
        let _ =
            overlay_window.set_position(tauri::Position::Logical(tauri::LogicalPosition { x, y }));
    }
}

/// Creates the speaking overlay window and keeps it hidden by default
#[cfg(not(target_os = "macos"))]
pub fn create_speaking_overlay(app_handle: &AppHandle) {
    let position = calculate_overlay_position(app_handle);

    // On Linux (Wayland), monitor detection often fails, but we don't need exact coordinates
    // for Layer Shell as we use anchors. On other platforms, we require a position.
    #[cfg(not(target_os = "linux"))]
    if position.is_none() {
        debug!("Failed to determine overlay position, not creating overlay window");
        return;
    }

    let mut builder = WebviewWindowBuilder::new(
        app_handle,
        OVERLAY_LABEL,
        WebviewUrl::App(OVERLAY_URL.into()),
    )
    .title("Speaking")
    .resizable(false)
    .focusable(false)
    .inner_size(OVERLAY_WIDTH, OVERLAY_HEIGHT)
    .shadow(false)
    .maximizable(false)
    .minimizable(false)
    .closable(false)
    .accept_first_mouse(true)
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .transparent(true)
    .focused(false)
    .visible(false);

    if let Some((x, y)) = position {
        builder = builder.position(x, y);
    }

    match builder.build() {
        #[cfg(target_os = "linux")]
        Ok(window) => {
            if init_gtk_layer_shell(&window) {
                debug!("GTK layer shell initialized for overlay window");
            } else {
                debug!("GTK layer shell not available, falling back to regular window");
                // GTK keeps non-resizable windows at least as big as the
                // webview's natural size (200 px tall), so the overlay could
                // not shrink to fit. Layer-shell surfaces stop drawing when
                // resizable, so only regular windows get this.
                let size = tauri::Size::Logical(tauri::LogicalSize {
                    width: OVERLAY_WIDTH,
                    height: OVERLAY_HEIGHT,
                });
                let _ = window.set_resizable(true);
                let _ = window.set_min_size(Some(size));
                let _ = window.set_max_size(Some(size));
                let _ = window.set_size(size);
            }
            debug!("Speaking overlay window created successfully (hidden)");
        }
        #[cfg(not(target_os = "linux"))]
        Ok(_) => {
            debug!("Speaking overlay window created successfully (hidden)");
        }
        Err(e) => {
            debug!("Failed to create speaking overlay window: {}", e);
        }
    }
}

/// Creates the speaking overlay panel and keeps it hidden by default (macOS)
#[cfg(target_os = "macos")]
pub fn create_speaking_overlay(app_handle: &AppHandle) {
    let Some((x, y)) = calculate_overlay_position(app_handle) else {
        log::error!("Failed to determine overlay position, not creating overlay panel");
        return;
    };
    // PanelBuilder creates a Tauri window then converts it to NSPanel.
    // The window remains registered, so get_webview_window() still works.
    match PanelBuilder::<_, SpeakingOverlayPanel>::new(app_handle, OVERLAY_LABEL)
        .url(WebviewUrl::App(OVERLAY_URL.into()))
        .title("Speaking")
        .position(tauri::Position::Logical(tauri::LogicalPosition { x, y }))
        .level(PanelLevel::Status)
        .size(tauri::Size::Logical(tauri::LogicalSize {
            width: OVERLAY_WIDTH,
            height: OVERLAY_HEIGHT,
        }))
        .has_shadow(false)
        .transparent(true)
        .no_activate(true)
        // Clicking the overlay's buttons must not activate Parrot, which
        // would bring the main window forward.
        .style_mask(StyleMask::empty().borderless().nonactivating_panel())
        .corner_radius(0.0)
        .with_window(|w| w.decorations(false).transparent(true).focusable(false))
        .collection_behavior(
            CollectionBehavior::new()
                .can_join_all_spaces()
                .full_screen_auxiliary(),
        )
        .build()
    {
        Ok(panel) => panel.hide(),
        Err(e) => log::error!("Failed to create speaking overlay panel: {}", e),
    }
}

/// Shows "Processing..." while the first sentence is synthesized.
pub fn show_processing_overlay(app_handle: &AppHandle) {
    show_overlay(app_handle, "processing", None);
}

/// Shows the text being spoken.
pub fn show_speaking_overlay(app_handle: &AppHandle, text: Option<String>) {
    show_overlay(app_handle, "speaking", text);
}

fn show_overlay(app_handle: &AppHandle, state: &'static str, text: Option<String>) {
    let generation = OVERLAY_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app_handle.clone();
    // Callers run on worker threads, but monitor and window queries go
    // through GDK/Xlib, which crashes on X11 when used off the main thread.
    let _ = app_handle.run_on_main_thread(move || {
        if OVERLAY_GENERATION.load(Ordering::SeqCst) != generation {
            return;
        }
        if settings::get_settings(&app).overlay_position == OverlayPosition::None {
            return;
        }
        let Some(window) = app.get_webview_window(OVERLAY_LABEL) else {
            return;
        };
        // Position only when appearing, so the overlay stays on its monitor
        // while speaking even if the cursor moves to another one.
        if !window.is_visible().unwrap_or(false) {
            position_overlay(&app, &window);
        }
        let _ = window.show();
        #[cfg(target_os = "windows")]
        force_overlay_topmost(&window);
        let _ = window.emit("show-overlay", ShowPayload { state, text });
    });
}

/// Fades the overlay out, then hides its window unless it was shown again
/// in the meantime.
pub fn hide_speaking_overlay(app_handle: &AppHandle) {
    let generation = OVERLAY_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app_handle.clone();
    let _ = app_handle.run_on_main_thread(move || {
        if OVERLAY_GENERATION.load(Ordering::SeqCst) != generation {
            return;
        }
        let Some(window) = app.get_webview_window(OVERLAY_LABEL) else {
            return;
        };
        let _ = window.emit("hide-overlay", ());
        std::thread::spawn(move || {
            std::thread::sleep(FADE_OUT);
            let target = window.clone();
            let _ = window.run_on_main_thread(move || {
                if OVERLAY_GENERATION.load(Ordering::SeqCst) == generation {
                    let _ = target.hide();
                }
            });
        });
    });
}

/// Moves the overlay to match the overlay position setting.
pub fn update_overlay_position(app_handle: &AppHandle) {
    if let Some(window) = app_handle.get_webview_window(OVERLAY_LABEL) {
        position_overlay(app_handle, &window);
    }
}

/// Shows a caption while speaking.
pub fn show_overlay_caption(app_handle: &AppHandle, caption: &str) {
    let _ = app_handle.emit_to(OVERLAY_LABEL, "overlay-text", caption);
}
