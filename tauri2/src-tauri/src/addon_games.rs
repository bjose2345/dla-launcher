//! Add-ons put into their installed games and taken out again (ADR 0120):
//! what the cards show, and one such job at a time, its progress sent as an
//! event.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, PoisonError},
};

use dla_application::{
    addon_layers::{
        AddonGameAction, AddonGameProgress, AddonGameStage, AddonGameView, AddonLayerError,
        AddonLayerService, GameAddon, LayerEnd, LibraryAddonGame, OlderInGame, Renewed,
    },
    cancellation::CancellationToken,
    file_switch::Undone,
    launch::LaunchService,
};
use dla_domain::{addon_layer::AddonLayer, installation::InstallationId};
use uuid::Uuid;

use crate::{
    addon_renewals::{AddonRenewals, OlderAddonGames},
    commands::{AppState, blocking},
    file_jobs::{FileHold, FileJob, FileJobs},
    operation::{BackgroundOperation, OperationProgress},
};

pub const ADDON_GAME_PROGRESS_EVENT: &str = "addon-game-progress";

/// What an uninstall refused because the add-on is still in a game answers
/// with, before the code and the other add-on's title.
const STILL_IN_GAME: &str = "addon_still_in_game";

impl OperationProgress for AddonGameProgress {
    type Stage = AddonGameStage;

    fn operation_id(&self) -> &str {
        &self.operation_id
    }

    fn stage(&self) -> AddonGameStage {
        self.stage
    }

    fn is_terminal(&self) -> bool {
        matches!(self.stage, AddonGameStage::Done | AddonGameStage::Failed)
    }
}

/// Finishes what a crash cut short, before anything can be started.
pub fn recover(service: &AddonLayerService) {
    match service.recover() {
        Ok(recovery) => {
            log::info!(
                target: "dla::addons",
                "event=addon_game_recovery rolled_back={} completed={} dropped={} orphan_asides={}",
                recovery.rolled_back,
                recovery.completed,
                recovery.dropped,
                recovery.orphan_asides
            );
            for (installation_id, error) in recovery.unfinished {
                log::warn!(
                    target: "dla::addons",
                    "event=addon_game_recovery_unfinished installation_id={} error={error}",
                    installation_id.0
                );
            }
        }
        Err(error) => log::warn!(
            target: "dla::addons",
            "event=addon_game_recovery_failed error={error}"
        ),
    }
}

/// One job, as its progress names it.
#[derive(Clone)]
struct Job {
    operation_id: String,
    game: InstallationId,
    addon: Option<InstallationId>,
    action: AddonGameAction,
}

impl Job {
    fn progress(&self, stage: AddonGameStage) -> AddonGameProgress {
        AddonGameProgress {
            operation_id: self.operation_id.clone(),
            base_installation_id: self.game.clone(),
            addon_installation_id: self.addon.clone(),
            action: self.action,
            stage,
            copied_bytes: 0,
            total_bytes: 0,
            code: None,
            other: None,
            set_back: 0,
            left: 0,
            turned_off: Vec::new(),
        }
    }
}

type Observe<'a> = &'a dyn Fn(AddonGameStage, u64, u64);

pub struct AddonGameController {
    service: Arc<AddonLayerService>,
    jobs: Arc<FileJobs>,
    launch: Arc<LaunchService>,
    renewals: AddonRenewals,
    operation: BackgroundOperation<AddonGameProgress, Job, AddonLayerError>,
    /// By game, the operations that put an add-on back by themselves and
    /// that the player has not seen yet.
    back: Mutex<HashMap<InstallationId, HashSet<String>>>,
}

impl AddonGameController {
    pub fn new(
        service: Arc<AddonLayerService>,
        jobs: Arc<FileJobs>,
        launch: Arc<LaunchService>,
        app: tauri::AppHandle,
    ) -> Self {
        Self {
            service,
            jobs,
            launch,
            renewals: AddonRenewals::default(),
            operation: BackgroundOperation::new(
                app,
                ADDON_GAME_PROGRESS_EVENT,
                "dla::addons",
                "addon_game",
            ),
            back: Mutex::default(),
        }
    }

    /// Starts the job in the background. Refused, as a failed progress with
    /// the code `busy`, while another runs or something else has the files
    /// of the game or of the add-on. Both are held for the job and let go
    /// just before its last progress is recorded, so a page that acts on
    /// that progress finds them free.
    fn start(
        self: &Arc<Self>,
        job: Job,
        installing: bool,
        run: impl FnOnce(&AddonLayerService, &str, Observe<'_>) -> LayerEnd<Undone> + Send + 'static,
    ) -> AddonGameProgress {
        let initial = job.progress(AddonGameStage::Checking);
        let busy = || AddonGameProgress {
            code: Some("busy".to_owned()),
            ..job.progress(AddonGameStage::Failed)
        };
        if installing {
            return busy();
        }
        let Some(holds) = self.hold(&job) else {
            return busy();
        };
        if !self
            .operation
            .begin(job.clone(), &CancellationToken::default(), &initial)
        {
            return busy();
        }
        log::info!(
            target: "dla::addons",
            "event=addon_game_started operation_id={} installation_id={} action={:?}",
            job.operation_id,
            job.game.0,
            job.action
        );
        let controller = Arc::clone(self);
        tauri::async_runtime::spawn_blocking(move || {
            let now = dla_sqlite::current_timestamp();
            let LayerEnd { result, turned_off } =
                run(&controller.service, &now, &|stage, copied, total| {
                    controller.operation.progress.record(&AddonGameProgress {
                        copied_bytes: copied,
                        total_bytes: total,
                        ..job.progress(stage)
                    });
                });
            for problem in &turned_off {
                log::warn!(
                    target: "dla::addons",
                    "event=addon_game_turned_off operation_id={} problem={problem}",
                    job.operation_id
                );
            }
            let turned_off = turned_off
                .iter()
                .map(|problem| problem.change)
                .collect::<Vec<_>>();
            drop(holds);
            let result = result.map(|undone| {
                log::info!(
                    target: "dla::addons",
                    "event=addon_game_done operation_id={} set_back={} left={}",
                    job.operation_id,
                    undone.set_back,
                    undone.left
                );
                if job.action == AddonGameAction::Install {
                    controller.log_accepted(&job.operation_id);
                }
                controller.operation.progress.record(&AddonGameProgress {
                    set_back: undone.set_back,
                    left: undone.left,
                    turned_off: turned_off.clone(),
                    ..job.progress(AddonGameStage::Done)
                });
            });
            controller
                .operation
                .finish(&job.operation_id, result, |_, _, error| AddonGameProgress {
                    code: Some(error.code().to_owned()),
                    other: error
                        .other_work()
                        .map(|work| controller.service.named(work)),
                    turned_off: turned_off.clone(),
                    ..job.progress(AddonGameStage::Failed)
                });
        });
        initial
    }

    fn hold(&self, job: &Job) -> Option<(FileHold, Option<FileHold>)> {
        let game = self.jobs.hold(&job.game, FileJob::Addon)?;
        let addon = match &job.addon {
            Some(addon) => Some(self.jobs.hold(addon, FileJob::Addon)?),
            None => None,
        };
        Some((game, addon))
    }

    /// Takes the add-on out of every game it is in, for an uninstall that
    /// holds the add-on itself. The error names why one could not go.
    pub fn take_out_of_games(&self, addon: &InstallationId) -> Result<(), String> {
        let refused = |code: &str, other: Option<&str>| {
            let title = other
                .map(|work| self.service.named(work))
                .map(|work| {
                    [work.title_english, work.title, work.code]
                        .into_iter()
                        .find(|title| !title.is_empty())
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            format!("{STILL_IN_GAME}:{code}:{title}")
        };
        for (operation_id, game) in self
            .service
            .games_with(addon)
            .map_err(|error| error.to_string())?
        {
            let _hold = self
                .jobs
                .hold(&game, FileJob::Addon)
                .ok_or_else(|| refused("busy", None))?;
            let end = self.service.remove(
                &operation_id,
                &dla_sqlite::current_timestamp(),
                &|_, _, _| {},
            );
            for problem in &end.turned_off {
                log::warn!(
                    target: "dla::addons",
                    "event=addon_game_turned_off operation_id={operation_id} problem={problem}"
                );
            }
            end.result.map_err(|error| {
                log::warn!(
                    target: "dla::addons",
                    "event=addon_not_taken_out operation_id={operation_id} error={error}"
                );
                refused(error.code(), error.other_work())
            })?;
        }
        Ok(())
    }

    /// The add-ons in a game, before an update or a repair that holds it
    /// changes its folder.
    pub fn remember(&self, game: &InstallationId) -> Vec<AddonLayer> {
        self.service.remember(game).unwrap_or_else(|error| {
            log::warn!(target: "dla::addons", "event=addons_not_remembered installation_id={} error={error}", game.0);
            Vec::new()
        })
    }

    /// After an update switched the game to a new folder.
    pub fn replaced(&self, game: &InstallationId, old_root: &str) {
        if let Err(error) = self.service.replaced(game, old_root) {
            log::warn!(target: "dla::addons", "event=update_addons_not_dropped installation_id={} error={error}", game.0);
        }
    }

    /// Puts the remembered add-ons into the game's folder of now, each only
    /// when that is proven safe, as a part of the job that holds the game.
    /// One whose own files something else changes meanwhile stays out.
    pub fn put_back(&self, game: &InstallationId, mut remembered: Vec<AddonLayer>) {
        if remembered.is_empty() {
            return;
        }
        let mut holds = Vec::new();
        remembered.retain(|layer| {
            let hold = layer
                .addon_installation_id
                .as_ref()
                .and_then(|addon| self.jobs.hold(addon, FileJob::Addon));
            let held = hold.is_some();
            holds.extend(hold);
            held
        });
        let LayerEnd { result, turned_off } = self.service.put_back(
            game,
            &remembered,
            &dla_sqlite::current_timestamp(),
            &new_operation,
        );
        for problem in &turned_off {
            log::warn!(target: "dla::addons", "event=addons_put_back_turned_off installation_id={} problem={problem}", game.0);
        }
        match result {
            Ok(ended) => {
                for one in ended {
                    match one.result {
                        Ok(operation_id) => {
                            log::info!(target: "dla::addons", "event=addon_put_back installation_id={} operation_id={operation_id} work={}", game.0, one.work);
                            self.log_accepted(&operation_id);
                            self.tell_back(game, operation_id);
                        }
                        Err(error) => {
                            log::info!(target: "dla::addons", "event=addon_stays_out installation_id={} work={} reason={error}", game.0, one.work);
                        }
                    }
                }
            }
            Err(error) => {
                log::warn!(target: "dla::addons", "event=addons_not_put_back installation_id={} error={error}", game.0);
            }
        }
        drop(holds);
        self.changed(game);
    }

    /// After the add-on's own files were unpacked again, while the caller
    /// holds it: each game with the old ones gets the new ones, or none. A
    /// game that is in use keeps the old ones, the card says so, and
    /// [`Self::renew_later`] tries again.
    pub fn addon_unpacked_again(&self, addon: &InstallationId) {
        let older = self
            .service
            .games_with_older(addon)
            .unwrap_or_else(|error| not_read(Some(addon), &error));
        for one in older {
            if !self.in_play(&one.game) && self.runs_on(&one.game) {
                log::info!(target: "dla::addons", "event=addon_not_renewed installation_id={} reason=runs_on", one.game.0);
                continue;
            }
            let Some(hold) = self.jobs.hold(&one.game, FileJob::AddonRenewal) else {
                log::info!(target: "dla::addons", "event=addon_not_renewed installation_id={} reason=held", one.game.0);
                continue;
            };
            self.renew_one(&one);
            drop(hold);
            self.changed(&one.game);
        }
    }

    fn renew_one(&self, older: &OlderInGame) {
        let game = &older.game;
        let LayerEnd { result, turned_off } = self.service.renew(
            &older.operation_id,
            &dla_sqlite::current_timestamp(),
            &new_operation,
        );
        for problem in &turned_off {
            log::warn!(target: "dla::addons", "event=addon_renew_turned_off installation_id={} problem={problem}", game.0);
        }
        match result {
            Ok(Renewed::Unchanged) => {}
            Ok(Renewed::Back(operation_id)) => {
                log::info!(target: "dla::addons", "event=addon_renewed installation_id={} operation_id={operation_id}", game.0);
                self.log_accepted(&operation_id);
                self.tell_back(game, operation_id);
            }
            Ok(Renewed::Out(reason)) => {
                log::info!(target: "dla::addons", "event=addon_stays_out installation_id={} reason={reason}", game.0);
            }
            Err(error) => {
                log::warn!(target: "dla::addons", "event=addon_not_renewed installation_id={} error={error}", game.0);
            }
        }
    }

    /// Tries the older add-ons of a game, those of an add-on's games, or all
    /// in the background, once nothing of the game runs. Closing the
    /// launcher does not wait for it.
    pub fn renew_later(self: &Arc<Self>, id: Option<&InstallationId>) {
        let controller = Arc::clone(self);
        let id = id.cloned();
        let started = std::thread::Builder::new()
            .name("dla-addon-renewal".to_owned())
            .spawn(move || controller.renewals.run(&*controller, id.as_ref()));
        if let Err(error) = started {
            log::warn!(target: "dla::addons", "event=addon_renewal_not_started error={error}");
        }
    }

    fn log_accepted(&self, operation_id: &str) {
        if let Ok(accepted) = self.service.accepted(operation_id) {
            log::info!(target: "dla::addons", "event=addon_accepted operation_id={operation_id} by={accepted}");
        }
    }

    fn tell_back(&self, game: &InstallationId, operation_id: String) {
        self.back
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(game.clone())
            .or_default()
            .insert(operation_id);
    }

    /// Has the pages read the game's add-ons again: a job of no one add-on
    /// that is done.
    fn changed(&self, game: &InstallationId) {
        let job = Job {
            operation_id: new_operation(),
            game: game.clone(),
            addon: None,
            action: AddonGameAction::Install,
        };
        self.operation
            .progress
            .send(&job.progress(AddonGameStage::Done));
    }

    /// The job that runs now. The last progress is recorded before the slot
    /// is freed: a page that reads again on it must see the job over.
    fn running(&self) -> Option<AddonGameProgress> {
        self.operation.progress.latest().filter(|progress| {
            !progress.is_terminal()
                && self
                    .operation
                    .slot
                    .holds(|job| job.operation_id == progress.operation_id)
        })
    }
}

impl OlderAddonGames for AddonGameController {
    fn with_older(&self, id: Option<&InstallationId>) -> Vec<InstallationId> {
        let older = match id {
            None => self.service.all_older(),
            Some(id) => self.service.older_in(id).and_then(|mut older| {
                older.extend(self.service.games_with_older(id)?);
                Ok(older)
            }),
        }
        .unwrap_or_else(|error| not_read(id, &error));
        let mut games = older.into_iter().map(|one| one.game).collect::<Vec<_>>();
        games.dedup();
        games
    }

    fn in_play(&self, game: &InstallationId) -> bool {
        self.service.in_play(game).unwrap_or(true)
    }

    fn runs_on(&self, game: &InstallationId) -> bool {
        self.launch.runs_unwatched(game).unwrap_or(true)
    }

    fn renew(&self, game: &InstallationId) {
        // Whatever holds the game or an add-on asks again when it lets go.
        let Some(hold) = self.jobs.hold(game, FileJob::AddonRenewal) else {
            return;
        };
        if self.in_play(game) {
            return;
        }
        let older = self
            .service
            .older_in(game)
            .unwrap_or_else(|error| not_read(Some(game), &error));
        for one in older {
            if let Some(_addon) = self.jobs.hold(&one.addon, FileJob::AddonRenewal) {
                self.renew_one(&one);
            }
        }
        drop(hold);
        self.changed(game);
    }
}

fn not_read(id: Option<&InstallationId>, error: &AddonLayerError) -> Vec<OlderInGame> {
    log::warn!(target: "dla::addons", "event=older_addons_not_read installation_id={} error={error}", id.map_or("all", |id| id.0.as_str()));
    Vec::new()
}

fn new_operation() -> String {
    Uuid::new_v4().to_string()
}

/// What the card of an add-on shows. The folders are read as they are now
/// when the launcher did not put it in.
#[tauri::command]
pub async fn read_addon_game(
    state: tauri::State<'_, AppState>,
    installation_id: String,
) -> Result<AddonGameView, String> {
    let games = Arc::clone(&state.addon_games);
    blocking(move || -> Result<AddonGameView, AddonLayerError> {
        let id = InstallationId(installation_id);
        let mut view = games.service.read(&id)?;
        view.working = games
            .running()
            .filter(|running| running.addon_installation_id.as_ref() == Some(&id))
            .map(|running| running.action);
        Ok(view)
    })
    .await
}

/// The Library's add-ons that are in their game, for the lists to mark.
#[tauri::command]
pub async fn read_library_addon_games(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<LibraryAddonGame>, String> {
    let games = Arc::clone(&state.addon_games);
    blocking(move || games.service.read_library()).await
}

/// The add-ons a game has, and those an update or a repair left out.
#[tauri::command]
pub async fn read_game_addons(
    state: tauri::State<'_, AppState>,
    installation_id: String,
) -> Result<Vec<GameAddon>, String> {
    let games = Arc::clone(&state.addon_games);
    blocking(move || -> Result<Vec<GameAddon>, AddonLayerError> {
        let game = InstallationId(installation_id);
        let mut addons = games.service.read_game(&game)?;
        if let Some(back) = games
            .back
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&game)
        {
            for addon in &mut addons {
                addon.back = back.contains(&addon.operation_id);
            }
        }
        if let Some(running) = games
            .running()
            .filter(|running| running.base_installation_id == game)
        {
            for addon in addons
                .iter_mut()
                .filter(|addon| addon.addon_installation_id == running.addon_installation_id)
            {
                addon.working = Some(running.action);
            }
        }
        Ok(addons)
    })
    .await
}

/// The player saw which add-ons went back into the game by themselves.
#[tauri::command]
pub fn forget_addons_back(state: tauri::State<'_, AppState>, installation_id: String) {
    state
        .addon_games
        .back
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&InstallationId(installation_id));
}

/// Puts an installed add-on into its game. Without `anyway` it changes
/// nothing when the add-on may be for another version.
#[tauri::command]
pub async fn install_addon_into_game(
    state: tauri::State<'_, AppState>,
    installation_id: String,
    anyway: bool,
) -> Result<AddonGameProgress, String> {
    let addon = InstallationId(installation_id);
    let games = Arc::clone(&state.addon_games);
    let wanted = addon.clone();
    let game = blocking(move || games.service.game_for(&wanted)).await?;
    let installing = [&game, &addon]
        .into_iter()
        .any(|id| state.package_preparation.installation_is_active(id));
    let job = Job {
        operation_id: new_operation(),
        game,
        addon: Some(addon.clone()),
        action: AddonGameAction::Install,
    };
    let operation_id = job.operation_id.clone();
    Ok(state
        .addon_games
        .start(job, installing, move |service, now, stage| {
            let end = service.install(&addon, anyway, &operation_id, now, stage);
            LayerEnd {
                result: end.result.map(|()| Undone::default()),
                turned_off: end.turned_off,
            }
        }))
}

/// Takes an add-on out of its game, or finishes one that was cut short.
#[tauri::command]
pub async fn remove_addon_from_game(
    state: tauri::State<'_, AppState>,
    operation_id: String,
) -> Result<AddonGameProgress, String> {
    let games = Arc::clone(&state.addon_games);
    let asked = operation_id.clone();
    let (game, addon) = blocking(move || games.service.parties(&asked)).await?;
    let installing = state.package_preparation.installation_is_active(&game);
    let job = Job {
        operation_id: new_operation(),
        game,
        addon,
        action: AddonGameAction::Remove,
    };
    Ok(state
        .addon_games
        .start(job, installing, move |service, now, stage| {
            service.remove(&operation_id, now, stage)
        }))
}
