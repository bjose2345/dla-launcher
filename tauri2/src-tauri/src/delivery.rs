use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use dla_application::{
    addons::AddonWorks,
    delivery::{
        DeliveryControl, DeliveryError, DeliveryProgressSink, DeliveryService, InstallProgress,
        JobReading, LocalInstallOutcome, LocalInstaller, as_the_library_sees,
    },
    identity::{ArchiveHash, ArchiveHashAlgorithm},
    installation::InstallationStore,
    installation_from_scan::{CreateInstallationFromScanRequest, InstallationFromScanService},
    installation_review::{InstallationReviewRequest, InstallationReviewService},
    package_preparation::{
        PackageDestinationConflictPolicy, PackagePreparationError, PackagePreparationStore,
    },
    remembered_sign_in::{
        KeptSignIn, PendingSignIn, RememberedSignInService, RememberedStep, SignInArchive,
    },
    scanner::{
        ArchiveHashError, ArchiveHashRequest, ArchiveHasher, ScanCancellation, ScanResultRequest,
    },
};
use dla_connector::{Connector, ConnectorConfig, ConnectorState};
use dla_delivery::{DeliveryClient, Dial};
use dla_domain::{
    delivery::{
        DeliveryArchive, DeliveryJob, DeliveryJobId, DeliveryPhase, DeliveryProblem,
        DeliveryProgress, GameUpdateRequest,
    },
    installation::{InstallationId, InstallationStatus},
    package::{ArchiveRetentionPolicy, PackagePreparationStage},
    scanner::ScanMatchOutcome,
};
use dla_scanner::ScanAccessRegistry;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    delivery_access::EmbeddedAccess,
    game_update::{GameUpdates, NewRelease, NotRead, Updated},
    install_queues::InstallQueues,
    package_preparation::PrepareNow,
    scanner::ScanController,
};

pub const DELIVERY_CHANGED_EVENT: &str = "delivery-changed";
pub const DELIVERY_PROGRESS_EVENT: &str = "delivery-progress";
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
const FORWARD_TIMEOUT: Duration = Duration::from_secs(20);
/// The longest the remembered sign-in waits between looks, so the end of its
/// two weeks and a password store that opens later are seen in time.
const REMEMBERED_LOOK: Duration = Duration::from_secs(10 * 60);

/// Wakes the remembered sign-in's background work before its next look,
/// such as to end at once a session the member left.
#[derive(Default)]
struct Nudge {
    due: Mutex<bool>,
    nudged: Condvar,
}

impl Nudge {
    fn nudge(&self) {
        *self.due.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.nudged.notify_all();
    }

    fn wait(&self, timeout: Duration) {
        let due = self.due.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut due, _) = self
            .nudged
            .wait_timeout_while(due, timeout, |due| !*due)
            .unwrap_or_else(PoisonError::into_inner);
        *due = false;
    }
}

/// The bundled cloudflared forward to the downloads route, started at the
/// first sign-in and kept for the rest of the session.
pub struct Forward {
    access: EmbeddedAccess,
    program: PathBuf,
    connector: OnceLock<Connector>,
}

impl Forward {
    pub fn new(access: EmbeddedAccess, program: PathBuf) -> Self {
        Self {
            access,
            program,
            connector: OnceLock::new(),
        }
    }

    pub fn dial(self: &Arc<Self>) -> Dial {
        let forward = Arc::clone(self);
        Arc::new(move || forward.connector.get().and_then(Connector::local_address))
    }

    pub(crate) fn ensure(&self) -> Result<(), DeliveryError> {
        let connector = self.connector.get_or_init(|| {
            Connector::start(
                ConnectorConfig {
                    program: self.program.clone(),
                    hostname: self.access.hostname.clone(),
                    token: self.access.token.clone(),
                },
                |state| log::info!(target: "dla::delivery", "event=forward_state state={state:?}"),
            )
        });
        let started = Instant::now();
        while started.elapsed() < FORWARD_TIMEOUT {
            if matches!(connector.state(), ConnectorState::Listening { .. }) {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(100));
        }
        Err(DeliveryError::problem(
            DeliveryProblem::Unreachable,
            "the connection to DLA could not be opened",
        ))
    }
}

pub fn cloudflared_sidecar() -> PathBuf {
    sidecar_program(std::env::current_exe().ok().as_deref(), "dla-cloudflared")
}

/// The sidecar in the `tools` folder of the launcher's own folder (Windows
/// packages), else beside the launcher, else its bare name for `PATH`: the
/// deb keeps the launcher under /usr/share and the sidecars in /usr/bin.
fn sidecar_program(launcher: Option<&Path>, name: &str) -> PathBuf {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    launcher
        .and_then(Path::parent)
        .and_then(|folder| {
            [folder.join("tools").join(&file), folder.join(&file)]
                .into_iter()
                .find(|program| program.is_file())
        })
        .unwrap_or_else(|| PathBuf::from(file))
}

/// The downloads listener serves one transfer per account at a time, so
/// game deliveries and the launcher's own update take turns. Deliveries come
/// first: the update reads only while none runs, and stops after its range
/// when one wants to start (ADR 0100).
#[derive(Default)]
pub struct AccountLine {
    users: Mutex<LineUsers>,
    freed: Condvar,
}

#[derive(Default)]
struct LineUsers {
    deliveries: bool,
    update: bool,
}

/// A turn on the line, given back when dropped.
pub struct LineTurn<'a> {
    line: &'a AccountLine,
    deliveries: bool,
}

impl AccountLine {
    fn users(&self) -> std::sync::MutexGuard<'_, LineUsers> {
        self.users.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for the update to stop, then holds the line for deliveries.
    fn deliveries(&self) -> LineTurn<'_> {
        let mut users = self.users();
        users.deliveries = true;
        while users.update {
            users = self
                .freed
                .wait(users)
                .unwrap_or_else(PoisonError::into_inner);
        }
        LineTurn {
            line: self,
            deliveries: true,
        }
    }

    /// The line for the update, unless deliveries hold or want it.
    pub fn update(&self) -> Option<LineTurn<'_>> {
        let mut users = self.users();
        if users.deliveries {
            return None;
        }
        users.update = true;
        Some(LineTurn {
            line: self,
            deliveries: false,
        })
    }

    pub fn deliveries_want_it(&self) -> bool {
        self.users().deliveries
    }
}

impl Drop for LineTurn<'_> {
    fn drop(&mut self) {
        let mut users = self.line.users();
        if self.deliveries {
            users.deliveries = false;
        } else {
            users.update = false;
        }
        self.line.freed.notify_all();
    }
}

#[derive(Default)]
struct JobControl {
    pause: AtomicBool,
    cancel: AtomicBool,
}

impl DeliveryControl for JobControl {
    fn check(&self) -> Result<(), DeliveryError> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(DeliveryError::Cancelled);
        }
        if self.pause.load(Ordering::Acquire) {
            return Err(DeliveryError::Paused);
        }
        Ok(())
    }
}

#[derive(Default)]
struct Gate {
    phase: Option<DeliveryPhase>,
    emitted_at: Option<Instant>,
}

struct ProgressEvents {
    app: AppHandle,
    latest: Mutex<Option<DeliveryProgress>>,
    gate: Mutex<Gate>,
}

impl ProgressEvents {
    fn publish(&self, progress: &DeliveryProgress) {
        if let Ok(mut latest) = self.latest.lock() {
            *latest = Some(progress.clone());
        }
        let mut gate = self.gate.lock().unwrap_or_else(|error| error.into_inner());
        let now = Instant::now();
        let due = gate.phase != Some(progress.phase)
            || gate
                .emitted_at
                .is_none_or(|at| now.saturating_duration_since(at) >= PROGRESS_INTERVAL);
        if due {
            gate.phase = Some(progress.phase);
            gate.emitted_at = Some(now);
            if let Err(error) = self.app.emit(DELIVERY_PROGRESS_EVENT, progress) {
                log::warn!("could not emit delivery progress: {error}");
            }
        }
    }
}

/// What the running job reports: progress as throttled progress events, and
/// each saved status as a full change, so the interface follows the job.
struct JobEvents<'a>(&'a DeliveryController);

impl DeliveryProgressSink for JobEvents<'_> {
    fn publish(&self, progress: &DeliveryProgress) {
        self.0.progress.publish(progress);
    }

    fn job_saved(&self, _job: &DeliveryJob) {
        self.0.changed();
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryView {
    /// Counts changes, so the interface keeps the newest view when a command's
    /// reply and the change events arrive out of order.
    pub revision: u64,
    /// Whether this build can reach DLA at all.
    pub available: bool,
    pub account: Option<String>,
    pub install_folder: Option<String>,
    pub jobs: Vec<DeliveryJob>,
    pub progress: Option<DeliveryProgress>,
    /// Whether the sign-in window offers "Stay signed in": only while the
    /// system's password store can keep a sign-in.
    pub can_stay_signed_in: bool,
    /// The remembered sign-in ended and the member has not seen it yet.
    pub signed_out_notice: bool,
    /// When the remembered sign-in ends, as an RFC 3339 time, while the
    /// launcher is signed in with one. Only the time, never the sign-in.
    pub signed_in_until: Option<String>,
    /// Whether the account menu offers "Sign out of all devices": signed in,
    /// to an archive that keeps sign-ins as sessions.
    pub can_sign_out_everywhere: bool,
    /// While signed out: a kept sign-in still being restored at start, or
    /// one waiting for the archive to be reached.
    pub pending_sign_in: Option<PendingSignIn>,
}

/// A refused delivery command, as a stable code plus untranslated detail.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryFailure {
    pub problem: DeliveryProblem,
    pub detail: String,
}

impl From<DeliveryError> for DeliveryFailure {
    fn from(error: DeliveryError) -> Self {
        match error {
            DeliveryError::Problem { problem, detail } => Self { problem, detail },
            other => Self {
                problem: DeliveryProblem::Unavailable,
                detail: other.to_string(),
            },
        }
    }
}

pub struct DeliveryController {
    service: Arc<DeliveryService>,
    client: Option<Arc<DeliveryClient>>,
    app: AppHandle,
    progress: Arc<ProgressEvents>,
    running: Mutex<Option<(DeliveryJobId, Arc<JobControl>)>>,
    worker: AtomicBool,
    revision: AtomicU64,
    records: Option<Arc<dyn dla_application::installation::InstallationStore>>,
    prepared: Option<Arc<dyn dla_application::package_preparation::PackagePreparationStore>>,
    line: Arc<AccountLine>,
    remembered: Option<Arc<RememberedSignInService>>,
    nudge: Nudge,
    queues: Option<Arc<InstallQueues>>,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn rfc3339(unix_seconds: u64) -> Option<String> {
    OffsetDateTime::from_unix_timestamp(i64::try_from(unix_seconds).ok()?)
        .ok()?
        .format(&Rfc3339)
        .ok()
}

fn platform() -> &'static str {
    std::env::consts::OS
}

/// Windows canonical paths carry the `\\?\` prefix, which the rest of the
/// launcher never stores, so a drive path keeps its ordinary form.
fn ordinary_path(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

fn unavailable() -> DeliveryError {
    DeliveryError::problem(
        DeliveryProblem::Unavailable,
        "Install from DLA is not available in this build",
    )
}

// Problems that concern the whole session rather than one work stop the
// queue, so the remaining jobs are not failed one after another.
fn stops_the_queue(problem: Option<DeliveryProblem>) -> bool {
    !matches!(
        problem,
        None | Some(
            DeliveryProblem::NotInArchive
                | DeliveryProblem::Forbidden
                | DeliveryProblem::Corrupt
                | DeliveryProblem::Install
                | DeliveryProblem::NeedsBase
        )
    )
}

impl DeliveryController {
    pub fn new(
        service: Arc<DeliveryService>,
        client: Option<Arc<DeliveryClient>>,
        app: AppHandle,
    ) -> Self {
        Self {
            service,
            client,
            progress: Arc::new(ProgressEvents {
                app: app.clone(),
                latest: Mutex::new(None),
                gate: Mutex::new(Gate::default()),
            }),
            app,
            running: Mutex::new(None),
            worker: AtomicBool::new(false),
            revision: AtomicU64::new(0),
            records: None,
            prepared: None,
            line: Arc::default(),
            remembered: None,
            nudge: Nudge::default(),
            queues: None,
        }
    }

    /// With these, an add-on download waits for a base installing from this
    /// PC, and the installs from this PC hear when a download ends
    /// (ADR 0107).
    pub fn with_queues(mut self, queues: Arc<InstallQueues>) -> Self {
        self.queues = Some(queues);
        self
    }

    /// Looks at the queue again, as when an install from this PC that an
    /// add-on here waits for has ended.
    pub fn wake(self: &Arc<Self>) {
        self.kick();
    }

    /// Signs the member in, and lets them stay signed in through the
    /// system's password store.
    pub fn with_remembered(mut self, remembered: Arc<RememberedSignInService>) -> Self {
        self.remembered = Some(remembered);
        self
    }

    /// Shares the account's one transfer with the launcher's own update.
    pub fn with_line(mut self, line: Arc<AccountLine>) -> Self {
        self.line = line;
        self
    }

    /// Whether a job is downloading or installing now.
    pub fn busy(&self) -> bool {
        self.running
            .lock()
            .map(|running| running.is_some())
            .unwrap_or(true)
    }

    /// Lets the controller read the installed works, to update them.
    pub fn with_installations(
        mut self,
        records: Arc<dyn dla_application::installation::InstallationStore>,
        prepared: Arc<dyn dla_application::package_preparation::PackagePreparationStore>,
    ) -> Self {
        self.records = Some(records);
        self.prepared = Some(prepared);
        self
    }

    /// Brings an installed work to the newest release the Archive has. The
    /// work must be unpacked into a folder of its own, from archives that
    /// say which release they are; where they came from does not matter.
    pub fn update_installation(
        self: &Arc<Self>,
        installation_id: InstallationId,
        keep_old: bool,
    ) -> Result<DeliveryView, DeliveryError> {
        let not_updatable =
            |detail: &str| DeliveryError::problem(DeliveryProblem::NotInArchive, detail);
        let installation = self
            .records
            .as_ref()
            .ok_or_else(unavailable)?
            .read(&installation_id)
            .map_err(|error| not_updatable(&error.to_string()))?
            .ok_or_else(|| not_updatable("the work is not in the Library"))?;
        let work = installation
            .effective_catalog_work_code()
            .ok_or_else(|| not_updatable("the work is not a catalog work"))?
            .to_owned();
        let prepared = self
            .prepared
            .as_ref()
            .ok_or_else(unavailable)?
            .read_prepared_package(&installation_id)
            .map_err(|error| not_updatable(&error.to_string()))?
            .ok_or_else(|| not_updatable("the work is not unpacked into a folder of its own"))?;
        let installed = installation
            .installed_version(Some(&prepared))
            .ok_or_else(|| {
                not_updatable("the launcher does not know which version is installed")
            })?;
        // Beside the work's folder, on the drive the new version goes to.
        let staged_in = Path::new(&prepared.destination_root)
            .parent()
            .map(|parent| parent.to_string_lossy().into_owned())
            .ok_or_else(|| not_updatable("the installed work has no folder beside it"))?;
        self.update(
            &work,
            &staged_in,
            &installed.day,
            GameUpdateRequest {
                installation_id,
                keep_old,
            },
        )
    }

    fn signed_in(&self) -> bool {
        self.client
            .as_ref()
            .is_some_and(|client| client.signed_in_as().is_some())
    }

    pub fn view(&self) -> Result<DeliveryView, DeliveryError> {
        // Read before the state, so a view is never older than its revision.
        let revision = self.revision.load(Ordering::SeqCst);
        let running = self
            .running
            .lock()
            .map(|running| running.is_some())
            .unwrap_or(false);
        let account = self
            .client
            .as_ref()
            .and_then(|client| client.signed_in_as());
        let signed_in_until = account
            .as_deref()
            .zip(self.remembered.as_ref())
            .and_then(|(account, remembered)| remembered.remembered_until(account))
            .and_then(rfc3339);
        Ok(DeliveryView {
            revision,
            available: self.client.is_some(),
            account,
            signed_in_until,
            install_folder: self.service.install_folder(platform())?,
            jobs: self.jobs()?,
            can_stay_signed_in: self
                .remembered
                .as_ref()
                .is_some_and(|remembered| remembered.can_remember()),
            signed_out_notice: self
                .remembered
                .as_ref()
                .is_some_and(|remembered| remembered.notice()),
            can_sign_out_everywhere: self
                .remembered
                .as_ref()
                .is_some_and(|remembered| remembered.can_sign_out_everywhere()),
            pending_sign_in: self
                .remembered
                .as_ref()
                .and_then(|remembered| remembered.pending()),
            progress: running
                .then(|| {
                    self.progress
                        .latest
                        .lock()
                        .ok()
                        .and_then(|latest| latest.clone())
                })
                .flatten(),
        })
    }

    /// Every job, a review finished in the Library included.
    fn jobs(&self) -> Result<Vec<DeliveryJob>, DeliveryError> {
        let jobs = self.service.jobs()?;
        Ok(match (&self.records, &self.prepared) {
            (Some(records), Some(prepared)) => {
                as_the_library_sees(jobs, records.as_ref(), prepared.as_ref())
            }
            _ => jobs,
        })
    }

    fn changed(&self) {
        self.revision.fetch_add(1, Ordering::SeqCst);
        match self.view() {
            Ok(view) => {
                if let Err(error) = self.app.emit(DELIVERY_CHANGED_EVENT, view) {
                    log::warn!("could not emit delivery changes: {error}");
                }
            }
            Err(error) => log::warn!("could not read deliveries: {error}"),
        }
        if let Some(queues) = &self.queues {
            queues.delivery_changed();
        }
    }

    fn sign_in_service(&self) -> Result<&Arc<RememberedSignInService>, DeliveryError> {
        self.client
            .as_ref()
            .and(self.remembered.as_ref())
            .ok_or_else(unavailable)
    }

    /// Signs in with what the member typed. With `stay_signed_in` the archive
    /// exchanges the password for a session token, which the system's
    /// password store keeps for two weeks; without, any kept sign-in is
    /// forgotten.
    pub fn sign_in(
        self: &Arc<Self>,
        username: &str,
        password: Zeroizing<String>,
        stay_signed_in: bool,
    ) -> Result<DeliveryView, DeliveryError> {
        let remembered = self.sign_in_service()?;
        let kept = remembered.sign_in(username, password, stay_signed_in, unix_now())?;
        log::info!(target: "dla::delivery", "event=signed_in");
        match kept {
            KeptSignIn::Kept => {
                log::info!(target: "dla::delivery", "event=sign_in_remembered kept=true");
            }
            KeptSignIn::NotAsked => {}
            KeptSignIn::NoTokens => {
                log::info!(target: "dla::delivery", "event=sign_in_not_remembered reason=no_sessions");
            }
            KeptSignIn::NotOpened(problem) => {
                log::warn!(target: "dla::delivery", "event=sign_in_not_remembered problem={problem:?}");
            }
            KeptSignIn::NotSaved(error) | KeptSignIn::NotForgotten(error) => {
                log::warn!(target: "dla::delivery", "event=sign_in_not_remembered error={error}");
            }
        }
        self.nudge.nudge();
        self.kick();
        self.changed();
        self.view()
    }

    /// Signs out here at once. The session is ended on the archive in the
    /// background, again later while there is no connection.
    pub fn sign_out(&self) -> Result<DeliveryView, DeliveryError> {
        self.pause_running();
        match &self.remembered {
            Some(remembered) => {
                if let Err(error) = remembered.sign_out(unix_now()) {
                    log::warn!(target: "dla::delivery", "event=remembered_sign_in_not_forgotten error={error}");
                }
                self.nudge.nudge();
            }
            None => {
                if let Some(client) = &self.client {
                    client.release();
                }
            }
        }
        self.changed();
        self.view()
    }

    /// Ends every session of the account on the archive, then signs out
    /// here. Without an answer from the archive nothing changes.
    pub fn sign_out_everywhere(&self) -> Result<DeliveryView, DeliveryError> {
        self.sign_in_service()?.sign_out_everywhere()?;
        log::info!(target: "dla::delivery", "event=signed_out_everywhere");
        self.pause_running();
        self.changed();
        self.view()
    }

    fn pause_running(&self) {
        if let Some((_, control)) = self.running.lock().ok().and_then(|running| running.clone()) {
            control.pause.store(true, Ordering::Release);
        }
    }

    pub fn dismiss_signed_out(&self) -> Result<DeliveryView, DeliveryError> {
        if let Some(remembered) = &self.remembered {
            remembered.dismiss_notice();
        }
        self.changed();
        self.view()
    }

    /// The archive ended the session a request used. Answers whether the
    /// launcher signed out for it; a sign-in or sign-out the member made in
    /// between wins.
    fn session_ended(&self) -> bool {
        let Some(remembered) = &self.remembered else {
            return false;
        };
        match remembered.ended_by_archive() {
            Ok(false) => return false,
            Ok(true) => {}
            Err(error) => {
                log::warn!(target: "dla::delivery", "event=remembered_sign_in_not_forgotten error={error}");
            }
        }
        log::info!(target: "dla::delivery", "event=remembered_sign_in_ended end=Archive signed_out=true");
        self.pause_running();
        self.changed();
        true
    }

    /// Signs in with the remembered sign-in at start, in the background, ends
    /// on the archive the sessions the member left, and ends the remembered
    /// sign-in once its two weeks are over. `on_session` runs after the
    /// launcher is signed in or out this way, as after the member does.
    pub fn stay_signed_in(self: &Arc<Self>, on_session: impl Fn() + Send + Sync + 'static) {
        let (Some(remembered), Some(client)) = (self.remembered.clone(), self.client.as_ref())
        else {
            return;
        };
        let on_session = Arc::new(on_session);
        {
            let controller = Arc::downgrade(self);
            let on_session = Arc::clone(&on_session);
            client.on_session_ended(Arc::new(move |_account: &str| {
                if let Some(controller) = controller.upgrade()
                    && controller.session_ended()
                {
                    on_session();
                }
            }));
        }
        let controller = Arc::clone(self);
        let started = thread::Builder::new()
            .name("dla-remembered-sign-in".into())
            .spawn(move || {
                loop {
                    if !remembered.store_ready() && remembered.probe() {
                        controller.changed();
                    }
                    let pending = remembered.pending();
                    let announced = match remembered.step(unix_now()) {
                        RememberedStep::Idle => false,
                        RememberedStep::Waiting => {
                            log::info!(target: "dla::delivery", "event=remembered_sign_in_waiting");
                            false
                        }
                        RememberedStep::SignedIn => {
                            log::info!(target: "dla::delivery", "event=signed_in remembered=true");
                            controller.kick();
                            controller.changed();
                            on_session();
                            true
                        }
                        RememberedStep::Ended { end, sign_out } => {
                            log::info!(
                                target: "dla::delivery",
                                "event=remembered_sign_in_ended end={end:?} signed_out={sign_out}"
                            );
                            if sign_out {
                                controller.pause_running();
                                on_session();
                            }
                            controller.changed();
                            true
                        }
                    };
                    if !announced && remembered.pending() != pending {
                        controller.changed();
                    }
                    let left = remembered.end_due(unix_now());
                    if left > 0 {
                        log::info!(target: "dla::delivery", "event=sign_out_waiting sessions={left}");
                    }
                    let wait = remembered.next_step_at().map_or(REMEMBERED_LOOK, |at| {
                        Duration::from_secs(at.saturating_sub(unix_now()))
                    });
                    controller
                        .nudge
                        .wait(wait.clamp(Duration::from_secs(1), REMEMBERED_LOOK));
                }
            });
        if let Err(error) = started {
            log::warn!(target: "dla::delivery", "event=remembered_sign_in_unstarted error={error}");
        }
    }

    pub fn set_install_folder(&self, folder: &Path) -> Result<DeliveryView, DeliveryError> {
        let metadata = fs::symlink_metadata(folder).map_err(|error| {
            DeliveryError::problem(DeliveryProblem::InstallFolder, error.to_string())
        })?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(DeliveryError::problem(
                DeliveryProblem::InstallFolder,
                "the install folder must be a regular folder",
            ));
        }
        let canonical = ordinary_path(folder.canonicalize().map_err(|error| {
            DeliveryError::problem(DeliveryProblem::InstallFolder, error.to_string())
        })?);
        self.service.set_install_folder(
            platform(),
            &canonical.to_string_lossy(),
            &dla_sqlite::current_timestamp(),
        )?;
        self.changed();
        self.view()
    }

    pub fn install_folder_free_space(&self) -> Result<Option<u64>, DeliveryError> {
        self.service.install_folder_free_space(platform())
    }

    pub fn install(self: &Arc<Self>, work_code: &str) -> Result<DeliveryView, DeliveryError> {
        if self.client.is_none() {
            return Err(unavailable());
        }
        let folder = self.service.install_folder(platform())?.ok_or_else(|| {
            DeliveryError::problem(
                DeliveryProblem::InstallFolder,
                "choose an install folder first",
            )
        })?;
        let job = self.service.queue(
            work_code,
            &folder,
            DeliveryJobId(Uuid::new_v4().to_string()),
            &dla_sqlite::current_timestamp(),
        )?;
        log::info!(target: "dla::delivery", "event=queued job_id={} work_code={}", job.id.0, job.work_code);
        self.kick();
        self.changed();
        self.view()
    }

    /// Queues the newer release of an installed work, to bring the work to
    /// it. `staged_in` is the folder the work's own folder lies in, and
    /// `installed_day` the day its installed release came out.
    pub fn update(
        self: &Arc<Self>,
        work_code: &str,
        staged_in: &str,
        installed_day: &str,
        update: GameUpdateRequest,
    ) -> Result<DeliveryView, DeliveryError> {
        if self.client.is_none() {
            return Err(unavailable());
        }
        let job = self.service.queue_update(
            work_code,
            staged_in,
            installed_day,
            update,
            DeliveryJobId(Uuid::new_v4().to_string()),
            &dla_sqlite::current_timestamp(),
        )?;
        log::info!(target: "dla::delivery", "event=update_queued job_id={} work_code={}", job.id.0, job.work_code);
        self.kick();
        self.changed();
        self.view()
    }

    fn running_control(&self, id: &DeliveryJobId) -> Option<Arc<JobControl>> {
        self.running
            .lock()
            .ok()
            .and_then(|running| running.clone())
            .filter(|(running, _)| running == id)
            .map(|(_, control)| control)
    }

    pub fn pause(&self, id: &DeliveryJobId) -> Result<DeliveryView, DeliveryError> {
        match self.running_control(id) {
            Some(control) => control.pause.store(true, Ordering::Release),
            None => {
                self.service.pause(id, &dla_sqlite::current_timestamp())?;
            }
        }
        self.changed();
        self.view()
    }

    pub fn resume(self: &Arc<Self>, id: &DeliveryJobId) -> Result<DeliveryView, DeliveryError> {
        self.service.resume(id, &dla_sqlite::current_timestamp())?;
        self.kick();
        self.changed();
        self.view()
    }

    pub fn cancel(&self, id: &DeliveryJobId) -> Result<DeliveryView, DeliveryError> {
        let cancelled = match self.running_control(id) {
            Some(control) => {
                control.cancel.store(true, Ordering::Release);
                Ok(())
            }
            None => self
                .service
                .cancel(id, &dla_sqlite::current_timestamp())
                .map(drop),
        };
        // A job whose files could not be deleted stays, stopped with the reason.
        self.changed();
        cancelled?;
        self.view()
    }

    pub fn remove(&self, id: &DeliveryJobId) -> Result<DeliveryView, DeliveryError> {
        self.service.remove(id)?;
        self.changed();
        self.view()
    }

    /// Starts the worker unless it runs already. It works through the queue
    /// one job at a time while the session is signed in.
    fn kick(self: &Arc<Self>) {
        if !self.signed_in() || self.worker.swap(true, Ordering::AcqRel) {
            return;
        }
        let controller = Arc::clone(self);
        thread::spawn(move || {
            controller.work();
            controller.worker.store(false, Ordering::Release);
            // A job queued while the worker was finishing.
            if controller.signed_in() && matches!(controller.service.next_queued(), Ok(Some(_))) {
                controller.kick();
            }
        });
    }

    fn work(&self) {
        if !matches!(self.service.next_queued(), Ok(Some(_))) {
            return;
        }
        let _turn = self.line.deliveries();
        while self.signed_in() {
            let job = match self.service.next_queued() {
                Ok(Some(job)) => job,
                Ok(None) => return,
                Err(error) => {
                    log::warn!(target: "dla::delivery", "event=queue_unreadable error={error}");
                    return;
                }
            };
            let control = Arc::new(JobControl::default());
            if let Ok(mut running) = self.running.lock() {
                *running = Some((job.id.clone(), Arc::clone(&control)));
            }
            self.changed();
            let result = self.service.run(
                &job.id,
                control.as_ref(),
                &JobEvents(self),
                &dla_sqlite::current_timestamp,
            );
            if let Ok(mut running) = self.running.lock() {
                *running = None;
            }
            self.changed();
            match result {
                Ok(job) => {
                    log::info!(
                        target: "dla::delivery",
                        "event=job_stopped job_id={} status={:?} problem={:?}",
                        job.id.0,
                        job.status,
                        job.problem
                    );
                    if matches!(
                        job.problem,
                        Some(DeliveryProblem::Credentials | DeliveryProblem::SignInRequired)
                    ) {
                        match (&self.remembered, &self.client) {
                            (Some(remembered), _) => remembered.sign_in_refused(),
                            (None, Some(client)) => drop(client.release()),
                            (None, None) => {}
                        }
                        self.changed();
                    }
                    if stops_the_queue(job.problem) {
                        return;
                    }
                }
                Err(error) => {
                    log::warn!(target: "dla::delivery", "event=job_unrunnable error={error}");
                    return;
                }
            }
        }
    }
}

/// SHA-256 values Install verified while downloading, so identifying the
/// archives afterwards does not read gigabytes again. An entry counts only
/// while the file keeps the size and modification time it had then.
#[derive(Default)]
pub struct KnownDigests(Mutex<HashMap<PathBuf, KnownDigest>>);

/// Size, modification time and SHA-256 of one verified file.
type KnownDigest = (u64, Option<SystemTime>, String);

impl KnownDigests {
    fn remember(&self, path: &Path, sha256: &str) {
        if let (Ok(metadata), Ok(path), Ok(mut known)) =
            (fs::metadata(path), path.canonicalize(), self.0.lock())
        {
            known.insert(
                path,
                (metadata.len(), metadata.modified().ok(), sha256.to_owned()),
            );
        }
    }

    fn lookup(&self, path: &Path) -> Option<String> {
        let canonical = path.canonicalize().ok()?;
        let metadata = fs::metadata(&canonical).ok()?;
        let known = self.0.lock().ok()?;
        let (size, modified, sha256) = known.get(&canonical)?;
        (*size == metadata.len() && *modified == metadata.modified().ok()).then(|| sha256.clone())
    }

    fn forget(&self, paths: &[PathBuf]) {
        if let Ok(mut known) = self.0.lock() {
            for path in paths {
                if let Ok(path) = path.canonicalize() {
                    known.remove(&path);
                }
            }
        }
    }
}

/// The scanner's archive hasher, answering from `KnownDigests` first.
pub struct KnownDigestHasher {
    inner: Arc<dyn ArchiveHasher>,
    access: Arc<ScanAccessRegistry>,
    known: Arc<KnownDigests>,
}

impl KnownDigestHasher {
    pub fn new(
        inner: Arc<dyn ArchiveHasher>,
        access: Arc<ScanAccessRegistry>,
        known: Arc<KnownDigests>,
    ) -> Self {
        Self {
            inner,
            access,
            known,
        }
    }
}

impl ArchiveHasher for KnownDigestHasher {
    fn hash(
        &self,
        request: &ArchiveHashRequest,
        cancellation: &dyn ScanCancellation,
        read: &(dyn Fn(u64) + Sync),
    ) -> Result<ArchiveHash, ArchiveHashError> {
        if request.algorithm == ArchiveHashAlgorithm::Sha256
            && let Ok(root) = self.access.resolve(&request.access_handle)
            && let Some(digest) = self.known.lookup(&root.join(&request.relative_path))
        {
            return Ok(ArchiveHash {
                algorithm: ArchiveHashAlgorithm::Sha256,
                digest,
            });
        }
        self.inner.hash(request, cancellation, read)
    }
}

/// Lets a scan notice a pause or cancellation of its job.
struct ControlCancellation<'a>(&'a dyn DeliveryControl);

impl ScanCancellation for ControlCancellation<'_> {
    fn is_cancelled(&self) -> bool {
        self.0.check().is_err()
    }
}

fn install_problem(detail: impl std::fmt::Display) -> DeliveryError {
    DeliveryError::problem(DeliveryProblem::Install, detail.to_string())
}

/// Reads a job's verified archives in its staging folder as the work, and
/// makes or refreshes its installation; with it, whether the Library held
/// no such entry before. Only a result read from one of the job's own
/// archives counts: the scan lists its results in no meaningful order, so
/// any other archive of the work lying in the folder could otherwise be
/// installed in its place.
fn identify_download(
    scanner: &ScanController,
    installations: &InstallationFromScanService,
    records: &dyn InstallationStore,
    work_code: &str,
    staging_folder: &str,
    archives: &[DeliveryArchive],
    control: &dyn DeliveryControl,
) -> Result<(dla_domain::installation::Installation, bool), DeliveryError> {
    let session =
        match scanner.scan_folder_now(Path::new(staging_folder), &ControlCancellation(control)) {
            Ok(session) => session,
            Err(error) => {
                control.check()?;
                return Err(install_problem(error));
            }
        };
    let results = scanner
        .browse_results(ScanResultRequest {
            session_id: session.session.id.0.clone(),
            outcome: Some(ScanMatchOutcome::Matched),
            limit: 200,
            offset: 0,
        })
        .map_err(install_problem)?;
    let selected = results
        .items
        .into_iter()
        .find(|item| {
            let own = item
                .relative_path
                .as_deref()
                .is_some_and(|path| archives.iter().any(|archive| archive.file_name == path));
            own && item
                .result
                .selected_work_code
                .as_deref()
                .is_some_and(|code| code.eq_ignore_ascii_case(work_code))
        })
        .ok_or_else(|| {
            install_problem(format!(
                "the downloaded archives were not recognised as {work_code}"
            ))
        })?;
    let known = records.list().map_err(install_problem)?;
    let read = installations
        .create_or_refresh(CreateInstallationFromScanRequest {
            session_id: session.session.id.clone(),
            selected_result_id: selected.result.id.clone(),
        })
        .map_err(install_problem)?;
    let added = !known.iter().any(|installation| installation.id == read.id);
    Ok((read, added))
}

/// The local half of Install: the same scan, installation and package
/// preparation a subscriber could run by hand, without the choices.
pub struct ShellInstaller {
    scanner: Arc<ScanController>,
    installations: Arc<InstallationFromScanService>,
    records: Arc<dyn InstallationStore>,
    prepared: Arc<dyn PackagePreparationStore>,
    preparation: Arc<dyn PrepareNow>,
    review: Arc<InstallationReviewService>,
    known: Arc<KnownDigests>,
    updates: Option<Arc<GameUpdates>>,
    addons: Option<Arc<dyn AddonWorks>>,
}

impl ShellInstaller {
    pub fn new(
        scanner: Arc<ScanController>,
        installations: Arc<InstallationFromScanService>,
        records: Arc<dyn InstallationStore>,
        prepared: Arc<dyn PackagePreparationStore>,
        preparation: Arc<dyn PrepareNow>,
        review: Arc<InstallationReviewService>,
        known: Arc<KnownDigests>,
    ) -> Self {
        Self {
            scanner,
            installations,
            records,
            prepared,
            preparation,
            review,
            known,
            updates: None,
            addons: None,
        }
    }

    pub fn with_updates(mut self, updates: Arc<GameUpdates>) -> Self {
        self.updates = Some(updates);
        self
    }

    pub fn with_addons(mut self, addons: Arc<dyn AddonWorks>) -> Self {
        self.addons = Some(addons);
        self
    }

    /// Reads the archives as the work and has the job keep the entry before
    /// anything is unpacked.
    fn identify(
        &self,
        work_code: &str,
        staging_folder: &str,
        archives: &[DeliveryArchive],
        reading: &dyn JobReading,
        control: &dyn DeliveryControl,
    ) -> Result<dla_domain::installation::Installation, DeliveryError> {
        let (read, added) = identify_download(
            &self.scanner,
            &self.installations,
            self.records.as_ref(),
            work_code,
            staging_folder,
            archives,
            control,
        )?;
        reading.read(&read.id, added)?;
        Ok(read)
    }

    /// Brings an installed work to the newer release in the staging folder.
    /// The release is unpacked into a folder of its own beside the one in
    /// use; until the installation plays from it, every way out leaves the
    /// old version as it was.
    #[allow(clippy::too_many_arguments)]
    fn update(
        &self,
        work_code: &str,
        staging_folder: &str,
        archives: &[DeliveryArchive],
        update: &GameUpdateRequest,
        reading: &dyn JobReading,
        control: &dyn DeliveryControl,
        progress: InstallProgress<'_>,
    ) -> Result<LocalInstallOutcome, DeliveryError> {
        let updates = self
            .updates
            .as_ref()
            .ok_or_else(|| install_problem("updates are not available here"))?;
        let id = &update.installation_id;
        let cancelled = || control.check().is_err();
        let observe = |update: &dla_domain::package::PackagePreparationProgress| {
            let phase = match update.stage {
                PackagePreparationStage::Extracting | PackagePreparationStage::UnpackingSetup => {
                    DeliveryPhase::Unpacking
                }
                _ => DeliveryPhase::Installing,
            };
            progress(
                phase,
                update.counters.processed_bytes,
                update.counters.total_bytes,
            );
        };
        let outcome = updates
            .update(
                self.preparation.as_ref(),
                id,
                NewRelease {
                    folder: staging_folder,
                    retention: ArchiveRetentionPolicy::DeleteAfterVerifiedInstall,
                    keep_old: update.keep_old,
                },
                || match self.identify(work_code, staging_folder, archives, reading, control) {
                    Ok(read) => Ok(read),
                    Err(error @ (DeliveryError::Cancelled | DeliveryError::Paused)) => {
                        Err(NotRead::Stopped(error))
                    }
                    Err(error) => Err(NotRead::Failed(error.to_string())),
                },
                &cancelled,
                &observe,
            )
            .map_err(install_problem)?;
        match outcome {
            Updated::Installed => Ok(LocalInstallOutcome::Installed(id.clone())),
            Updated::NeedsReview(detail) => {
                Ok(LocalInstallOutcome::NeedsReview(id.clone(), detail))
            }
            Updated::Stopped(error) => Err(error),
            Updated::Cancelled => {
                control.check()?;
                Err(DeliveryError::Cancelled)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn identify_and_prepare(
        &self,
        work_code: &str,
        staging_folder: &str,
        archives: &[DeliveryArchive],
        install_folder: &str,
        reading: &dyn JobReading,
        control: &dyn DeliveryControl,
        progress: InstallProgress<'_>,
    ) -> Result<LocalInstallOutcome, DeliveryError> {
        // Unpacked before the job could say so, or by the player from the
        // Library meanwhile: only the end is left to do.
        let unpacked = match reading.made() {
            Some(made) => self
                .prepared
                .read_prepared_package(&made)
                .map_err(install_problem)?
                .map(|_| made),
            None => None,
        };
        let installation = match unpacked {
            Some(made) => made,
            None => {
                self.identify(work_code, staging_folder, archives, reading, control)?
                    .id
            }
        };
        let cancelled = || control.check().is_err();
        let observe = |update: &dla_domain::package::PackagePreparationProgress| {
            let phase = match update.stage {
                PackagePreparationStage::Extracting | PackagePreparationStage::UnpackingSetup => {
                    DeliveryPhase::Unpacking
                }
                _ => DeliveryPhase::Installing,
            };
            progress(
                phase,
                update.counters.processed_bytes,
                update.counters.total_bytes,
            );
        };
        let prepared = match self.preparation.execute_now(
            installation.clone(),
            install_folder.to_owned(),
            PackageDestinationConflictPolicy::Refuse,
            ArchiveRetentionPolicy::DeleteAfterVerifiedInstall,
            None,
            &cancelled,
            &observe,
        ) {
            Ok(prepared) => Some(prepared),
            Err(PackagePreparationError::AlreadyPrepared(_)) => None,
            Err(PackagePreparationError::Cancelled) => {
                control.check()?;
                return Err(DeliveryError::Cancelled);
            }
            Err(error) => {
                return Ok(LocalInstallOutcome::NeedsReview(
                    installation,
                    error.to_string(),
                ));
            }
        };
        // A review the player saved on an entry unpacked before stays.
        if prepared.is_none()
            && let Some(entry) = self.records.read(&installation).map_err(install_problem)?
            && entry.overrides.reviewed_at.is_some()
        {
            return Ok(match entry.status {
                InstallationStatus::Ready => LocalInstallOutcome::Installed(installation),
                _ => LocalInstallOutcome::NeedsReview(
                    installation,
                    "the installed files need a check before Play".to_owned(),
                ),
            });
        }
        // The owner chose no Review step for Install: the program the
        // package inspection found is accepted, so the work shows Play.
        // Without a detected program the Library still asks for one, but
        // not for an add-on, which starts nothing by itself (ADR 0106).
        if prepared
            .as_ref()
            .is_some_and(|prepared| prepared.preferred_action.is_none())
            && !self
                .addons
                .as_ref()
                .is_some_and(|addons| addons.needs_a_base(work_code))
        {
            return Ok(LocalInstallOutcome::NeedsReview(
                installation,
                "the launcher could not tell which program starts this work".to_owned(),
            ));
        }
        let reviewed = self
            .review
            .save(
                InstallationReviewRequest {
                    installation_id: installation.clone(),
                    catalog_identity: None,
                    custom_title: None,
                    preferred_action: None,
                    content_items: Vec::new(),
                },
                dla_sqlite::current_timestamp(),
            )
            .map_err(install_problem)?;
        if reviewed.status == InstallationStatus::Ready {
            Ok(LocalInstallOutcome::Installed(installation))
        } else {
            Ok(LocalInstallOutcome::NeedsReview(
                installation,
                "the installed files need a check before Play".to_owned(),
            ))
        }
    }
}

impl LocalInstaller for ShellInstaller {
    fn install(
        &self,
        work_code: &str,
        staging_folder: &str,
        install_folder: &str,
        archives: &[DeliveryArchive],
        update: Option<&GameUpdateRequest>,
        reading: &dyn JobReading,
        control: &dyn DeliveryControl,
        progress: InstallProgress<'_>,
    ) -> Result<LocalInstallOutcome, DeliveryError> {
        let paths: Vec<PathBuf> = archives
            .iter()
            .map(|archive| Path::new(staging_folder).join(&archive.file_name))
            .collect();
        for (path, archive) in paths.iter().zip(archives) {
            self.known.remember(path, &archive.sha256);
        }
        let outcome = match update {
            Some(update) => self.update(
                work_code,
                staging_folder,
                archives,
                update,
                reading,
                control,
                progress,
            ),
            None => self.identify_and_prepare(
                work_code,
                staging_folder,
                archives,
                install_folder,
                reading,
                control,
                progress,
            ),
        };
        self.known.forget(&paths);
        outcome
    }

    fn clear_cut_short(
        &self,
        install_folder: &str,
        reading: Option<&InstallationId>,
        update: Option<&GameUpdateRequest>,
    ) -> Result<(), DeliveryError> {
        let (installation, parent) = match (update, reading) {
            // An update unpacks beside the installed work, under its entry.
            (Some(update), _) => {
                let installed = self
                    .prepared
                    .read_prepared_package(&update.installation_id)
                    .map_err(install_problem)?;
                let Some(parent) = installed.as_ref().and_then(|installed| {
                    Path::new(&installed.destination_root)
                        .parent()
                        .map(|parent| parent.to_string_lossy().into_owned())
                }) else {
                    return Ok(());
                };
                (update.installation_id.clone(), parent)
            }
            (None, Some(reading)) => (reading.clone(), install_folder.to_owned()),
            (None, None) => return Ok(()),
        };
        self.preparation
            .remove_cut_short_unpacks(&installation, &parent)
            .map(drop)
            .map_err(|error| {
                DeliveryError::problem(DeliveryProblem::InstallFolder, error.to_string())
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_falls_back_to_path_when_not_beside_the_launcher() {
        let folder = tempfile::tempdir().unwrap();
        let launcher = folder.path().join("dla-launcher");
        assert_eq!(
            sidecar_program(Some(&launcher), "dla-cloudflared"),
            PathBuf::from(format!("dla-cloudflared{}", std::env::consts::EXE_SUFFIX))
        );

        let beside = folder
            .path()
            .join(format!("dla-cloudflared{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&beside, b"").unwrap();
        assert_eq!(sidecar_program(Some(&launcher), "dla-cloudflared"), beside);
        assert_eq!(
            sidecar_program(None, "dla-cloudflared"),
            PathBuf::from(format!("dla-cloudflared{}", std::env::consts::EXE_SUFFIX))
        );
    }

    #[test]
    fn sidecar_in_the_tools_folder_comes_before_one_beside_the_launcher() {
        let folder = tempfile::tempdir().unwrap();
        let launcher = folder.path().join("dla-launcher");
        let file = format!("dla-cloudflared{}", std::env::consts::EXE_SUFFIX);
        std::fs::create_dir(folder.path().join("tools")).unwrap();
        std::fs::write(folder.path().join(&file), b"").unwrap();
        let in_tools = folder.path().join("tools").join(&file);
        std::fs::write(&in_tools, b"").unwrap();

        assert_eq!(
            sidecar_program(Some(&launcher), "dla-cloudflared"),
            in_tools
        );
    }

    #[test]
    fn the_end_of_a_remembered_sign_in_reaches_the_page_as_a_time_only() {
        assert_eq!(
            rfc3339(1_800_000_000).as_deref(),
            Some("2027-01-15T08:00:00Z")
        );
        assert_eq!(rfc3339(u64::MAX), None);
    }

    #[test]
    fn install_folders_drop_only_the_windows_drive_prefix() {
        assert_eq!(
            ordinary_path(PathBuf::from(r"\\?\C:\Users\develop\DLA Works")),
            PathBuf::from(r"C:\Users\develop\DLA Works")
        );
        assert_eq!(
            ordinary_path(PathBuf::from(r"\\?\UNC\nas\games")),
            PathBuf::from(r"\\?\UNC\nas\games")
        );
        assert_eq!(
            ordinary_path(PathBuf::from("/home/develop/DLA Works")),
            PathBuf::from("/home/develop/DLA Works")
        );
    }

    #[test]
    fn verified_digests_count_only_for_the_unchanged_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("RJ01234567.zip");
        fs::write(&path, b"verified archive").unwrap();
        let known = KnownDigests::default();
        assert_eq!(known.lookup(&path), None);
        known.remember(&path, &"a".repeat(64));
        assert_eq!(
            known.lookup(&path).as_deref(),
            Some("a".repeat(64).as_str())
        );
        // Another spelling of the same file finds it too.
        assert!(
            known
                .lookup(&folder.path().join("./RJ01234567.zip"))
                .is_some()
        );

        fs::write(&path, b"changed after it was verified").unwrap();
        assert_eq!(known.lookup(&path), None, "a changed file is hashed again");
        known.remember(&path, &"b".repeat(64));
        known.forget(std::slice::from_ref(&path));
        assert_eq!(known.lookup(&path), None);
    }

    /// The scan, the scan store and the installation records Install uses,
    /// on a real folder and database, with a catalog that knows one work.
    mod reading_a_download {
        use std::{
            collections::VecDeque,
            io::{Cursor, Write},
            sync::atomic::AtomicUsize,
        };

        use dla_application::{
            catalog::{
                CatalogContext, CatalogContextQuery, CatalogError, CatalogPage, CatalogQuery,
                CatalogReader,
            },
            delivery::{
                DeliveryLocator, DeliveryStore, DeliveryTransfer, LibraryStagedFiles,
                ReleaseLookup, staging_folder,
            },
            identity::{CatalogArchiveIdentity, CatalogIdentityError, CatalogIdentityReader},
            maintenance::LibraryMaintenanceService,
            package_preparation::{
                ExecutePackagePreparationRequest, PackagePreparationCancellationToken,
                PackagePreparationProgressSink, PackagePreparationService,
            },
            scan_changes::ScanChangeService,
            scan_execution::ScanExecutionService,
            scanner::{
                ScanClock, ScanIdentifiers, ScanProgressSink, ScanRootPreferenceService,
                ScannerError,
            },
        };
        use dla_archive::{
            DesktopLibraryMaintenance, DesktopPackageInstaller, DesktopPackageManifestReader,
        };
        use dla_delivery::{Endpoint, FileTransfer};
        use dla_domain::{
            CatalogRomContents, CatalogWork, CatalogWorkDetail,
            delivery::DeliveryStatus,
            package::{PackagePreparationProgress, PreparedPackageInstallation},
            scanner::{ScanProgress, ScanResultId, ScanSessionId},
        };
        use dla_scanner::{DesktopFilesystem, DesktopScanRootLocations, SystemScanIdentifiers};
        use dla_sqlite::SqliteLibraryStore;
        use zip::write::SimpleFileOptions;

        use super::*;

        const WORK: &str = "RJ01000001";
        const OLD: &str = "RJ01000001.zip";
        const NEW: &str = "RJ01000001_v2.zip";

        struct Catalog;

        impl CatalogIdentityReader for Catalog {
            fn read_works_by_codes(
                &self,
                codes: &[String],
            ) -> Result<Vec<CatalogWork>, CatalogIdentityError> {
                Ok(codes
                    .iter()
                    .filter(|code| code.eq_ignore_ascii_case(WORK))
                    .map(|_| CatalogWork {
                        code: WORK.to_owned(),
                        source_code: WORK.to_owned(),
                        title: "Work".to_owned(),
                        title_english: String::new(),
                        added_date: "2026-01-01".to_owned(),
                        release_date: "2026-01-01".to_owned(),
                        updated_date: "2026-01-01".to_owned(),
                        age_rating: String::new(),
                        release_type: String::new(),
                        main_image_urls: Vec::new(),
                        thumbnail_urls: Vec::new(),
                        circles: Vec::new(),
                        categories: Vec::new(),
                        tags: Vec::new(),
                        synthetic: false,
                        latest_update: None,
                    })
                    .collect())
            }
            fn resolve_archive_hash(
                &self,
                _: &ArchiveHash,
            ) -> Result<Vec<CatalogWork>, CatalogIdentityError> {
                Ok(Vec::new())
            }
            fn find_archive_candidates_by_size(
                &self,
                _: &str,
                _: usize,
            ) -> Result<Vec<CatalogArchiveIdentity>, CatalogIdentityError> {
                Ok(Vec::new())
            }
        }

        impl CatalogReader for Catalog {
            fn browse(&self, _: &CatalogQuery) -> Result<CatalogPage, CatalogError> {
                unreachable!()
            }
            fn context(&self, _: &CatalogContextQuery) -> Result<CatalogContext, CatalogError> {
                unreachable!()
            }
            fn read(&self, _: &str) -> Result<Option<CatalogWorkDetail>, CatalogError> {
                Ok(None)
            }
            fn read_rom_contents(
                &self,
                _: &str,
                _: usize,
            ) -> Result<Option<CatalogRomContents>, CatalogError> {
                Ok(None)
            }
        }

        struct Quiet;

        impl ScanProgressSink for Quiet {
            fn publish(&self, _: &ScanProgress) -> Result<(), ScannerError> {
                Ok(())
            }
        }

        /// One moment for every record, so the scan's own order decides.
        struct Still;

        impl ScanClock for Still {
            fn now(&self) -> String {
                "2026-12-17T10:00:00Z".to_owned()
            }
        }

        /// Hands out the session names a test picks, then new ones.
        #[derive(Default)]
        struct Sessions(Mutex<VecDeque<String>>);

        impl ScanIdentifiers for Sessions {
            fn stable_id(&self, namespace: &str, value: &str) -> String {
                SystemScanIdentifiers.stable_id(namespace, value)
            }
            fn new_session_id(&self) -> ScanSessionId {
                ScanSessionId(
                    self.0
                        .lock()
                        .unwrap()
                        .pop_front()
                        .unwrap_or_else(|| Uuid::new_v4().to_string()),
                )
            }
        }

        struct Pipeline {
            scanner: Arc<ScanController>,
            installations: Arc<InstallationFromScanService>,
            library: Arc<SqliteLibraryStore>,
            sessions: Arc<Sessions>,
        }

        fn pipeline(database: &Path) -> Pipeline {
            let library = Arc::new(SqliteLibraryStore::open(database).unwrap());
            let access = Arc::new(ScanAccessRegistry::new());
            let filesystem = Arc::new(DesktopFilesystem::new(Arc::clone(&access)));
            let sessions = Arc::new(Sessions::default());
            let service = Arc::new(ScanExecutionService::new(
                filesystem.clone(),
                filesystem.clone(),
                Arc::new(Catalog),
                library.clone(),
                Arc::new(Quiet),
                Arc::new(Still),
                sessions.clone(),
            ));
            let scanner = ScanController::new(
                service,
                Arc::new(ScanChangeService::new(filesystem, library.clone())),
                access,
                Arc::new(ScanRootPreferenceService::new(
                    library.clone(),
                    Arc::new(DesktopScanRootLocations::new()),
                )),
            );
            let installations = InstallationFromScanService::with_package_inspection(
                library.clone(),
                library.clone(),
                Arc::new(DesktopPackageManifestReader::new()),
                Arc::new(Catalog),
            );
            Pipeline {
                scanner: Arc::new(scanner),
                installations: Arc::new(installations),
                library,
                sessions,
            }
        }

        fn zip(path: &Path, file: &str) {
            let mut bytes = Vec::new();
            {
                let mut zip = zip::ZipWriter::new(Cursor::new(&mut bytes));
                zip.start_file(file, SimpleFileOptions::default()).unwrap();
                zip.write_all(file.as_bytes()).unwrap();
                zip.finish().unwrap();
            }
            std::fs::write(path, bytes).unwrap();
        }

        struct Go;

        impl DeliveryControl for Go {
            fn check(&self) -> Result<(), DeliveryError> {
                Ok(())
            }
        }

        fn job_archive(name: &str) -> DeliveryArchive {
            DeliveryArchive {
                file_name: name.to_owned(),
                size: 0,
                sha256: String::new(),
                remote_path: None,
                complete: true,
            }
        }

        fn package_volumes(installation: &dla_domain::installation::Installation) -> Vec<String> {
            installation
                .detection
                .package_inspection
                .as_ref()
                .and_then(|inspection| inspection.source_set.as_ref())
                .map(|set| {
                    set.volumes
                        .iter()
                        .map(|volume| volume.relative_path.as_str().to_owned())
                        .collect()
                })
                .unwrap_or_default()
        }

        /// The archive the rule Install used until 2026-12-17 picks: the
        /// first result read as the work, in the scan's order.
        fn first_read_as_the_work(
            pipeline: &Pipeline,
            folder: &Path,
        ) -> (String, ScanSessionId, ScanResultId) {
            let session = pipeline
                .scanner
                .scan_folder_now(folder, &ControlCancellation(&Go))
                .unwrap();
            let item = pipeline
                .scanner
                .browse_results(ScanResultRequest {
                    session_id: session.session.id.0.clone(),
                    outcome: Some(ScanMatchOutcome::Matched),
                    limit: 200,
                    offset: 0,
                })
                .unwrap()
                .items
                .into_iter()
                .find(|item| item.result.selected_work_code.as_deref() == Some(WORK))
                .expect("a result read as the work");
            (
                item.relative_path.unwrap(),
                session.session.id,
                item.result.id,
            )
        }

        #[test]
        fn only_the_jobs_own_archive_is_read_as_the_work_when_another_lies_beside_it() {
            let root = tempfile::tempdir().unwrap();
            let folder = root.path().join("games").join(".dla-downloads").join(WORK);
            std::fs::create_dir_all(&folder).unwrap();
            // The release the Library keeps as a source, and the newer one
            // a download or an update brought beside it.
            zip(&folder.join(OLD), "old.txt");
            zip(&folder.join(NEW), "new.txt");
            let pipeline = pipeline(&root.path().join("library.sqlite"));

            // Each archive is a result of its own, read as the same work.
            pipeline
                .sessions
                .0
                .lock()
                .unwrap()
                .push_back("session-probe".to_owned());
            let probe = pipeline
                .scanner
                .browse_results(ScanResultRequest {
                    session_id: pipeline
                        .scanner
                        .scan_folder_now(&folder, &ControlCancellation(&Go))
                        .unwrap()
                        .session
                        .id
                        .0,
                    outcome: Some(ScanMatchOutcome::Matched),
                    limit: 200,
                    offset: 0,
                })
                .unwrap();
            let entry = |name: &str| {
                probe
                    .items
                    .iter()
                    .find(|item| item.relative_path.as_deref() == Some(name))
                    .and_then(|item| item.result.candidate_entry_id.clone())
                    .unwrap_or_else(|| panic!("{name} read as the work"))
            };
            let (old, new) = (entry(OLD), entry(NEW));

            // Which comes first follows the session's random name, not the
            // job: pick names that put the old archive first.
            let result = |session: &str, entry: &dla_domain::scanner::ScanEntryId| {
                SystemScanIdentifiers.stable_id("result", &format!("{session}\0{}", entry.0))
            };
            let old_first = (0..)
                .map(|number| format!("session-{number}"))
                .filter(|session| result(session, &old) < result(session, &new))
                .take(2)
                .collect::<Vec<_>>();
            pipeline.sessions.0.lock().unwrap().extend(old_first);

            // The rule used before reads the old archive as the download.
            let (picked, session, selected) = first_read_as_the_work(&pipeline, &folder);
            assert_eq!(picked, OLD);
            let read = pipeline
                .installations
                .create_or_refresh(CreateInstallationFromScanRequest {
                    session_id: session,
                    selected_result_id: selected,
                })
                .unwrap();
            assert_eq!(package_volumes(&read), [OLD]);

            // Now only the job's own archive counts, whatever the order.
            let (read, added) = identify_download(
                &pipeline.scanner,
                &pipeline.installations,
                pipeline.library.as_ref(),
                WORK,
                &folder.to_string_lossy(),
                &[job_archive(NEW)],
                &Go,
            )
            .unwrap();
            assert_eq!(package_volumes(&read), [NEW]);
            // With two archives in the folder, each is an entry of its own:
            // the job's is new.
            assert!(added);
            assert_eq!(
                read.detection
                    .content_items
                    .iter()
                    .map(|item| item.relative_path.as_str())
                    .collect::<Vec<_>>(),
                [NEW]
            );

            // A folder without the job's archive gives nothing to install.
            pipeline
                .sessions
                .0
                .lock()
                .unwrap()
                .push_back("session-none".to_owned());
            assert!(matches!(
                identify_download(
                    &pipeline.scanner,
                    &pipeline.installations,
                    pipeline.library.as_ref(),
                    WORK,
                    &folder.to_string_lossy(),
                    &[job_archive("RJ01000001_v3.zip")],
                    &Go,
                ),
                Err(DeliveryError::Problem {
                    problem: DeliveryProblem::Install,
                    ..
                })
            ));
        }

        const GAME: &[u8] = b"MZ synthetic game";
        const STORY: &[u8] = b"a story";
        const QUEUED: &str = "2026-12-17T09:00:00Z";

        /// The work as one zip: a program and a file beside it.
        fn game() -> Vec<u8> {
            let mut bytes = Vec::new();
            {
                let mut zip = zip::ZipWriter::new(Cursor::new(&mut bytes));
                for (name, data) in [("Game.exe", GAME), ("data/story.txt", STORY)] {
                    zip.start_file(name, SimpleFileOptions::default()).unwrap();
                    zip.write_all(data).unwrap();
                }
                zip.finish().unwrap();
            }
            bytes
        }

        /// The DLA archive, counted at each fetch; the real transfer keeps
        /// the folders.
        struct Fetching {
            data: Vec<u8>,
            fetched: AtomicUsize,
            folders: FileTransfer,
        }

        impl DeliveryTransfer for Fetching {
            fn fetch(
                &self,
                archive: &DeliveryArchive,
                folder: &str,
                control: &dyn DeliveryControl,
                progress: &mut dyn FnMut(DeliveryPhase, u64),
            ) -> Result<(), DeliveryError> {
                control.check()?;
                self.fetched.fetch_add(1, Ordering::SeqCst);
                fs::create_dir_all(folder).unwrap();
                fs::write(Path::new(folder).join(&archive.file_name), &self.data).unwrap();
                progress(DeliveryPhase::Receiving, self.data.len() as u64);
                Ok(())
            }
            fn clear(
                &self,
                folder: &str,
                keep: &[DeliveryArchive],
                in_use: &[String],
            ) -> Result<bool, DeliveryError> {
                self.folders.clear(folder, keep, in_use)
            }
            fn move_into(
                &self,
                from: &str,
                to: &str,
                archives: &[DeliveryArchive],
                in_use: &[String],
            ) -> Result<(), DeliveryError> {
                self.folders.move_into(from, to, archives, in_use)
            }
            fn staged_folders(&self, install_folder: &str) -> Vec<String> {
                self.folders.staged_folders(install_folder)
            }
        }

        struct Located;

        impl DeliveryLocator for Located {
            fn locate(
                &self,
                lookup: &ReleaseLookup<'_>,
                _: &dyn DeliveryControl,
            ) -> Result<Vec<String>, DeliveryError> {
                Ok(lookup
                    .archives
                    .iter()
                    .map(|archive| format!("/dlsite/2026-01/{}", archive.file_name))
                    .collect())
            }
        }

        struct Unwatched;

        impl DeliveryProgressSink for Unwatched {
            fn publish(&self, _: &DeliveryProgress) {}
            fn job_saved(&self, _: &DeliveryJob) {}
        }

        impl PackagePreparationProgressSink for Unwatched {
            fn publish(
                &self,
                _: &PackagePreparationProgress,
            ) -> Result<(), PackagePreparationError> {
                Ok(())
            }
        }

        /// The player closes the launcher the first time a file is unpacked.
        #[derive(Default)]
        struct Player {
            closing: AtomicBool,
            closed: AtomicBool,
        }

        impl DeliveryControl for Player {
            fn check(&self) -> Result<(), DeliveryError> {
                match self.closing.load(Ordering::SeqCst) {
                    true => Err(DeliveryError::Paused),
                    false => Ok(()),
                }
            }
        }

        /// The launcher's preparation without its window: a stop asked of
        /// the job reaches the unpack as the controller's watcher passes it.
        struct Unpack {
            service: PackagePreparationService,
            player: Arc<Player>,
        }

        struct Watched<'a> {
            token: &'a PackagePreparationCancellationToken,
            player: &'a Player,
            parent: &'a str,
            operation_id: &'a str,
            cancelled: &'a (dyn Fn() -> bool + Sync),
            observer: &'a (dyn Fn(&PackagePreparationProgress) + Sync),
        }

        /// What closing the launcher leaves when it ends the unpack before
        /// the unpack can remove its stage folder: the folder as it was.
        fn leave_as_closed(parent: &str, operation_id: &str) {
            let live = names_in(Path::new(parent))
                .into_iter()
                .find(|name| name.starts_with(&format!(".dla-stage-{operation_id}-")))
                .expect("the unpack's stage folder");
            copy_tree(
                &Path::new(parent).join(live),
                &Path::new(parent).join(format!(".dla-stage-{operation_id}-{}", Uuid::new_v4())),
            );
        }

        fn copy_tree(from: &Path, to: &Path) {
            fs::create_dir(to).unwrap();
            for entry in fs::read_dir(from).unwrap() {
                let entry = entry.unwrap();
                let target = to.join(entry.file_name());
                if entry.file_type().unwrap().is_dir() {
                    copy_tree(&entry.path(), &target);
                } else {
                    fs::copy(entry.path(), target).unwrap();
                }
            }
        }

        impl PackagePreparationProgressSink for Watched<'_> {
            fn publish(
                &self,
                progress: &PackagePreparationProgress,
            ) -> Result<(), PackagePreparationError> {
                (self.observer)(progress);
                if progress.stage == PackagePreparationStage::Extracting
                    && !self.player.closed.swap(true, Ordering::SeqCst)
                {
                    leave_as_closed(self.parent, self.operation_id);
                    self.player.closing.store(true, Ordering::SeqCst);
                }
                if (self.cancelled)() {
                    self.token.cancel();
                }
                Ok(())
            }
        }

        impl PrepareNow for Unpack {
            fn execute_now(
                &self,
                installation_id: InstallationId,
                destination_parent: String,
                destination_conflict_policy: PackageDestinationConflictPolicy,
                archive_retention: ArchiveRetentionPolicy,
                update_from: Option<String>,
                cancelled: &(dyn Fn() -> bool + Sync),
                observer: &(dyn Fn(&PackagePreparationProgress) + Sync),
            ) -> Result<PreparedPackageInstallation, PackagePreparationError> {
                let token = PackagePreparationCancellationToken::default();
                let operation_id = Uuid::new_v4().to_string();
                self.service.execute(
                    ExecutePackagePreparationRequest {
                        operation_id: operation_id.clone(),
                        installation_id,
                        destination_parent: destination_parent.clone(),
                        destination_conflict_policy,
                        archive_retention,
                        prepared_at: dla_sqlite::current_timestamp(),
                        update_from,
                    },
                    &token,
                    &Watched {
                        token: &token,
                        player: &self.player,
                        parent: &destination_parent,
                        operation_id: &operation_id,
                        cancelled,
                        observer,
                    },
                )
            }

            fn remove_cut_short_unpacks(
                &self,
                installation_id: &InstallationId,
                destination_parent: &str,
            ) -> Result<usize, PackagePreparationError> {
                self.service
                    .remove_cut_short_unpacks(installation_id, destination_parent)
            }
        }

        /// A stage folder as an unpack of `installation` makes it.
        fn stage(parent: &Path, installation: &str) -> PathBuf {
            let operation = Uuid::new_v4().to_string();
            let stage = parent.join(format!(".dla-stage-{operation}-{}", Uuid::new_v4()));
            fs::create_dir(&stage).unwrap();
            fs::write(
                stage.join(".dla-stage.json"),
                serde_json::json!({ "operationId": operation, "installationId": installation })
                    .to_string(),
            )
            .unwrap();
            fs::write(stage.join("Game.exe"), GAME).unwrap();
            stage
        }

        fn queued(
            id: &str,
            install: &str,
            size: u64,
            update: Option<InstallationId>,
        ) -> DeliveryJob {
            DeliveryJob {
                id: DeliveryJobId(id.to_owned()),
                work_code: WORK.to_owned(),
                release_date: "2026-01-01".to_owned(),
                version: String::new(),
                update_date: String::new(),
                archives: vec![DeliveryArchive {
                    file_name: OLD.to_owned(),
                    size,
                    sha256: "ab".repeat(32),
                    remote_path: None,
                    complete: false,
                }],
                install_folder: install.to_owned(),
                status: DeliveryStatus::Queued,
                received_bytes: 0,
                problem: None,
                detail: None,
                installation_id: None,
                update: update.map(|installation_id| GameUpdateRequest {
                    installation_id,
                    keep_old: false,
                }),
                own_folder: false,
                reading: None,
                created_at: QUEUED.to_owned(),
                updated_at: QUEUED.to_owned(),
            }
        }

        struct Download {
            _root: tempfile::TempDir,
            install: String,
            library: Arc<SqliteLibraryStore>,
            unpack: Arc<Unpack>,
            review: Arc<InstallationReviewService>,
            transfer: Arc<Fetching>,
            service: DeliveryService,
            player: Arc<Player>,
            job: DeliveryJobId,
            /// What other unpacks and the launcher's other work left in the
            /// install folder, which no download of this work touches.
            foreign: Vec<PathBuf>,
        }

        impl Download {
            /// A download of the work, queued.
            fn new() -> Self {
                Self::of(game(), None)
            }

            /// A download of `data` as the work, queued.
            fn of(data: Vec<u8>, addons: Option<Arc<dyn AddonWorks>>) -> Self {
                let root = tempfile::tempdir().unwrap();
                let install = root.path().join("games");
                fs::create_dir_all(&install).unwrap();
                let install = install
                    .canonicalize()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                let pipeline = pipeline(&root.path().join("library.sqlite"));
                let library = pipeline.library.clone();
                let player = Arc::new(Player::default());
                let unpack = Arc::new(Unpack {
                    service: PackagePreparationService::new(
                        library.clone(),
                        library.clone(),
                        library.clone(),
                        Arc::new(DesktopPackageManifestReader::new()),
                        Arc::new(DesktopPackageInstaller::new()),
                    ),
                    player: player.clone(),
                });
                let review = Arc::new(InstallationReviewService::new(
                    Arc::new(Catalog),
                    library.clone(),
                ));
                let removal = Arc::new(LibraryMaintenanceService::new(
                    library.clone(),
                    library.clone(),
                    library.clone(),
                    library.clone(),
                    Arc::new(DesktopLibraryMaintenance::new()),
                    Arc::new(DesktopPackageManifestReader::new()),
                    Arc::new(DesktopPackageInstaller::new()),
                ));
                let transfer = Arc::new(Fetching {
                    data,
                    fetched: AtomicUsize::new(0),
                    folders: FileTransfer::new(Arc::new(
                        DeliveryClient::new(Endpoint::self_test("http://127.0.0.1:9/v1").unwrap())
                            .unwrap(),
                    )),
                });
                let service = DeliveryService::new(
                    Arc::new(Catalog),
                    library.clone(),
                    library.clone(),
                    Arc::new(Located),
                    transfer.clone(),
                    Arc::new({
                        let installer = ShellInstaller::new(
                            pipeline.scanner.clone(),
                            pipeline.installations.clone(),
                            library.clone(),
                            library.clone(),
                            unpack.clone(),
                            review.clone(),
                            Arc::new(KnownDigests::default()),
                        );
                        match addons {
                            Some(addons) => installer.with_addons(addons),
                            None => installer,
                        }
                    }),
                    Arc::new(
                        LibraryStagedFiles::new(library.clone(), library.clone())
                            .with_removal(removal),
                    ),
                );
                let job = queued("job", &install, transfer.data.len() as u64, None);
                DeliveryStore::save_delivery_job(library.as_ref(), &job).unwrap();
                let unmarked = Path::new(&install).join(format!(
                    ".dla-stage-{}-{}",
                    Uuid::new_v4(),
                    Uuid::new_v4()
                ));
                fs::create_dir(&unmarked).unwrap();
                fs::write(unmarked.join("Game.exe"), GAME).unwrap();
                let backup = Path::new(&install).join(format!(
                    ".dla-backup-{}-{}",
                    Uuid::new_v4(),
                    Uuid::new_v4()
                ));
                fs::create_dir(&backup).unwrap();
                fs::write(backup.join("Game.exe"), GAME).unwrap();
                let foreign = vec![
                    stage(Path::new(&install), "installation-another-work"),
                    unmarked,
                    backup,
                ];
                Self {
                    _root: root,
                    install,
                    library,
                    unpack,
                    review,
                    transfer,
                    service,
                    player,
                    job: job.id,
                    foreign,
                }
            }

            /// The stage folders in the install folder that are not foreign.
            fn left_behind(&self) -> Vec<String> {
                names_in(Path::new(&self.install))
                    .into_iter()
                    .filter(|name| {
                        name.starts_with(".dla-stage-")
                            && !self.foreign.iter().any(|foreign| {
                                foreign.file_name().unwrap().to_string_lossy() == *name
                            })
                    })
                    .collect()
            }

            fn foreign_kept(&self) {
                for foreign in &self.foreign {
                    assert_eq!(
                        fs::read(foreign.join("Game.exe")).unwrap(),
                        GAME,
                        "{foreign:?}"
                    );
                }
            }

            /// The folders that are not the launcher's own.
            fn visible(&self) -> Vec<String> {
                names_in(Path::new(&self.install))
                    .into_iter()
                    .filter(|name| !name.starts_with('.'))
                    .collect()
            }

            fn run(&self) -> DeliveryJob {
                self.service
                    .run(
                        &self.job,
                        self.player.as_ref(),
                        &Unwatched,
                        &dla_sqlite::current_timestamp,
                    )
                    .unwrap()
            }

            /// Closed the first time a file is unpacked: the entry the job
            /// read, kept by the job.
            fn closed_while_unpacking(&self) -> InstallationId {
                let paused = self.run();
                assert_eq!(paused.status, DeliveryStatus::Paused, "{:?}", paused.detail);
                assert!(self.player.closed.load(Ordering::SeqCst));
                self.player.closing.store(false, Ordering::SeqCst);
                let read = paused.reading.expect("the job keeps its entry");
                assert_eq!(self.entries(), std::slice::from_ref(&read));
                assert!(self.unpacked(&read).is_none());
                assert!(self.visible().is_empty());
                assert_eq!(self.left_behind().len(), 1);
                assert_eq!(names_in(Path::new(&self.staging())), [OLD]);
                read
            }

            fn staging(&self) -> String {
                staging_folder(&self.install, WORK)
            }

            fn entries(&self) -> Vec<InstallationId> {
                InstallationStore::list(self.library.as_ref())
                    .unwrap()
                    .into_iter()
                    .map(|installation| installation.id)
                    .collect()
            }

            fn unpacked(&self, id: &InstallationId) -> Option<PreparedPackageInstallation> {
                self.library.read_prepared_package(id).unwrap()
            }

            fn fetched(&self) -> usize {
                self.transfer.fetched.load(Ordering::SeqCst)
            }
        }

        fn names_in(folder: &Path) -> Vec<String> {
            let mut names = fs::read_dir(folder)
                .map(|entries| {
                    entries
                        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_else(|_| Vec::new());
            names.sort();
            names
        }

        struct Addon;

        impl AddonWorks for Addon {
            fn needs_a_base(&self, work_code: &str) -> bool {
                work_code == WORK
            }
        }

        /// Files to copy into a base work, with no program among them.
        fn pack() -> Vec<u8> {
            let mut bytes = Vec::new();
            {
                let mut zip = zip::ZipWriter::new(Cursor::new(&mut bytes));
                for (name, data) in [("Pack/data/extra.dat", STORY), ("Pack/data/more.dat", GAME)] {
                    zip.start_file(name, SimpleFileOptions::default()).unwrap();
                    zip.write_all(data).unwrap();
                }
                zip.finish().unwrap();
            }
            bytes
        }

        #[test]
        fn an_add_on_without_a_program_is_installed_and_any_other_work_waits_for_a_check() {
            for (addons, status) in [
                (
                    Some(Arc::new(Addon) as Arc<dyn AddonWorks>),
                    DeliveryStatus::Installed,
                ),
                (None, DeliveryStatus::NeedsReview),
            ] {
                let download = Download::of(pack(), addons);
                download.player.closed.store(true, Ordering::SeqCst);
                let done = download.run();
                assert_eq!(done.status, status, "{:?}", done.detail);
                let read = done.installation_id.expect("the entry it read");
                let prepared = download.unpacked(&read).expect("unpacked");
                assert!(prepared.preferred_action.is_none());
                assert_eq!(
                    fs::read(Path::new(&prepared.destination_root).join("Pack/data/extra.dat"))
                        .unwrap(),
                    STORY
                );
            }
        }

        #[test]
        fn a_download_closed_while_unpacking_ends_with_the_entry_it_read() {
            let download = Download::new();
            let read = download.closed_while_unpacking();

            download
                .service
                .resume(&download.job, &dla_sqlite::current_timestamp())
                .unwrap();
            let done = download.run();
            assert_eq!(done.status, DeliveryStatus::Installed, "{:?}", done.detail);
            assert_eq!(done.installation_id.as_ref(), Some(&read));
            assert_eq!(download.fetched(), 1);
            assert_eq!(download.entries(), std::slice::from_ref(&read));
            let prepared = download.unpacked(&read).expect("unpacked");
            assert!(prepared.sources_deleted);
            let installed = Path::new(&prepared.destination_root);
            assert_eq!(fs::read(installed.join("Game.exe")).unwrap(), GAME);
            assert_eq!(fs::read(installed.join("data/story.txt")).unwrap(), STORY);
            assert!(!Path::new(&download.staging()).exists());
            assert_eq!(
                download.visible(),
                [installed.file_name().unwrap().to_string_lossy()]
            );
            assert!(download.left_behind().is_empty());
            download.foreign_kept();
        }

        #[test]
        fn cancelling_a_download_closed_while_unpacking_takes_its_entry_and_archive_away() {
            let download = Download::new();
            download.closed_while_unpacking();
            download
                .service
                .cancel(&download.job, &dla_sqlite::current_timestamp())
                .unwrap();
            assert!(download.service.jobs().unwrap().is_empty());
            assert!(download.entries().is_empty());
            assert!(!Path::new(&download.staging()).exists());
            assert!(download.left_behind().is_empty());
            download.foreign_kept();
        }

        #[test]
        fn cancelling_an_update_clears_its_cut_short_unpack_and_keeps_the_version_in_use() {
            let download = Download::new();
            download.player.closed.store(true, Ordering::SeqCst);
            let done = download.run();
            assert_eq!(done.status, DeliveryStatus::Installed, "{:?}", done.detail);
            let installed = done.installation_id.unwrap();
            let in_use = download.unpacked(&installed).unwrap().destination_root;
            // What an update of the work left beside it when the launcher
            // closed while it unpacked.
            let parent = Path::new(&in_use).parent().unwrap();
            stage(parent, &installed.0);
            assert_eq!(download.left_behind().len(), 1);

            let update = queued("update", &download.install, 1, Some(installed.clone()));
            DeliveryStore::save_delivery_job(download.library.as_ref(), &update).unwrap();
            download
                .service
                .cancel(&update.id, &dla_sqlite::current_timestamp())
                .unwrap();
            assert!(
                download
                    .service
                    .jobs()
                    .unwrap()
                    .iter()
                    .all(|job| job.id != update.id)
            );
            assert!(download.left_behind().is_empty());
            assert_eq!(fs::read(Path::new(&in_use).join("Game.exe")).unwrap(), GAME);
            assert_eq!(
                fs::read(Path::new(&in_use).join("data/story.txt")).unwrap(),
                STORY
            );
            assert_eq!(download.entries(), [installed]);
            download.foreign_kept();
        }

        #[test]
        fn what_the_player_did_with_the_entry_while_the_download_waited_stays() {
            let review = |download: &Download, read: &InstallationId| {
                download
                    .review
                    .save(
                        InstallationReviewRequest {
                            installation_id: read.clone(),
                            catalog_identity: None,
                            custom_title: Some("Mine".to_owned()),
                            preferred_action: None,
                            content_items: Vec::new(),
                        },
                        dla_sqlite::current_timestamp(),
                    )
                    .unwrap();
            };
            let title = |download: &Download, read: &InstallationId| {
                InstallationStore::read(download.library.as_ref(), read)
                    .unwrap()
                    .unwrap()
                    .overrides
                    .custom_title
            };

            // Named in the Library, then cancelled: the entry and its
            // archive stay.
            let download = Download::new();
            let read = download.closed_while_unpacking();
            review(&download, &read);
            download
                .service
                .cancel(&download.job, &dla_sqlite::current_timestamp())
                .unwrap();
            assert!(download.service.jobs().unwrap().is_empty());
            assert_eq!(download.entries(), std::slice::from_ref(&read));
            assert_eq!(names_in(Path::new(&download.staging())), [OLD]);
            assert!(download.left_behind().is_empty());

            // Installed from the Library with its archive kept and named,
            // then started again: the job only ends.
            let download = Download::new();
            let read = download.closed_while_unpacking();
            download
                .unpack
                .service
                .execute(
                    ExecutePackagePreparationRequest {
                        operation_id: "library-install".to_owned(),
                        installation_id: read.clone(),
                        destination_parent: download.install.clone(),
                        destination_conflict_policy: PackageDestinationConflictPolicy::Refuse,
                        archive_retention: ArchiveRetentionPolicy::Keep,
                        prepared_at: dla_sqlite::current_timestamp(),
                        update_from: None,
                    },
                    &PackagePreparationCancellationToken::default(),
                    &Unwatched,
                )
                .unwrap();
            assert!(download.left_behind().is_empty());
            review(&download, &read);
            download
                .service
                .resume(&download.job, &dla_sqlite::current_timestamp())
                .unwrap();
            let done = download.run();
            assert_ne!(done.status, DeliveryStatus::Failed, "{:?}", done.detail);
            assert_eq!(done.installation_id.as_ref(), Some(&read));
            assert_eq!(download.fetched(), 1);
            assert_eq!(download.entries(), std::slice::from_ref(&read));
            assert_eq!(title(&download, &read).as_deref(), Some("Mine"));
            assert!(!download.unpacked(&read).unwrap().sources_deleted);
            assert_eq!(names_in(Path::new(&download.staging())), [OLD]);
            download.foreign_kept();
        }
    }
}
