use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use dla_application::{
    cancellation::CancellationToken,
    delivery::InstallFolderStore,
    installation_review::InstallationReviewService,
    maintenance::LibraryMaintenanceService,
    package_preparation::{
        PackageDestinationConflictPolicy, PackageDestinationState, PackagePreparationError,
    },
    scan_findings::{
        AddScanFindingsRequest, AddedScanFinding, FoundUpdate, InstallTurn, ScanFindingError,
        ScanFindingRefusal, ScanFindingService,
    },
};
use dla_domain::{
    installation::{InstallationId, InstallationStatus, ManualCatalogIdentity},
    package::ArchiveRetentionPolicy,
    scanner::{ScanRootId, ScanSessionId},
};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::{
    game_update::{GameUpdates, NewRelease, NotRead, Updated},
    install_queues::InstallQueues,
    library_add::refusal_text,
    package_preparation::PackagePreparationController,
};

pub const SCAN_INSTALLS_CHANGED_EVENT: &str = "scan-installs-changed";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanInstallStatus {
    Queued,
    Installing,
    Installed,
    NeedsReview,
    Failed,
    Cancelled,
}

/// An archive the scanner found, installing so it can join the Library.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanInstall {
    pub installation_id: InstallationId,
    /// The scan root of the finding the install was queued from, which with
    /// `key` names that finding. None, with an empty key, when no finding
    /// queued it.
    pub root_id: Option<ScanRootId>,
    pub key: String,
    pub name: String,
    pub work_code: Option<String>,
    pub status: ScanInstallStatus,
    pub detail: Option<String>,
    pub conflict: Option<ScanInstallConflict>,
    /// Why the install was refused when its turn came, such as an add-on
    /// whose base is not installed (ADR 0106).
    pub refusal: Option<ScanFindingRefusal>,
    /// The identity the add chose, which the install confirms. Kept so an
    /// install queued again for the work confirms it too.
    #[serde(skip)]
    pub identity: Option<ManualCatalogIdentity>,
    /// The add that queued the install made the Library entry, so a refusal
    /// takes the entry away again, as Undo does.
    #[serde(skip)]
    pub made_entry: bool,
}

/// The folder an install would unpack into, already there in the install
/// folder: the install failed, and the user chooses what happens to it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanInstallConflict {
    pub folder_name: String,
    pub keep_both_name: Option<String>,
    /// False for the folder of another work in the Library.
    pub replaceable: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanInstallView {
    /// Counts changes, so the interface keeps the newest view when a reply and
    /// the change events arrive out of order.
    pub revision: u64,
    pub install_folder: Option<String>,
    pub installs: Vec<ScanInstall>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanAddOutcome {
    Added,
    Installing,
    AlreadyInLibrary,
    Refused,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanAddResult {
    pub key: String,
    pub outcome: ScanAddOutcome,
    pub installation_id: Option<InstallationId>,
    pub refusal: Option<ScanFindingRefusal>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanAddResponse {
    pub results: Vec<ScanAddResult>,
    pub installs: ScanInstallView,
}

struct Queued {
    installation_id: InstallationId,
    identity: Option<ManualCatalogIdentity>,
    made_entry: bool,
    retention: ArchiveRetentionPolicy,
    policy: PackageDestinationConflictPolicy,
    /// Set when the archive is a newer release of the installed work
    /// `installation_id` names, which is brought to it.
    update: Option<QueuedUpdate>,
}

struct QueuedUpdate {
    found: FoundUpdate,
    keep_old: bool,
}

#[derive(Default)]
struct State {
    installs: Vec<ScanInstall>,
    queue: VecDeque<Queued>,
    cancels: HashMap<InstallationId, CancellationToken>,
}

impl State {
    /// Queues `install`, which confirms the identity it holds. False while
    /// the work is already queued or installing.
    fn enqueue(
        &mut self,
        install: ScanInstall,
        retention: ArchiveRetentionPolicy,
        policy: PackageDestinationConflictPolicy,
        update: Option<QueuedUpdate>,
    ) -> bool {
        let active = self.installs.iter().any(|existing| {
            existing.installation_id == install.installation_id
                && matches!(
                    existing.status,
                    ScanInstallStatus::Queued | ScanInstallStatus::Installing
                )
        });
        if active {
            return false;
        }
        self.installs
            .retain(|existing| existing.installation_id != install.installation_id);
        self.queue.push_back(Queued {
            installation_id: install.installation_id.clone(),
            identity: install.identity.clone(),
            made_entry: install.made_entry,
            retention,
            policy,
            update,
        });
        self.installs.push(install);
        true
    }

    /// The install of an archive the Library records but has not unpacked.
    /// It keeps the finding and the identity of an earlier install of the
    /// work, such as one whose folder was taken and is answered with Keep
    /// both or Replace, so its row stays tied to that finding and the work
    /// ends as that install would have. An identity saved on the record
    /// since, in Edit details, is the user's later word and wins.
    fn recorded_install(
        &self,
        installation_id: InstallationId,
        name: String,
        work_code: Option<String>,
        saved_identity: Option<ManualCatalogIdentity>,
    ) -> ScanInstall {
        let (root_id, key, identity) = self
            .installs
            .iter()
            .find(|install| install.installation_id == installation_id)
            .map(|install| {
                (
                    install.root_id.clone(),
                    install.key.clone(),
                    install.identity.clone(),
                )
            })
            .unwrap_or_default();
        ScanInstall {
            installation_id,
            root_id,
            key,
            name,
            work_code,
            status: ScanInstallStatus::Queued,
            detail: None,
            conflict: None,
            refusal: None,
            identity: saved_identity.or(identity),
            made_entry: false,
        }
    }
}

/// Installs the archives a scan found, one after another, into the install
/// folder Install from DLA also uses, and confirms each into the Library.
/// The user's archives are kept unless "+ Add" was asked to delete them.
pub struct ScanInstallController {
    findings: Arc<ScanFindingService>,
    preparation: Arc<PackagePreparationController>,
    review: Arc<InstallationReviewService>,
    maintenance: Arc<LibraryMaintenanceService>,
    folders: Arc<dyn InstallFolderStore>,
    updates: Option<Arc<GameUpdates>>,
    queues: Option<Arc<InstallQueues>>,
    app: AppHandle,
    state: Mutex<State>,
    worker: AtomicBool,
    revision: AtomicU64,
}

fn platform() -> &'static str {
    std::env::consts::OS
}

impl ScanInstallController {
    pub fn new(
        findings: Arc<ScanFindingService>,
        preparation: Arc<PackagePreparationController>,
        review: Arc<InstallationReviewService>,
        maintenance: Arc<LibraryMaintenanceService>,
        folders: Arc<dyn InstallFolderStore>,
        app: AppHandle,
    ) -> Self {
        Self {
            findings,
            preparation,
            review,
            maintenance,
            folders,
            updates: None,
            queues: None,
            app,
            state: Mutex::new(State::default()),
            worker: AtomicBool::new(false),
            revision: AtomicU64::new(0),
        }
    }

    /// With these, an archive that is a newer release of an installed work
    /// can update it.
    pub fn with_updates(mut self, updates: Arc<GameUpdates>) -> Self {
        self.updates = Some(updates);
        self
    }

    /// With these, an add-on here waits for a base the downloads install,
    /// and the downloads hear when an install here ends (ADR 0107).
    pub fn with_queues(mut self, queues: Arc<InstallQueues>) -> Self {
        self.queues = Some(queues);
        self
    }

    /// Whether found archives are being installed now.
    pub fn busy(&self) -> bool {
        self.worker.load(Ordering::SeqCst)
    }

    /// Whether an install of the work is queued or running here.
    pub fn installing(&self, work_code: &str) -> bool {
        self.state.lock().is_ok_and(|state| {
            state.installs.iter().any(|install| {
                matches!(
                    install.status,
                    ScanInstallStatus::Queued | ScanInstallStatus::Installing
                ) && install
                    .work_code
                    .as_deref()
                    .is_some_and(|code| code.eq_ignore_ascii_case(work_code.trim()))
            })
        })
    }

    /// Looks at the queue again, as when a download an add-on here waits
    /// for has ended.
    pub fn wake(self: &Arc<Self>) {
        if self.state.lock().is_ok_and(|state| !state.queue.is_empty()) {
            self.kick();
        }
    }

    fn queues_changed(&self) {
        if let Some(queues) = &self.queues {
            queues.scanner_changed();
        }
    }

    pub fn view(&self) -> ScanInstallView {
        let revision = self.revision.load(Ordering::SeqCst);
        let installs = self
            .state
            .lock()
            .map(|state| state.installs.clone())
            .unwrap_or_default();
        let install_folder = self
            .folders
            .read_install_folder(platform())
            .unwrap_or_else(|error| {
                log::warn!("could not read the install folder: {error}");
                None
            });
        ScanInstallView {
            revision,
            install_folder,
            installs,
        }
    }

    pub fn changed(&self) {
        self.revision.fetch_add(1, Ordering::SeqCst);
        if let Err(error) = self.app.emit(SCAN_INSTALLS_CHANGED_EVENT, self.view()) {
            log::warn!("could not emit scan install changes: {error}");
        }
    }

    pub fn add(
        self: &Arc<Self>,
        request: AddScanFindingsRequest,
    ) -> Result<ScanAddResponse, ScanFindingError> {
        let added = self
            .findings
            .add_from_scanner(request, &dla_sqlite::current_timestamp())?;
        let mut queued_any = false;
        let results = added
            .into_iter()
            .map(|outcome| match outcome {
                AddedScanFinding::Added {
                    key,
                    installation_id,
                } => ScanAddResult {
                    key,
                    outcome: ScanAddOutcome::Added,
                    installation_id: Some(installation_id),
                    refusal: None,
                    detail: None,
                },
                AddedScanFinding::AlreadyInLibrary {
                    key,
                    installation_id,
                } => ScanAddResult {
                    key,
                    outcome: ScanAddOutcome::AlreadyInLibrary,
                    installation_id: Some(installation_id),
                    refusal: None,
                    detail: None,
                },
                AddedScanFinding::Refused {
                    key,
                    reason,
                    detail,
                } => ScanAddResult {
                    key,
                    outcome: ScanAddOutcome::Refused,
                    installation_id: None,
                    refusal: Some(reason),
                    detail: (!detail.is_empty()).then_some(detail),
                },
                AddedScanFinding::NeedsInstall {
                    key,
                    root_id,
                    installation_id,
                    identity,
                    name,
                    work_code,
                } => {
                    queued_any |= self.enqueue(
                        ScanInstall {
                            installation_id: installation_id.clone(),
                            root_id: Some(root_id),
                            key: key.clone(),
                            name,
                            work_code,
                            status: ScanInstallStatus::Queued,
                            detail: None,
                            conflict: None,
                            refusal: None,
                            identity,
                            made_entry: true,
                        },
                        ArchiveRetentionPolicy::Keep,
                        PackageDestinationConflictPolicy::Refuse,
                        None,
                    );
                    ScanAddResult {
                        key,
                        outcome: ScanAddOutcome::Installing,
                        installation_id: Some(installation_id),
                        refusal: None,
                        detail: None,
                    }
                }
            })
            .collect();
        if queued_any {
            self.kick();
            self.changed();
        }
        Ok(ScanAddResponse {
            results,
            installs: self.view(),
        })
    }

    /// Queues an archive "+ Add" chose, keeping or deleting its volumes once
    /// it is installed and checked. False when it is already queued.
    pub fn queue(
        self: &Arc<Self>,
        install: ScanInstall,
        retention: ArchiveRetentionPolicy,
    ) -> bool {
        let queued = self.enqueue(
            install,
            retention,
            PackageDestinationConflictPolicy::Refuse,
            None,
        );
        if queued {
            self.kick();
            self.changed();
        }
        queued
    }

    /// Where an install stands, with the reason it failed.
    pub fn status(
        &self,
        installation_id: &InstallationId,
    ) -> Option<(ScanInstallStatus, Option<String>)> {
        let state = self.state.lock().ok()?;
        state
            .installs
            .iter()
            .find(|install| &install.installation_id == installation_id)
            .map(|install| (install.status, install.detail.clone()))
    }

    fn enqueue(
        &self,
        install: ScanInstall,
        retention: ArchiveRetentionPolicy,
        policy: PackageDestinationConflictPolicy,
        update: Option<QueuedUpdate>,
    ) -> bool {
        self.state
            .lock()
            .is_ok_and(|mut state| state.enqueue(install, retention, policy, update))
    }

    /// Queues the update of an installed work from an archive the scan
    /// found, which holds a newer release of it. The archive stays where it
    /// is.
    pub fn update(
        self: &Arc<Self>,
        session_id: &ScanSessionId,
        key: &str,
        keep_old: bool,
    ) -> Result<ScanInstallView, ScanFindingError> {
        if self.updates.is_none() {
            return Err(ScanFindingError::Failed(
                "updates are not available here".to_owned(),
            ));
        }
        let found = self.findings.found_update(session_id, key)?;
        let install = ScanInstall {
            installation_id: found.installed.clone(),
            root_id: Some(found.root_id.clone()),
            key: found.key.clone(),
            name: found.name.clone(),
            work_code: found.work_code.clone(),
            status: ScanInstallStatus::Queued,
            detail: None,
            conflict: None,
            refusal: None,
            identity: None,
            made_entry: false,
        };
        if self.enqueue(
            install,
            ArchiveRetentionPolicy::Keep,
            PackageDestinationConflictPolicy::Refuse,
            Some(QueuedUpdate { found, keep_old }),
        ) {
            self.kick();
            self.changed();
        }
        Ok(self.view())
    }

    /// Installs an archive the Library already records but has not unpacked,
    /// such as one added before adding and installing were one step. `policy`
    /// is the user's answer when its folder is already in the install folder.
    pub fn install_existing(
        self: &Arc<Self>,
        installation_id: InstallationId,
        policy: PackageDestinationConflictPolicy,
    ) -> Result<ScanInstallView, String> {
        let installation = self
            .review
            .read(&installation_id)
            .map_err(|error| error.to_string())?;
        let Some(inspection) = &installation.detection.package_inspection else {
            return Err("this work has no archive to install".to_owned());
        };
        let install = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .recorded_install(
                installation_id,
                inspection.source.relative_path.as_str().to_owned(),
                installation
                    .effective_catalog_work_code()
                    .map(str::to_owned),
                installation.overrides.catalog_identity.clone(),
            );
        if self.enqueue(install, ArchiveRetentionPolicy::Keep, policy, None) {
            self.kick();
            self.changed();
        }
        Ok(self.view())
    }

    /// Stops a queued or running install and forgets the work, as Undo does;
    /// the scanned archives stay where they are.
    pub fn cancel(&self, installation_id: &InstallationId) -> ScanInstallView {
        // A queued update names a work that is in the Library and stays.
        let removed_from_queue = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let queued = state
                .queue
                .iter()
                .position(|item| &item.installation_id == installation_id);
            let removed = queued.and_then(|position| state.queue.remove(position));
            if removed.is_some() {
                set_status(
                    &mut state,
                    installation_id,
                    ScanInstallStatus::Cancelled,
                    None,
                );
            } else if let Some(cancel) = state.cancels.get(installation_id) {
                cancel.cancel();
            }
            removed.map(|item| item.update.is_some())
        };
        if let Some(update) = removed_from_queue {
            if !update {
                self.forget(installation_id);
            }
            self.changed();
            self.queues_changed();
        }
        self.view()
    }

    fn forget(&self, installation_id: &InstallationId) {
        if let Err(error) = self.maintenance.remove_from_library(installation_id) {
            log::warn!(
                target: "dla::scanner",
                "event=scan_install_forget_failed installation_id={} error={error}",
                installation_id.0
            );
        }
    }

    fn kick(self: &Arc<Self>) {
        if self.worker.swap(true, Ordering::SeqCst) {
            return;
        }
        let controller = Arc::clone(self);
        std::thread::spawn(move || {
            loop {
                while let Some(next) = controller.next() {
                    controller.install(next);
                }
                controller.worker.store(false, Ordering::SeqCst);
                let more = controller.ready().is_some();
                if !more || controller.worker.swap(true, Ordering::SeqCst) {
                    break;
                }
            }
        });
    }

    /// The first queued install whose turn has come: an add-on whose base
    /// is being installed in either queue waits (ADR 0107). Asked with the
    /// queue let go, since the answer reads the queue too.
    fn ready(&self) -> Option<InstallationId> {
        let queued = self
            .state
            .lock()
            .ok()?
            .queue
            .iter()
            .map(|item| {
                (
                    item.installation_id.clone(),
                    item.identity.clone(),
                    item.update.is_some(),
                )
            })
            .collect::<Vec<_>>();
        queued
            .into_iter()
            .find(|(id, identity, update)| {
                *update || self.findings.install_turn(id, identity.as_ref()) != InstallTurn::Wait
            })
            .map(|(id, ..)| id)
    }

    fn next(&self) -> Option<(Queued, CancellationToken)> {
        let ready = self.ready()?;
        let mut state = self.state.lock().ok()?;
        let position = state
            .queue
            .iter()
            .position(|item| item.installation_id == ready)?;
        let next = state.queue.remove(position)?;
        let cancel = CancellationToken::default();
        state
            .cancels
            .insert(next.installation_id.clone(), cancel.clone());
        set_status(
            &mut state,
            &next.installation_id,
            ScanInstallStatus::Installing,
            None,
        );
        drop(state);
        self.changed();
        Some((next, cancel))
    }

    fn install(&self, (queued, cancel): (Queued, CancellationToken)) {
        let id = queued.installation_id.clone();
        let updating = queued.update.is_some();
        let made_entry = queued.made_entry;
        // Asked when the install's turn comes, so an add-on queued behind its
        // base finds out how the base's install ended. An update brings an
        // installed work to a newer release and is not asked.
        let turn = if updating {
            InstallTurn::Go
        } else {
            self.findings.install_turn(&id, queued.identity.as_ref())
        };
        if turn == InstallTurn::Wait {
            if let Ok(mut state) = self.state.lock() {
                state.cancels.remove(&id);
                set_status(&mut state, &id, ScanInstallStatus::Queued, None);
                state.queue.push_back(queued);
            }
            self.changed();
            return;
        }
        let admitted = match turn {
            InstallTurn::NeedsBase => Err(ScanFindingRefusal::NeedsBase),
            InstallTurn::Go | InstallTurn::Wait => Ok(()),
        };
        let mut conflict = None;
        let (status, detail, refusal) = install_admitted(admitted, || {
            conflict = (!updating && queued.policy == PackageDestinationConflictPolicy::Refuse)
                .then(|| self.conflict(&id))
                .flatten();
            match &conflict {
                Some(conflict) => (
                    ScanInstallStatus::Failed,
                    Some(format!(
                        "the install folder already has a folder named {}",
                        conflict.folder_name
                    )),
                ),
                None if updating => self.update_installed(queued, &cancel),
                None => self.prepare_and_confirm(queued, &cancel),
            }
        });
        // A cancelled install forgets the work, as Undo does, and so does a
        // refused one whose entry the add made. An update that stopped leaves
        // the installed work as it was.
        if (status == ScanInstallStatus::Cancelled && !updating)
            || (refusal.is_some() && made_entry)
        {
            self.forget(&id);
        }
        log::info!(
            target: "dla::scanner",
            "event=scan_install_finished installation_id={} status={status:?}",
            id.0
        );
        if let Ok(mut state) = self.state.lock() {
            state.cancels.remove(&id);
            set_status(&mut state, &id, status, detail);
            if let Some(install) = state
                .installs
                .iter_mut()
                .find(|install| install.installation_id == id)
            {
                install.conflict = conflict;
                install.refusal = refusal;
            }
        }
        self.changed();
        self.queues_changed();
    }

    /// The folder already standing where this archive would unpack, if any.
    /// A failure to look is left to the install itself to report.
    fn conflict(&self, installation_id: &InstallationId) -> Option<ScanInstallConflict> {
        let folder = self.folders.read_install_folder(platform()).ok()??;
        let preview = self
            .preparation
            .inspect_destination_in(installation_id, folder)
            .ok()?;
        let replaceable = match preview.state {
            PackageDestinationState::Available
            | PackageDestinationState::ManagedSameInstallation => return None,
            PackageDestinationState::OccupiedUnknown
            | PackageDestinationState::ManagedOrphanedInstallation => true,
            PackageDestinationState::ManagedOtherInstallation => false,
        };
        Some(ScanInstallConflict {
            folder_name: preview.destination_name,
            keep_both_name: preview.keep_both_destination_name,
            replaceable,
        })
    }

    /// Brings the installed work to the release in the found archive, as
    /// an update from the Archive does, and keeps the archive.
    fn update_installed(
        &self,
        queued: Queued,
        cancel: &CancellationToken,
    ) -> (ScanInstallStatus, Option<String>) {
        let (Some(updates), Some(update)) = (&self.updates, queued.update) else {
            return (
                ScanInstallStatus::Failed,
                Some("updates are not available here".to_owned()),
            );
        };
        let cancelled = || cancel.is_cancelled();
        let outcome = updates.update(
            self.preparation.as_ref(),
            &queued.installation_id,
            NewRelease {
                folder: &update.found.folder,
                retention: ArchiveRetentionPolicy::Keep,
                keep_old: update.keep_old,
            },
            || {
                self.findings
                    .read_update(&update.found)
                    .map_err(|error| NotRead::<()>::Failed(error.to_string()))
            },
            &cancelled,
            &|_| {},
        );
        match outcome {
            Ok(Updated::Installed) => (ScanInstallStatus::Installed, None),
            Ok(Updated::NeedsReview(detail)) => (ScanInstallStatus::NeedsReview, Some(detail)),
            Ok(Updated::Cancelled | Updated::Stopped(())) => (ScanInstallStatus::Cancelled, None),
            Err(error) => (ScanInstallStatus::Failed, Some(error)),
        }
    }

    fn prepare_and_confirm(
        &self,
        queued: Queued,
        cancel: &CancellationToken,
    ) -> (ScanInstallStatus, Option<String>) {
        let folder = match self.folders.read_install_folder(platform()) {
            Ok(Some(folder)) => folder,
            Ok(None) => {
                return (
                    ScanInstallStatus::Failed,
                    Some("choose an install folder first".to_owned()),
                );
            }
            Err(error) => return (ScanInstallStatus::Failed, Some(error.to_string())),
        };
        unpack_and_confirm(
            cancel,
            |cancelled| {
                self.preparation
                    .execute_now(
                        queued.installation_id.clone(),
                        folder,
                        queued.policy,
                        queued.retention,
                        None,
                        cancelled,
                        &|_| {},
                    )
                    .map(|_| ())
            },
            || {
                let installation = self
                    .review
                    .read(&queued.installation_id)
                    .map_err(|error| error.to_string())?;
                self.findings
                    .confirm(
                        &installation,
                        queued.identity,
                        &dla_sqlite::current_timestamp(),
                    )
                    .map(|saved| saved.status)
                    .map_err(|error| error.to_string())
            },
        )
    }
}

/// Unpacks a queued archive, then confirms its review. Cancel stops the
/// unpack while preparation can still roll it back. Once preparation has
/// returned, its folder is activated and stored, and with "Delete archives
/// after unpacking" the archives are gone: a cancel then is too late, the
/// install completes, and Undo uninstalls it. Cancelling here instead would
/// forget the record and leave the folder behind.
fn unpack_and_confirm(
    cancel: &CancellationToken,
    prepare: impl FnOnce(&(dyn Fn() -> bool + Sync)) -> Result<(), PackagePreparationError>,
    confirm: impl FnOnce() -> Result<InstallationStatus, String>,
) -> (ScanInstallStatus, Option<String>) {
    let cancelled = || cancel.is_cancelled();
    match prepare(&cancelled) {
        Ok(()) | Err(PackagePreparationError::AlreadyPrepared(_)) => {}
        Err(PackagePreparationError::Cancelled) => return (ScanInstallStatus::Cancelled, None),
        Err(error) => return (ScanInstallStatus::Failed, Some(error.to_string())),
    }
    match confirm() {
        Ok(InstallationStatus::Ready) => (ScanInstallStatus::Installed, None),
        Ok(_) => (ScanInstallStatus::NeedsReview, None),
        Err(error) => (ScanInstallStatus::Failed, Some(error)),
    }
}

/// Runs an install only when its work may join the Library now: a refused
/// one is not unpacked and fails with the reason (ADR 0106).
fn install_admitted(
    admitted: Result<(), ScanFindingRefusal>,
    install: impl FnOnce() -> (ScanInstallStatus, Option<String>),
) -> (
    ScanInstallStatus,
    Option<String>,
    Option<ScanFindingRefusal>,
) {
    match admitted {
        Ok(()) => {
            let (status, detail) = install();
            (status, detail, None)
        }
        Err(reason) => (
            ScanInstallStatus::Failed,
            Some(refusal_text(reason, "")),
            Some(reason),
        ),
    }
}

fn set_status(
    state: &mut State,
    installation_id: &InstallationId,
    status: ScanInstallStatus,
    detail: Option<String>,
) {
    if let Some(install) = state
        .installs
        .iter_mut()
        .find(|install| &install.installation_id == installation_id)
    {
        install.status = status;
        install.detail = detail;
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn a_cancel_that_comes_once_the_archive_is_unpacked_still_confirms_the_install() {
        let cancel = CancellationToken::default();
        let confirmed = Cell::new(false);

        let ended = unpack_and_confirm(
            &cancel,
            |_| {
                cancel.cancel();
                Ok(())
            },
            || {
                confirmed.set(true);
                Ok(InstallationStatus::Ready)
            },
        );

        assert_eq!(ended, (ScanInstallStatus::Installed, None));
        assert!(confirmed.get());
    }

    #[test]
    fn a_cancel_while_unpacking_cancels_and_confirms_nothing() {
        let cancel = CancellationToken::default();
        let confirmed = Cell::new(false);

        let ended = unpack_and_confirm(
            &cancel,
            |cancelled| {
                cancel.cancel();
                assert!(cancelled());
                Err(PackagePreparationError::Cancelled)
            },
            || {
                confirmed.set(true);
                Ok(InstallationStatus::Ready)
            },
        );

        assert_eq!(ended, (ScanInstallStatus::Cancelled, None));
        assert!(!confirmed.get());
    }

    #[test]
    fn an_install_refused_when_its_turn_comes_unpacks_nothing() {
        let unpacked = Cell::new(false);
        let unpack = || {
            unpacked.set(true);
            (ScanInstallStatus::Installed, None)
        };

        let refused = install_admitted(Err(ScanFindingRefusal::NeedsBase), unpack);

        assert_eq!(
            refused,
            (
                ScanInstallStatus::Failed,
                Some("add the work this one needs first".to_owned()),
                Some(ScanFindingRefusal::NeedsBase),
            )
        );
        assert!(!unpacked.get());
        assert_eq!(
            install_admitted(Ok(()), unpack),
            (ScanInstallStatus::Installed, None, None)
        );
        assert!(unpacked.get());
    }

    #[test]
    fn installs_run_one_at_a_time_in_the_order_they_were_queued() {
        let mut state = State::default();
        for work in ["base", "dlc"] {
            let install = state.recorded_install(
                InstallationId(format!("installation-{work}")),
                format!("{work}.zip"),
                None,
                None,
            );
            assert!(enqueue(&mut state, install));
        }
        let first = state.queue.pop_front().expect("first");
        assert_eq!(first.installation_id.0, "installation-base");
        assert_eq!(
            state
                .queue
                .front()
                .map(|next| next.installation_id.0.as_str()),
            Some("installation-dlc")
        );
    }

    fn enqueue(state: &mut State, install: ScanInstall) -> bool {
        state.enqueue(
            install,
            ArchiveRetentionPolicy::Keep,
            PackageDestinationConflictPolicy::Refuse,
            None,
        )
    }

    #[test]
    fn an_install_queued_from_a_finding_names_its_scan_root_also_after_keep_both() {
        let mut state = State::default();
        let id = InstallationId("installation-1".to_owned());
        assert!(enqueue(
            &mut state,
            ScanInstall {
                installation_id: id.clone(),
                root_id: Some(ScanRootId("root-1".to_owned())),
                key: "root".to_owned(),
                name: "Sample Work".to_owned(),
                work_code: None,
                status: ScanInstallStatus::Queued,
                detail: None,
                conflict: None,
                refusal: None,
                identity: Some(ManualCatalogIdentity::Unidentified),
                made_entry: true,
            },
        ));
        let listed = serde_json::to_value(&state.installs).expect("install list");
        assert_eq!(listed[0]["rootId"], "root-1");
        assert_eq!(listed[0]["key"], "root");
        assert!(listed[0].get("identity").is_none());

        // The worker takes it, and its folder is taken.
        let first = state.queue.pop_front().expect("queued install");
        assert_eq!(first.identity, Some(ManualCatalogIdentity::Unidentified));
        set_status(
            &mut state,
            &id,
            ScanInstallStatus::Failed,
            Some("the install folder already has a folder named Sample Work".to_owned()),
        );
        // What Keep both queues through install_existing.
        let again = state.recorded_install(id.clone(), "sample-work.zip".to_owned(), None, None);
        assert!(state.enqueue(
            again,
            ArchiveRetentionPolicy::Keep,
            PackageDestinationConflictPolicy::KeepBoth,
            None,
        ));

        let listed = serde_json::to_value(&state.installs).expect("install list");
        assert_eq!(listed.as_array().map(Vec::len), Some(1));
        assert_eq!(listed[0]["rootId"], "root-1");
        assert_eq!(listed[0]["key"], "root");
        assert_eq!(listed[0]["status"], "queued");
        let retried = state.queue.pop_front().expect("queued again");
        assert_eq!(retried.installation_id, id);
        assert_eq!(retried.policy, PackageDestinationConflictPolicy::KeepBoth);
        assert_eq!(retried.identity, Some(ManualCatalogIdentity::Unidentified));

        let picked_since = ManualCatalogIdentity::CatalogWork {
            work_code: "RJ09999999".to_owned(),
        };
        let again = state.recorded_install(
            id,
            "sample-work.zip".to_owned(),
            None,
            Some(picked_since.clone()),
        );
        assert_eq!(again.identity, Some(picked_since));
    }

    #[test]
    fn an_install_no_finding_queued_names_no_scan_root() {
        let mut state = State::default();
        let id = InstallationId("installation-1".to_owned());
        let install = state.recorded_install(id.clone(), "sample-work.zip".to_owned(), None, None);
        assert!(enqueue(&mut state, install));

        let listed = serde_json::to_value(&state.installs).expect("install list");
        assert_eq!(listed[0]["rootId"], serde_json::Value::Null);
        assert_eq!(listed[0]["key"], "");
        assert_eq!(
            state.queue.front().map(|queued| &queued.identity),
            Some(&None)
        );
    }
}
