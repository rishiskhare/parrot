//! Routes shortcut presses from either shortcut backend to their actions.

use log::warn;
use tauri::{AppHandle, Manager};

use crate::actions::toggle_pause;
use crate::settings::{PLAY_PAUSE_BINDING, SPEAK_BINDING};
use crate::ActionCoordinator;

pub fn handle_shortcut_event(app: &AppHandle, binding_id: &str, is_pressed: bool) {
    match binding_id {
        SPEAK_BINDING => match app.try_state::<ActionCoordinator>() {
            Some(coordinator) => coordinator.send(is_pressed),
            None => warn!("ActionCoordinator is not initialized"),
        },
        PLAY_PAUSE_BINDING => {
            if is_pressed {
                toggle_pause(app);
            }
        }
        _ => warn!("No action for shortcut '{binding_id}'"),
    }
}
