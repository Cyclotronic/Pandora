//! Desktop egui background-thread wrapper around [`pandora_web::updater`].

pub use pandora_web::updater::*;

use crate::AppFlavor;
use chrono::Utc;
use eframe::egui;
use std::sync::{Arc, Mutex};

/// Spawns a non-blocking background thread to query GitHub Releases and repaint the egui window.
pub fn spawn_update_check(flavor: AppFlavor, slot: Arc<Mutex<UpdateUiState>>, ctx: egui::Context) {
    spawn_update_check_for_stem(flavor.bin_name(), slot, ctx);
}

/// As [`spawn_update_check`], for an app identified by its published binary stem.
pub fn spawn_update_check_for_stem(
    stem: &'static str,
    slot: Arc<Mutex<UpdateUiState>>,
    ctx: egui::Context,
) {
    {
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*guard, UpdateUiState::Checking) {
            return;
        }
        *guard = UpdateUiState::Checking;
    }
    ctx.request_repaint();

    std::thread::spawn(move || {
        let next_state = match fetch_latest_release_for_stem(stem) {
            Ok(report) => UpdateUiState::Checked(Box::new(report)),
            Err(message) => UpdateUiState::Failed {
                message,
                checked_at_utc: Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string(),
            },
        };
        if let Ok(mut guard) = slot.lock() {
            *guard = next_state;
        }
        ctx.request_repaint();
    });
}
