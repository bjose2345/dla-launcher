//! Backups of installed games' saves.

use std::sync::Arc;

use dla_application::save_backups::{SaveBackupError, SavesView};
use dla_domain::installation::InstallationId;

use crate::commands::{AppState, blocking};

#[tauri::command]
pub async fn read_game_saves(
    state: tauri::State<'_, AppState>,
    installation_id: String,
) -> Result<SavesView, String> {
    let saves = Arc::clone(&state.saves);
    blocking(move || saves.read(&InstallationId(installation_id))).await
}

#[tauri::command]
pub async fn back_up_game_saves(
    state: tauri::State<'_, AppState>,
    installation_id: String,
    label: String,
) -> Result<SavesView, String> {
    let saves = Arc::clone(&state.saves);
    blocking(move || {
        let installation_id = InstallationId(installation_id);
        let view = saves.back_up_now(&installation_id, &label, &dla_sqlite::current_timestamp())?;
        log::info!(target: "dla::saves", "event=saves_backed_up installation_id={}", installation_id.0);
        Ok::<_, SaveBackupError>(view)
    })
    .await
}

#[tauri::command]
pub async fn restore_game_saves(
    state: tauri::State<'_, AppState>,
    installation_id: String,
    backup_id: String,
) -> Result<SavesView, String> {
    let saves = Arc::clone(&state.saves);
    let launch = Arc::clone(&state.launch);
    blocking(move || {
        let installation_id = InstallationId(installation_id);
        let view = saves.restore(
            &installation_id,
            &backup_id,
            launch.is_running(),
            &dla_sqlite::current_timestamp(),
        )?;
        log::info!(
            target: "dla::saves",
            "event=saves_restored installation_id={} backup_id={backup_id}",
            installation_id.0
        );
        Ok::<_, SaveBackupError>(view)
    })
    .await
}

#[tauri::command]
pub async fn delete_game_save_backup(
    state: tauri::State<'_, AppState>,
    installation_id: String,
    backup_id: String,
) -> Result<SavesView, String> {
    let saves = Arc::clone(&state.saves);
    blocking(move || saves.delete(&InstallationId(installation_id), &backup_id)).await
}

#[tauri::command]
pub async fn keep_game_save_backup(
    state: tauri::State<'_, AppState>,
    installation_id: String,
    backup_id: String,
    kept: bool,
    label: String,
) -> Result<SavesView, String> {
    let saves = Arc::clone(&state.saves);
    blocking(move || saves.keep(&InstallationId(installation_id), &backup_id, kept, &label)).await
}

#[tauri::command]
pub async fn set_game_saves_after_playing(
    state: tauri::State<'_, AppState>,
    installation_id: String,
    on: bool,
) -> Result<SavesView, String> {
    let saves = Arc::clone(&state.saves);
    blocking(move || saves.set_after_playing(&InstallationId(installation_id), on)).await
}
