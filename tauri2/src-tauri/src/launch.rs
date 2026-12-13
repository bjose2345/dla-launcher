use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

use dla_application::{
    launch::{LaunchActivityObserver, LaunchService},
    save_backups::SaveBackupService,
};
use dla_domain::{installation::LaunchActionKind, launch::LaunchActivity};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

pub const LAUNCH_ACTIVITY_EVENT: &str = "launch-activity";

#[cfg(desktop)]
const START_CORRECTIONS_AFTER_START: Duration = Duration::from_secs(10);
#[cfg(desktop)]
const START_CORRECTIONS_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// Looks for newer start program corrections where they are published, as
/// for cheat sheets: shortly after the start and then a few times a day.
/// Without a network the launcher keeps the corrections it has.
#[cfg(desktop)]
pub fn watch_published_start_corrections(
    corrections: Arc<dla_application::start_corrections::StartCorrectionShelf>,
) {
    let watch = std::thread::Builder::new()
        .name("dla-start-corrections".to_owned())
        .spawn(move || {
            std::thread::sleep(START_CORRECTIONS_AFTER_START);
            loop {
                match corrections.update() {
                    Ok(update) => log::info!(
                        target: "dla::launch",
                        "event=start_corrections_fetched starts={} changed={}",
                        update.starts,
                        update.changed.join(",")
                    ),
                    Err(error) => log::info!(
                        target: "dla::launch",
                        "event=start_corrections_not_fetched error={error}"
                    ),
                }
                std::thread::sleep(START_CORRECTIONS_EVERY);
            }
        });
    if let Err(error) = watch {
        log::warn!(target: "dla::launch", "event=start_corrections_watch_failed error={error}");
    }
}
pub const LAUNCHER_CLOSE_EVENT: &str = "launcher-close-requested";

/// The backups of saves started after a game ended. Closing the launcher on
/// the player's word waits for them.
#[derive(Clone, Default)]
pub struct SaveBackupsUnderWay(Arc<Mutex<Vec<JoinHandle<()>>>>);

impl SaveBackupsUnderWay {
    fn add(&self, backup: JoinHandle<()>) {
        if let Ok(mut backups) = self.0.lock() {
            backups.retain(|earlier| !earlier.is_finished());
            backups.push(backup);
        }
    }

    pub fn finish(&self) {
        let backups = self
            .0
            .lock()
            .map(|mut backups| std::mem::take(&mut *backups))
            .unwrap_or_default();
        for backup in backups {
            let _ = backup.join();
        }
    }
}

/// A request to close the launcher, for the screen: what the launcher
/// started and is still running, which may be nothing.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct LauncherCloseRequest {
    installation_ids: BTreeSet<String>,
}

/// Which close request the screen has taken up. A screen that no longer
/// answers must not keep the window from closing.
#[derive(Clone, Default)]
pub struct CloseQuestion {
    asked: Arc<AtomicU64>,
    answered: Arc<AtomicU64>,
}

impl CloseQuestion {
    fn ask(&self) -> u64 {
        self.asked.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// The screen took up the latest request, or the player answered it.
    pub fn answer(&self) {
        self.answered
            .store(self.asked.load(Ordering::SeqCst), Ordering::SeqCst);
    }

    /// Whether `question` is the latest request and the screen has not
    /// taken it up. A later request has a wait of its own.
    fn unanswered(&self, question: u64) -> bool {
        self.asked.load(Ordering::SeqCst) == question
            && self.answered.load(Ordering::SeqCst) < question
    }
}

/// How long the screen has to take up a close request.
const CLOSE_QUESTION_WAIT: Duration = Duration::from_secs(3);

/// Closes the launcher as its window's close button always did: what it
/// started goes on by itself.
pub fn close_now(app: &AppHandle) {
    if let Some(state) = app.try_state::<crate::commands::AppState>()
        && let Err(error) = state.native_video.close_all(app)
    {
        log::warn!(target: "dla::media", "event=native_video_window_sync_failed error={error}");
    }
    app.exit(0);
}

/// Hands a request to close the launcher to the screen, with what the
/// launcher started and is still running. The screen asks the player, or
/// closes at once when the player turned the question off. Answers false
/// when the request could not be sent; a screen that does not take it up in
/// time closes the launcher as before.
pub fn ask_before_closing(
    app: &AppHandle,
    launch: &LaunchService,
    question: &CloseQuestion,
) -> bool {
    let installation_ids = match launch.running() {
        Ok(running) => running
            .into_iter()
            .map(|activity| activity.installation_id.0)
            .collect::<BTreeSet<_>>(),
        Err(error) => {
            log::warn!(target: "dla::lifecycle", "event=running_games_not_read error={error}");
            BTreeSet::new()
        }
    };
    let running = installation_ids.len();
    let asked = question.ask();
    if let Err(error) = app.emit(
        LAUNCHER_CLOSE_EVENT,
        LauncherCloseRequest { installation_ids },
    ) {
        log::warn!(target: "dla::lifecycle", "event=close_question_not_sent error={error}");
        return false;
    }
    log::info!(target: "dla::lifecycle", "event=close_asked running={running}");
    let waiting = {
        let app = app.clone();
        let question = question.clone();
        std::thread::Builder::new()
            .name("dla-close-question".to_owned())
            .spawn(move || {
                std::thread::sleep(CLOSE_QUESTION_WAIT);
                if question.unanswered(asked) {
                    log::warn!(target: "dla::lifecycle", "event=close_question_not_taken_up");
                    close_now(&app);
                }
            })
    };
    if let Err(error) = waiting {
        log::warn!(target: "dla::lifecycle", "event=close_question_wait_not_started error={error}");
    }
    true
}

pub struct TauriLaunchActivityEvents {
    app: AppHandle,
    saves: Arc<SaveBackupService>,
    backups: SaveBackupsUnderWay,
}

impl TauriLaunchActivityEvents {
    pub fn new(
        app: AppHandle,
        saves: Arc<SaveBackupService>,
        backups: SaveBackupsUnderWay,
    ) -> Self {
        Self {
            app,
            saves,
            backups,
        }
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
        match backing_up {
            Ok(backup) => self.backups.add(backup),
            Err(error) => {
                log::warn!(target: "dla::saves", "event=save_backup_not_started error={error}");
            }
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

#[cfg(test)]
mod tests {
    use super::CloseQuestion;

    #[test]
    fn a_close_request_is_unanswered_until_the_screen_takes_it_up() {
        let question = CloseQuestion::default();
        let first = question.ask();
        assert!(question.unanswered(first));

        question.answer();
        assert!(!question.unanswered(first));

        // Cancelled, then asked again: the earlier wait no longer counts.
        let second = question.ask();
        assert!(!question.unanswered(first));
        assert!(question.unanswered(second));
        question.answer();
        assert!(!question.unanswered(second));
    }
}
