use std::sync::Arc;

use dla_application::{launch::LaunchActivityObserver, save_backups::SaveBackupService};
use dla_domain::{installation::LaunchActionKind, launch::LaunchActivity};
use tauri::{AppHandle, Emitter};

pub const LAUNCH_ACTIVITY_EVENT: &str = "launch-activity";

pub struct TauriLaunchActivityEvents {
    app: AppHandle,
    saves: Arc<SaveBackupService>,
}

impl TauriLaunchActivityEvents {
    pub fn new(app: AppHandle, saves: Arc<SaveBackupService>) -> Self {
        Self { app, saves }
    }

    /// A game that ended may have written saves: they are backed up apart
    /// from the launch, which has nothing to wait for.
    fn back_up_saves(&self, activity: &LaunchActivity) {
        let saves = Arc::clone(&self.saves);
        let installation_id = activity.installation_id.clone();
        let backing_up = std::thread::Builder::new()
            .name("dla-save-backup".to_owned())
            .spawn(move || {
                match saves.after_playing(&installation_id, &dla_sqlite::current_timestamp()) {
                    Ok(Some(backup)) => log::info!(
                        target: "dla::saves",
                        "event=saves_backed_up_after_playing installation_id={} files={}",
                        installation_id.0,
                        backup.files
                    ),
                    Ok(None) => {}
                    Err(error) => log::warn!(
                        target: "dla::saves",
                        "event=saves_not_backed_up installation_id={} error={error}",
                        installation_id.0
                    ),
                }
            });
        if let Err(error) = backing_up {
            log::warn!(target: "dla::saves", "event=save_backup_not_started error={error}");
        }
    }
}

impl LaunchActivityObserver for TauriLaunchActivityEvents {
    fn launch_activity_changed(&self, activity: &LaunchActivity) {
        if let Err(error) = self.app.emit(LAUNCH_ACTIVITY_EVENT, activity) {
            log::warn!(target: "dla::launch", "event=launch_activity_emit_failed error={error}");
        }
        if activity.status.is_terminal()
            && activity.action == Some(LaunchActionKind::LaunchExecutable)
        {
            self.back_up_saves(activity);
        }
    }
}
