use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        mpsc::{self, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use dla_domain::{
    installation::{
        Installation, InstallationId, InstallationPlatform, InstallationStatus, LaunchActionKind,
        LaunchTarget, ManualLaunchSelection, RelativePath, StartChooser,
    },
    launch::{
        GameRuntime, LaunchActivity, LaunchActivityId, LaunchActivityStatus, LaunchAdapter,
        MissingRuntime, PictureFilter, WindowScale,
    },
    translation::UnpackedProgram,
};
use serde::Serialize;
use thiserror::Error;

use crate::{
    catalog::CatalogReader,
    installation::{InstallationLibraryError, InstallationStore},
    package_preparation::{PackagePreparationError, PackagePreparationStore},
    start_program::{
        StartFiles, effective_start, helper_like, installation_programs, program_label,
    },
};

/// A game that ends by itself this soon after it started most likely could
/// not run; a program the player tries in its place is remembered once it
/// has run this long. The Library's notice uses the same time.
pub const QUICK_EXIT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaunchInstallationRequest {
    pub installation_id: InstallationId,
    pub activity_id: LaunchActivityId,
    pub attempted_at: String,
    /// The program of a game the launcher unpacked from its executable: it
    /// starts when that executable is what the installation starts.
    pub program: Option<UnpackedProgram>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaunchExecutionPlan {
    pub installation_id: InstallationId,
    pub root_path: String,
    pub action: LaunchActionKind,
    pub relative_target: RelativePath,
    pub supported_platforms: Vec<InstallationPlatform>,
    pub expected_sha256: Option<String>,
    /// Start the work in a Japanese locale (on Windows; Wine always does).
    pub japanese_locale: bool,
    /// Enlarge the game's window to the screen (on Linux, through gamescope).
    pub window_scale: Option<WindowScale>,
    /// The refresh rate gamescope paces the enlarged game at, in Hz; none
    /// leaves the launcher's default.
    pub refresh_rate: Option<u32>,
    /// How gamescope draws the enlarged picture; none is sharp pixels.
    pub picture_filter: Option<PictureFilter>,
    /// Draw MangoHud's performance overlay over the enlarged game.
    pub performance_overlay: bool,
    /// Milliseconds without movement before gamescope hides the cursor;
    /// none leaves its ten seconds.
    pub cursor_hide_delay: Option<u32>,
    /// Show the hover bar over the enlarged game in place of the desktop's
    /// title bar, where the gamescope can (ADR 0087).
    pub hover_bar: bool,
    /// What the hover bar names screenshots after: the player's title for
    /// the work, else its work code.
    pub screenshot_name: Option<String>,
}

/// The player's choices for how a work starts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LaunchOptions {
    pub japanese_locale: bool,
    /// A video player program for the work's videos; none for the launcher's.
    pub video_player: Option<String>,
    /// An audio player program for the work's tracks; none for the launcher's.
    pub audio_player: Option<String>,
    /// How Linux shows the game's window; none leaves it as the game made it.
    pub window_scale: Option<WindowScale>,
    /// The refresh rate of the enlarged game, in Hz; none is the default.
    pub refresh_rate: Option<u32>,
    /// How the enlarged picture is drawn; none is sharp pixels.
    pub picture_filter: Option<PictureFilter>,
    /// Show frame rate and load over the enlarged game.
    pub performance_overlay: bool,
    /// Milliseconds without movement before the enlarged game's cursor
    /// hides; none is ten seconds.
    pub cursor_hide_delay: Option<u32>,
    /// Show the hover bar over the enlarged game; on unless the player turns
    /// it off.
    pub hover_bar: bool,
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            japanese_locale: false,
            video_player: None,
            audio_player: None,
            window_scale: None,
            refresh_rate: None,
            picture_filter: None,
            performance_overlay: false,
            cursor_hide_delay: None,
            hover_bar: true,
        }
    }
}

fn screenshot_name(installation: &Installation) -> Option<String> {
    installation
        .overrides
        .custom_title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .or_else(|| installation.effective_catalog_work_code())
        .map(str::to_owned)
}

pub trait LaunchOptionStore: Send + Sync {
    fn read_launch_options(
        &self,
        installation_id: &InstallationId,
    ) -> Result<LaunchOptions, LaunchError>;

    fn save_launch_options(
        &self,
        installation_id: &InstallationId,
        options: LaunchOptions,
    ) -> Result<(), LaunchError>;
}

pub struct LaunchExecutionResult {
    pub adapter: LaunchAdapter,
    pub process: Box<dyn ManagedLaunchProcess>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LaunchProcessExit {
    pub exit_code: Option<i32>,
}

#[derive(Debug, Error)]
pub enum LaunchError {
    #[error("launch request is missing {0}")]
    InvalidRequest(&'static str),
    #[error("installation was not found: {0}")]
    NotFound(String),
    #[error("installation must be ready before it can be launched")]
    NeedsReview,
    #[error("installation must be explicitly reviewed before it can be launched")]
    NotReviewed,
    #[error("installation has no explicit launch action")]
    MissingAction,
    #[error("this checkpoint supports executable launch actions only")]
    UnsupportedAction,
    #[error("an executable launch action must target a relative file")]
    InvalidTarget,
    #[error("the selected launch target is not detected executable content")]
    MissingContentTarget,
    #[error("the selected launch target is ignored by the installation review")]
    IgnoredTarget,
    #[error("launch adapter failed: {0}")]
    Adapter(String),
    #[error("launch activity persistence failed: {0}")]
    Persistence(String),
    #[error("this installation is already running ({0})")]
    AlreadyRunning(String),
    #[error("launch activity was not found: {0}")]
    ActivityNotFound(String),
    #[error("the selected launch is no longer running")]
    NotRunning,
    #[error("the selected process is not owned by this launcher session")]
    NotOwned,
    #[error("launch supervisor failed: {0}")]
    Supervisor(String),
    #[error("a fix is being applied to or removed from this game")]
    FixChanging,
    #[error("an add-on is being put into or taken out of this game")]
    AddonChanging,
    #[error("every program of this game was tried")]
    NoOtherProgram,
    #[error(transparent)]
    Library(#[from] InstallationLibraryError),
    #[error(transparent)]
    Package(#[from] PackagePreparationError),
}

impl LaunchError {
    pub fn adapter(error: impl std::fmt::Display) -> Self {
        Self::Adapter(error.to_string())
    }

    pub fn persistence(error: impl std::fmt::Display) -> Self {
        Self::Persistence(error.to_string())
    }
}

pub trait LaunchExecutor: Send + Sync {
    fn execute(&self, plan: &LaunchExecutionPlan) -> Result<LaunchExecutionResult, LaunchError>;

    /// A runtime the work's program needs and the system lacks. Nothing
    /// where the executor cannot tell.
    fn missing_runtime(
        &self,
        _plan: &LaunchExecutionPlan,
    ) -> Result<Option<MissingRuntime>, LaunchError> {
        Ok(None)
    }

    /// Fetches the runtime from its maker and installs it where the work's
    /// program runs.
    fn install_runtime(
        &self,
        _plan: &LaunchExecutionPlan,
        _runtime: GameRuntime,
    ) -> Result<(), LaunchError> {
        Err(LaunchError::adapter(
            "runtimes cannot be installed on this system",
        ))
    }

    /// Whether the work's program runs only on Windows, so this system cannot
    /// start it. False where the executor cannot tell.
    fn windows_only(&self, _plan: &LaunchExecutionPlan) -> bool {
        false
    }

    /// Whether a program from the work's folder runs although the one the
    /// plan started has ended: the game handed over to another program. It
    /// looks for a short while, as such a program may start just after.
    fn game_still_running(&self, _plan: &LaunchExecutionPlan) -> bool {
        false
    }
}

pub trait ManagedLaunchProcess: Send {
    fn process_id(&self) -> u32;
    fn try_wait(&mut self) -> Result<Option<LaunchProcessExit>, LaunchError>;
    fn terminate(&mut self) -> Result<(), LaunchError>;
    fn wait(&mut self) -> Result<LaunchProcessExit, LaunchError>;
}

pub trait LaunchClock: Send + Sync {
    fn now(&self) -> String;
}

pub trait LaunchActivityStore: Send + Sync {
    fn begin_launch_activity(&self, activity: &LaunchActivity) -> Result<(), LaunchError>;
    fn save_launch_activity(&self, activity: &LaunchActivity) -> Result<(), LaunchError>;
    fn read_launch_activity(
        &self,
        activity_id: &LaunchActivityId,
    ) -> Result<Option<LaunchActivity>, LaunchError>;
    fn list_launch_activities(
        &self,
        installation_id: Option<&InstallationId>,
        limit: u32,
    ) -> Result<Vec<LaunchActivity>, LaunchError>;
    fn interrupt_active_launches(
        &self,
        interrupted_at: &str,
        reason: &str,
    ) -> Result<u64, LaunchError>;
    /// Deletes the launches of an installation that have ended; a launch still
    /// going on stays.
    fn forget_ended_launches(&self, installation_id: &InstallationId) -> Result<u64, LaunchError>;
}

/// A fix applied to an installation, as its start sees it (ADR 0094).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FixAtStart {
    /// No fix is applied to the installation's files.
    None,
    /// A fix is being applied or undone: nothing may start.
    Changing,
    /// The same for an add-on (ADR 0120).
    AddonChanging,
    /// A fix is applied. It wrote these files over or beside the game's,
    /// each with the SHA-256 it wrote.
    Applied {
        written: Vec<(RelativePath, String)>,
    },
}

pub trait StartFixes: Send + Sync {
    fn fix_at_start(&self, installation_id: &InstallationId) -> Result<FixAtStart, LaunchError>;
}

/// What the notice of a game that closed right after it started offers
/// (ADR 0095).
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuickExitOffer {
    /// A program from the game's folder still runs: the game handed over to
    /// it, and there is nothing to tell.
    HandedOver,
    /// Starting it again is all there is.
    TryAgain,
    /// Another program of the game, named as the player sees it.
    Next { program: String },
    /// Every program was tried.
    ChooseProgram,
}

/// A program of a work unpacked from an archive that Edit details offers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartProgramOption {
    pub path: RelativePath,
    pub label: String,
    /// What Play starts without the player's choice.
    pub recommended: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartProgramChoice {
    /// Empty for a work that was not unpacked from an archive.
    pub programs: Vec<StartProgramOption>,
    /// What Play starts now.
    pub current: Option<RelativePath>,
    pub chosen_by_player: bool,
}

/// A program the player started from the notice in place of the one that
/// closed. Play keeps it once it has run [`QUICK_EXIT`].
#[derive(Clone, Debug)]
struct Trial {
    activity_id: LaunchActivityId,
    path: RelativePath,
    state: TrialState,
}

#[derive(Clone, Debug)]
enum TrialState {
    Running,
    /// Undone before it was remembered.
    Cancelled,
    Remembered {
        previous: Option<ManualLaunchSelection>,
    },
}

type Trials = Arc<Mutex<BTreeMap<InstallationId, Trial>>>;

/// What the monitor does once the process has run for the time given.
type OnLasting = (Duration, Box<dyn FnOnce() + Send>);

pub trait LaunchActivityObserver: Send + Sync {
    fn launch_activity_changed(&self, activity: &LaunchActivity);
}

/// A launch activity store that reports every activity it writes, so the page
/// learns that a launch started or ended without polling for it.
pub struct ObservedLaunchActivityStore {
    inner: Arc<dyn LaunchActivityStore>,
    observer: Arc<dyn LaunchActivityObserver>,
}

impl ObservedLaunchActivityStore {
    pub fn new(
        inner: Arc<dyn LaunchActivityStore>,
        observer: Arc<dyn LaunchActivityObserver>,
    ) -> Self {
        Self { inner, observer }
    }
}

impl LaunchActivityStore for ObservedLaunchActivityStore {
    fn begin_launch_activity(&self, activity: &LaunchActivity) -> Result<(), LaunchError> {
        self.inner.begin_launch_activity(activity)?;
        self.observer.launch_activity_changed(activity);
        Ok(())
    }

    fn save_launch_activity(&self, activity: &LaunchActivity) -> Result<(), LaunchError> {
        self.inner.save_launch_activity(activity)?;
        self.observer.launch_activity_changed(activity);
        Ok(())
    }

    fn read_launch_activity(
        &self,
        activity_id: &LaunchActivityId,
    ) -> Result<Option<LaunchActivity>, LaunchError> {
        self.inner.read_launch_activity(activity_id)
    }

    fn list_launch_activities(
        &self,
        installation_id: Option<&InstallationId>,
        limit: u32,
    ) -> Result<Vec<LaunchActivity>, LaunchError> {
        self.inner.list_launch_activities(installation_id, limit)
    }

    fn interrupt_active_launches(
        &self,
        interrupted_at: &str,
        reason: &str,
    ) -> Result<u64, LaunchError> {
        self.inner.interrupt_active_launches(interrupted_at, reason)
    }

    fn forget_ended_launches(&self, installation_id: &InstallationId) -> Result<u64, LaunchError> {
        self.inner.forget_ended_launches(installation_id)
    }
}

pub struct LaunchService {
    installations: Arc<dyn InstallationStore>,
    preparations: Arc<dyn PackagePreparationStore>,
    executor: Arc<dyn LaunchExecutor>,
    activities: Arc<dyn LaunchActivityStore>,
    clock: Arc<dyn LaunchClock>,
    options: Option<Arc<dyn LaunchOptionStore>>,
    fixes: Option<Arc<dyn StartFixes>>,
    files: Option<Arc<dyn StartFiles>>,
    catalog: Option<Arc<dyn CatalogReader>>,
    active: Arc<Mutex<BTreeMap<LaunchActivityId, ActiveLaunch>>>,
    trials: Trials,
    poll_interval: Duration,
    /// How long a program the player tried runs before Play keeps it.
    lasting: Duration,
}

#[derive(Clone)]
struct ActiveLaunch {
    process_id: u32,
    commands: Sender<ProcessCommand>,
}

enum ProcessCommand {
    Stop {
        requested_at: String,
        response: Sender<Result<(), LaunchError>>,
    },
}

impl LaunchService {
    pub fn new(
        installations: Arc<dyn InstallationStore>,
        preparations: Arc<dyn PackagePreparationStore>,
        executor: Arc<dyn LaunchExecutor>,
        activities: Arc<dyn LaunchActivityStore>,
        clock: Arc<dyn LaunchClock>,
    ) -> Self {
        Self::with_poll_interval(
            installations,
            preparations,
            executor,
            activities,
            clock,
            Duration::from_millis(200),
        )
    }

    fn with_poll_interval(
        installations: Arc<dyn InstallationStore>,
        preparations: Arc<dyn PackagePreparationStore>,
        executor: Arc<dyn LaunchExecutor>,
        activities: Arc<dyn LaunchActivityStore>,
        clock: Arc<dyn LaunchClock>,
        poll_interval: Duration,
    ) -> Self {
        Self {
            installations,
            preparations,
            executor,
            activities,
            clock,
            options: None,
            fixes: None,
            files: None,
            catalog: None,
            active: Arc::new(Mutex::new(BTreeMap::new())),
            trials: Arc::new(Mutex::new(BTreeMap::new())),
            poll_interval,
            lasting: QUICK_EXIT,
        }
    }

    #[cfg(test)]
    fn remembering_after(mut self, lasting: Duration) -> Self {
        self.lasting = lasting;
        self
    }

    pub fn with_launch_options(mut self, options: Arc<dyn LaunchOptionStore>) -> Self {
        self.options = Some(options);
        self
    }

    pub fn with_fixes(mut self, fixes: Arc<dyn StartFixes>) -> Self {
        self.fixes = Some(fixes);
        self
    }

    pub fn with_start_files(mut self, files: Arc<dyn StartFiles>) -> Self {
        self.files = Some(files);
        self
    }

    /// The catalog's file records name the programs of an archive better
    /// than what its inspection kept.
    pub fn with_catalog(mut self, catalog: Arc<dyn CatalogReader>) -> Self {
        self.catalog = Some(catalog);
        self
    }

    fn fix_at_start(&self, installation_id: &InstallationId) -> Result<FixAtStart, LaunchError> {
        match &self.fixes {
            Some(fixes) => fixes.fix_at_start(installation_id),
            None => Ok(FixAtStart::None),
        }
    }

    fn launch_options(
        &self,
        installation_id: &InstallationId,
    ) -> Result<LaunchOptions, LaunchError> {
        match &self.options {
            Some(options) => options.read_launch_options(installation_id),
            None => Ok(LaunchOptions::default()),
        }
    }

    pub fn reconcile_after_restart(&self) -> Result<u64, LaunchError> {
        self.activities.interrupt_active_launches(
            &self.clock.now(),
            "the launcher restarted before the process exit was observed",
        )
    }

    pub fn launch(
        &self,
        request: LaunchInstallationRequest,
    ) -> Result<LaunchActivity, LaunchError> {
        self.start(request, None)
    }

    /// Starts the next program of the game the notice offers, in place of
    /// the one that closed right after it started. Play keeps it once it has
    /// run [`QUICK_EXIT`].
    pub fn try_next_program(
        &self,
        request: LaunchInstallationRequest,
    ) -> Result<LaunchActivity, LaunchError> {
        validate_request(&request)?;
        let installation = self
            .installations
            .read(&request.installation_id)?
            .ok_or_else(|| LaunchError::NotFound(request.installation_id.0.clone()))?;
        let next = self
            .next_program(&installation)?
            .ok_or(LaunchError::NoOtherProgram)?;
        self.start(request, Some(next))
    }

    fn start(
        &self,
        request: LaunchInstallationRequest,
        trial: Option<RelativePath>,
    ) -> Result<LaunchActivity, LaunchError> {
        validate_request(&request)?;
        let installation = self
            .installations
            .read(&request.installation_id)?
            .ok_or_else(|| LaunchError::NotFound(request.installation_id.0.clone()))?;

        let (mut plan, fix) = match self.plan_with_fix(&installation) {
            Ok(planned) => planned,
            Err(error) => {
                self.record_preflight_failure(&request, &installation, &error)?;
                return Err(error);
            }
        };
        if let Some(trial) = &trial
            && *trial != plan.relative_target
        {
            plan.expected_sha256 = match &fix {
                FixAtStart::Applied { written } => written
                    .iter()
                    .find(|(path, _)| path == trial)
                    .map(|(_, sha256)| sha256.clone()),
                _ => None,
            };
            plan.relative_target = trial.clone();
            plan.supported_platforms = vec![InstallationPlatform::Windows];
        }
        if let Some(program) = &request.program
            && plan.relative_target == program.in_place_of
        {
            plan.relative_target = program.path.clone();
            plan.expected_sha256 = Some(program.sha256.clone());
        }

        let mut activity = LaunchActivity {
            id: request.activity_id.clone(),
            installation_id: request.installation_id.clone(),
            action: Some(plan.action),
            target_path: Some(plan.relative_target.to_string()),
            adapter: None,
            status: LaunchActivityStatus::Starting,
            process_id: None,
            error: None,
            attempted_at: request.attempted_at.clone(),
            started_at: None,
            ended_at: None,
            duration_ms: None,
            exit_code: None,
            stop_requested_at: None,
        };
        self.activities.begin_launch_activity(&activity)?;
        // A fix writes its intent before it looks for starts, and this looks
        // for the fix again after the start is recorded: one of the two
        // sees the other.
        match self.fix_at_start(&installation.id) {
            Ok(again) if again == fix => {}
            changed => {
                let error = match changed {
                    Err(error) => error,
                    Ok(FixAtStart::AddonChanging) => LaunchError::AddonChanging,
                    Ok(_) => LaunchError::FixChanging,
                };
                activity.status = LaunchActivityStatus::Failed;
                activity.error = Some(error.to_string());
                activity.ended_at = Some(self.clock.now());
                self.activities.save_launch_activity(&activity)?;
                return Err(error);
            }
        }

        let mut execution = match self.executor.execute(&plan) {
            Ok(execution) => execution,
            Err(error) => {
                activity.status = LaunchActivityStatus::Failed;
                activity.error = Some(error.to_string());
                activity.ended_at = Some(self.clock.now());
                self.activities.save_launch_activity(&activity)?;
                return Err(error);
            }
        };

        let process_id = execution.process.process_id();
        let started_at = self.clock.now();
        activity.adapter = Some(execution.adapter);
        activity.status = LaunchActivityStatus::Running;
        activity.process_id = Some(process_id);
        activity.started_at = Some(started_at);
        if let Err(error) = self.activities.save_launch_activity(&activity) {
            let cleanup_error = terminate_and_reap(execution.process.as_mut()).err();
            let failure = match cleanup_error {
                Some(cleanup_error) => {
                    format!("{error}; process cleanup also failed: {cleanup_error}")
                }
                None => error.to_string(),
            };
            activity.status = LaunchActivityStatus::Failed;
            activity.error = Some(failure);
            activity.ended_at = Some(self.clock.now());
            activity.duration_ms = Some(0);
            if let Err(terminal_error) = self.activities.save_launch_activity(&activity) {
                return Err(LaunchError::persistence(format!(
                    "{error}; terminal launch state also failed to persist: {terminal_error}"
                )));
            }
            return Err(error);
        }

        let on_lasting = match trial {
            None => None,
            Some(path) => {
                match self.trials.lock() {
                    Ok(mut trials) => {
                        trials.insert(
                            installation.id.clone(),
                            Trial {
                                activity_id: activity.id.clone(),
                                path,
                                state: TrialState::Running,
                            },
                        );
                    }
                    Err(error) => {
                        return Err(self.record_supervision_failure(
                            activity,
                            execution.process,
                            format!("could not keep the program tried: {error}"),
                        ));
                    }
                }
                let installations = Arc::clone(&self.installations);
                let trials = Arc::clone(&self.trials);
                let clock = Arc::clone(&self.clock);
                let installation_id = installation.id.clone();
                let activity_id = activity.id.clone();
                let remember = Box::new(move || {
                    remember_trial(
                        installations.as_ref(),
                        &trials,
                        &installation_id,
                        &activity_id,
                        &clock.now(),
                    );
                }) as Box<dyn FnOnce() + Send>;
                Some((self.lasting, remember))
            }
        };
        self.supervise(activity.clone(), execution.process, on_lasting)?;
        Ok(activity)
    }

    /// Whether a program of the game runs that this launcher does not watch:
    /// the game handed over to it, or an earlier launcher started it. It
    /// looks for a short while.
    pub fn runs_unwatched(&self, id: &InstallationId) -> Result<bool, LaunchError> {
        let Some(installation) = self.installations.read(id)? else {
            return Ok(false);
        };
        Ok(self
            .plan_with_fix(&installation)
            .is_ok_and(|(plan, _)| self.executor.game_still_running(&plan)))
    }

    /// What the notice offers for `activity`, a start of a game that closed
    /// right after it started.
    pub fn quick_exit_offer(
        &self,
        activity_id: &LaunchActivityId,
    ) -> Result<QuickExitOffer, LaunchError> {
        let activity = self
            .activities
            .read_launch_activity(activity_id)?
            .ok_or_else(|| LaunchError::ActivityNotFound(activity_id.0.clone()))?;
        let installation = self
            .installations
            .read(&activity.installation_id)?
            .ok_or_else(|| LaunchError::NotFound(activity.installation_id.0.clone()))?;
        let Ok((plan, _)) = self.plan_with_fix(&installation) else {
            return Ok(QuickExitOffer::TryAgain);
        };
        if self.executor.game_still_running(&plan) {
            return Ok(QuickExitOffer::HandedOver);
        }
        let closed = activity
            .target_path
            .as_deref()
            .and_then(|path| RelativePath::parse(path).ok());
        let Some(closed) = closed.filter(|_| {
            activity.action == Some(LaunchActionKind::LaunchExecutable)
                && plan.action == LaunchActionKind::LaunchExecutable
        }) else {
            return Ok(QuickExitOffer::TryAgain);
        };
        // A game that stops at the seller's activation step is not worked
        // around with another program (ADR 0092).
        let closed_plan = LaunchExecutionPlan {
            relative_target: closed,
            ..plan.clone()
        };
        if self.executor.windows_only(&closed_plan) {
            return Ok(QuickExitOffer::TryAgain);
        }
        Ok(match self.next_program(&installation)? {
            Some(next) => {
                let all = self
                    .programs(&installation)?
                    .into_iter()
                    .map(|program| program.relative_path)
                    .collect::<Vec<_>>();
                QuickExitOffer::Next {
                    program: program_label(&next, &all),
                }
            }
            None => QuickExitOffer::ChooseProgram,
        })
    }

    /// Puts back what Play started before the program the player tried was
    /// remembered, or keeps it from being remembered. False when there is
    /// nothing to undo.
    pub fn undo_remembered_start(
        &self,
        installation_id: &InstallationId,
    ) -> Result<bool, LaunchError> {
        let mut trials = self
            .trials
            .lock()
            .map_err(|error| LaunchError::Supervisor(error.to_string()))?;
        let Some(trial) = trials.get_mut(installation_id) else {
            return Ok(false);
        };
        let previous = match &trial.state {
            TrialState::Running => {
                trial.state = TrialState::Cancelled;
                return Ok(true);
            }
            TrialState::Cancelled => return Ok(false),
            TrialState::Remembered { previous } => previous.clone(),
        };
        let tried = trial.path.clone();
        trials.remove(installation_id);
        let mut installation = self
            .installations
            .read(installation_id)?
            .ok_or_else(|| LaunchError::NotFound(installation_id.0.clone()))?;
        // The player chose again in Edit details since: that choice stands.
        let still_tried = installation
            .overrides
            .preferred_action
            .as_ref()
            .is_some_and(|selection| {
                selection.chosen_by == StartChooser::Player
                    && selection.target == LaunchTarget::RelativePath(tried.clone())
            });
        if !still_tried {
            return Ok(false);
        }
        let mut overrides = installation.overrides.clone();
        overrides.preferred_action = previous;
        installation
            .replace_overrides(overrides, self.clock.now())
            .map_err(InstallationLibraryError::from)?;
        self.installations.replace_overrides(
            installation_id,
            &installation.overrides,
            installation.status,
            &installation.updated_at,
        )?;
        Ok(true)
    }

    /// The programs Edit details offers for a work unpacked from an archive,
    /// in the order Play would try them.
    pub fn start_programs(
        &self,
        installation_id: &InstallationId,
    ) -> Result<StartProgramChoice, LaunchError> {
        let installation = self
            .installations
            .read(installation_id)?
            .ok_or_else(|| LaunchError::NotFound(installation_id.0.clone()))?;
        if self
            .preparations
            .read_prepared_package(installation_id)?
            .is_none()
        {
            return Ok(StartProgramChoice::default());
        }
        let current = self
            .plan_with_fix(&installation)
            .ok()
            .map(|(plan, _)| plan.relative_target);
        let mut automatic = installation.clone();
        automatic.overrides.preferred_action = None;
        let recommended = self
            .plan_with_fix(&automatic)
            .ok()
            .map(|(plan, _)| plan.relative_target);
        let programs = self
            .programs(&installation)?
            .into_iter()
            .map(|program| program.relative_path)
            .collect::<Vec<_>>();
        Ok(StartProgramChoice {
            programs: programs
                .iter()
                .map(|path| StartProgramOption {
                    path: path.clone(),
                    label: program_label(path, &programs),
                    recommended: recommended.as_ref() == Some(path),
                })
                .collect(),
            current,
            chosen_by_player: installation
                .overrides
                .preferred_action
                .as_ref()
                .is_some_and(|selection| selection.chosen_by == StartChooser::Player),
        })
    }

    fn programs(
        &self,
        installation: &Installation,
    ) -> Result<Vec<dla_detection::RankedPackageProgram>, LaunchError> {
        let prepared = self.preparations.read_prepared_package(&installation.id)?;
        let fix = match prepared {
            Some(_) => self.fix_at_start(&installation.id)?,
            None => FixAtStart::None,
        };
        let catalog = prepared
            .as_ref()
            .and(installation.detection.package_inspection.as_ref())
            .and_then(|inspection| {
                let release = inspection.catalog_release.as_ref()?;
                let work = installation.effective_catalog_work_code()?;
                self.catalog
                    .as_ref()?
                    .read_rom_contents(work, release.rom_position)
                    .ok()
                    .flatten()
            });
        let root = prepared
            .as_ref()
            .map_or(installation.root_path.as_str(), |prepared| {
                prepared.destination_root.as_str()
            });
        let mut programs =
            installation_programs(installation, prepared.as_ref(), &fix, catalog.as_ref());
        if let Some(files) = &self.files {
            programs.retain(|program| files.is_file(root, &program.relative_path));
        }
        Ok(programs)
    }

    /// The program the notice offers next: the first of the game's
    /// programs in its folder without a tool's name, in the order Play would
    /// try them, that is not what Play starts and was not tried since the
    /// game last ran for [`QUICK_EXIT`].
    fn next_program(
        &self,
        installation: &Installation,
    ) -> Result<Option<RelativePath>, LaunchError> {
        let mut tried = self.tried_programs(&installation.id)?;
        if let Ok((plan, _)) = self.plan_with_fix(installation) {
            tried.push(plan.relative_target.to_string());
        }
        Ok(self
            .programs(installation)?
            .into_iter()
            .filter(|program| !helper_like(program))
            .map(|program| program.relative_path)
            .find(|path| {
                !tried
                    .iter()
                    .any(|tried| tried.eq_ignore_ascii_case(path.as_str()))
            }))
    }

    /// The programs that ended by themselves, or never ran, since the
    /// installation's last start that ran for [`QUICK_EXIT`].
    fn tried_programs(&self, installation_id: &InstallationId) -> Result<Vec<String>, LaunchError> {
        let lasting = u64::try_from(self.lasting.as_millis()).unwrap_or(u64::MAX);
        let mut activities = self
            .activities
            .list_launch_activities(Some(installation_id), 100)?;
        activities.sort_by(|newer, older| older.attempted_at.cmp(&newer.attempted_at));
        Ok(activities
            .into_iter()
            .filter(|activity| !activity.status.is_active())
            .take_while(|activity| activity.duration_ms.is_none_or(|ran| ran < lasting))
            .filter_map(|activity| activity.target_path)
            .collect())
    }

    pub fn stop(&self, activity_id: &LaunchActivityId) -> Result<LaunchActivity, LaunchError> {
        let active = self
            .active
            .lock()
            .map_err(|error| LaunchError::Supervisor(error.to_string()))?
            .get(activity_id)
            .cloned();
        let Some(active) = active else {
            let activity = self
                .activities
                .read_launch_activity(activity_id)?
                .ok_or_else(|| LaunchError::ActivityNotFound(activity_id.0.clone()))?;
            return if activity.status.is_active() {
                Err(LaunchError::NotOwned)
            } else {
                Err(LaunchError::NotRunning)
            };
        };
        let (response_tx, response_rx) = mpsc::channel();
        active
            .commands
            .send(ProcessCommand::Stop {
                requested_at: self.clock.now(),
                response: response_tx,
            })
            .map_err(|_| LaunchError::NotRunning)?;
        match response_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(result) => result?,
            Err(RecvTimeoutError::Timeout) => {
                return Err(LaunchError::Supervisor(
                    "timed out while stopping the process".to_owned(),
                ));
            }
            Err(RecvTimeoutError::Disconnected) => return Err(LaunchError::NotRunning),
        }
        self.activities
            .read_launch_activity(activity_id)?
            .ok_or_else(|| LaunchError::ActivityNotFound(activity_id.0.clone()))
    }

    /// A runtime the installation's game needs and the system lacks. Nothing
    /// for a work that cannot be started as it is.
    pub fn missing_runtime(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Option<MissingRuntime>, LaunchError> {
        let installation = self
            .installations
            .read(installation_id)?
            .ok_or_else(|| LaunchError::NotFound(installation_id.0.clone()))?;
        match self.build_plan(&installation) {
            Ok(plan) => self.executor.missing_runtime(&plan),
            Err(_) => Ok(None),
        }
    }

    /// Installs the runtime the installation's game lacks, and answers with
    /// what it still lacks afterwards.
    pub fn install_missing_runtime(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Option<MissingRuntime>, LaunchError> {
        let installation = self
            .installations
            .read(installation_id)?
            .ok_or_else(|| LaunchError::NotFound(installation_id.0.clone()))?;
        let plan = self.build_plan(&installation)?;
        if let Some(missing) = self.executor.missing_runtime(&plan)? {
            self.executor.install_runtime(&plan, missing.runtime)?;
        }
        self.executor.missing_runtime(&plan)
    }

    /// Whether the installation's game runs only on Windows, so this system
    /// cannot start it. False for a work that cannot be started as it is.
    pub fn windows_only(&self, installation_id: &InstallationId) -> Result<bool, LaunchError> {
        let installation = self
            .installations
            .read(installation_id)?
            .ok_or_else(|| LaunchError::NotFound(installation_id.0.clone()))?;
        Ok(self
            .build_plan(&installation)
            .is_ok_and(|plan| self.executor.windows_only(&plan)))
    }

    /// The installations among `ids` whose game runs only on Windows. One
    /// the Library no longer has is none of them.
    pub fn windows_only_among(
        &self,
        ids: Vec<InstallationId>,
    ) -> Result<Vec<InstallationId>, LaunchError> {
        let mut found = Vec::new();
        for id in ids {
            match self.windows_only(&id) {
                Ok(true) => found.push(id),
                Ok(false) | Err(LaunchError::NotFound(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(found)
    }

    /// Whether a game this launcher started is still running.
    pub fn is_running(&self) -> bool {
        self.active
            .lock()
            .map(|active| !active.is_empty())
            .unwrap_or(false)
    }

    /// What this launcher started and is still running.
    pub fn running(&self) -> Result<Vec<LaunchActivity>, LaunchError> {
        let mut running = Vec::new();
        for id in self.active_ids()? {
            if let Some(activity) = self.activities.read_launch_activity(&id)? {
                running.push(activity);
            }
        }
        Ok(running)
    }

    /// Stops everything this launcher started and waits, up to `patience`,
    /// until each has ended and its end is recorded. Every one is asked to
    /// stop even when another refuses; the first refusal is the answer.
    pub fn stop_all(&self, patience: Duration) -> Result<(), LaunchError> {
        let mut refused = None;
        for id in self.active_ids()? {
            match self.stop(&id) {
                // Ended by itself between the look and the request.
                Ok(_) | Err(LaunchError::NotRunning) => {}
                Err(error) => refused = refused.or(Some(error)),
            }
        }
        let deadline = Instant::now() + patience;
        while self.is_running() {
            if Instant::now() >= deadline {
                return Err(refused.unwrap_or_else(|| {
                    LaunchError::Supervisor("timed out while stopping what is running".to_owned())
                }));
            }
            thread::sleep(self.poll_interval);
        }
        refused.map_or(Ok(()), Err)
    }

    fn active_ids(&self) -> Result<Vec<LaunchActivityId>, LaunchError> {
        Ok(self
            .active
            .lock()
            .map_err(|error| LaunchError::Supervisor(error.to_string()))?
            .keys()
            .cloned()
            .collect())
    }

    pub fn recent(&self, limit: u32) -> Result<Vec<LaunchActivity>, LaunchError> {
        self.activities
            .list_launch_activities(None, normalized_history_limit(limit))
    }

    pub fn history(
        &self,
        installation_id: &InstallationId,
        limit: u32,
    ) -> Result<Vec<LaunchActivity>, LaunchError> {
        self.activities
            .list_launch_activities(Some(installation_id), normalized_history_limit(limit))
    }

    /// Starts the play time and count of an installation from nothing again.
    pub fn reset_play_time(&self, installation_id: &InstallationId) -> Result<u64, LaunchError> {
        self.activities.forget_ended_launches(installation_id)
    }

    fn supervise(
        &self,
        activity: LaunchActivity,
        process: Box<dyn ManagedLaunchProcess>,
        on_lasting: Option<OnLasting>,
    ) -> Result<(), LaunchError> {
        let (commands, receiver) = mpsc::channel();
        let process_id = process.process_id();
        let activity_id = activity.id.clone();
        let (start_sender, start_receiver) = mpsc::sync_channel(0);
        let activities = Arc::clone(&self.activities);
        let clock = Arc::clone(&self.clock);
        let active = Arc::clone(&self.active);
        let poll_interval = self.poll_interval;
        if let Err(error) = thread::Builder::new()
            .name(format!("launch-{}", activity.id.0))
            .spawn(move || {
                if let Ok((activity, process)) = start_receiver.recv() {
                    monitor_process(
                        activity,
                        process,
                        receiver,
                        activities,
                        clock,
                        active,
                        poll_interval,
                        on_lasting,
                    );
                }
            })
        {
            return Err(self.record_supervision_failure(
                activity,
                process,
                format!("could not start process monitor: {error}"),
            ));
        }

        match self.active.lock() {
            Ok(mut active) => {
                active.insert(
                    activity_id.clone(),
                    ActiveLaunch {
                        process_id,
                        commands,
                    },
                );
            }
            Err(error) => {
                drop(start_sender);
                return Err(self.record_supervision_failure(
                    activity,
                    process,
                    format!("could not register process monitor: {error}"),
                ));
            }
        }

        match start_sender.send((activity, process)) {
            Ok(()) => Ok(()),
            Err(error) => {
                remove_active(&self.active, &activity_id, process_id);
                let (activity, process) = error.0;
                Err(self.record_supervision_failure(
                    activity,
                    process,
                    "process monitor stopped before supervision began".to_owned(),
                ))
            }
        }
    }

    fn record_supervision_failure(
        &self,
        mut activity: LaunchActivity,
        mut process: Box<dyn ManagedLaunchProcess>,
        reason: String,
    ) -> LaunchError {
        let cleanup_error = terminate_and_reap(process.as_mut()).err();
        let reason = match cleanup_error {
            Some(error) => format!("{reason}; process cleanup also failed: {error}"),
            None => reason,
        };
        activity.status = LaunchActivityStatus::Failed;
        activity.error = Some(reason.clone());
        activity.ended_at = Some(self.clock.now());
        activity.duration_ms = Some(0);
        match self.activities.save_launch_activity(&activity) {
            Ok(()) => LaunchError::Supervisor(reason),
            Err(error) => LaunchError::Supervisor(format!(
                "{reason}; terminal launch state also failed to persist: {error}"
            )),
        }
    }

    fn build_plan(&self, installation: &Installation) -> Result<LaunchExecutionPlan, LaunchError> {
        self.plan_with_fix(installation).map(|(plan, _)| plan)
    }

    /// The plan, and the fix it was made with: what Play starts is
    /// [`effective_start`] (ADR 0095), and the hash a fix wrote takes the
    /// place of the package's for a file the fix replaced (ADR 0094).
    fn plan_with_fix(
        &self,
        installation: &Installation,
    ) -> Result<(LaunchExecutionPlan, FixAtStart), LaunchError> {
        if installation.status != InstallationStatus::Ready {
            return Err(LaunchError::NeedsReview);
        }
        if installation.overrides.reviewed_at.is_none() {
            return Err(LaunchError::NotReviewed);
        }
        let prepared = self.preparations.read_prepared_package(&installation.id)?;
        // A fix is only ever applied to a prepared package.
        let fix = match prepared {
            Some(_) => self.fix_at_start(&installation.id)?,
            None => FixAtStart::None,
        };
        let start = effective_start(installation, prepared.as_ref(), &fix, self.files.as_deref())?;
        let options = self.launch_options(&installation.id)?;
        let plan = LaunchExecutionPlan {
            installation_id: installation.id.clone(),
            root_path: start.root,
            action: start.action,
            relative_target: start.path,
            supported_platforms: start.supported_platforms,
            expected_sha256: start.expected_sha256,
            japanese_locale: options.japanese_locale,
            window_scale: options.window_scale,
            refresh_rate: options.refresh_rate,
            picture_filter: options.picture_filter,
            performance_overlay: options.performance_overlay,
            cursor_hide_delay: options.cursor_hide_delay,
            hover_bar: options.hover_bar,
            screenshot_name: screenshot_name(installation),
        };
        Ok((plan, fix))
    }

    fn record_preflight_failure(
        &self,
        request: &LaunchInstallationRequest,
        installation: &Installation,
        error: &LaunchError,
    ) -> Result<(), LaunchError> {
        let (action, target_path) = launch_hint(installation);
        self.activities.save_launch_activity(&LaunchActivity {
            id: request.activity_id.clone(),
            installation_id: request.installation_id.clone(),
            action,
            target_path,
            adapter: None,
            status: LaunchActivityStatus::Failed,
            process_id: None,
            error: Some(error.to_string()),
            attempted_at: request.attempted_at.clone(),
            started_at: None,
            ended_at: Some(request.attempted_at.clone()),
            duration_ms: None,
            exit_code: None,
            stop_requested_at: None,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn monitor_process(
    mut activity: LaunchActivity,
    mut process: Box<dyn ManagedLaunchProcess>,
    commands: mpsc::Receiver<ProcessCommand>,
    activities: Arc<dyn LaunchActivityStore>,
    clock: Arc<dyn LaunchClock>,
    active: Arc<Mutex<BTreeMap<LaunchActivityId, ActiveLaunch>>>,
    poll_interval: Duration,
    mut on_lasting: Option<OnLasting>,
) {
    let started = Instant::now();
    let mut stop_requested = false;
    let mut remember_once_lasting = |stop_requested: bool| {
        if !stop_requested
            && let Some((lasting, _)) = &on_lasting
            && started.elapsed() >= *lasting
            && let Some((_, remember)) = on_lasting.take()
        {
            remember();
        }
    };
    loop {
        if let Ok(ProcessCommand::Stop {
            requested_at,
            response,
        }) = commands.try_recv()
        {
            let result = process.terminate();
            if result.is_ok() {
                stop_requested = true;
                activity.status = LaunchActivityStatus::Stopping;
                activity.stop_requested_at = Some(requested_at);
                if let Err(error) = activities.save_launch_activity(&activity) {
                    let _ = response.send(Err(error));
                } else {
                    let _ = response.send(Ok(()));
                }
            } else {
                let _ = response.send(result);
            }
        }

        match process.try_wait() {
            Ok(Some(outcome)) => {
                remember_once_lasting(stop_requested);
                activity.ended_at = Some(clock.now());
                activity.duration_ms = Some(duration_millis(started.elapsed()));
                activity.exit_code = outcome.exit_code;
                if stop_requested {
                    activity.status = LaunchActivityStatus::Stopped;
                    activity.error = None;
                } else if outcome.exit_code == Some(0) {
                    activity.status = LaunchActivityStatus::Exited;
                    activity.error = None;
                } else {
                    activity.status = LaunchActivityStatus::Failed;
                    activity.error = Some(match outcome.exit_code {
                        Some(code) => format!("process exited with code {code}"),
                        None => "process terminated without an exit code".to_owned(),
                    });
                }
                persist_terminal_activity(&activities, &activity, poll_interval);
                remove_active(&active, &activity.id, process.process_id());
                return;
            }
            Ok(None) => {
                remember_once_lasting(stop_requested);
                thread::sleep(poll_interval);
            }
            Err(error) => {
                let cleanup_error = terminate_and_reap(process.as_mut()).err();
                activity.status = LaunchActivityStatus::Failed;
                activity.error = Some(match cleanup_error {
                    Some(cleanup_error) => {
                        format!("{error}; process cleanup also failed: {cleanup_error}")
                    }
                    None => error.to_string(),
                });
                activity.ended_at = Some(clock.now());
                activity.duration_ms = Some(duration_millis(started.elapsed()));
                persist_terminal_activity(&activities, &activity, poll_interval);
                remove_active(&active, &activity.id, process.process_id());
                return;
            }
        }
    }
}

fn persist_terminal_activity(
    activities: &Arc<dyn LaunchActivityStore>,
    activity: &LaunchActivity,
    retry_interval: Duration,
) {
    for attempt in 1..=3 {
        match activities.save_launch_activity(activity) {
            Ok(()) => return,
            Err(_) if attempt < 3 => thread::sleep(retry_interval),
            Err(error) => eprintln!(
                "could not persist terminal launch activity {} after {attempt} attempts: {error}",
                activity.id.0
            ),
        }
    }
}

fn terminate_and_reap(process: &mut dyn ManagedLaunchProcess) -> Result<(), LaunchError> {
    process.terminate()?;
    process.wait().map(|_| ())
}

fn remove_active(
    active: &Mutex<BTreeMap<LaunchActivityId, ActiveLaunch>>,
    activity_id: &LaunchActivityId,
    process_id: u32,
) {
    if let Ok(mut active) = active.lock()
        && active
            .get(activity_id)
            .is_some_and(|launch| launch.process_id == process_id)
    {
        active.remove(activity_id);
    }
}

fn duration_millis(duration: Duration) -> u64 {
    duration.as_millis().try_into().unwrap_or(u64::MAX)
}

fn normalized_history_limit(limit: u32) -> u32 {
    limit.clamp(1, 100)
}

fn validate_request(request: &LaunchInstallationRequest) -> Result<(), LaunchError> {
    if request.installation_id.0.trim().is_empty() {
        return Err(LaunchError::InvalidRequest("installation ID"));
    }
    if request.activity_id.0.trim().is_empty() {
        return Err(LaunchError::InvalidRequest("activity ID"));
    }
    if request.attempted_at.trim().is_empty() {
        return Err(LaunchError::InvalidRequest("attempt timestamp"));
    }
    Ok(())
}

/// Keeps the program the player tried as what Play starts, unless the try
/// was undone or another took its place.
fn remember_trial(
    installations: &dyn InstallationStore,
    trials: &Mutex<BTreeMap<InstallationId, Trial>>,
    installation_id: &InstallationId,
    activity_id: &LaunchActivityId,
    now: &str,
) {
    let Ok(mut trials) = trials.lock() else {
        return;
    };
    let Some(trial) = trials
        .get_mut(installation_id)
        .filter(|trial| trial.activity_id == *activity_id)
    else {
        return;
    };
    if !matches!(trial.state, TrialState::Running) {
        return;
    }
    let remembered =
        installations
            .read(installation_id)
            .ok()
            .flatten()
            .and_then(|mut installation| {
                let previous = installation.overrides.preferred_action.clone();
                let mut overrides = installation.overrides.clone();
                overrides.preferred_action = Some(ManualLaunchSelection {
                    action: LaunchActionKind::LaunchExecutable,
                    target: LaunchTarget::RelativePath(trial.path.clone()),
                    chosen_by: StartChooser::Player,
                });
                installation
                    .replace_overrides(overrides, now.to_owned())
                    .ok()?;
                installations
                    .replace_overrides(
                        installation_id,
                        &installation.overrides,
                        installation.status,
                        &installation.updated_at,
                    )
                    .ok()
                    .map(|()| previous)
            });
    match remembered {
        Some(previous) => trial.state = TrialState::Remembered { previous },
        None => {
            trials.remove(installation_id);
        }
    }
}

fn launch_hint(installation: &Installation) -> (Option<LaunchActionKind>, Option<String>) {
    installation
        .overrides
        .preferred_action
        .as_ref()
        .map(|selection| {
            let target = match &selection.target {
                LaunchTarget::InstallationRoot => None,
                LaunchTarget::RelativePath(path) => Some(path.to_string()),
            };
            (Some(selection.action), target)
        })
        .unwrap_or((None, None))
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use dla_domain::{
        installation::{
            CatalogIdentity, ContentItem, InferenceConfidence, InstallationDetection,
            InstallationOverrides, LaunchCandidate, LaunchCandidateId, ManualCatalogIdentity,
            ManualLaunchSelection, MediaType,
        },
        package::{
            ArchiveRetentionPolicy, PackageLaunchCandidate, PackageSourceSet, PackageSourceSetKind,
            PreparedPackageInstallation,
        },
        scanner::ScanMatchConfidence,
    };

    use super::*;

    struct MemoryInstallationStore {
        installation: Installation,
    }

    impl InstallationStore for MemoryInstallationStore {
        fn create(&self, _installation: &Installation) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }

        fn create_or_refresh(
            &self,
            _installation: &Installation,
        ) -> Result<Installation, InstallationLibraryError> {
            unreachable!()
        }

        fn read(
            &self,
            installation_id: &InstallationId,
        ) -> Result<Option<Installation>, InstallationLibraryError> {
            Ok((self.installation.id == *installation_id).then(|| self.installation.clone()))
        }

        fn list(&self) -> Result<Vec<Installation>, InstallationLibraryError> {
            Ok(vec![self.installation.clone()])
        }

        fn replace_detection(
            &self,
            _installation_id: &InstallationId,
            _detection: &InstallationDetection,
            _status: InstallationStatus,
            _updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }

        fn replace_overrides(
            &self,
            _installation_id: &InstallationId,
            _overrides: &InstallationOverrides,
            _status: InstallationStatus,
            _updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }
    }

    struct MemoryPreparationStore {
        prepared: Option<PreparedPackageInstallation>,
    }

    impl PackagePreparationStore for MemoryPreparationStore {
        fn read_prepared_package(
            &self,
            installation_id: &InstallationId,
        ) -> Result<Option<PreparedPackageInstallation>, PackagePreparationError> {
            Ok(self
                .prepared
                .as_ref()
                .filter(|prepared| prepared.installation_id == *installation_id)
                .cloned())
        }

        fn save_prepared_package(
            &self,
            _prepared: &PreparedPackageInstallation,
        ) -> Result<(), PackagePreparationError> {
            unreachable!()
        }
    }

    struct RecordingExecutor {
        plans: Mutex<Vec<LaunchExecutionPlan>>,
        failure: Option<String>,
        behavior: ProcessBehavior,
    }

    #[derive(Clone, Copy)]
    enum ProcessBehavior {
        ExitAfter { polls: usize, exit_code: i32 },
        LongRunning,
    }

    struct FakeProcess {
        polls_remaining: Option<usize>,
        exit_code: i32,
        terminated: bool,
    }

    impl FakeProcess {
        fn new(behavior: ProcessBehavior) -> Self {
            match behavior {
                ProcessBehavior::ExitAfter { polls, exit_code } => Self {
                    polls_remaining: Some(polls),
                    exit_code,
                    terminated: false,
                },
                ProcessBehavior::LongRunning => Self {
                    polls_remaining: None,
                    exit_code: 0,
                    terminated: false,
                },
            }
        }
    }

    impl ManagedLaunchProcess for FakeProcess {
        fn process_id(&self) -> u32 {
            42
        }

        fn try_wait(&mut self) -> Result<Option<LaunchProcessExit>, LaunchError> {
            if self.terminated {
                return Ok(Some(LaunchProcessExit { exit_code: None }));
            }
            let Some(remaining) = self.polls_remaining.as_mut() else {
                return Ok(None);
            };
            if *remaining == 0 {
                Ok(Some(LaunchProcessExit {
                    exit_code: Some(self.exit_code),
                }))
            } else {
                *remaining -= 1;
                Ok(None)
            }
        }

        fn terminate(&mut self) -> Result<(), LaunchError> {
            self.terminated = true;
            Ok(())
        }

        fn wait(&mut self) -> Result<LaunchProcessExit, LaunchError> {
            if self.terminated {
                Ok(LaunchProcessExit { exit_code: None })
            } else if self.polls_remaining.is_some() {
                Ok(LaunchProcessExit {
                    exit_code: Some(self.exit_code),
                })
            } else {
                Err(LaunchError::Supervisor(
                    "long-running fixture must be terminated before waiting".to_owned(),
                ))
            }
        }
    }

    impl LaunchExecutor for RecordingExecutor {
        fn execute(
            &self,
            plan: &LaunchExecutionPlan,
        ) -> Result<LaunchExecutionResult, LaunchError> {
            self.plans.lock().expect("plans").push(plan.clone());
            if let Some(failure) = &self.failure {
                Err(LaunchError::adapter(failure))
            } else {
                Ok(LaunchExecutionResult {
                    adapter: LaunchAdapter::LinuxWine,
                    process: Box::new(FakeProcess::new(self.behavior)),
                })
            }
        }
    }

    #[derive(Default)]
    struct RecordingObserver(Mutex<Vec<LaunchActivityStatus>>);

    impl LaunchActivityObserver for RecordingObserver {
        fn launch_activity_changed(&self, activity: &LaunchActivity) {
            self.0.lock().expect("observed").push(activity.status);
        }
    }

    #[test]
    fn an_observed_store_reports_each_activity_it_writes() {
        let inner = Arc::new(MemoryActivityStore::default());
        let observer = Arc::new(RecordingObserver::default());
        let store = ObservedLaunchActivityStore::new(
            Arc::clone(&inner) as Arc<dyn LaunchActivityStore>,
            Arc::clone(&observer) as Arc<dyn LaunchActivityObserver>,
        );
        let mut activity = LaunchActivity {
            id: LaunchActivityId("launch-observed".to_owned()),
            installation_id: InstallationId("installation-observed".to_owned()),
            action: None,
            target_path: None,
            adapter: None,
            status: LaunchActivityStatus::Starting,
            process_id: None,
            error: None,
            attempted_at: "2026-08-09T12:00:00Z".to_owned(),
            started_at: None,
            ended_at: None,
            duration_ms: None,
            exit_code: None,
            stop_requested_at: None,
        };

        store.begin_launch_activity(&activity).expect("begin");
        activity.status = LaunchActivityStatus::Running;
        store.save_launch_activity(&activity).expect("save");

        assert_eq!(
            *observer.0.lock().expect("observed"),
            vec![
                LaunchActivityStatus::Starting,
                LaunchActivityStatus::Running
            ]
        );
        assert_eq!(
            store
                .read_launch_activity(&activity.id)
                .expect("read")
                .expect("stored")
                .status,
            LaunchActivityStatus::Running
        );
        assert_eq!(inner.activities.lock().expect("activities").len(), 2);
    }

    #[derive(Default)]
    struct MemoryActivityStore {
        activities: Mutex<Vec<LaunchActivity>>,
        fail_running_saves: AtomicUsize,
    }

    impl LaunchActivityStore for MemoryActivityStore {
        fn begin_launch_activity(&self, activity: &LaunchActivity) -> Result<(), LaunchError> {
            let activities = self.activities.lock().expect("activities");
            if let Some(existing) = latest_for_installation(&activities, &activity.installation_id)
                && existing.status.is_active()
            {
                return Err(LaunchError::AlreadyRunning(existing.id.0.clone()));
            }
            drop(activities);
            self.save_launch_activity(activity)
        }

        fn save_launch_activity(&self, activity: &LaunchActivity) -> Result<(), LaunchError> {
            if activity.status == LaunchActivityStatus::Running
                && self
                    .fail_running_saves
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, |remaining| {
                        remaining.checked_sub(1)
                    })
                    .is_ok()
            {
                return Err(LaunchError::persistence(
                    "synthetic running-state write failure",
                ));
            }
            self.activities
                .lock()
                .expect("activities")
                .push(activity.clone());
            Ok(())
        }

        fn read_launch_activity(
            &self,
            activity_id: &LaunchActivityId,
        ) -> Result<Option<LaunchActivity>, LaunchError> {
            Ok(self
                .activities
                .lock()
                .expect("activities")
                .iter()
                .rev()
                .find(|activity| activity.id == *activity_id)
                .cloned())
        }

        fn list_launch_activities(
            &self,
            installation_id: Option<&InstallationId>,
            limit: u32,
        ) -> Result<Vec<LaunchActivity>, LaunchError> {
            let snapshots = self.activities.lock().expect("activities");
            let mut unique = BTreeMap::new();
            for activity in snapshots.iter().rev() {
                if installation_id.is_none_or(|id| activity.installation_id == *id) {
                    unique
                        .entry(activity.id.clone())
                        .or_insert_with(|| activity.clone());
                }
            }
            Ok(unique.into_values().take(limit as usize).collect())
        }

        fn interrupt_active_launches(
            &self,
            interrupted_at: &str,
            reason: &str,
        ) -> Result<u64, LaunchError> {
            let active: Vec<_> = self
                .list_launch_activities(None, 100)?
                .into_iter()
                .filter(|activity| activity.status.is_active())
                .collect();
            for mut activity in active.iter().cloned() {
                activity.status = LaunchActivityStatus::Interrupted;
                activity.error = Some(reason.to_owned());
                activity.ended_at = Some(interrupted_at.to_owned());
                self.save_launch_activity(&activity)?;
            }
            Ok(active.len() as u64)
        }

        fn forget_ended_launches(
            &self,
            installation_id: &InstallationId,
        ) -> Result<u64, LaunchError> {
            let ended: Vec<_> = self
                .list_launch_activities(Some(installation_id), u32::MAX)?
                .into_iter()
                .filter(|activity| activity.status.is_terminal())
                .map(|activity| activity.id)
                .collect();
            self.activities
                .lock()
                .expect("activities")
                .retain(|activity| !ended.contains(&activity.id));
            Ok(ended.len() as u64)
        }
    }

    fn latest_for_installation<'a>(
        activities: &'a [LaunchActivity],
        installation_id: &InstallationId,
    ) -> Option<&'a LaunchActivity> {
        let latest_id = activities
            .iter()
            .rev()
            .find(|activity| activity.installation_id == *installation_id)?
            .id
            .clone();
        activities
            .iter()
            .rev()
            .find(|activity| activity.id == latest_id)
    }

    #[derive(Default)]
    struct TestClock {
        tick: AtomicUsize,
    }

    impl LaunchClock for TestClock {
        fn now(&self) -> String {
            let tick = self.tick.fetch_add(1, Ordering::Relaxed);
            format!("2026-08-09T01:00:{tick:02}Z")
        }
    }

    fn path(value: &str) -> RelativePath {
        RelativePath::parse(value).expect("fixture path")
    }

    fn installation(reviewed: bool, with_manual_action: bool) -> Installation {
        let executable = path("Game.exe");
        Installation {
            id: InstallationId("installation-1".to_owned()),
            scan_root_id: None,
            root_path: "/library/source".to_owned(),
            platform: InstallationPlatform::Windows,
            status: InstallationStatus::Ready,
            detection: InstallationDetection {
                source_scan_session_id: None,
                catalog_identity: Some(CatalogIdentity {
                    work_code: "RJ00000001".to_owned(),
                    confidence: ScanMatchConfidence::Exact,
                    reason_codes: vec!["archive_sha256_match".to_owned()],
                }),
                suggested_status: InstallationStatus::Ready,
                content_items: vec![ContentItem {
                    relative_path: executable.clone(),
                    path_key: "game.exe".to_owned(),
                    media_type: MediaType::Executable,
                    size_bytes: Some(7),
                    modified_at: None,
                    confidence: InferenceConfidence::High,
                    reason_codes: vec!["file_extension".to_owned()],
                }],
                launch_candidates: vec![LaunchCandidate {
                    id: LaunchCandidateId("candidate-1".to_owned()),
                    action: LaunchActionKind::LaunchExecutable,
                    target: LaunchTarget::RelativePath(executable.clone()),
                    supported_platforms: vec![InstallationPlatform::Windows],
                    confidence: InferenceConfidence::High,
                    reason_codes: vec!["preferred_executable_name".to_owned()],
                }],
                package_inspection: None,
            },
            overrides: InstallationOverrides {
                catalog_identity: None,
                custom_title: None,
                preferred_action: with_manual_action.then_some(ManualLaunchSelection {
                    action: LaunchActionKind::LaunchExecutable,
                    target: LaunchTarget::RelativePath(executable),
                    chosen_by: Default::default(),
                }),
                content_items: vec![],
                reviewed_at: reviewed.then(|| "2026-08-09T00:00:00Z".to_owned()),
            },
            discovered_at: "2026-08-09T00:00:00Z".to_owned(),
            updated_at: "2026-08-09T00:00:00Z".to_owned(),
        }
    }

    fn prepared() -> PreparedPackageInstallation {
        PreparedPackageInstallation {
            installation_id: InstallationId("installation-1".to_owned()),
            destination_root: "/library/prepared".to_owned(),
            content_root: None,
            preferred_action: Some(PackageLaunchCandidate {
                action: LaunchActionKind::LaunchExecutable,
                relative_path: path("game/Game.exe"),
                supported_platforms: vec![InstallationPlatform::Windows],
                confidence: InferenceConfidence::High,
                reason_codes: vec!["verified_package_action".to_owned()],
                expected_sha256: Some("abc123".to_owned()),
            }),
            source_set: PackageSourceSet {
                kind: PackageSourceSetKind::SingleArchive,
                volumes: vec![],
            },
            archive_retention: ArchiveRetentionPolicy::Keep,
            sources_deleted: false,
            source_cleanup_error: None,
            installed_file_count: 1,
            installed_bytes: 7,
            prepared_at: "2026-08-09T00:00:00Z".to_owned(),
            version: None,
            inner_unpack: None,
        }
    }

    fn request() -> LaunchInstallationRequest {
        LaunchInstallationRequest {
            installation_id: InstallationId("installation-1".to_owned()),
            activity_id: LaunchActivityId("launch-1".to_owned()),
            attempted_at: "2026-08-09T01:00:00Z".to_owned(),
            program: None,
        }
    }

    fn lifecycle_service(
        behavior: ProcessBehavior,
        activities: Arc<MemoryActivityStore>,
    ) -> LaunchService {
        LaunchService::with_poll_interval(
            Arc::new(MemoryInstallationStore {
                installation: installation(true, true),
            }),
            Arc::new(MemoryPreparationStore { prepared: None }),
            Arc::new(RecordingExecutor {
                plans: Mutex::new(vec![]),
                failure: None,
                behavior,
            }),
            activities,
            Arc::new(TestClock::default()),
            Duration::from_millis(1),
        )
    }

    fn wait_for_status(
        activities: &MemoryActivityStore,
        activity_id: &LaunchActivityId,
        expected: LaunchActivityStatus,
    ) -> LaunchActivity {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let activity = activities
                .read_launch_activity(activity_id)
                .expect("activity read")
                .expect("activity");
            if activity.status == expected {
                return activity;
            }
            assert!(
                Instant::now() < deadline,
                "timed out at {:?}",
                activity.status
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn prepared_package_action_is_authoritative_and_records_started_activity() {
        let executor = Arc::new(RecordingExecutor {
            plans: Mutex::new(vec![]),
            failure: None,
            behavior: ProcessBehavior::LongRunning,
        });
        let activities = Arc::new(MemoryActivityStore::default());
        let service = LaunchService::new(
            Arc::new(MemoryInstallationStore {
                installation: installation(true, true),
            }),
            Arc::new(MemoryPreparationStore {
                prepared: Some(prepared()),
            }),
            executor.clone(),
            activities.clone(),
            Arc::new(TestClock::default()),
        );

        let running = service.launch(request()).expect("running activity");

        assert_eq!(running.target_path.as_deref(), Some("game/Game.exe"));
        assert_eq!(running.adapter, Some(LaunchAdapter::LinuxWine));
        let plans = executor.plans.lock().expect("plans");
        assert_eq!(plans[0].root_path, "/library/prepared");
        assert_eq!(plans[0].expected_sha256.as_deref(), Some("abc123"));
        let saved = activities.activities.lock().expect("activities");
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].status, LaunchActivityStatus::Starting);
        assert_eq!(saved[1].status, LaunchActivityStatus::Running);
        drop(saved);
        service
            .stop(&running.id)
            .expect("stop long-running process");
    }

    #[test]
    fn asks_whether_a_game_runs_only_on_windows_only_when_it_can_be_started() {
        #[derive(Default)]
        struct WindowsOnlyExecutor {
            asked: AtomicUsize,
        }

        impl LaunchExecutor for WindowsOnlyExecutor {
            fn execute(
                &self,
                _plan: &LaunchExecutionPlan,
            ) -> Result<LaunchExecutionResult, LaunchError> {
                unreachable!()
            }

            fn windows_only(&self, _plan: &LaunchExecutionPlan) -> bool {
                self.asked.fetch_add(1, Ordering::Relaxed);
                true
            }
        }

        let service = |reviewed: bool, executor: Arc<WindowsOnlyExecutor>| {
            LaunchService::new(
                Arc::new(MemoryInstallationStore {
                    installation: installation(reviewed, true),
                }),
                Arc::new(MemoryPreparationStore {
                    prepared: Some(prepared()),
                }),
                executor,
                Arc::new(MemoryActivityStore::default()),
                Arc::new(TestClock::default()),
            )
        };
        let id = InstallationId("installation-1".to_owned());

        let executor = Arc::new(WindowsOnlyExecutor::default());
        assert!(service(true, executor.clone()).windows_only(&id).unwrap());
        assert_eq!(executor.asked.load(Ordering::Relaxed), 1);

        let executor = Arc::new(WindowsOnlyExecutor::default());
        assert!(!service(false, executor.clone()).windows_only(&id).unwrap());
        assert_eq!(executor.asked.load(Ordering::Relaxed), 0);

        assert!(matches!(
            service(true, executor.clone()).windows_only(&InstallationId("other".to_owned())),
            Err(LaunchError::NotFound(_))
        ));

        let cannot_tell = LaunchService::new(
            Arc::new(MemoryInstallationStore {
                installation: installation(true, true),
            }),
            Arc::new(MemoryPreparationStore {
                prepared: Some(prepared()),
            }),
            Arc::new(RecordingExecutor {
                plans: Mutex::new(vec![]),
                failure: None,
                behavior: ProcessBehavior::LongRunning,
            }),
            Arc::new(MemoryActivityStore::default()),
            Arc::new(TestClock::default()),
        );
        assert!(!cannot_tell.windows_only(&id).unwrap());
        assert_eq!(
            service(true, executor)
                .windows_only_among(vec![InstallationId("other".to_owned()), id.clone()])
                .unwrap(),
            [id]
        );
    }

    #[test]
    fn starts_the_unpacked_program_in_place_of_the_executable_it_came_from() {
        let unpacked = |in_place_of: &str| UnpackedProgram {
            in_place_of: RelativePath::parse(in_place_of).unwrap(),
            path: RelativePath::parse("game/Unpacked.exe").unwrap(),
            sha256: "def456".to_owned(),
        };
        let launched = |program: UnpackedProgram| {
            let executor = Arc::new(RecordingExecutor {
                plans: Mutex::new(vec![]),
                failure: None,
                behavior: ProcessBehavior::LongRunning,
            });
            let service = LaunchService::new(
                Arc::new(MemoryInstallationStore {
                    installation: installation(true, true),
                }),
                Arc::new(MemoryPreparationStore {
                    prepared: Some(prepared()),
                }),
                executor.clone(),
                Arc::new(MemoryActivityStore::default()),
                Arc::new(TestClock::default()),
            );
            let running = service
                .launch(LaunchInstallationRequest {
                    program: Some(program),
                    ..request()
                })
                .expect("running activity");
            service
                .stop(&running.id)
                .expect("stop long-running process");
            let plan = executor.plans.lock().expect("plans")[0].clone();
            (running.target_path, plan)
        };

        let (target, plan) = launched(unpacked("game/Game.exe"));
        assert_eq!(target.as_deref(), Some("game/Unpacked.exe"));
        assert_eq!(plan.relative_target.as_str(), "game/Unpacked.exe");
        assert_eq!(plan.expected_sha256.as_deref(), Some("def456"));

        let (target, plan) = launched(unpacked("game/Other.exe"));
        assert_eq!(target.as_deref(), Some("game/Game.exe"));
        assert_eq!(plan.expected_sha256.as_deref(), Some("abc123"));
    }

    /// Answers each start's look at the fix in turn, the last answer for
    /// every later look.
    struct SequencedFixes(Mutex<Vec<FixAtStart>>);

    impl StartFixes for SequencedFixes {
        fn fix_at_start(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<FixAtStart, LaunchError> {
            let mut answers = self.0.lock().expect("answers");
            Ok(if answers.len() > 1 {
                answers.remove(0)
            } else {
                answers[0].clone()
            })
        }
    }

    fn fixed_service(
        answers: Vec<FixAtStart>,
        executor: Arc<RecordingExecutor>,
        activities: Arc<MemoryActivityStore>,
    ) -> LaunchService {
        LaunchService::new(
            Arc::new(MemoryInstallationStore {
                installation: installation(true, true),
            }),
            Arc::new(MemoryPreparationStore {
                prepared: Some(prepared()),
            }),
            executor,
            activities,
            Arc::new(TestClock::default()),
        )
        .with_fixes(Arc::new(SequencedFixes(Mutex::new(answers))))
    }

    fn recording_executor() -> Arc<RecordingExecutor> {
        Arc::new(RecordingExecutor {
            plans: Mutex::new(vec![]),
            failure: None,
            behavior: ProcessBehavior::LongRunning,
        })
    }

    #[test]
    fn a_start_program_a_fix_replaced_is_checked_against_the_hash_the_fix_wrote() {
        for (fix, expected) in [
            (
                FixAtStart::Applied {
                    written: vec![(path("game/Game.exe"), "f1x".to_owned())],
                },
                "f1x",
            ),
            (FixAtStart::None, "abc123"),
        ] {
            let executor = recording_executor();
            let service = fixed_service(
                vec![fix],
                executor.clone(),
                Arc::new(MemoryActivityStore::default()),
            );
            let running = service.launch(request()).expect("running activity");
            service.stop(&running.id).expect("stop");
            let plans = executor.plans.lock().expect("plans");
            assert_eq!(plans[0].expected_sha256.as_deref(), Some(expected));
        }
    }

    #[test]
    fn nothing_starts_while_a_fix_changes_nor_when_one_begins_after_the_check() {
        for answers in [
            vec![FixAtStart::Changing],
            vec![FixAtStart::None, FixAtStart::Changing],
            vec![
                FixAtStart::None,
                FixAtStart::Applied {
                    written: vec![(path("game/Game.exe"), "f1x".to_owned())],
                },
            ],
        ] {
            let executor = recording_executor();
            let activities = Arc::new(MemoryActivityStore::default());
            let service = fixed_service(answers.clone(), executor.clone(), activities.clone());

            let error = service.launch(request()).expect_err("refused");

            assert!(matches!(error, LaunchError::FixChanging), "{answers:?}");
            assert!(executor.plans.lock().expect("plans").is_empty());
            let saved = activities.activities.lock().expect("activities");
            assert_eq!(
                saved.last().map(|activity| activity.status),
                Some(LaunchActivityStatus::Failed),
                "{answers:?}"
            );
            assert!(!service.is_running());
        }
    }

    struct ChosenOptions;

    impl LaunchOptionStore for ChosenOptions {
        fn read_launch_options(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<LaunchOptions, LaunchError> {
            Ok(LaunchOptions {
                japanese_locale: true,
                video_player: None,
                audio_player: None,
                window_scale: Some(WindowScale::Fit),
                refresh_rate: Some(60),
                picture_filter: Some(PictureFilter::Smooth),
                performance_overlay: true,
                cursor_hide_delay: Some(3000),
                hover_bar: false,
            })
        }

        fn save_launch_options(
            &self,
            _installation_id: &InstallationId,
            _options: LaunchOptions,
        ) -> Result<(), LaunchError> {
            Ok(())
        }
    }

    #[test]
    fn hands_the_executor_the_players_launch_options() {
        let executor = Arc::new(RecordingExecutor {
            plans: Mutex::new(vec![]),
            failure: None,
            behavior: ProcessBehavior::LongRunning,
        });
        let launches = |options: Option<Arc<dyn LaunchOptionStore>>| {
            let service = LaunchService::new(
                Arc::new(MemoryInstallationStore {
                    installation: installation(true, true),
                }),
                Arc::new(MemoryPreparationStore {
                    prepared: Some(prepared()),
                }),
                executor.clone(),
                Arc::new(MemoryActivityStore::default()),
                Arc::new(TestClock::default()),
            );
            let service = match options {
                Some(options) => service.with_launch_options(options),
                None => service,
            };
            let running = service.launch(request()).expect("running activity");
            service.stop(&running.id).expect("stop");
        };

        launches(None);
        launches(Some(Arc::new(ChosenOptions)));

        let plans = executor.plans.lock().expect("plans");
        assert!(!plans[0].japanese_locale);
        assert_eq!(plans[0].window_scale, None);
        assert!(plans[1].japanese_locale);
        assert_eq!(plans[1].window_scale, Some(WindowScale::Fit));
        assert_eq!(plans[0].refresh_rate, None);
        assert_eq!(plans[1].refresh_rate, Some(60));
        assert_eq!(plans[0].picture_filter, None);
        assert_eq!(plans[1].picture_filter, Some(PictureFilter::Smooth));
        assert!(!plans[0].performance_overlay && plans[1].performance_overlay);
        assert_eq!(plans[0].cursor_hide_delay, None);
        assert_eq!(plans[1].cursor_hide_delay, Some(3000));
        assert!(plans[0].hover_bar && !plans[1].hover_bar);
        assert_eq!(plans[0].screenshot_name.as_deref(), Some("RJ00000001"));
    }

    #[test]
    fn screenshots_are_named_after_the_players_title_then_the_work_code() {
        let mut work = installation(true, true);
        assert_eq!(screenshot_name(&work).as_deref(), Some("RJ00000001"));
        work.overrides.custom_title = Some("  My title ".to_owned());
        assert_eq!(screenshot_name(&work).as_deref(), Some("My title"));
        work.overrides.custom_title = Some(" ".to_owned());
        work.overrides.catalog_identity = Some(ManualCatalogIdentity::Unidentified);
        assert_eq!(screenshot_name(&work), None);
    }

    #[test]
    fn launch_requires_an_explicit_review_and_records_the_rejection() {
        let executor = Arc::new(RecordingExecutor {
            plans: Mutex::new(vec![]),
            failure: None,
            behavior: ProcessBehavior::LongRunning,
        });
        let activities = Arc::new(MemoryActivityStore::default());
        let service = LaunchService::new(
            Arc::new(MemoryInstallationStore {
                installation: installation(false, true),
            }),
            Arc::new(MemoryPreparationStore { prepared: None }),
            executor.clone(),
            activities.clone(),
            Arc::new(TestClock::default()),
        );

        assert!(matches!(
            service.launch(request()),
            Err(LaunchError::NotReviewed)
        ));
        assert!(executor.plans.lock().expect("plans").is_empty());
        let saved = activities.activities.lock().expect("activities");
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].status, LaunchActivityStatus::Failed);
        assert!(
            saved[0]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("reviewed"))
        );
    }

    #[test]
    fn direct_installation_never_substitutes_a_generated_candidate_for_manual_consent() {
        let activities = Arc::new(MemoryActivityStore::default());
        let service = LaunchService::new(
            Arc::new(MemoryInstallationStore {
                installation: installation(true, false),
            }),
            Arc::new(MemoryPreparationStore { prepared: None }),
            Arc::new(RecordingExecutor {
                plans: Mutex::new(vec![]),
                failure: None,
                behavior: ProcessBehavior::LongRunning,
            }),
            activities.clone(),
            Arc::new(TestClock::default()),
        );

        assert!(matches!(
            service.launch(request()),
            Err(LaunchError::MissingAction)
        ));
        assert_eq!(activities.activities.lock().expect("activities").len(), 1);
    }

    #[test]
    fn adapter_failure_is_recorded_after_the_starting_attempt() {
        let activities = Arc::new(MemoryActivityStore::default());
        let service = LaunchService::new(
            Arc::new(MemoryInstallationStore {
                installation: installation(true, true),
            }),
            Arc::new(MemoryPreparationStore { prepared: None }),
            Arc::new(RecordingExecutor {
                plans: Mutex::new(vec![]),
                failure: Some("Wine is unavailable".to_owned()),
                behavior: ProcessBehavior::LongRunning,
            }),
            activities.clone(),
            Arc::new(TestClock::default()),
        );

        assert!(matches!(
            service.launch(request()),
            Err(LaunchError::Adapter(_))
        ));
        let saved = activities.activities.lock().expect("activities");
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].status, LaunchActivityStatus::Starting);
        assert_eq!(saved[1].status, LaunchActivityStatus::Failed);
        assert!(
            saved[1]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("Wine"))
        );
    }

    #[test]
    fn running_state_persistence_failure_terminates_and_closes_the_attempt() {
        let activities = Arc::new(MemoryActivityStore {
            activities: Mutex::new(vec![]),
            fail_running_saves: AtomicUsize::new(1),
        });
        let service = lifecycle_service(ProcessBehavior::LongRunning, activities.clone());

        assert!(matches!(
            service.launch(request()),
            Err(LaunchError::Persistence(_))
        ));
        let saved = activities.activities.lock().expect("activities");
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].status, LaunchActivityStatus::Starting);
        assert_eq!(saved[1].status, LaunchActivityStatus::Failed);
        assert_eq!(saved[1].duration_ms, Some(0));
        assert!(
            saved[1]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("running-state write failure"))
        );
    }

    #[test]
    fn normal_exit_is_reaped_and_recorded() {
        let activities = Arc::new(MemoryActivityStore::default());
        let service = lifecycle_service(
            ProcessBehavior::ExitAfter {
                polls: 1,
                exit_code: 0,
            },
            activities.clone(),
        );

        let running = service.launch(request()).expect("launch");
        let exited = wait_for_status(&activities, &running.id, LaunchActivityStatus::Exited);

        assert_eq!(exited.exit_code, Some(0));
        assert!(exited.ended_at.is_some());
        assert!(exited.duration_ms.is_some());
        assert!(matches!(
            service.stop(&running.id),
            Err(LaunchError::NotRunning)
        ));
    }

    #[test]
    fn immediate_nonzero_exit_is_recorded_as_failed() {
        let activities = Arc::new(MemoryActivityStore::default());
        let service = lifecycle_service(
            ProcessBehavior::ExitAfter {
                polls: 0,
                exit_code: 23,
            },
            activities.clone(),
        );

        let running = service.launch(request()).expect("launch");
        let failed = wait_for_status(&activities, &running.id, LaunchActivityStatus::Failed);

        assert_eq!(failed.exit_code, Some(23));
        assert_eq!(failed.error.as_deref(), Some("process exited with code 23"));
    }

    #[test]
    fn duplicate_launch_is_rejected_while_the_first_process_is_owned() {
        let activities = Arc::new(MemoryActivityStore::default());
        let service = lifecycle_service(ProcessBehavior::LongRunning, activities);
        let running = service.launch(request()).expect("first launch");
        let mut duplicate = request();
        duplicate.activity_id = LaunchActivityId("launch-2".to_owned());

        assert!(matches!(
            service.launch(duplicate),
            Err(LaunchError::AlreadyRunning(_))
        ));
        service.stop(&running.id).expect("stop process");
    }

    #[test]
    fn launcher_owned_process_can_be_stopped_and_reaped() {
        let activities = Arc::new(MemoryActivityStore::default());
        let service = lifecycle_service(ProcessBehavior::LongRunning, activities.clone());
        let running = service.launch(request()).expect("launch");

        let stopping = service.stop(&running.id).expect("stop request");
        assert!(matches!(
            stopping.status,
            LaunchActivityStatus::Stopping | LaunchActivityStatus::Stopped
        ));
        let stopped = wait_for_status(&activities, &running.id, LaunchActivityStatus::Stopped);
        assert!(stopped.stop_requested_at.is_some());
        assert!(stopped.ended_at.is_some());
    }

    #[test]
    fn what_is_running_is_listed_and_stopped_until_it_has_ended() {
        let activities = Arc::new(MemoryActivityStore::default());
        let service = lifecycle_service(ProcessBehavior::LongRunning, activities.clone());
        let started = service.launch(request()).expect("launch");

        let running = service.running().expect("running");
        assert_eq!(
            running
                .iter()
                .map(|activity| (&activity.id, &activity.installation_id))
                .collect::<Vec<_>>(),
            [(&started.id, &started.installation_id)]
        );

        service.stop_all(Duration::from_secs(2)).expect("stop all");

        assert!(!service.is_running());
        assert!(service.running().expect("running").is_empty());
        let stopped = activities
            .read_launch_activity(&started.id)
            .expect("read")
            .expect("activity");
        assert_eq!(stopped.status, LaunchActivityStatus::Stopped);
        assert!(stopped.stop_requested_at.is_some());
        service
            .stop_all(Duration::from_secs(2))
            .expect("nothing left to stop");
    }

    #[test]
    fn restart_reconciliation_interrupts_unresolved_activity() {
        let activities = Arc::new(MemoryActivityStore::default());
        let unresolved = LaunchActivity {
            id: LaunchActivityId("launch-before-restart".to_owned()),
            installation_id: InstallationId("installation-1".to_owned()),
            action: Some(LaunchActionKind::LaunchExecutable),
            target_path: Some("Game.exe".to_owned()),
            adapter: Some(LaunchAdapter::LinuxWine),
            status: LaunchActivityStatus::Running,
            process_id: Some(77),
            error: None,
            attempted_at: "2026-08-09T00:00:00Z".to_owned(),
            started_at: Some("2026-08-09T00:00:01Z".to_owned()),
            ended_at: None,
            duration_ms: None,
            exit_code: None,
            stop_requested_at: None,
        };
        activities
            .save_launch_activity(&unresolved)
            .expect("unresolved activity");
        let service = lifecycle_service(ProcessBehavior::LongRunning, activities.clone());

        assert_eq!(service.reconcile_after_restart().expect("reconcile"), 1);
        let interrupted = activities
            .read_launch_activity(&unresolved.id)
            .expect("read")
            .expect("activity");
        assert_eq!(interrupted.status, LaunchActivityStatus::Interrupted);
        assert!(
            interrupted
                .error
                .as_deref()
                .is_some_and(|value| value.contains("restarted"))
        );
    }

    #[test]
    fn the_notice_and_the_backend_agree_on_how_soon_is_too_soon() {
        let pill = include_str!("../../../../shared/ui/src/features/library/ActiveLaunchPill.tsx");
        let millis = pill
            .lines()
            .find_map(|line| line.trim().strip_prefix("const QUICK_EXIT_MS = "))
            .and_then(|value| value.strip_suffix(';'))
            .map(|value| value.replace('_', ""))
            .and_then(|value| value.parse::<u128>().ok())
            .expect("the notice's time");
        assert_eq!(millis, QUICK_EXIT.as_millis());
    }

    /// One installation whose overrides can change, as the library keeps it.
    struct SharedInstallationStore(Mutex<Installation>);

    impl InstallationStore for SharedInstallationStore {
        fn create(&self, _installation: &Installation) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }

        fn create_or_refresh(
            &self,
            _installation: &Installation,
        ) -> Result<Installation, InstallationLibraryError> {
            unreachable!()
        }

        fn read(
            &self,
            installation_id: &InstallationId,
        ) -> Result<Option<Installation>, InstallationLibraryError> {
            let installation = self.0.lock().expect("installation");
            Ok((installation.id == *installation_id).then(|| installation.clone()))
        }

        fn list(&self) -> Result<Vec<Installation>, InstallationLibraryError> {
            Ok(vec![self.0.lock().expect("installation").clone()])
        }

        fn replace_detection(
            &self,
            _installation_id: &InstallationId,
            _detection: &InstallationDetection,
            _status: InstallationStatus,
            _updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }

        fn replace_overrides(
            &self,
            _installation_id: &InstallationId,
            overrides: &InstallationOverrides,
            status: InstallationStatus,
            _updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            let mut installation = self.0.lock().expect("installation");
            installation.overrides = overrides.clone();
            installation.status = status;
            Ok(())
        }
    }

    struct TrialExecutor {
        plans: Mutex<Vec<LaunchExecutionPlan>>,
        behavior: ProcessBehavior,
        marked: Vec<&'static str>,
        handed_over: bool,
    }

    impl LaunchExecutor for TrialExecutor {
        fn execute(
            &self,
            plan: &LaunchExecutionPlan,
        ) -> Result<LaunchExecutionResult, LaunchError> {
            self.plans.lock().expect("plans").push(plan.clone());
            Ok(LaunchExecutionResult {
                adapter: LaunchAdapter::LinuxWine,
                process: Box::new(FakeProcess::new(self.behavior)),
            })
        }

        fn windows_only(&self, plan: &LaunchExecutionPlan) -> bool {
            self.marked.contains(&plan.relative_target.as_str())
        }

        fn game_still_running(&self, _plan: &LaunchExecutionPlan) -> bool {
            self.handed_over
        }
    }

    const PROGRAMS: [&str; 5] = [
        "Game/Game.exe",
        "Game/Other.exe",
        "Game/Third.exe",
        "Game/Tool.exe",
        "Game/Setup.exe",
    ];

    struct Bench {
        service: LaunchService,
        store: Arc<SharedInstallationStore>,
        activities: Arc<MemoryActivityStore>,
        executor: Arc<TrialExecutor>,
    }

    fn trial(executor: TrialExecutor, lasting: Duration) -> Bench {
        let (installation, prepared) = crate::start_program::tests::archive(&PROGRAMS);
        let store = Arc::new(SharedInstallationStore(Mutex::new(installation)));
        let activities = Arc::new(MemoryActivityStore::default());
        let executor = Arc::new(executor);
        let service = LaunchService::with_poll_interval(
            store.clone(),
            Arc::new(MemoryPreparationStore {
                prepared: Some(prepared),
            }),
            executor.clone(),
            activities.clone(),
            Arc::new(TestClock::default()),
            Duration::from_millis(1),
        )
        .with_start_files(Arc::new(crate::start_program::tests::Files::of(&PROGRAMS)))
        .remembering_after(lasting);
        Bench {
            service,
            store,
            activities,
            executor,
        }
    }

    fn trial_executor(behavior: ProcessBehavior) -> TrialExecutor {
        TrialExecutor {
            plans: Mutex::new(vec![]),
            behavior,
            marked: vec![],
            handed_over: false,
        }
    }

    impl Bench {
        /// A start of `program` that ended by itself after `ran_ms`.
        fn ended(&self, number: u32, program: &str, ran_ms: u64) -> LaunchActivityId {
            let id = LaunchActivityId(format!("launch-ended-{number}"));
            self.activities
                .save_launch_activity(&LaunchActivity {
                    id: id.clone(),
                    installation_id: InstallationId("installation-1".to_owned()),
                    action: Some(LaunchActionKind::LaunchExecutable),
                    target_path: Some(program.to_owned()),
                    adapter: Some(LaunchAdapter::LinuxWine),
                    status: LaunchActivityStatus::Exited,
                    process_id: Some(42),
                    error: None,
                    attempted_at: format!("2026-12-11T00:0{number}:00Z"),
                    started_at: Some(format!("2026-12-11T00:0{number}:00Z")),
                    ended_at: Some(format!("2026-12-11T00:0{number}:01Z")),
                    duration_ms: Some(ran_ms),
                    exit_code: Some(0),
                    stop_requested_at: None,
                })
                .expect("ended start");
            id
        }

        fn try_next(&self, number: u32) -> LaunchActivity {
            self.service
                .try_next_program(LaunchInstallationRequest {
                    installation_id: InstallationId("installation-1".to_owned()),
                    activity_id: LaunchActivityId(format!("launch-tried-{number}")),
                    attempted_at: format!("2026-12-11T00:0{number}:00Z"),
                    program: None,
                })
                .expect("next program started")
        }

        fn chosen(&self) -> Option<ManualLaunchSelection> {
            self.store
                .0
                .lock()
                .expect("installation")
                .overrides
                .preferred_action
                .clone()
        }

        fn offer(&self, activity: &LaunchActivityId) -> QuickExitOffer {
            self.service.quick_exit_offer(activity).expect("offer")
        }
    }

    #[test]
    fn a_program_tried_from_the_notice_is_kept_once_it_ran_long_enough_and_undo_puts_back_play() {
        let trial = trial(
            trial_executor(ProcessBehavior::LongRunning),
            Duration::from_millis(20),
        );
        let closed = trial.ended(1, "Game/Game.exe", 2_000);
        assert_eq!(
            trial.offer(&closed),
            QuickExitOffer::Next {
                program: "Other.exe".to_owned()
            }
        );

        let tried = trial.try_next(2);
        assert_eq!(tried.target_path.as_deref(), Some("Game/Other.exe"));
        let deadline = Instant::now() + Duration::from_secs(5);
        while trial.chosen().is_none() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            trial.chosen(),
            Some(crate::start_program::tests::player("Game/Other.exe"))
        );
        trial.service.stop(&tried.id).expect("stop");

        assert!(
            trial
                .service
                .undo_remembered_start(&InstallationId("installation-1".to_owned()))
                .expect("undo")
        );
        assert_eq!(trial.chosen(), None);
        assert!(
            !trial
                .service
                .undo_remembered_start(&InstallationId("installation-1".to_owned()))
                .expect("nothing more to undo")
        );
    }

    #[test]
    fn a_program_tried_that_closes_at_once_is_not_kept_and_the_next_one_is_offered() {
        let trial = trial(
            trial_executor(ProcessBehavior::ExitAfter {
                polls: 3,
                exit_code: 0,
            }),
            Duration::from_secs(10),
        );
        trial.ended(1, "Game/Game.exe", 2_000);
        let tried = trial.try_next(2);
        let ended = wait_for_status(&trial.activities, &tried.id, LaunchActivityStatus::Exited);
        assert_eq!(trial.chosen(), None);
        assert_eq!(
            trial.offer(&ended.id),
            QuickExitOffer::Next {
                program: "Third.exe".to_owned()
            }
        );

        let last = trial.ended(3, "Game/Third.exe", 1_000);
        assert_eq!(trial.offer(&last), QuickExitOffer::ChooseProgram);
        assert!(matches!(
            trial.service.try_next_program(LaunchInstallationRequest {
                installation_id: InstallationId("installation-1".to_owned()),
                activity_id: LaunchActivityId("launch-tried-4".to_owned()),
                attempted_at: "2026-12-11T00:04:00Z".to_owned(),
                program: None,
            }),
            Err(LaunchError::NoOtherProgram)
        ));
        let plans = trial.executor.plans.lock().expect("plans");
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].relative_target.as_str(), "Game/Other.exe");
        assert_eq!(plans[0].expected_sha256, None);
    }

    #[test]
    fn a_game_that_ran_long_enough_since_has_every_program_to_offer_again() {
        let trial = trial(
            trial_executor(ProcessBehavior::LongRunning),
            Duration::from_secs(10),
        );
        trial.ended(1, "Game/Other.exe", 1_000);
        trial.ended(2, "Game/Game.exe", 60_000);
        let closed = trial.ended(3, "Game/Game.exe", 1_000);
        assert_eq!(
            trial.offer(&closed),
            QuickExitOffer::Next {
                program: "Other.exe".to_owned()
            }
        );
    }

    #[test]
    fn nothing_else_is_offered_for_a_program_with_the_activation_layer_or_one_that_handed_over() {
        let mut marked = trial_executor(ProcessBehavior::LongRunning);
        marked.marked = vec!["Game/Game.exe"];
        let trial_marked = trial(marked, Duration::from_secs(10));
        let closed = trial_marked.ended(1, "Game/Game.exe", 2_000);
        assert_eq!(trial_marked.offer(&closed), QuickExitOffer::TryAgain);

        let mut handed = trial_executor(ProcessBehavior::LongRunning);
        handed.handed_over = true;
        let trial_handed = trial(handed, Duration::from_secs(10));
        let closed = trial_handed.ended(1, "Game/Game.exe", 2_000);
        assert_eq!(trial_handed.offer(&closed), QuickExitOffer::HandedOver);
    }

    #[test]
    fn edit_details_lists_an_archives_programs_with_plays_own_pick() {
        let trial = trial(
            trial_executor(ProcessBehavior::LongRunning),
            Duration::from_secs(10),
        );
        let id = InstallationId("installation-1".to_owned());
        let choice = trial.service.start_programs(&id).expect("programs");
        assert_eq!(
            choice
                .programs
                .iter()
                .map(|program| (program.label.as_str(), program.recommended))
                .collect::<Vec<_>>(),
            [
                ("Game.exe", true),
                ("Other.exe", false),
                ("Third.exe", false),
                ("Tool.exe", false),
            ]
        );
        assert_eq!(choice.current, Some(path("Game/Game.exe")));
        assert!(!choice.chosen_by_player);

        trial
            .store
            .0
            .lock()
            .expect("installation")
            .overrides
            .preferred_action = Some(crate::start_program::tests::player("Game/Third.exe"));
        let choice = trial.service.start_programs(&id).expect("programs");
        assert_eq!(choice.current, Some(path("Game/Third.exe")));
        assert!(choice.chosen_by_player);
        assert!(choice.programs[0].recommended);

        let running = trial
            .service
            .launch(LaunchInstallationRequest {
                installation_id: id,
                activity_id: LaunchActivityId("launch-chosen".to_owned()),
                attempted_at: "2026-12-11T00:01:00Z".to_owned(),
                program: None,
            })
            .expect("start");
        trial.service.stop(&running.id).expect("stop");
        let plans = trial.executor.plans.lock().expect("plans");
        assert_eq!(plans[0].relative_target.as_str(), "Game/Third.exe");
        assert_eq!(
            plans[0].expected_sha256.as_deref(),
            Some("sha-Game/Third.exe")
        );
    }
}
