//! Cheats for installed games. The cheat script and the translation plugins
//! share a game's plugin list, so each change by one is followed by a
//! refresh of what the other recorded about that list.

use std::sync::Arc;

use dla_application::cheats::CheatsView;
use dla_domain::installation::InstallationId;

use crate::commands::{AppState, blocking};

/// Looks for newer cheat sheets where they are published, shortly after the
/// start and then a few times a day. Without a network the launcher keeps
/// the sheets it has.
#[cfg(desktop)]
pub fn watch_published_sheets(sheets: Arc<dla_application::cheat_sheets::CheatSheetShelf>) {
    crate::published::watch("dla-cheat-sheets", move || {
        match sheets.update(&dla_sqlite::current_timestamp()) {
            Ok(update) => log::info!(
                target: "dla::cheats",
                "event=cheat_sheets_fetched sheets={} changed={}",
                update.sheets,
                update.changed.join(",")
            ),
            Err(error) => {
                log::info!(target: "dla::cheats", "event=cheat_sheets_not_fetched error={error}");
            }
        }
    });
}

fn refresh_translation_files(
    translation: &crate::translation::TranslationController,
    installation_id: &InstallationId,
) {
    if let Err(error) = translation.games().refresh_files(installation_id) {
        log::warn!(
            target: "dla::cheats",
            "event=translation_files_not_refreshed installation_id={} error={error}",
            installation_id.0
        );
    }
}

#[tauri::command]
pub async fn read_game_cheats(
    state: tauri::State<'_, AppState>,
    installation_id: String,
) -> Result<CheatsView, String> {
    let cheats = Arc::clone(&state.cheats);
    blocking(move || cheats.read(&InstallationId(installation_id))).await
}

/// Looks for newer cheat sheets now, and answers with the game's cheats as
/// they then are.
#[tauri::command]
pub async fn check_cheat_sheets(
    state: tauri::State<'_, AppState>,
    installation_id: String,
) -> Result<CheatsView, String> {
    let cheats = Arc::clone(&state.cheats);
    let sheets = Arc::clone(&state.cheat_sheets);
    blocking(move || {
        let update = sheets.update(&dla_sqlite::current_timestamp())?;
        log::info!(
            target: "dla::cheats",
            "event=cheat_sheets_fetched sheets={} changed={}",
            update.sheets,
            update.changed.join(",")
        );
        cheats.read(&InstallationId(installation_id))
    })
    .await
}

#[tauri::command]
pub async fn turn_on_game_cheats(
    state: tauri::State<'_, AppState>,
    installation_id: String,
) -> Result<CheatsView, String> {
    let hold = state.file_jobs.hold_command(&installation_id)?;
    let cheats = Arc::clone(&state.cheats);
    let translation = Arc::clone(&state.translation);
    blocking(move || {
        let _hold = hold;
        let installation_id = InstallationId(installation_id);
        let view = cheats.turn_on(&installation_id, dla_sqlite::current_timestamp())?;
        log::info!(target: "dla::cheats", "event=cheats_turned_on installation_id={}", installation_id.0);
        refresh_translation_files(&translation, &installation_id);
        Ok::<_, dla_application::cheats::CheatError>(view)
    })
    .await
}

#[tauri::command]
pub async fn turn_off_game_cheats(
    state: tauri::State<'_, AppState>,
    installation_id: String,
) -> Result<CheatsView, String> {
    let hold = state.file_jobs.hold_command(&installation_id)?;
    let cheats = Arc::clone(&state.cheats);
    let translation = Arc::clone(&state.translation);
    blocking(move || {
        let _hold = hold;
        let installation_id = InstallationId(installation_id);
        let view = cheats.turn_off(&installation_id)?;
        log::info!(target: "dla::cheats", "event=cheats_turned_off installation_id={}", installation_id.0);
        refresh_translation_files(&translation, &installation_id);
        Ok::<_, dla_application::cheats::CheatError>(view)
    })
    .await
}

#[tauri::command]
pub async fn set_game_cheat(
    state: tauri::State<'_, AppState>,
    installation_id: String,
    cheat: String,
    on: bool,
) -> Result<CheatsView, String> {
    let hold = state.file_jobs.hold_command(&installation_id)?;
    let cheats = Arc::clone(&state.cheats);
    blocking(move || {
        let _hold = hold;
        cheats.set(&InstallationId(installation_id), &cheat, on)
    })
    .await
}
