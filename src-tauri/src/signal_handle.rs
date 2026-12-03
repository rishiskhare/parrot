use crate::ActionCoordinator;
use log::{debug, warn};
use signal_hook::consts::{SIGUSR1, SIGUSR2};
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

pub fn setup_signal_handler(app_handle: AppHandle, mut signals: Signals) {
    debug!("Signal handlers registered (SIGUSR1, SIGUSR2)");
    thread::spawn(move || {
        for sig in signals.forever() {
            let signal_name = match sig {
                SIGUSR1 => "SIGUSR1",
                SIGUSR2 => "SIGUSR2",
                _ => continue,
            };
            debug!("Received {signal_name}");
            press_speak(&app_handle);
        }
    });
}
