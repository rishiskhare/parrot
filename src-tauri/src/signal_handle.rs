use crate::ActionCoordinator;
use log::{debug, warn};
use signal_hook::iterator::Signals;
use std::thread;
use tauri::{AppHandle, Manager};

/// Sends a press and release of the speak shortcut to the coordinator.
fn press_speak(app: &AppHandle) {
    if let Some(c) = app.try_state::<ActionCoordinator>() {
        c.send(true);
        c.send(false);
    } else {
        warn!("ActionCoordinator not initialized");
    }
}

/// Toggles speech on each SIGUSR2. SIGUSR1 is not used because WebKitGTK's
/// garbage collector sends it to its own process (see issue #19).
pub fn setup_signal_handler(app_handle: AppHandle, mut signals: Signals) {
    debug!("Signal handler registered (SIGUSR2)");
    thread::spawn(move || {
        for _ in signals.forever() {
            debug!("Received SIGUSR2");
            press_speak(&app_handle);
        }
    });
}
