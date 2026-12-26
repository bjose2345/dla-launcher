//! What the catalog says a work needs or offers as add-ons (ADR 0106), read
//! for the screens when they ask.

use std::sync::Arc;

use dla_application::addons::{
    AddonFolder, AddonInstallQuestion, AddonNeed, AddonService, LibraryAddon, WorkAddons,
};
use dla_domain::installation::InstallationId;
#[cfg(desktop)]
use tauri::AppHandle;

use crate::commands::{AppState, blocking, work_on_this_pc};

pub struct AddonState(pub Arc<AddonService>);

#[tauri::command]
pub async fn read_work_addons(
    state: tauri::State<'_, AddonState>,
    work_code: String,
) -> Result<WorkAddons, String> {
    let service = Arc::clone(&state.0);
    blocking(move || service.work(&work_code)).await
}

#[tauri::command]
pub async fn read_library_addons(
    state: tauri::State<'_, AddonState>,
) -> Result<Vec<LibraryAddon>, String> {
    let service = Arc::clone(&state.0);
    blocking(move || service.library()).await
}

/// Of the works a screen lists, the add-ons with the base each needs and
/// whether the Library holds that base.
#[tauri::command]
pub async fn read_addon_needs(
    state: tauri::State<'_, AddonState>,
    work_codes: Vec<String>,
) -> Result<Vec<AddonNeed>, String> {
    let service = Arc::clone(&state.0);
    blocking(move || service.needs(&work_codes)).await
}

/// Asked before an add-on is installed while its base is not, with where
/// "Install both" would get the base (ADR 0107).
#[tauri::command]
pub async fn read_addon_install_question(
    state: tauri::State<'_, AddonState>,
    app: tauri::State<'_, AppState>,
    work_code: String,
) -> Result<Option<AddonInstallQuestion>, String> {
    let service = Arc::clone(&state.0);
    let scanner = Arc::clone(&app.scanner);
    let findings = Arc::clone(&app.scan_findings);
    blocking(move || {
        service.install_question(&work_code, &|base| {
            work_on_this_pc(&scanner, &findings, base)
                .inspect_err(|error| {
                    log::warn!(target: "dla::addons", "event=base_on_this_pc_unread error={error}");
                })
                .ok()
        })
    })
    .await
}

#[tauri::command]
pub async fn has_installation_readme(
    state: tauri::State<'_, AddonState>,
    installation_id: String,
) -> Result<bool, String> {
    let service = Arc::clone(&state.0);
    blocking(move || {
        service
            .readme(&InstallationId(installation_id))
            .map(|readme| readme.is_some())
    })
    .await
}

/// Opens a Library work's readme in the program the system opens such files
/// with.
#[cfg(desktop)]
#[tauri::command]
pub async fn open_installation_readme(
    app: AppHandle,
    state: tauri::State<'_, AddonState>,
    installation_id: String,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;

    let service = Arc::clone(&state.0);
    let (root, path) = blocking(move || service.readme(&InstallationId(installation_id)))
        .await?
        .ok_or_else(|| "the work has no readme".to_owned())?;
    let file = path
        .as_str()
        .split('/')
        .fold(std::path::PathBuf::from(root), |file, part| file.join(part));
    app.opener()
        .open_path(file.to_string_lossy(), None::<&str>)
        .map_err(|error| error.to_string())
}

#[cfg(mobile)]
#[tauri::command]
pub async fn open_installation_readme(_installation_id: String) -> Result<(), String> {
    Err("opening files is available on Windows and Linux".to_owned())
}

/// Opens the add-on's folder at the place to copy from, or the game's at the
/// place to copy into, in the system file manager.
#[cfg(desktop)]
#[tauri::command]
pub async fn open_addon_place(
    app: AppHandle,
    state: tauri::State<'_, AddonState>,
    installation_id: String,
    folder: AddonFolder,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;

    let service = Arc::clone(&state.0);
    let folder = blocking(move || service.place_folder(&InstallationId(installation_id), folder))
        .await?
        .ok_or_else(|| "the add-on has no known place in its base".to_owned())?;
    if !folder.is_dir() {
        return Err(format!("the folder no longer exists: {}", folder.display()));
    }
    app.opener()
        .open_path(folder.to_string_lossy(), None::<&str>)
        .map_err(|error| error.to_string())
}

#[cfg(mobile)]
#[tauri::command]
pub async fn open_addon_place(
    _installation_id: String,
    _folder: AddonFolder,
) -> Result<(), String> {
    Err("opening folders is available on Windows and Linux".to_owned())
}
