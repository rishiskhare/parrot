//! Runs speak-shortcut presses one at a time on one thread, so presses from
//! the shortcut backends and Unix signals can't race each other.

use crate::actions::speak_selection;
use log::{error, warn};
use std::sync::mpsc::{self, Sender};
use std::thread;

pub struct ActionCoordinator {
    tx: Sender<bool>,
}

impl ActionCoordinator {
    pub fn new(app: tauri::AppHandle) -> Self {
        let (tx, rx) = mpsc::channel::<bool>();
        thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                // Key repeat sends more presses while the key is held; only the first counts.
                let mut held = false;
                while let Ok(is_pressed) = rx.recv() {
                    if is_pressed && !held {
                        speak_selection(&app);
                    }
                    held = is_pressed;
                }
            }));
            if let Err(e) = result {
                error!("Shortcut coordinator panicked: {e:?}");
            }
        });
        Self { tx }
    }

    /// Queues a press or release of the speak shortcut.
    pub fn send(&self, is_pressed: bool) {
        if self.tx.send(is_pressed).is_err() {
            warn!("Shortcut coordinator channel closed");
        }
    }
}
