//! Fixes from the DLA archive for installed works (ADR 0094): what the
//! Library shows, and one apply or undo at a time, its progress sent as an
//! event.

use std::sync::Arc;

use dla_application::{
    cancellation::CancellationToken,
    fixes::{
        FixAction, FixEnd, FixError, FixStage, GameFixProgress, GameFixService, GameFixView,
        PublishedFixes, PublishedLetter, Undone,
    },
};
use dla_domain::{fix::FixLetter, installation::InstallationId};
use uuid::Uuid;

use crate::{
    commands::{AppState, blocking},
    file_jobs::{FileJob, FileJobs},
    operation::{BackgroundOperation, OperationProgress},
};

pub const GAME_FIX_PROGRESS_EVENT: &str = "game-fix-progress";

impl OperationProgress for GameFixProgress {
    type Stage = FixStage;

    fn operation_id(&self) -> &str {
        &self.operation_id
    }

    fn stage(&self) -> FixStage {
        self.stage
    }

    fn is_terminal(&self) -> bool {
        matches!(self.stage, FixStage::Done | FixStage::Failed)
    }
}

fn progress(
    operation_id: &str,
    installation_id: &InstallationId,
    action: FixAction,
    stage: FixStage,
) -> GameFixProgress {
    GameFixProgress {
        operation_id: operation_id.to_owned(),
        installation_id: installation_id.clone(),
        action,
        stage,
        code: None,
        set_back: 0,
        left: 0,
        turned_off: Vec::new(),
    }
}

/// The archive's fixes, with every list that cannot be read logged: the
/// Library then shows nothing (ADR 0094), and only the log says why.
pub struct LoggedPublishedFixes(Arc<dyn PublishedFixes>);

impl LoggedPublishedFixes {
    pub fn new(published: Arc<dyn PublishedFixes>) -> Self {
        Self(published)
    }
}

impl PublishedFixes for LoggedPublishedFixes {
    fn latest(&self, work: &str, day: &str) -> Result<PublishedLetter, FixError> {
        let latest = self.0.latest(work, day);
        if let Err(error) = &latest {
            log::warn!(
                target: "dla::fixes",
                "event=game_fix_list_failed work_code={work} day={day} error={error}"
            );
        }
        latest
    }

    fn download(&self, work: &str, day: &str, letter: FixLetter) -> Result<Vec<u8>, FixError> {
        self.0.download(work, day, letter)
    }
}

pub struct GameFixController {
    service: Arc<GameFixService>,
    jobs: Arc<FileJobs>,
    operation: BackgroundOperation<GameFixProgress, InstallationId, FixError>,
}

impl GameFixController {
    pub fn new(service: Arc<GameFixService>, jobs: Arc<FileJobs>, app: tauri::AppHandle) -> Self {
        Self {
            service,
            jobs,
            operation: BackgroundOperation::new(
                app,
                GAME_FIX_PROGRESS_EVENT,
                "dla::fixes",
                "game_fix",
            ),
        }
    }

    /// Starts an apply or an undo in the background. Refused, as a failed
    /// progress with the code `busy`, while another fix job runs, the work
    /// is being installed or updated, or a command is changing its files or
    /// starting it. The installation is held alone for the
    /// job and let go just before its last progress is recorded, so a page
    /// that acts on that progress finds it free.
    fn start(
        self: &Arc<Self>,
        installation_id: InstallationId,
        action: FixAction,
        letter: Option<FixLetter>,
        installing: bool,
    ) -> GameFixProgress {
        let operation_id = Uuid::new_v4().to_string();
        let initial = progress(&operation_id, &installation_id, action, FixStage::Checking);
        let busy = || GameFixProgress {
            code: Some("busy".to_owned()),
            ..progress(&operation_id, &installation_id, action, FixStage::Failed)
        };
        if installing {
            return busy();
        }
        let Some(hold) = self.jobs.hold(&installation_id, FileJob::Fix) else {
            return busy();
        };
        if !self.operation.begin(
            installation_id.clone(),
            &CancellationToken::default(),
            &initial,
        ) {
            return busy();
        }
        log::info!(
            target: "dla::fixes",
            "event=game_fix_started operation_id={operation_id} installation_id={} action={action:?}",
            installation_id.0
        );
        let controller = Arc::clone(self);
        tauri::async_runtime::spawn_blocking(move || {
            let progress = |stage| progress(&operation_id, &installation_id, action, stage);
            let stage = |stage: FixStage| controller.operation.progress.record(&progress(stage));
            let now = dla_sqlite::current_timestamp();
            let FixEnd { result, turned_off } = match (action, letter) {
                (FixAction::Apply, Some(letter)) => {
                    let end = controller.service.apply(
                        &installation_id,
                        letter,
                        &operation_id,
                        &now,
                        &stage,
                    );
                    FixEnd {
                        result: end.result.map(|()| Undone::default()),
                        turned_off: end.turned_off,
                    }
                }
                (FixAction::Apply, None) => FixEnd {
                    result: Err(FixError::NotOffered),
                    turned_off: Vec::new(),
                },
                (FixAction::Undo, _) => controller.service.undo(&installation_id, &now, &stage),
            };
            for problem in &turned_off {
                log::warn!(
                    target: "dla::fixes",
                    "event=game_fix_turned_off operation_id={operation_id} problem={problem}"
                );
            }
            let turned_off = turned_off
                .iter()
                .map(|problem| problem.change)
                .collect::<Vec<_>>();
            let result = result.map(|undone| {
                log::info!(
                    target: "dla::fixes",
                    "event=game_fix_done operation_id={operation_id} set_back={} left={}",
                    undone.set_back,
                    undone.left
                );
                drop(hold);
                controller.operation.progress.record(&GameFixProgress {
                    set_back: undone.set_back,
                    left: undone.left,
                    turned_off: turned_off.clone(),
                    ..progress(FixStage::Done)
                });
            });
            controller
                .operation
                .finish(&operation_id, result, |_, _, error| GameFixProgress {
                    code: Some(error.code().to_owned()),
                    turned_off: turned_off.clone(),
                    ..progress(FixStage::Failed)
                });
        });
        initial
    }

    /// The view, with whether an apply or undo of this installation runs
    /// now: its record then reads as cut short.
    fn read(&self, installation_id: &InstallationId) -> Result<GameFixView, FixError> {
        let mut view = self.service.read(installation_id)?;
        // The terminal progress is recorded before the slot is freed: a
        // page that reads again on it must see the job over.
        view.working = self
            .operation
            .progress
            .latest()
            .filter(|progress| {
                !progress.is_terminal()
                    && progress.installation_id == *installation_id
                    && self.operation.slot.holds(|held| held == installation_id)
            })
            .map(|progress| progress.action);
        Ok(view)
    }
}

/// What the Library shows of fixes for the installation. A list that cannot
/// be read is no error; the view says it was not checked.
#[tauri::command]
pub async fn read_game_fix(
    state: tauri::State<'_, AppState>,
    installation_id: String,
) -> Result<GameFixView, String> {
    let fixes = Arc::clone(&state.fixes);
    blocking(move || fixes.read(&InstallationId(installation_id))).await
}

/// Applies the letter the player was offered.
#[tauri::command]
pub fn apply_game_fix(
    state: tauri::State<'_, AppState>,
    installation_id: String,
    letter: String,
) -> Result<GameFixProgress, String> {
    let letter = FixLetter::parse(&letter).ok_or("a fix's letter is one capital letter")?;
    let installation_id = InstallationId(installation_id);
    let installing = state
        .package_preparation
        .installation_is_active(&installation_id);
    Ok(state
        .fixes
        .start(installation_id, FixAction::Apply, Some(letter), installing))
}

/// Takes the fix away, or finishes one that was cut short.
#[tauri::command]
pub fn undo_game_fix(
    state: tauri::State<'_, AppState>,
    installation_id: String,
) -> Result<GameFixProgress, String> {
    let installation_id = InstallationId(installation_id);
    let installing = state
        .package_preparation
        .installation_is_active(&installation_id);
    Ok(state
        .fixes
        .start(installation_id, FixAction::Undo, None, installing))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Archive;

    impl PublishedFixes for Archive {
        fn latest(&self, work: &str, _day: &str) -> Result<PublishedLetter, FixError> {
            match work {
                "RJ00000001" => Ok(PublishedLetter::Letter(FixLetter::parse("D").unwrap())),
                "RJ00000002" => Ok(PublishedLetter::None),
                "RJ00000003" => Ok(PublishedLetter::SignedOut),
                "RJ00000004" => Ok(PublishedLetter::Refused),
                _ => Err(FixError::Unavailable("io: connection reset".to_owned())),
            }
        }

        fn download(
            &self,
            _work: &str,
            _day: &str,
            letter: FixLetter,
        ) -> Result<Vec<u8>, FixError> {
            Ok(vec![letter.as_char() as u8])
        }
    }

    #[test]
    fn the_logged_list_answers_what_the_archive_answers() {
        let logged = LoggedPublishedFixes::new(Arc::new(Archive));
        let day = "2022-07-29";
        let d = FixLetter::parse("D").unwrap();

        assert_eq!(
            logged.latest("RJ00000001", day).unwrap(),
            PublishedLetter::Letter(d)
        );
        assert_eq!(
            logged.latest("RJ00000002", day).unwrap(),
            PublishedLetter::None
        );
        assert_eq!(
            logged.latest("RJ00000003", day).unwrap(),
            PublishedLetter::SignedOut
        );
        assert_eq!(
            logged.latest("RJ00000004", day).unwrap(),
            PublishedLetter::Refused
        );
        assert!(matches!(
            logged.latest("RJ00000005", day),
            Err(FixError::Unavailable(reason)) if reason == "io: connection reset"
        ));
        assert_eq!(logged.download("RJ00000001", day, d).unwrap(), b"D");
    }
}
