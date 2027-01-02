//! The speaking overlay: a small always-on-top window that shows the text
//! being read. The window has one fixed size, so it is positioned only when
//! it appears, and all animation happens in CSS (SpeakingOverlay.css).

use crate::input;
use crate::settings::{self, OverlayPlacement, OverlayPosition};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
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

/// Window size in logical pixels: the 520 x 96 card in SpeakingOverlay.css
/// plus the 16px transparent margin around it (index.html), which leaves room
/// for the card's shadow.
const OVERLAY_WIDTH: f64 = 552.0;
const OVERLAY_HEIGHT: f64 = 128.0;

// Distance from the bottom edge to the window: the screen edge on macOS (the
// panel sits above the dock), the work area (above the taskbar or dock)
// elsewhere. The window's 16px margin is the visible gap.
const OVERLAY_BOTTOM_OFFSET: f64 = 0.0;

/// How long the fade-out in SpeakingOverlay.css takes.
const FADE_OUT: Duration = Duration::from_millis(150);

/// Incremented by every show and hide. A queued show or a delayed hide runs
/// only if no later show or hide was requested in the meantime.
static OVERLAY_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Where the overlay was before the user dragged it, since it last appeared.
static DRAG_START: Mutex<Option<PhysicalPosition<i32>>> = Mutex::new(None);

/// What the overlay shows while Parrot speaks.
#[derive(Serialize, Clone, PartialEq)]
pub struct OverlayCaption {
    pub text: String,
    /// Whether the user can skip to a next sentence.
    pub has_next_sentence: bool,
}

#[derive(Serialize, Clone)]
struct ShowPayload {
    state: &'static str,
    caption: Option<OverlayCaption>,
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
            gtk_window.set_anchor(Edge::Bottom, true);
            gtk_window.set_anchor(Edge::Top, false);
            gtk_window.set_layer_shell_margin(Edge::Bottom, OVERLAY_BOTTOM_OFFSET as i32);
            gtk_window.set_layer_shell_margin(Edge::Top, 0);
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

/// The part of a monitor the overlay can be on, in logical pixels.
#[derive(Debug, Clone, Copy)]
struct Area {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Area {
    fn of(monitor: &tauri::Monitor) -> Self {
        // As in `default_overlay_position`, the macOS panel can cover the dock.
        #[cfg(target_os = "macos")]
        let (position, size) = (*monitor.position(), *monitor.size());
        #[cfg(not(target_os = "macos"))]
        let (position, size) = (monitor.work_area().position, monitor.work_area().size);
        let position = position.to_logical::<f64>(monitor.scale_factor());
        let size = size.to_logical::<f64>(monitor.scale_factor());
        Self {
            x: position.x,
            y: position.y,
            width: size.width,
            height: size.height,
        }
    }

    /// How far the overlay can move to the right and down inside the area.
    fn room(&self) -> (f64, f64) {
        (
            (self.width - OVERLAY_WIDTH).max(0.0),
            (self.height - OVERLAY_HEIGHT).max(0.0),
        )
    }

    /// The top-left corner of the overlay for a placement.
    fn position_of(&self, placement: OverlayPlacement) -> (f64, f64) {
        let (right, down) = self.room();
        (
            self.x + placement.x.clamp(0.0, 1.0) * right,
            self.y + placement.y.clamp(0.0, 1.0) * down,
        )
    }

    /// The placement closest to the overlay's top-left corner.
    fn placement_of(&self, (x, y): (f64, f64)) -> OverlayPlacement {
        let (right, down) = self.room();
        let share = |offset: f64, room: f64| {
            if room > 0.0 {
                (offset / room).clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        OverlayPlacement {
            x: share(x - self.x, right),
            y: share(y - self.y, down),
        }
    }
}

/// Top-left corner, in logical pixels, for the overlay on the monitor under the
/// cursor: where the user dragged it, or else centered at the bottom.
fn calculate_overlay_position(app_handle: &AppHandle) -> Option<(f64, f64)> {
    let monitor = get_monitor_with_cursor(app_handle)?;
    Some(match settings::get_settings(app_handle).overlay_placement {
        Some(placement) => Area::of(&monitor).position_of(placement),
        None => default_overlay_position(&monitor),
    })
}

fn default_overlay_position(monitor: &tauri::Monitor) -> (f64, f64) {
    let scale = monitor.scale_factor();

    // Use work area for horizontal centering (respects side docks).
    let work_area = monitor.work_area();
    let work_area_width = work_area.size.width as f64 / scale;
    let work_area_x = work_area.position.x as f64 / scale;
    let x = work_area_x + (work_area_width - OVERLAY_WIDTH) / 2.0;

    // macOS: the NSPanel renders above the dock at PanelLevel::Status, so
    // float just above the screen bottom. Elsewhere, float above the
    // taskbar/dock via the work area.
    #[cfg(target_os = "macos")]
    let (bottom_y, bottom_height) = (monitor.position().y, monitor.size().height);
    #[cfg(not(target_os = "macos"))]
    let (bottom_y, bottom_height) = (work_area.position.y, work_area.size.height);
    let y = bottom_y as f64 / scale + bottom_height as f64 / scale
        - OVERLAY_HEIGHT
        - OVERLAY_BOTTOM_OFFSET;

    (x, y)
}

/// Lets the user drag the overlay until they release the mouse button. Called
/// when the button is pressed on it.
pub fn start_dragging(app_handle: &AppHandle) {
    let Some(window) = app_handle.get_webview_window(OVERLAY_LABEL) else {
        return;
    };
    if let Ok(position) = window.outer_position() {
        lock_drag_start().get_or_insert(position);
    }
    if let Err(e) = window.start_dragging() {
        log::warn!("Failed to drag the overlay: {e}");
    }
}

/// Saves where the user dragged the overlay, if it moved. The system reports no
/// end of a drag, so this runs when the overlay hides or the app exits. Returns
/// whether the position was saved.
fn save_dragged_position(app_handle: &AppHandle, window: &WebviewWindow) -> bool {
    let Some(start) = lock_drag_start().take() else {
        return false;
    };
    // Wayland hides where windows are, so there the position doesn't change.
    let (Ok(position), Ok(Some(monitor))) = (window.outer_position(), window.current_monitor())
    else {
        return false;
    };
    if position == start {
        return false;
    }
    let position = position.to_logical::<f64>(monitor.scale_factor());
    let mut settings = settings::get_settings(app_handle);
    settings.overlay_placement = Some(Area::of(&monitor).placement_of((position.x, position.y)));
    settings::write_settings(app_handle, settings);
    true
}

/// Ignores where the user dragged the overlay since it last appeared, so that
/// hiding it doesn't save that position. A later drag counts again.
pub fn forget_drag() {
    lock_drag_start().take();
}

/// Saves the position if the app exits while the overlay is still showing.
pub fn save_position_on_exit(app_handle: &AppHandle) {
    let Some(window) = app_handle.get_webview_window(OVERLAY_LABEL) else {
        return;
    };
    if save_dragged_position(app_handle, &window) {
        // The store plugin writes its file before this runs.
        settings::save_to_disk(app_handle);
    }
}

fn lock_drag_start() -> MutexGuard<'static, Option<PhysicalPosition<i32>>> {
    DRAG_START.lock().unwrap_or_else(|p| p.into_inner())
}

fn position_overlay(app_handle: &AppHandle, overlay_window: &WebviewWindow) {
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
pub fn show_speaking_overlay(app_handle: &AppHandle, caption: OverlayCaption) {
    show_overlay(app_handle, "speaking", Some(caption));
}

fn show_overlay(app_handle: &AppHandle, state: &'static str, caption: Option<OverlayCaption>) {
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
        let _ = window.emit("show-overlay", ShowPayload { state, caption });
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
                    save_dragged_position(&app, &target);
                    let _ = target.hide();
                }
            });
        });
    });
}

/// Shows a caption while speaking.
pub fn show_overlay_caption(app_handle: &AppHandle, caption: &OverlayCaption) {
    let _ = app_handle.emit_to(OVERLAY_LABEL, "overlay-caption", caption);
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAPTOP: Area = Area {
        x: 0.0,
        y: 25.0,
        width: 1440.0,
        height: 875.0,
    };
    /// A bigger screen to the left of the laptop.
    const MONITOR: Area = Area {
        x: -2560.0,
        y: -300.0,
        width: 2560.0,
        height: 1440.0,
    };

    #[test]
    fn a_dragged_overlay_appears_where_it_was_left() {
        for (area, position) in [(LAPTOP, (100.0, 400.0)), (MONITOR, (-900.0, -200.0))] {
            let (x, y) = area.position_of(area.placement_of(position));
            assert!((x - position.0).abs() < 1e-6 && (y - position.1).abs() < 1e-6);
        }
    }

    #[test]
    fn a_dragged_overlay_keeps_its_place_on_another_screen() {
        let bottom_right = LAPTOP.placement_of((1440.0 - OVERLAY_WIDTH, 900.0 - OVERLAY_HEIGHT));
        assert_eq!(
            MONITOR.position_of(bottom_right),
            (-OVERLAY_WIDTH, 1140.0 - OVERLAY_HEIGHT)
        );
    }

    #[test]
    fn a_dragged_overlay_stays_on_the_screen() {
        // Partly off the top left, and a saved value from an edited file.
        let top_left = LAPTOP.placement_of((-200.0, -50.0));
        assert_eq!(LAPTOP.position_of(top_left), (0.0, 25.0));
        let beyond = OverlayPlacement { x: 7.0, y: -3.0 };
        assert_eq!(
            LAPTOP.position_of(beyond),
            (1440.0 - OVERLAY_WIDTH, LAPTOP.y)
        );
    }

    #[test]
    fn a_screen_smaller_than_the_overlay_shows_its_top_left() {
        let tiny = Area {
            x: 10.0,
            y: 20.0,
            width: 300.0,
            height: 100.0,
        };
        let placement = tiny.placement_of((50.0, 60.0));
        assert_eq!(placement, OverlayPlacement { x: 0.0, y: 0.0 });
        assert_eq!(tiny.position_of(placement), (10.0, 20.0));
        let from_another_screen = OverlayPlacement { x: 1.0, y: 1.0 };
        assert_eq!(tiny.position_of(from_another_screen), (10.0, 20.0));
    }
}
