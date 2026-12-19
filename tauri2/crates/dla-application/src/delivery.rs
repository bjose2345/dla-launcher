use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};

use dla_domain::{
    CatalogRom,
    delivery::{
        DeliveryArchive, DeliveryJob, DeliveryJobId, DeliveryPhase, DeliveryProblem,
        DeliveryProgress, DeliveryStatus, GameUpdateRequest,
    },
    installation::InstallationId,
};
use thiserror::Error;

use crate::{
    catalog::CatalogReader,
    installation::InstallationStore,
    maintenance::LibraryMaintenanceService,
    package_preparation::PackagePreparationStore,
    scan_findings::{AddonBases, InstallTurn},
};

const NEEDS_BASE: &str = "the work this add-on needs is not installed";

/// The folder inside the install folder that holds downloads in progress,
/// one subfolder per work. It is on the install folder's volume so space
/// checks cover the archives and their extraction together.
pub const STAGING_FOLDER: &str = ".dla-downloads";

#[derive(Debug, Error)]
pub enum DeliveryError {
    #[error("the download was paused")]
    Paused,
    #[error("the download was cancelled")]
    Cancelled,
    #[error("{detail}")]
    Problem {
        problem: DeliveryProblem,
        detail: String,
    },
    #[error("delivery persistence failed: {0}")]
    Persistence(String),
}

impl DeliveryError {
    pub fn problem(problem: DeliveryProblem, detail: impl Into<String>) -> Self {
        Self::Problem {
            problem,
            detail: detail.into(),
        }
    }

    pub fn persistence(error: impl std::fmt::Display) -> Self {
        Self::Persistence(error.to_string())
    }
}

/// Lets a running job notice a pause or cancellation between steps.
pub trait DeliveryControl: Send + Sync {
    fn check(&self) -> Result<(), DeliveryError>;
}

pub trait DeliveryProgressSink: Send + Sync {
    fn publish(&self, progress: &DeliveryProgress);
    /// The running job was saved with a new status or a finished archive.
    fn job_saved(&self, job: &DeliveryJob);
}

pub trait DeliveryStore: Send + Sync {
    fn list_delivery_jobs(&self) -> Result<Vec<DeliveryJob>, DeliveryError>;
    fn save_delivery_job(&self, job: &DeliveryJob) -> Result<(), DeliveryError>;
    fn remove_delivery_job(&self, id: &DeliveryJobId) -> Result<(), DeliveryError>;
}

pub struct ReleaseLookup<'a> {
    pub work_code: &'a str,
    /// The work's release date and the release's update date, which suggest
    /// the archive months to search first.
    pub release_date: &'a str,
    pub update_date: &'a str,
    pub archives: &'a [DeliveryArchive],
}

pub trait DeliveryLocator: Send + Sync {
    /// The remote path of each archive, in order, found by its SHA-256.
    fn locate(
        &self,
        lookup: &ReleaseLookup<'_>,
        control: &dyn DeliveryControl,
    ) -> Result<Vec<String>, DeliveryError>;
}

pub trait DeliveryTransfer: Send + Sync {
    /// Downloads one located archive into `folder`, resuming a part saved
    /// there earlier, verifies its size and SHA-256, and renames it to its
    /// file name. Progress reports the bytes of this archive held locally.
    fn fetch(
        &self,
        archive: &DeliveryArchive,
        folder: &str,
        control: &dyn DeliveryControl,
        progress: &mut dyn FnMut(DeliveryPhase, u64),
    ) -> Result<(), DeliveryError>;

    /// Deletes everything in a staging folder but the files of `keep` (the
    /// archives and their parts) and what `in_use` names, then the folder
    /// and the staging folder above it once they are empty. `in_use` holds
    /// paths the Library uses; a folder among them stands for everything in
    /// it. Returns whether something the Library uses is still in the folder.
    fn clear(
        &self,
        folder: &str,
        keep: &[DeliveryArchive],
        in_use: &[String],
    ) -> Result<bool, DeliveryError>;

    /// Moves the files of `archives` and their parts from one staging folder
    /// into another, leaving what `in_use` names where it is. A transfer
    /// that cannot moves nothing, and the job starts over.
    fn move_into(
        &self,
        _from: &str,
        _to: &str,
        _archives: &[DeliveryArchive],
        _in_use: &[String],
    ) -> Result<(), DeliveryError> {
        Ok(())
    }

    /// The folders inside the staging folder of an install folder.
    fn staged_folders(&self, _install_folder: &str) -> Vec<String> {
        Vec::new()
    }

    /// Free bytes on the volume that holds `folder`, or `None` when the
    /// system cannot tell.
    fn free_space(&self, _folder: &str) -> Option<u64> {
        None
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LocalInstallOutcome {
    Installed(InstallationId),
    /// In the Library, but preparation stopped for a decision, such as an
    /// occupied destination folder. The reason is shown with Review.
    NeedsReview(InstallationId, String),
}

/// Reports a phase with its processed and total bytes.
pub type InstallProgress<'a> = &'a (dyn Fn(DeliveryPhase, u64, u64) + Sync);

/// The Library entry a job's own reading of its archives makes, which the
/// job keeps.
pub trait JobReading: Sync {
    /// The entry an earlier run of the job made, if any.
    fn made(&self) -> Option<InstallationId>;
    /// The archives were read as `installation`, which this reading added to
    /// the Library when `added` and found there already otherwise. Called
    /// before anything is unpacked; the job keeps the entry before it goes on.
    fn read(&self, installation: &InstallationId, added: bool) -> Result<(), DeliveryError>;
}

pub trait LocalInstaller: Send + Sync {
    /// Identifies the verified archives, creates the installation, and
    /// prepares it into the install folder, deleting the archives once
    /// committed.
    ///
    /// With `update`, the work is installed already: its newer release goes
    /// into a folder of its own, the saves and the launcher's changes are
    /// carried over, and the installation then plays from the new folder.
    ///
    /// An entry an earlier run made and that is unpacked already, by that
    /// run or by the player, is finished instead of read again.
    #[allow(clippy::too_many_arguments)]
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
    ) -> Result<LocalInstallOutcome, DeliveryError>;

    /// Deletes what an unpack of the job that was cut short left where the
    /// job unpacks: the install folder for the entry its reading made, the
    /// folder beside the installed work for an update. A preparation of the
    /// same entry that runs now keeps its folder.
    fn clear_cut_short(
        &self,
        _install_folder: &str,
        _reading: Option<&InstallationId>,
        _update: Option<&GameUpdateRequest>,
    ) -> Result<(), DeliveryError> {
        Ok(())
    }
}

/// The install folder chosen once on this computer, per platform.
pub trait InstallFolderStore: Send + Sync {
    fn read_install_folder(&self, platform: &str) -> Result<Option<String>, DeliveryError>;
    fn save_install_folder(
        &self,
        platform: &str,
        folder: &str,
        now: &str,
    ) -> Result<(), DeliveryError>;
}

/// The work's usual staging folder, where every job of the work in that
/// install folder downloads unless the Library uses files in it.
pub fn staging_folder(install_folder: &str, work_code: &str) -> String {
    Path::new(install_folder)
        .join(STAGING_FOLDER)
        .join(work_code)
        .to_string_lossy()
        .into_owned()
}

/// The folder a job downloads into.
pub fn job_staging_folder(job: &DeliveryJob) -> String {
    let usual = staging_folder(&job.install_folder, &job.work_code);
    match job.own_folder {
        true => format!("{usual}-{}", job.id.0),
        false => usual,
    }
}

/// Whether a folder inside the staging folder belongs to the work: its
/// usual folder or a job's own.
fn is_work_folder(folder: &str, work_code: &str) -> bool {
    Path::new(folder)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case(work_code)
                || name
                    .get(..work_code.len() + 1)
                    .is_some_and(|start| start.eq_ignore_ascii_case(&format!("{work_code}-")))
        })
}

/// What the Library still uses inside download staging folders.
pub trait StagedFilesInUse: Send + Sync {
    /// Paths inside staging folders that an installation holds as its
    /// content, keeps as the source of its unpacked files, which Repair and
    /// the health check read, or was unpacked into; a folder stands for
    /// everything in it. The archives of `except`, a job's own entry, and
    /// their folder are left out; a folder it was unpacked into is not. An
    /// error means the Library could not be read, and nothing may be deleted.
    fn staged_files_in_use(
        &self,
        except: Option<&InstallationId>,
    ) -> Result<Vec<String>, DeliveryError>;

    /// Takes a job's own entry out of the Library while it is only the
    /// reading of the job's archives: never unpacked, and nothing of the
    /// player's on it. Returns whether it went.
    fn forget_reading(&self, _installation: &InstallationId) -> Result<bool, DeliveryError> {
        Ok(false)
    }

    /// An entry read from `folder`, never unpacked, and first found at or
    /// after `since`.
    fn reading_in(
        &self,
        _folder: &str,
        _since: &str,
    ) -> Result<Option<InstallationId>, DeliveryError> {
        Ok(None)
    }
}

/// `StagedFilesInUse` from the Library's installations and unpacked
/// packages.
pub struct LibraryStagedFiles {
    installations: Arc<dyn InstallationStore>,
    preparations: Arc<dyn PackagePreparationStore>,
    removal: Option<Arc<LibraryMaintenanceService>>,
}

impl LibraryStagedFiles {
    pub fn new(
        installations: Arc<dyn InstallationStore>,
        preparations: Arc<dyn PackagePreparationStore>,
    ) -> Self {
        Self {
            installations,
            preparations,
            removal: None,
        }
    }

    /// Lets a job's own entry go through the Library's removal.
    pub fn with_removal(mut self, maintenance: Arc<LibraryMaintenanceService>) -> Self {
        self.removal = Some(maintenance);
        self
    }
}

impl StagedFilesInUse for LibraryStagedFiles {
    fn staged_files_in_use(
        &self,
        except: Option<&InstallationId>,
    ) -> Result<Vec<String>, DeliveryError> {
        let installations = self
            .installations
            .list()
            .map_err(DeliveryError::persistence)?;
        let ids = installations
            .iter()
            .map(|installation| installation.id.clone())
            .collect::<Vec<_>>();
        let prepared = self
            .preparations
            .read_prepared_packages(&ids)
            .map_err(DeliveryError::persistence)?
            .into_iter()
            .map(|prepared| (prepared.installation_id.clone(), prepared))
            .collect::<HashMap<_, _>>();
        let mut in_use = Vec::new();
        for installation in &installations {
            let prepared = prepared.get(&installation.id);
            if let Some(prepared) = prepared
                && in_staging(&prepared.destination_root)
            {
                in_use.push(prepared.destination_root.clone());
            }
            // Unpacked, with its archives gone: only the unpacked files count.
            if prepared.is_some_and(|prepared| prepared.sources_deleted)
                || except == Some(&installation.id)
            {
                continue;
            }
            if in_staging(&installation.root_path) {
                in_use.push(installation.root_path.clone());
                continue;
            }
            let inspection = installation.detection.package_inspection.as_ref();
            let sources = prepared
                .map(|prepared| &prepared.source_set)
                .into_iter()
                .chain(inspection.and_then(|inspection| inspection.source_set.as_ref()))
                .flat_map(|set| set.volumes.iter())
                .chain(inspection.map(|inspection| &inspection.source))
                .map(|source| source.relative_path.as_str());
            let content = installation
                .detection
                .content_items
                .iter()
                .map(|item| item.relative_path.as_str());
            for relative in sources.chain(content).filter(|path| in_staging(path)) {
                in_use.push(
                    Path::new(&installation.root_path)
                        .join(relative)
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
        Ok(in_use)
    }

    fn forget_reading(&self, installation: &InstallationId) -> Result<bool, DeliveryError> {
        let Some(maintenance) = &self.removal else {
            return Ok(false);
        };
        maintenance
            .remove_unused_reading(installation)
            .map_err(DeliveryError::persistence)
    }

    fn reading_in(
        &self,
        folder: &str,
        since: &str,
    ) -> Result<Option<InstallationId>, DeliveryError> {
        let found = self
            .installations
            .list()
            .map_err(DeliveryError::persistence)?
            .into_iter()
            .filter(|installation| {
                Path::new(&installation.root_path) == Path::new(folder)
                    && installation.discovered_at.as_str() >= since
            });
        for installation in found {
            if self
                .preparations
                .read_prepared_package(&installation.id)
                .map_err(DeliveryError::persistence)?
                .is_none()
            {
                return Ok(Some(installation.id));
            }
        }
        Ok(None)
    }
}

/// Whether a path runs through a staging folder, written either way.
fn in_staging(path: &str) -> bool {
    path.split(['/', '\\'])
        .any(|part| part.eq_ignore_ascii_case(STAGING_FOLDER))
}

/// What became of a cancelled job.
enum Cancel {
    Forgotten,
    /// Its files could not be deleted, for this reason.
    Kept(DeliveryError),
}

/// Stores the entry a job's reading makes as soon as it is made.
struct KeptReading<'a> {
    store: &'a dyn DeliveryStore,
    job: Mutex<DeliveryJob>,
}

impl JobReading for KeptReading<'_> {
    fn made(&self) -> Option<InstallationId> {
        self.job
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .reading
            .clone()
    }

    fn read(&self, installation: &InstallationId, added: bool) -> Result<(), DeliveryError> {
        let mut job = self.job.lock().unwrap_or_else(PoisonError::into_inner);
        if added && job.reading.as_ref() != Some(installation) {
            job.reading = Some(installation.clone());
            self.store.save_delivery_job(&job)?;
        }
        Ok(())
    }
}

/// The work code of a download request, once it is a catalog code and an
/// install folder is chosen.
fn checked_request<'a>(work_code: &'a str, install_folder: &str) -> Result<&'a str, DeliveryError> {
    let work_code = work_code.trim();
    if work_code.is_empty() || !work_code.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(DeliveryError::problem(
            DeliveryProblem::NotInArchive,
            "not a catalog work code",
        ));
    }
    if install_folder.trim().is_empty() {
        return Err(DeliveryError::problem(
            DeliveryProblem::InstallFolder,
            "choose an install folder first",
        ));
    }
    Ok(work_code)
}

/// The jobs as the Library sees their works. A download that stopped for a
/// review shows as installed once the Library holds its work unpacked,
/// reviewed and ready, as the work's page and Play require.
///
/// Only what is shown changes. The stored job keeps `needs_review`, so
/// nothing that follows a stored status, such as removing the staging
/// folder, runs for it, and a review undone or a work removed from the
/// Library shows the stored status again. An update that stopped for a
/// review keeps it: the work it updates was ready before it ran. A job whose
/// work cannot be read is shown as stored.
pub fn as_the_library_sees(
    mut jobs: Vec<DeliveryJob>,
    installations: &dyn InstallationStore,
    preparations: &dyn PackagePreparationStore,
) -> Vec<DeliveryJob> {
    for job in &mut jobs {
        if job.status != DeliveryStatus::NeedsReview || job.update.is_some() {
            continue;
        }
        let Some(id) = job.installation_id.as_ref() else {
            continue;
        };
        let reviewed = matches!(
            installations.read(id),
            Ok(Some(installation)) if installation.reviewed_and_ready()
        );
        if reviewed && matches!(preparations.read_prepared_package(id), Ok(Some(_))) {
            job.status = DeliveryStatus::Installed;
            job.detail = None;
        }
    }
    jobs
}

/// A work's newest catalog release: its version, update date and archives.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Release {
    pub version: String,
    pub update_date: String,
    pub archives: Vec<DeliveryArchive>,
}

/// The ROMs sharing the latest update date and version form the newest
/// release; a multipart release keeps all its volumes. Among equally dated
/// groups the later one in catalog order wins. Every archive needs a size and
/// a SHA-256, because nothing unverifiable is installed.
pub fn newest_release(roms: &[CatalogRom]) -> Result<Release, DeliveryError> {
    let mut groups: Vec<((&str, &str), Vec<&CatalogRom>)> = Vec::new();
    for rom in roms {
        let key = (rom.update_date.trim(), rom.version.trim());
        match groups.iter_mut().find(|(group, _)| *group == key) {
            Some((_, members)) => members.push(rom),
            None => groups.push((key, vec![rom])),
        }
    }
    let ((update_date, version), members) = groups
        .into_iter()
        .max_by(|(left, _), (right, _)| left.0.cmp(right.0))
        .ok_or_else(|| {
            DeliveryError::problem(
                DeliveryProblem::NotInArchive,
                "the catalog lists no archive for this work",
            )
        })?;
    let archives = members
        .into_iter()
        .map(|rom| {
            let sha256 = rom.sha256.trim().to_ascii_lowercase();
            let size = rom.size.trim().parse::<u64>().unwrap_or(0);
            let valid = !rom.name.trim().is_empty()
                && size > 0
                && sha256.len() == 64
                && sha256.bytes().all(|byte| byte.is_ascii_hexdigit());
            if !valid {
                return Err(DeliveryError::problem(
                    DeliveryProblem::NotInArchive,
                    format!("the catalog has no size or SHA-256 for {}", rom.name),
                ));
            }
            Ok(DeliveryArchive {
                file_name: rom.name.trim().to_owned(),
                size,
                sha256,
                remote_path: None,
                complete: false,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Release {
        version: version.to_owned(),
        update_date: update_date.to_owned(),
        archives,
    })
}

pub struct DeliveryService {
    catalog: Arc<dyn CatalogReader>,
    store: Arc<dyn DeliveryStore>,
    folders: Arc<dyn InstallFolderStore>,
    locator: Arc<dyn DeliveryLocator>,
    transfer: Arc<dyn DeliveryTransfer>,
    installer: Arc<dyn LocalInstaller>,
    in_use: Arc<dyn StagedFilesInUse>,
    addons: Option<Arc<dyn AddonBases>>,
}

impl DeliveryService {
    pub fn new(
        catalog: Arc<dyn CatalogReader>,
        store: Arc<dyn DeliveryStore>,
        folders: Arc<dyn InstallFolderStore>,
        locator: Arc<dyn DeliveryLocator>,
        transfer: Arc<dyn DeliveryTransfer>,
        installer: Arc<dyn LocalInstaller>,
        in_use: Arc<dyn StagedFilesInUse>,
    ) -> Self {
        Self {
            catalog,
            store,
            folders,
            locator,
            transfer,
            installer,
            in_use,
            addons: None,
        }
    }

    /// With these, an add-on is installed only once its base is (ADR 0107).
    pub fn with_addons(mut self, addons: Arc<dyn AddonBases>) -> Self {
        self.addons = Some(addons);
        self
    }

    /// Whether the job may install now. An update brings an installed work
    /// to a newer release and is not held to the add-on rule.
    fn turn(&self, job: &DeliveryJob) -> InstallTurn {
        match &self.addons {
            Some(addons) if job.update.is_none() => addons.install_turn(&job.work_code),
            _ => InstallTurn::Go,
        }
    }

    pub fn install_folder(&self, platform: &str) -> Result<Option<String>, DeliveryError> {
        self.folders.read_install_folder(platform)
    }

    pub fn set_install_folder(
        &self,
        platform: &str,
        folder: &str,
        now: &str,
    ) -> Result<(), DeliveryError> {
        self.folders.save_install_folder(platform, folder, now)
    }

    /// Free bytes where the install folder is, while one is chosen and the
    /// system can tell.
    pub fn install_folder_free_space(&self, platform: &str) -> Result<Option<u64>, DeliveryError> {
        Ok(self
            .folders
            .read_install_folder(platform)?
            .and_then(|folder| self.transfer.free_space(&folder)))
    }

    /// Jobs a closed app left running are queued again; their downloaded
    /// archives and parts are kept, so they continue where they stopped. A
    /// cancel the closed app cut short is finished: what it downloaded is
    /// deleted, then the job. Returns how many jobs were queued again.
    pub fn reconcile_after_restart(&self, now: &str) -> Result<usize, DeliveryError> {
        let mut count = 0;
        for mut job in self.store.list_delivery_jobs()? {
            match job.status {
                DeliveryStatus::Downloading | DeliveryStatus::Installing => {
                    job.status = DeliveryStatus::Queued;
                    job.updated_at = now.to_owned();
                    self.store.save_delivery_job(&job)?;
                    count += 1;
                }
                DeliveryStatus::Cancelled => {
                    self.forget_cancelled(&mut job, now)?;
                }
                _ => {}
            }
        }
        Ok(count)
    }

    /// Every job, oldest first. A cancelled job is on its way out and is
    /// not one of them.
    pub fn jobs(&self) -> Result<Vec<DeliveryJob>, DeliveryError> {
        let mut jobs = self.store.list_delivery_jobs()?;
        jobs.retain(|job| job.status != DeliveryStatus::Cancelled);
        jobs.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then(left.id.cmp(&right.id))
        });
        Ok(jobs)
    }

    fn find(&self, id: &DeliveryJobId) -> Result<DeliveryJob, DeliveryError> {
        self.store
            .list_delivery_jobs()?
            .into_iter()
            .find(|job| &job.id == id)
            .ok_or_else(|| DeliveryError::problem(DeliveryProblem::Unavailable, "no such download"))
    }

    /// Queues the newest release of a work. A work that already has an
    /// unfinished job gets that job back instead of a second one.
    pub fn queue(
        &self,
        work_code: &str,
        install_folder: &str,
        id: DeliveryJobId,
        now: &str,
    ) -> Result<DeliveryJob, DeliveryError> {
        let work_code = checked_request(work_code, install_folder)?;
        if let Some(existing) = self.unfinished(work_code)? {
            return Ok(existing);
        }
        let job = self.new_job(work_code, install_folder, id, now)?;
        self.store.save_delivery_job(&job)?;
        Ok(job)
    }

    /// Queues the newest release of a work that is installed, to update it.
    /// `installed_day` is the day the installed release came out: a release
    /// that is not newer is refused, and nothing is stored for it. A queued
    /// download of the work becomes the update, or stays as it was when the
    /// release is not newer. `install_folder` is the folder the work's own
    /// folder lies in: the download is staged there, on the same drive the
    /// new version is unpacked to.
    pub fn queue_update(
        &self,
        work_code: &str,
        install_folder: &str,
        installed_day: &str,
        update: GameUpdateRequest,
        id: DeliveryJobId,
        now: &str,
    ) -> Result<DeliveryJob, DeliveryError> {
        let work_code = checked_request(work_code, install_folder)?;
        let mut job = match self.unfinished(work_code)? {
            Some(existing)
                if existing.update.is_some() || existing.status != DeliveryStatus::Queued =>
            {
                return Ok(existing);
            }
            Some(existing) => existing,
            None => self.new_job(work_code, install_folder, id, now)?,
        };
        let newer = job.update_date.trim().get(..10).unwrap_or_default() > installed_day;
        if !newer {
            return Err(DeliveryError::problem(
                DeliveryProblem::NotInArchive,
                "the Archive has no newer release of this work",
            ));
        }
        job.installation_id = Some(update.installation_id.clone());
        job.update = Some(update);
        self.store.save_delivery_job(&job)?;
        Ok(job)
    }

    fn unfinished(&self, work_code: &str) -> Result<Option<DeliveryJob>, DeliveryError> {
        Ok(self
            .jobs()?
            .into_iter()
            .find(|job| job.work_code.eq_ignore_ascii_case(work_code) && !job.status.is_finished()))
    }

    /// A queued job for the work's newest release, not yet stored.
    fn new_job(
        &self,
        work_code: &str,
        install_folder: &str,
        id: DeliveryJobId,
        now: &str,
    ) -> Result<DeliveryJob, DeliveryError> {
        let detail = self
            .catalog
            .read(work_code)
            .map_err(|error| {
                DeliveryError::problem(DeliveryProblem::NotInArchive, error.to_string())
            })?
            .ok_or_else(|| {
                DeliveryError::problem(
                    DeliveryProblem::NotInArchive,
                    "the work is not in the catalog",
                )
            })?;
        let release = newest_release(&detail.roms)?;
        Ok(DeliveryJob {
            id,
            work_code: detail.work.code.clone(),
            release_date: detail.work.release_date.clone(),
            version: release.version,
            update_date: release.update_date,
            archives: release.archives,
            install_folder: install_folder.to_owned(),
            status: DeliveryStatus::Queued,
            received_bytes: 0,
            problem: None,
            detail: None,
            installation_id: None,
            update: None,
            own_folder: false,
            reading: None,
            created_at: now.to_owned(),
            updated_at: now.to_owned(),
        })
    }

    /// The oldest queued job, if any, but an add-on that waits for its base
    /// being installed (ADR 0107).
    pub fn next_queued(&self) -> Result<Option<DeliveryJob>, DeliveryError> {
        Ok(self.jobs()?.into_iter().find(|job| {
            job.status == DeliveryStatus::Queued && self.turn(job) != InstallTurn::Wait
        }))
    }

    /// Runs one job until it is installed, needs review, stops on a problem,
    /// or is paused or cancelled through `control`. The returned job is
    /// already saved, or forgotten when it was cancelled.
    pub fn run(
        &self,
        id: &DeliveryJobId,
        control: &dyn DeliveryControl,
        sink: &dyn DeliveryProgressSink,
        now: &dyn Fn() -> String,
    ) -> Result<DeliveryJob, DeliveryError> {
        let mut job = self.find(id)?;
        if job.status != DeliveryStatus::Queued {
            return Ok(job);
        }
        match self.turn(&job) {
            InstallTurn::Go => {}
            InstallTurn::Wait => return Ok(job),
            InstallTurn::NeedsBase => {
                job.status = DeliveryStatus::Failed;
                job.problem = Some(DeliveryProblem::NeedsBase);
                job.detail = Some(NEEDS_BASE.to_owned());
                job.updated_at = now();
                self.store.save_delivery_job(&job)?;
                return Ok(job);
            }
        }
        job.status = DeliveryStatus::Downloading;
        job.problem = None;
        job.detail = None;
        job.updated_at = now();
        self.store.save_delivery_job(&job)?;
        sink.job_saved(&job);
        let delivered = match self.prepare_staging(&mut job) {
            Ok(staging) => self.deliver(&mut job, &staging, control, sink),
            Err(error) => Err(error),
        };
        match delivered {
            // Downloaded; the base is still being installed.
            Ok(None) => job.status = DeliveryStatus::Queued,
            Ok(Some(outcome)) => {
                let (status, installation) = match outcome {
                    LocalInstallOutcome::Installed(id) => (DeliveryStatus::Installed, id),
                    LocalInstallOutcome::NeedsReview(id, reason) => {
                        job.detail = Some(reason);
                        (DeliveryStatus::NeedsReview, id)
                    }
                };
                job.status = status;
                job.installation_id = Some(installation);
                // The archives are deleted once the installation commits;
                // anything left in staging that the Library does not use is
                // no longer needed. What cannot go now goes when the work is
                // downloaded next.
                if status == DeliveryStatus::Installed {
                    self.clear_staging(&job).ok();
                }
            }
            Err(DeliveryError::Paused) => job.status = DeliveryStatus::Paused,
            Err(DeliveryError::Cancelled) => {
                // Gone, or kept stopped when its files could not be deleted.
                self.forget_cancelled(&mut job, &now())?;
                return Ok(job);
            }
            Err(DeliveryError::Problem { problem, detail }) => {
                job.status = DeliveryStatus::Failed;
                job.problem = Some(problem);
                job.detail = Some(detail);
            }
            Err(error @ DeliveryError::Persistence(_)) => {
                job.status = DeliveryStatus::Failed;
                job.problem = Some(DeliveryProblem::Unavailable);
                job.detail = Some(error.to_string());
            }
        }
        job.updated_at = now();
        self.store.save_delivery_job(&job)?;
        Ok(job)
    }

    /// Makes the job's staging folder hold nothing but its own archives and
    /// their parts, and returns it. A job downloads into the work's usual
    /// folder, where an earlier part continues, unless the Library uses
    /// files in it: then into a folder of its own, taking its parts along.
    /// The entry the job's own reading made does not count: the job goes on
    /// with it in the same folder. The work's other staging folders lose
    /// what nothing uses. Nothing is deleted while the Library cannot be
    /// read.
    fn prepare_staging(&self, job: &mut DeliveryJob) -> Result<String, DeliveryError> {
        let own = self.own_reading(job)?;
        let in_use = self.in_use.staged_files_in_use(None)?;
        let others = match &own {
            Some(own) => self.in_use.staged_files_in_use(Some(own))?,
            None => in_use.clone(),
        };
        let mut staging = job_staging_folder(job);
        let mut shared = self.transfer.clear(&staging, &job.archives, &others)?;
        if shared && !job.own_folder {
            let usual = staging;
            job.own_folder = true;
            staging = job_staging_folder(job);
            if let Err(error) = self
                .transfer
                .move_into(&usual, &staging, &job.archives, &in_use)
            {
                job.own_folder = false;
                return Err(error);
            }
            // An archive the Library uses under the same name stayed where
            // it was: every archive is checked again in the new folder.
            job.received_bytes = 0;
            for archive in &mut job.archives {
                archive.complete = false;
            }
            self.store.save_delivery_job(job)?;
            shared = self.transfer.clear(&staging, &job.archives, &in_use)?;
        }
        if shared {
            return Err(DeliveryError::problem(
                DeliveryProblem::InstallFolder,
                "the Library uses files in this download's own folder",
            ));
        }
        for other in self.transfer.staged_folders(&job.install_folder) {
            if other != staging && is_work_folder(&other, &job.work_code) {
                self.transfer.clear(&other, &[], &in_use).ok();
            }
        }
        Ok(staging)
    }

    /// Deletes the job's staging folder but what the Library uses in it.
    fn clear_staging(&self, job: &DeliveryJob) -> Result<(), DeliveryError> {
        let in_use = self.in_use.staged_files_in_use(None)?;
        self.transfer
            .clear(&job_staging_folder(job), &[], &in_use)
            .map(drop)
    }

    /// The Library entry the job's own reading made. A job that does not
    /// know it, stored before jobs kept it or stopped before it could save
    /// it, takes the entry read from its folder since it was queued and
    /// never unpacked once its archives were all in, unless another download
    /// names it.
    fn own_reading(&self, job: &mut DeliveryJob) -> Result<Option<InstallationId>, DeliveryError> {
        if job.reading.is_some() || !job.archives.iter().all(|archive| archive.complete) {
            return Ok(job.reading.clone());
        }
        let Some(found) = self
            .in_use
            .reading_in(&job_staging_folder(job), &job.created_at)?
        else {
            return Ok(None);
        };
        let named = self.store.list_delivery_jobs()?.into_iter().any(|other| {
            other.id != job.id
                && (other.installation_id.as_ref() == Some(&found)
                    || other.reading.as_ref() == Some(&found))
        });
        if named {
            return Ok(None);
        }
        job.reading = Some(found);
        self.store.save_delivery_job(job)?;
        Ok(job.reading.clone())
    }

    /// Downloads what the job lacks, then installs it once its turn has
    /// come: None while the base of an add-on is still being installed,
    /// with the archives kept complete.
    fn deliver(
        &self,
        job: &mut DeliveryJob,
        staging: &str,
        control: &dyn DeliveryControl,
        sink: &dyn DeliveryProgressSink,
    ) -> Result<Option<LocalInstallOutcome>, DeliveryError> {
        let total = job.total_bytes();
        let publish = |phase: DeliveryPhase, received: u64| {
            sink.publish(&DeliveryProgress {
                job_id: job.id.clone(),
                work_code: job.work_code.clone(),
                phase,
                received_bytes: received,
                total_bytes: total,
            })
        };
        if job
            .archives
            .iter()
            .any(|archive| archive.remote_path.is_none())
        {
            publish(DeliveryPhase::Locating, job.received_bytes);
            let paths = self.locator.locate(
                &ReleaseLookup {
                    work_code: &job.work_code,
                    release_date: &job.release_date,
                    update_date: &job.update_date,
                    archives: &job.archives,
                },
                control,
            )?;
            if paths.len() != job.archives.len() {
                return Err(DeliveryError::problem(
                    DeliveryProblem::NotInArchive,
                    "the DLA archive does not hold every file of this release",
                ));
            }
            for (archive, path) in job.archives.iter_mut().zip(paths) {
                archive.remote_path = Some(path);
            }
            self.store.save_delivery_job(job)?;
        }
        let mut done: u64 = job
            .archives
            .iter()
            .filter(|archive| archive.complete)
            .map(|archive| archive.size)
            .sum();
        for index in 0..job.archives.len() {
            if job.archives[index].complete {
                continue;
            }
            control.check()?;
            let archive = job.archives[index].clone();
            let progress = DeliveryProgress {
                job_id: job.id.clone(),
                work_code: job.work_code.clone(),
                phase: DeliveryPhase::Checking,
                received_bytes: done,
                total_bytes: total,
            };
            self.transfer
                .fetch(&archive, staging, control, &mut |phase, held| {
                    sink.publish(&DeliveryProgress {
                        phase,
                        received_bytes: done + held,
                        ..progress.clone()
                    })
                })?;
            done += archive.size;
            job.archives[index].complete = true;
            job.received_bytes = done;
            self.store.save_delivery_job(job)?;
            sink.job_saved(job);
        }
        control.check()?;
        // Asked again: the base may have failed or been cancelled meanwhile.
        match self.turn(job) {
            InstallTurn::Go => {}
            InstallTurn::Wait => return Ok(None),
            InstallTurn::NeedsBase => {
                return Err(DeliveryError::problem(
                    DeliveryProblem::NeedsBase,
                    NEEDS_BASE,
                ));
            }
        }
        job.status = DeliveryStatus::Installing;
        self.store.save_delivery_job(job)?;
        sink.job_saved(job);
        let installing = |phase: DeliveryPhase, processed: u64, of: u64| {
            sink.publish(&DeliveryProgress {
                job_id: job.id.clone(),
                work_code: job.work_code.clone(),
                phase,
                received_bytes: processed,
                total_bytes: of,
            })
        };
        installing(DeliveryPhase::Installing, 0, 0);
        let reading = KeptReading {
            store: self.store.as_ref(),
            job: Mutex::new(job.clone()),
        };
        let outcome = self.installer.install(
            &job.work_code,
            staging,
            &job.install_folder,
            &job.archives,
            job.update.as_ref(),
            &reading,
            control,
            &installing,
        );
        job.reading = reading.made();
        outcome.map(Some)
    }

    /// Puts a paused or failed job back in the queue.
    pub fn resume(&self, id: &DeliveryJobId, now: &str) -> Result<DeliveryJob, DeliveryError> {
        let mut job = self.find(id)?;
        if matches!(job.status, DeliveryStatus::Paused | DeliveryStatus::Failed) {
            job.status = DeliveryStatus::Queued;
            job.problem = None;
            job.detail = None;
            job.updated_at = now.to_owned();
            self.store.save_delivery_job(&job)?;
        }
        Ok(job)
    }

    /// Pauses a queued job. A running job is paused through its control.
    pub fn pause(&self, id: &DeliveryJobId, now: &str) -> Result<DeliveryJob, DeliveryError> {
        let mut job = self.find(id)?;
        if job.status == DeliveryStatus::Queued {
            job.status = DeliveryStatus::Paused;
            job.updated_at = now.to_owned();
            self.store.save_delivery_job(&job)?;
        }
        Ok(job)
    }

    /// Cancels a job that is not running: what it downloaded is deleted,
    /// then the job. When the files cannot be deleted the job stays, stopped
    /// with the reason, and the reason is returned. A running job is
    /// cancelled through its control.
    pub fn cancel(&self, id: &DeliveryJobId, now: &str) -> Result<DeliveryJob, DeliveryError> {
        let mut job = self.find(id)?;
        if matches!(
            job.status,
            DeliveryStatus::Queued | DeliveryStatus::Paused | DeliveryStatus::Failed
        ) && let Cancel::Kept(error) = self.forget_cancelled(&mut job, now)?
        {
            return Err(error);
        }
        Ok(job)
    }

    /// Deletes what a cancelled job downloaded, then the job. The job is
    /// stored as cancelled first, so a cancel cut short ends at the next
    /// start. What an unpack cut short left goes first, then the Library
    /// entry the job's reading made, while it was never unpacked and the
    /// player has done nothing with it; what the Library uses then stays.
    /// Files that cannot be deleted, or
    /// a Library that cannot be read, are never left unseen: the job stays,
    /// failed with the reason, and checks every archive again if it is
    /// resumed.
    fn forget_cancelled(&self, job: &mut DeliveryJob, now: &str) -> Result<Cancel, DeliveryError> {
        job.status = DeliveryStatus::Cancelled;
        job.updated_at = now.to_owned();
        self.store.save_delivery_job(job)?;
        let cleared = self
            .own_reading(job)
            .and_then(|own| {
                // First, so a folder that cannot go keeps the entry it
                // belongs to, which Clean up in the Library still knows.
                self.installer.clear_cut_short(
                    &job.install_folder,
                    own.as_ref(),
                    job.update.as_ref(),
                )?;
                match own {
                    // An entry the player did something with keeps its files.
                    Some(own) => self.in_use.forget_reading(&own).map(drop),
                    None => Ok(()),
                }
            })
            .and_then(|()| self.clear_staging(job));
        let Err(error) = cleared else {
            self.store.remove_delivery_job(&job.id)?;
            return Ok(Cancel::Forgotten);
        };
        let (problem, detail) = match &error {
            DeliveryError::Problem { problem, detail } => (*problem, detail.clone()),
            other => (DeliveryProblem::Unavailable, other.to_string()),
        };
        job.status = DeliveryStatus::Failed;
        job.problem = Some(problem);
        job.detail = Some(detail);
        job.received_bytes = 0;
        for archive in &mut job.archives {
            archive.complete = false;
        }
        self.store.save_delivery_job(job)?;
        Ok(Cancel::Kept(error))
    }

    /// Forgets a finished job.
    pub fn remove(&self, id: &DeliveryJobId) -> Result<(), DeliveryError> {
        let job = self.find(id)?;
        if !job.status.is_finished() {
            return Err(DeliveryError::problem(
                DeliveryProblem::Unavailable,
                "cancel the download before removing it",
            ));
        }
        self.store.remove_delivery_job(id)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        sync::{
            Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
    };

    use dla_domain::{
        CatalogWork, CatalogWorkDetail,
        installation::{
            ContentItem, InferenceConfidence, Installation, InstallationDetection,
            InstallationOverrides, InstallationStatus, MediaType,
        },
        package::{PreparedPackageInstallation, SourceArtifact},
    };

    use super::*;
    use crate::{
        catalog::{CatalogContext, CatalogContextQuery, CatalogError, CatalogPage, CatalogQuery},
        installation::InstallationLibraryError,
        package_preparation::PackagePreparationError,
        start_program::tests::{archive, path},
    };

    fn rom(name: &str, size: &str, sha: char, update_date: &str, version: &str) -> CatalogRom {
        CatalogRom {
            name: name.to_owned(),
            size: size.to_owned(),
            crc: String::new(),
            md5: String::new(),
            sha1: String::new(),
            sha256: sha.to_string().repeat(64),
            file_count: None,
            update_date: update_date.to_owned(),
            version: version.to_owned(),
        }
    }

    #[test]
    fn the_newest_release_keeps_all_its_volumes() {
        let original = [
            rom("RJ00000101.part1.exe", "100", 'a', "", ""),
            rom("RJ00000101.part2.rar", "50", 'b', "", ""),
        ];
        let release = newest_release(&original).unwrap();
        assert_eq!(release.archives.len(), 2);
        assert_eq!(release.archives[1].file_name, "RJ00000101.part2.rar");

        let updated = [
            original[0].clone(),
            original[1].clone(),
            rom("RJ00000101.zip", "120", 'C', "2026-02-21", "1.1"),
        ];
        let release = newest_release(&updated).unwrap();
        assert_eq!(release.update_date, "2026-02-21");
        assert_eq!(release.version, "1.1");
        assert_eq!(release.archives.len(), 1);
        assert_eq!(release.archives[0].sha256, "c".repeat(64));

        // Equally dated groups: the later one in catalog order.
        let same_day = [
            rom("RJ1.zip", "1", 'a', "2026-01-01", "1.0"),
            rom("RJ1_v2.zip", "1", 'b', "2026-01-01", "2.0"),
        ];
        assert_eq!(newest_release(&same_day).unwrap().version, "2.0");
    }

    #[test]
    fn a_release_without_sizes_or_hashes_is_refused() {
        for roms in [
            vec![],
            vec![rom("RJ1.zip", "", 'a', "", "")],
            vec![
                rom("RJ1.zip", "10", 'a', "", ""),
                CatalogRom {
                    sha256: "short".into(),
                    ..rom("RJ1.part2.rar", "1", 'a', "", "")
                },
            ],
        ] {
            match newest_release(&roms) {
                Err(DeliveryError::Problem {
                    problem: DeliveryProblem::NotInArchive,
                    ..
                }) => {}
                other => panic!("{roms:?}: {other:?}"),
            }
        }
    }

    struct Catalog(Vec<CatalogRom>);

    impl CatalogReader for Catalog {
        fn browse(&self, _: &CatalogQuery) -> Result<CatalogPage, CatalogError> {
            unimplemented!()
        }
        fn context(&self, _: &CatalogContextQuery) -> Result<CatalogContext, CatalogError> {
            unimplemented!()
        }
        fn read(&self, code: &str) -> Result<Option<CatalogWorkDetail>, CatalogError> {
            if code != "RJ00000101" {
                return Ok(None);
            }
            Ok(Some(CatalogWorkDetail {
                work: CatalogWork {
                    code: code.to_owned(),
                    source_code: code.to_owned(),
                    title: String::new(),
                    title_english: String::new(),
                    added_date: String::new(),
                    release_date: "2025-11-07".to_owned(),
                    updated_date: String::new(),
                    age_rating: String::new(),
                    release_type: String::new(),
                    main_image_urls: Vec::new(),
                    thumbnail_urls: Vec::new(),
                    circles: Vec::new(),
                    categories: Vec::new(),
                    tags: Vec::new(),
                    synthetic: false,
                    latest_update: None,
                },
                sample_image_urls: Vec::new(),
                file_formats: Vec::new(),
                supported_languages: Vec::new(),
                miscellanies: Vec::new(),
                voice_actors: Vec::new(),
                roms: self.0.clone(),
                related_works: Vec::new(),
                rating: None,
                descriptions: Default::default(),
            }))
        }
        fn read_rom_contents(
            &self,
            _: &str,
            _: usize,
        ) -> Result<Option<dla_domain::CatalogRomContents>, CatalogError> {
            unimplemented!()
        }
    }

    #[derive(Default)]
    struct Store(Mutex<BTreeMap<DeliveryJobId, DeliveryJob>>);

    impl DeliveryStore for Store {
        fn list_delivery_jobs(&self) -> Result<Vec<DeliveryJob>, DeliveryError> {
            Ok(self.0.lock().unwrap().values().cloned().collect())
        }
        fn save_delivery_job(&self, job: &DeliveryJob) -> Result<(), DeliveryError> {
            self.0.lock().unwrap().insert(job.id.clone(), job.clone());
            Ok(())
        }
        fn remove_delivery_job(&self, id: &DeliveryJobId) -> Result<(), DeliveryError> {
            self.0.lock().unwrap().remove(id);
            Ok(())
        }
    }

    #[derive(Default)]
    struct Folders(Mutex<BTreeMap<String, String>>);

    impl InstallFolderStore for Folders {
        fn read_install_folder(&self, platform: &str) -> Result<Option<String>, DeliveryError> {
            Ok(self.0.lock().unwrap().get(platform).cloned())
        }
        fn save_install_folder(
            &self,
            platform: &str,
            folder: &str,
            _: &str,
        ) -> Result<(), DeliveryError> {
            self.0
                .lock()
                .unwrap()
                .insert(platform.to_owned(), folder.to_owned());
            Ok(())
        }
    }

    #[derive(Default)]
    struct Locator {
        calls: AtomicUsize,
    }

    impl DeliveryLocator for Locator {
        fn locate(
            &self,
            lookup: &ReleaseLookup<'_>,
            _: &dyn DeliveryControl,
        ) -> Result<Vec<String>, DeliveryError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(lookup.release_date, "2025-11-07");
            Ok(lookup
                .archives
                .iter()
                .map(|archive| format!("/dlsite/2025-11/{}", archive.file_name))
                .collect())
        }
    }

    #[derive(Default)]
    struct Transfer {
        fetched: Mutex<Vec<String>>,
        /// The folders archives were downloaded into.
        fetched_into: Mutex<Vec<String>>,
        /// Folders emptied but for a job's own files, as each run begins.
        tidied: Mutex<Vec<String>>,
        /// Folders emptied of everything the Library does not use.
        discarded: Mutex<Vec<String>>,
        moved: Mutex<Vec<(String, String)>>,
        fail_with: Mutex<Option<DeliveryProblem>>,
        free: Mutex<BTreeMap<String, u64>>,
        /// Deleting fails, as for a file another program holds open.
        refuse_discard: AtomicBool,
        /// The jobs' statuses as stored when a staging folder is deleted.
        watch: Mutex<Option<Arc<Store>>>,
        stored_at_discard: Mutex<Vec<Vec<DeliveryStatus>>>,
    }

    impl DeliveryTransfer for Transfer {
        fn fetch(
            &self,
            archive: &DeliveryArchive,
            folder: &str,
            control: &dyn DeliveryControl,
            progress: &mut dyn FnMut(DeliveryPhase, u64),
        ) -> Result<(), DeliveryError> {
            assert!(archive.remote_path.is_some());
            assert!(folder.starts_with(&staging_folder("/games", "RJ00000101")));
            self.fetched_into.lock().unwrap().push(folder.to_owned());
            if let Some(problem) = self.fail_with.lock().unwrap().take() {
                return Err(DeliveryError::problem(problem, "refused"));
            }
            control.check()?;
            progress(DeliveryPhase::Receiving, archive.size / 2);
            progress(DeliveryPhase::Verifying, archive.size);
            self.fetched.lock().unwrap().push(archive.file_name.clone());
            Ok(())
        }
        fn clear(
            &self,
            folder: &str,
            keep: &[DeliveryArchive],
            in_use: &[String],
        ) -> Result<bool, DeliveryError> {
            let shared = in_use
                .iter()
                .any(|path| Path::new(path).starts_with(folder));
            if !keep.is_empty() {
                self.tidied.lock().unwrap().push(folder.to_owned());
                return Ok(shared);
            }
            if let Some(store) = self.watch.lock().unwrap().as_ref() {
                let stored = store
                    .0
                    .lock()
                    .unwrap()
                    .values()
                    .map(|job| job.status)
                    .collect();
                self.stored_at_discard.lock().unwrap().push(stored);
            }
            if self.refuse_discard.load(Ordering::SeqCst) {
                return Err(DeliveryError::problem(
                    DeliveryProblem::InstallFolder,
                    "a file is in use",
                ));
            }
            self.discarded.lock().unwrap().push(folder.to_owned());
            Ok(shared)
        }
        fn move_into(
            &self,
            from: &str,
            to: &str,
            _: &[DeliveryArchive],
            _: &[String],
        ) -> Result<(), DeliveryError> {
            self.moved
                .lock()
                .unwrap()
                .push((from.to_owned(), to.to_owned()));
            Ok(())
        }
        fn free_space(&self, folder: &str) -> Option<u64> {
            self.free.lock().unwrap().get(folder).copied()
        }
    }

    /// What the Library uses in staging folders, or that it cannot be read.
    #[derive(Default)]
    struct InUse {
        paths: Mutex<Vec<String>>,
        unreadable: AtomicBool,
        /// The job's own entry each question left out.
        excepted: Mutex<Vec<Option<InstallationId>>>,
        forgotten: Mutex<Vec<InstallationId>>,
        /// What a job stored before jobs kept their entry finds.
        found: Mutex<Option<InstallationId>>,
        looked_in: Mutex<Vec<(String, String)>>,
    }

    impl StagedFilesInUse for InUse {
        fn staged_files_in_use(
            &self,
            except: Option<&InstallationId>,
        ) -> Result<Vec<String>, DeliveryError> {
            if self.unreadable.load(Ordering::SeqCst) {
                return Err(DeliveryError::persistence("the Library is locked"));
            }
            self.excepted.lock().unwrap().push(except.cloned());
            Ok(self.paths.lock().unwrap().clone())
        }
        fn forget_reading(&self, installation: &InstallationId) -> Result<bool, DeliveryError> {
            self.forgotten.lock().unwrap().push(installation.clone());
            Ok(true)
        }
        fn reading_in(
            &self,
            folder: &str,
            since: &str,
        ) -> Result<Option<InstallationId>, DeliveryError> {
            self.looked_in
                .lock()
                .unwrap()
                .push((folder.to_owned(), since.to_owned()));
            Ok(self.found.lock().unwrap().clone())
        }
    }

    /// Reads the archives as `read` when the job has no entry yet, checks
    /// that the job kept it before going on, then ends as it is told.
    struct ReadingInstaller {
        store: Arc<Store>,
        then: Mutex<Vec<Result<LocalInstallOutcome, DeliveryError>>>,
        made: Mutex<Vec<Option<InstallationId>>>,
        cut_short: Mutex<Vec<(String, Option<InstallationId>)>>,
        stuck: AtomicBool,
    }

    impl LocalInstaller for ReadingInstaller {
        fn install(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: &[DeliveryArchive],
            _: Option<&GameUpdateRequest>,
            reading: &dyn JobReading,
            _: &dyn DeliveryControl,
            _: InstallProgress<'_>,
        ) -> Result<LocalInstallOutcome, DeliveryError> {
            let made = reading.made();
            self.made.lock().unwrap().push(made.clone());
            if made.is_none() {
                let read = InstallationId("read".into());
                reading.read(&read, true)?;
                assert!(
                    self.store
                        .0
                        .lock()
                        .unwrap()
                        .values()
                        .any(|job| job.status == DeliveryStatus::Installing
                            && job.reading.as_ref() == Some(&read))
                );
            }
            self.then.lock().unwrap().remove(0)
        }

        fn clear_cut_short(
            &self,
            install_folder: &str,
            reading: Option<&InstallationId>,
            _: Option<&GameUpdateRequest>,
        ) -> Result<(), DeliveryError> {
            self.cut_short
                .lock()
                .unwrap()
                .push((install_folder.to_owned(), reading.cloned()));
            match self.stuck.load(Ordering::SeqCst) {
                true => Err(DeliveryError::problem(
                    DeliveryProblem::InstallFolder,
                    "permission denied",
                )),
                false => Ok(()),
            }
        }
    }

    /// Answers with the outcome it was given, and remembers the update it
    /// was last asked for.
    struct Installer(LocalInstallOutcome, Mutex<Option<GameUpdateRequest>>);

    impl LocalInstaller for Installer {
        fn install(
            &self,
            work_code: &str,
            _: &str,
            install_folder: &str,
            archives: &[DeliveryArchive],
            update: Option<&GameUpdateRequest>,
            _: &dyn JobReading,
            _: &dyn DeliveryControl,
            progress: InstallProgress<'_>,
        ) -> Result<LocalInstallOutcome, DeliveryError> {
            *self.1.lock().unwrap() = update.cloned();
            assert_eq!(work_code, "RJ00000101");
            assert_eq!(install_folder, "/games");
            assert!(archives.iter().all(|archive| archive.complete));
            progress(DeliveryPhase::Unpacking, 300, 600);
            Ok(self.0.clone())
        }
    }

    /// Pauses or cancels once `after` checks have passed.
    struct Control {
        checks: AtomicUsize,
        after: usize,
        then: fn() -> DeliveryError,
    }

    impl Control {
        fn never() -> Self {
            Self {
                checks: AtomicUsize::new(0),
                after: usize::MAX,
                then: || DeliveryError::Paused,
            }
        }
    }

    impl DeliveryControl for Control {
        fn check(&self) -> Result<(), DeliveryError> {
            if self.checks.fetch_add(1, Ordering::SeqCst) >= self.after {
                return Err((self.then)());
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct Sink(Mutex<Vec<DeliveryProgress>>, Mutex<Vec<DeliveryStatus>>);

    impl DeliveryProgressSink for Sink {
        fn publish(&self, progress: &DeliveryProgress) {
            self.0.lock().unwrap().push(progress.clone());
        }

        fn job_saved(&self, job: &DeliveryJob) {
            self.1.lock().unwrap().push(job.status);
        }
    }

    struct Fixture {
        service: DeliveryService,
        store: Arc<Store>,
        locator: Arc<Locator>,
        transfer: Arc<Transfer>,
        installer: Arc<Installer>,
        in_use: Arc<InUse>,
    }

    fn fixture(outcome: LocalInstallOutcome) -> Fixture {
        fixture_of(
            outcome,
            vec![
                rom("RJ00000101.part1.exe", "100", 'a', "", ""),
                rom("RJ00000101.part2.rar", "50", 'b', "", ""),
            ],
        )
    }

    fn fixture_of(outcome: LocalInstallOutcome, roms: Vec<CatalogRom>) -> Fixture {
        let store = Arc::new(Store::default());
        let locator = Arc::new(Locator::default());
        let transfer = Arc::new(Transfer::default());
        let installer = Arc::new(Installer(outcome, Mutex::new(None)));
        let in_use = Arc::new(InUse::default());
        let service = DeliveryService::new(
            Arc::new(Catalog(roms)),
            store.clone(),
            Arc::new(Folders::default()),
            locator.clone(),
            transfer.clone(),
            installer.clone(),
            in_use.clone(),
        );
        Fixture {
            service,
            store,
            locator,
            transfer,
            installer,
            in_use,
        }
    }

    fn id(value: &str) -> DeliveryJobId {
        DeliveryJobId(value.to_owned())
    }

    fn now() -> String {
        "2026-10-07T21:00:00Z".to_owned()
    }

    #[test]
    fn an_update_downloads_the_newer_release_for_the_installed_work() {
        let installed = InstallationId("installation".into());
        let f = fixture_of(
            LocalInstallOutcome::Installed(installed.clone()),
            vec![
                rom(
                    "RJ00000101 (2026-11-12).zip",
                    "100",
                    'a',
                    "2026-11-12",
                    "1.11",
                ),
                rom(
                    "RJ00000101 (2026-12-01).zip",
                    "120",
                    'b',
                    "2026-12-01",
                    "1.12",
                ),
            ],
        );
        let update = GameUpdateRequest {
            installation_id: installed.clone(),
            keep_old: true,
        };

        // The release installed is the newest: there is nothing to update to.
        assert!(matches!(
            f.service.queue_update(
                "RJ00000101",
                "/games",
                "2026-12-01",
                update.clone(),
                id("none"),
                &now()
            ),
            Err(DeliveryError::Problem {
                problem: DeliveryProblem::NotInArchive,
                ..
            })
        ));
        assert!(f.store.0.lock().unwrap().is_empty());

        let job = f
            .service
            .queue_update(
                "RJ00000101",
                "/games",
                "2026-11-12",
                update.clone(),
                id("one"),
                &now(),
            )
            .unwrap();
        assert_eq!((job.version.as_str(), job.total_bytes()), ("1.12", 120));
        assert_eq!(job.update, Some(update.clone()));
        assert_eq!(job.installation_id, Some(installed.clone()));

        let done = f
            .service
            .run(&id("one"), &Control::never(), &Sink::default(), &now)
            .unwrap();
        assert_eq!(done.status, DeliveryStatus::Installed);
        assert_eq!(*f.installer.1.lock().unwrap(), Some(update));
    }

    #[test]
    fn free_space_is_told_only_for_a_chosen_folder_the_system_can_measure() {
        let f = fixture(LocalInstallOutcome::Installed(InstallationId(
            "installation".into(),
        )));
        assert_eq!(f.service.install_folder_free_space("linux").unwrap(), None);

        f.service
            .set_install_folder("linux", "/games", &now())
            .unwrap();
        assert_eq!(f.service.install_folder_free_space("linux").unwrap(), None);

        f.transfer
            .free
            .lock()
            .unwrap()
            .insert("/games".into(), 7_000);
        assert_eq!(
            f.service.install_folder_free_space("linux").unwrap(),
            Some(7_000)
        );
        assert_eq!(
            f.service.install_folder_free_space("windows").unwrap(),
            None
        );
    }

    #[test]
    fn a_queued_work_is_found_downloaded_and_installed() {
        let f = fixture(LocalInstallOutcome::Installed(InstallationId(
            "installation".into(),
        )));
        let job = f
            .service
            .queue("RJ00000101", "/games", id("one"), "2026-10-07T20:00:00Z")
            .unwrap();
        assert_eq!(
            (job.status, job.total_bytes()),
            (DeliveryStatus::Queued, 150)
        );
        // Asking again returns the same unfinished job.
        assert_eq!(
            f.service
                .queue("rj00000101", "/games", id("two"), "x")
                .unwrap()
                .id,
            id("one")
        );
        assert_eq!(f.service.next_queued().unwrap().unwrap().id, id("one"));

        let sink = Sink::default();
        let job = f
            .service
            .run(&id("one"), &Control::never(), &sink, &now)
            .unwrap();
        assert_eq!(job.status, DeliveryStatus::Installed);
        assert_eq!(
            job.installation_id,
            Some(InstallationId("installation".into()))
        );
        assert_eq!(job.received_bytes, 150);
        assert!(job.archives.iter().all(|archive| archive.complete));
        assert_eq!(
            job.archives[0].remote_path.as_deref(),
            Some("/dlsite/2025-11/RJ00000101.part1.exe")
        );
        assert_eq!(
            *f.transfer.fetched.lock().unwrap(),
            ["RJ00000101.part1.exe", "RJ00000101.part2.rar"]
        );
        assert_eq!(f.transfer.discarded.lock().unwrap().len(), 1);
        let phases: Vec<_> = sink
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|p| (p.phase, p.received_bytes))
            .collect();
        assert_eq!(
            phases,
            [
                (DeliveryPhase::Locating, 0),
                (DeliveryPhase::Receiving, 50),
                (DeliveryPhase::Verifying, 100),
                (DeliveryPhase::Receiving, 125),
                (DeliveryPhase::Verifying, 150),
                (DeliveryPhase::Installing, 0),
                (DeliveryPhase::Unpacking, 300),
            ]
        );
        // Starting, each finished volume and installing are announced, so the
        // interface never shows a running job as waiting.
        assert_eq!(
            *sink.1.lock().unwrap(),
            [
                DeliveryStatus::Downloading,
                DeliveryStatus::Downloading,
                DeliveryStatus::Downloading,
                DeliveryStatus::Installing,
            ]
        );
        assert!(f.service.next_queued().unwrap().is_none());
        f.service.remove(&id("one")).unwrap();
        assert!(f.service.jobs().unwrap().is_empty());
    }

    /// The add-on rule's answers for the work, one per question, the last
    /// one kept.
    struct Turns(Mutex<Vec<InstallTurn>>);

    impl Turns {
        fn of(turns: &[InstallTurn]) -> Arc<Self> {
            Arc::new(Self(Mutex::new(turns.to_vec())))
        }
    }

    impl AddonBases for Turns {
        fn bases_of(
            &self,
            _: &[String],
        ) -> Result<HashMap<String, crate::scan_findings::AddonBase>, CatalogError> {
            Ok(HashMap::new())
        }
        fn install_turn(&self, _: &str) -> InstallTurn {
            let mut turns = self.0.lock().unwrap();
            if turns.len() > 1 {
                turns.remove(0)
            } else {
                turns[0]
            }
        }
    }

    fn add_on(turns: &Arc<Turns>) -> Fixture {
        let mut f = fixture(LocalInstallOutcome::Installed(InstallationId(
            "installation".into(),
        )));
        f.service = f.service.with_addons(turns.clone());
        f.service
            .queue("RJ00000101", "/games", id("add-on"), "t")
            .unwrap();
        f
    }

    #[test]
    fn an_add_on_waits_while_its_base_installs_and_is_refused_without_one() {
        let turns = Turns::of(&[InstallTurn::Wait]);
        let f = add_on(&turns);
        assert!(f.service.next_queued().unwrap().is_none());

        *turns.0.lock().unwrap() = vec![InstallTurn::NeedsBase];
        assert_eq!(f.service.next_queued().unwrap().unwrap().id, id("add-on"));
        let job = f
            .service
            .run(&id("add-on"), &Control::never(), &Sink::default(), &now)
            .unwrap();
        assert_eq!(
            (job.status, job.problem),
            (DeliveryStatus::Failed, Some(DeliveryProblem::NeedsBase))
        );
        assert!(f.transfer.fetched.lock().unwrap().is_empty());

        *turns.0.lock().unwrap() = vec![InstallTurn::Go];
        f.service.resume(&id("add-on"), "t").unwrap();
        let job = f
            .service
            .run(&id("add-on"), &Control::never(), &Sink::default(), &now)
            .unwrap();
        assert_eq!(job.status, DeliveryStatus::Installed);
    }

    #[test]
    fn an_add_on_downloaded_before_its_base_ended_installs_without_downloading_again() {
        // The base is still installing when the download ends: it waits.
        let turns = Turns::of(&[InstallTurn::Go, InstallTurn::Wait]);
        let f = add_on(&turns);
        let job = f
            .service
            .run(&id("add-on"), &Control::never(), &Sink::default(), &now)
            .unwrap();
        assert_eq!(job.status, DeliveryStatus::Queued);
        assert!(job.archives.iter().all(|archive| archive.complete));

        // The base failed meanwhile: refused, the archives kept.
        *turns.0.lock().unwrap() = vec![InstallTurn::Go, InstallTurn::NeedsBase];
        let job = f
            .service
            .run(&id("add-on"), &Control::never(), &Sink::default(), &now)
            .unwrap();
        assert_eq!(job.problem, Some(DeliveryProblem::NeedsBase));
        assert!(job.archives.iter().all(|archive| archive.complete));

        // Installed later, Try again unpacks what was downloaded.
        *turns.0.lock().unwrap() = vec![InstallTurn::Go];
        f.service.resume(&id("add-on"), "t").unwrap();
        let job = f
            .service
            .run(&id("add-on"), &Control::never(), &Sink::default(), &now)
            .unwrap();
        assert_eq!(job.status, DeliveryStatus::Installed);
        assert_eq!(f.transfer.fetched.lock().unwrap().len(), 2);
    }

    #[test]
    fn an_update_is_not_held_to_the_add_on_rule() {
        let f = add_on(&Turns::of(&[InstallTurn::NeedsBase]));
        let mut job = f.service.find(&id("add-on")).unwrap();
        job.update = Some(GameUpdateRequest {
            installation_id: InstallationId("installation".into()),
            keep_old: false,
        });
        f.store.save_delivery_job(&job).unwrap();

        let job = f
            .service
            .run(&id("add-on"), &Control::never(), &Sink::default(), &now)
            .unwrap();
        assert_eq!(job.status, DeliveryStatus::Installed);
    }

    #[test]
    fn a_paused_job_resumes_where_it_stopped() {
        let f = fixture(LocalInstallOutcome::Installed(InstallationId("i".into())));
        f.service
            .queue("RJ00000101", "/games", id("one"), "t")
            .unwrap();
        // The first archive passes its checks; the second is paused.
        let control = Control {
            checks: AtomicUsize::new(0),
            after: 2,
            then: || DeliveryError::Paused,
        };
        let job = f
            .service
            .run(&id("one"), &control, &Sink::default(), &now)
            .unwrap();
        assert_eq!(job.status, DeliveryStatus::Paused);
        assert_eq!(
            (job.archives[0].complete, job.archives[1].complete),
            (true, false)
        );
        assert_eq!(job.received_bytes, 100);
        assert!(f.service.remove(&id("one")).is_err());

        // Running a paused job does nothing until it is resumed.
        assert_eq!(
            f.service
                .run(&id("one"), &Control::never(), &Sink::default(), &now)
                .unwrap()
                .status,
            DeliveryStatus::Paused
        );
        assert_eq!(
            f.service.resume(&id("one"), "t").unwrap().status,
            DeliveryStatus::Queued
        );
        let job = f
            .service
            .run(&id("one"), &Control::never(), &Sink::default(), &now)
            .unwrap();
        assert_eq!(job.status, DeliveryStatus::Installed);
        assert_eq!(
            *f.transfer.fetched.lock().unwrap(),
            ["RJ00000101.part1.exe", "RJ00000101.part2.rar"]
        );
        assert_eq!(
            f.locator.calls.load(Ordering::SeqCst),
            1,
            "located only once"
        );
    }

    #[test]
    fn problems_are_kept_and_a_retry_continues() {
        let f = fixture(LocalInstallOutcome::NeedsReview(
            InstallationId("i".into()),
            "the destination folder is occupied".into(),
        ));
        f.service
            .queue("RJ00000101", "/games", id("one"), "t")
            .unwrap();
        *f.transfer.fail_with.lock().unwrap() = Some(DeliveryProblem::Allowance);
        let job = f
            .service
            .run(&id("one"), &Control::never(), &Sink::default(), &now)
            .unwrap();
        assert_eq!(
            (job.status, job.problem),
            (DeliveryStatus::Failed, Some(DeliveryProblem::Allowance))
        );
        assert_eq!(f.service.resume(&id("one"), "t").unwrap().problem, None);
        let job = f
            .service
            .run(&id("one"), &Control::never(), &Sink::default(), &now)
            .unwrap();
        assert_eq!(job.status, DeliveryStatus::NeedsReview);
        assert_eq!(
            job.detail.as_deref(),
            Some("the destination folder is occupied")
        );
        // A package that needs review keeps nothing to discard yet.
        assert!(f.transfer.discarded.lock().unwrap().is_empty());
    }

    #[test]
    fn a_cancelled_download_is_gone_after_its_files() {
        let f = fixture(LocalInstallOutcome::Installed(InstallationId("i".into())));
        *f.transfer.watch.lock().unwrap() = Some(f.store.clone());
        f.service
            .queue("RJ00000101", "/games", id("one"), "t")
            .unwrap();
        let control = Control {
            checks: AtomicUsize::new(0),
            after: 1,
            then: || DeliveryError::Cancelled,
        };
        let job = f
            .service
            .run(&id("one"), &control, &Sink::default(), &now)
            .unwrap();
        assert_eq!(job.status, DeliveryStatus::Cancelled);
        assert!(f.store.0.lock().unwrap().is_empty());

        for status in [
            DeliveryStatus::Queued,
            DeliveryStatus::Paused,
            DeliveryStatus::Failed,
        ] {
            let mut job = f
                .service
                .queue("RJ00000101", "/games", id("two"), "u")
                .unwrap();
            job.status = status;
            job.received_bytes = 40;
            f.store.save_delivery_job(&job).unwrap();
            assert_eq!(
                f.service.cancel(&id("two"), "u").unwrap().status,
                DeliveryStatus::Cancelled
            );
            assert!(f.service.jobs().unwrap().is_empty());
            assert!(f.store.0.lock().unwrap().is_empty());
        }

        // The files go first, while the job is stored as cancelled.
        assert_eq!(f.transfer.discarded.lock().unwrap().len(), 4);
        assert_eq!(
            *f.transfer.stored_at_discard.lock().unwrap(),
            vec![vec![DeliveryStatus::Cancelled]; 4]
        );
        // The same work can be downloaded again at once.
        assert_eq!(
            f.service
                .queue("RJ00000101", "/games", id("three"), "v")
                .unwrap()
                .status,
            DeliveryStatus::Queued
        );
    }

    #[test]
    fn files_that_cannot_be_deleted_keep_the_download_with_the_reason() {
        let f = fixture(LocalInstallOutcome::Installed(InstallationId("i".into())));
        f.transfer.refuse_discard.store(true, Ordering::SeqCst);
        let mut job = f
            .service
            .queue("RJ00000101", "/games", id("one"), "t")
            .unwrap();
        job.status = DeliveryStatus::Paused;
        job.received_bytes = 100;
        job.archives[0].complete = true;
        f.store.save_delivery_job(&job).unwrap();

        match f.service.cancel(&id("one"), "u") {
            Err(DeliveryError::Problem { problem, .. }) => {
                assert_eq!(problem, DeliveryProblem::InstallFolder)
            }
            other => panic!("{other:?}"),
        }
        let kept = f.service.jobs().unwrap().remove(0);
        assert_eq!(
            (kept.status, kept.problem, kept.detail.as_deref()),
            (
                DeliveryStatus::Failed,
                Some(DeliveryProblem::InstallFolder),
                Some("a file is in use")
            )
        );
        // Resumed, it checks every archive again.
        assert_eq!(kept.received_bytes, 0);
        assert!(kept.archives.iter().all(|archive| !archive.complete));

        // Cancelled while it runs, it is kept the same way.
        f.service.resume(&id("one"), "v").unwrap();
        let control = Control {
            checks: AtomicUsize::new(0),
            after: 1,
            then: || DeliveryError::Cancelled,
        };
        let stopped = f
            .service
            .run(&id("one"), &control, &Sink::default(), &now)
            .unwrap();
        assert_eq!(stopped.status, DeliveryStatus::Failed);
        assert_eq!(f.store.0.lock().unwrap()[&id("one")], stopped);

        // Once the files can go, Cancel ends it.
        f.transfer.refuse_discard.store(false, Ordering::SeqCst);
        f.service.cancel(&id("one"), "w").unwrap();
        assert!(f.store.0.lock().unwrap().is_empty());
        assert_eq!(f.transfer.discarded.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_cancel_cut_short_ends_at_the_next_start() {
        let f = fixture(LocalInstallOutcome::Installed(InstallationId("i".into())));
        for (job, status) in [
            ("cut", DeliveryStatus::Cancelled),
            ("paused", DeliveryStatus::Paused),
        ] {
            let mut saved = f
                .service
                .queue("RJ00000101", "/games", id(job), "t")
                .unwrap();
            saved.status = status;
            f.store.save_delivery_job(&saved).unwrap();
        }
        // Not shown while it is on its way out.
        assert_eq!(
            f.service
                .jobs()
                .unwrap()
                .into_iter()
                .map(|job| job.id)
                .collect::<Vec<_>>(),
            [id("paused")]
        );

        assert_eq!(f.service.reconcile_after_restart("u").unwrap(), 0);
        assert_eq!(f.transfer.discarded.lock().unwrap().len(), 1);
        assert_eq!(
            f.store
                .0
                .lock()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
            [id("paused")]
        );

        // Files that still cannot be deleted at the start keep it, stopped.
        let held = DeliveryJob {
            id: id("held"),
            status: DeliveryStatus::Cancelled,
            ..f.store.0.lock().unwrap()[&id("paused")].clone()
        };
        f.store.save_delivery_job(&held).unwrap();
        f.transfer.refuse_discard.store(true, Ordering::SeqCst);
        f.service.reconcile_after_restart("v").unwrap();
        assert_eq!(
            f.store.0.lock().unwrap()[&id("held")].status,
            DeliveryStatus::Failed
        );
    }

    #[test]
    fn the_install_folder_is_kept_and_interrupted_jobs_continue() {
        let f = fixture(LocalInstallOutcome::Installed(InstallationId("i".into())));
        assert_eq!(f.service.install_folder("linux").unwrap(), None);
        f.service
            .set_install_folder("linux", "/games", "t")
            .unwrap();
        assert_eq!(
            f.service.install_folder("linux").unwrap().as_deref(),
            Some("/games")
        );

        f.service
            .queue("RJ00000101", "/games", id("one"), "t")
            .unwrap();
        let mut job = f.store.0.lock().unwrap()[&id("one")].clone();
        job.status = DeliveryStatus::Downloading;
        f.store.save_delivery_job(&job).unwrap();
        assert_eq!(f.service.reconcile_after_restart("u").unwrap(), 1);
        assert_eq!(f.service.next_queued().unwrap().unwrap().id, id("one"));
    }

    #[test]
    fn unknown_works_and_missing_folders_are_refused() {
        let f = fixture(LocalInstallOutcome::Installed(InstallationId("i".into())));
        for (code, folder, expected) in [
            ("RJ999", "/games", DeliveryProblem::NotInArchive),
            ("../RJ1", "/games", DeliveryProblem::NotInArchive),
            ("RJ00000101", " ", DeliveryProblem::InstallFolder),
        ] {
            match f.service.queue(code, folder, id("x"), "t") {
                Err(DeliveryError::Problem { problem, .. }) => assert_eq!(problem, expected),
                other => panic!("{code}: {other:?}"),
            }
        }
        assert!(f.service.jobs().unwrap().is_empty());
    }

    /// The Library's records: installations, and the packages unpacked for
    /// them.
    #[derive(Default)]
    struct Library {
        installations: Mutex<BTreeMap<InstallationId, Installation>>,
        unpacked: Mutex<BTreeMap<InstallationId, PreparedPackageInstallation>>,
        unreadable: AtomicBool,
    }

    impl Library {
        fn holds(&self, installation: Installation, unpacked: Option<PreparedPackageInstallation>) {
            let id = installation.id.clone();
            self.installations
                .lock()
                .unwrap()
                .insert(id.clone(), installation);
            let mut packages = self.unpacked.lock().unwrap();
            match unpacked {
                Some(prepared) => packages.insert(id, prepared),
                None => packages.remove(&id),
            };
        }
    }

    impl InstallationStore for Library {
        fn create(&self, _: &Installation) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }
        fn create_or_refresh(
            &self,
            _: &Installation,
        ) -> Result<Installation, InstallationLibraryError> {
            unreachable!()
        }
        fn read(
            &self,
            id: &InstallationId,
        ) -> Result<Option<Installation>, InstallationLibraryError> {
            if self.unreadable.load(Ordering::SeqCst) {
                return Err(InstallationLibraryError::persistence("locked"));
            }
            Ok(self.installations.lock().unwrap().get(id).cloned())
        }
        fn list(&self) -> Result<Vec<Installation>, InstallationLibraryError> {
            if self.unreadable.load(Ordering::SeqCst) {
                return Err(InstallationLibraryError::persistence("locked"));
            }
            Ok(self
                .installations
                .lock()
                .unwrap()
                .values()
                .cloned()
                .collect())
        }
        fn replace_detection(
            &self,
            _: &InstallationId,
            _: &InstallationDetection,
            _: InstallationStatus,
            _: &str,
        ) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }
        fn replace_overrides(
            &self,
            _: &InstallationId,
            _: &InstallationOverrides,
            _: InstallationStatus,
            _: &str,
        ) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }
    }

    impl PackagePreparationStore for Library {
        fn read_prepared_package(
            &self,
            id: &InstallationId,
        ) -> Result<Option<PreparedPackageInstallation>, PackagePreparationError> {
            Ok(self.unpacked.lock().unwrap().get(id).cloned())
        }
        fn save_prepared_package(
            &self,
            _: &PreparedPackageInstallation,
        ) -> Result<(), PackagePreparationError> {
            unreachable!()
        }
    }

    fn stopped_for_review(job: &str, installation: &InstallationId) -> DeliveryJob {
        DeliveryJob {
            id: id(job),
            work_code: "RJ00000101".into(),
            release_date: "2025-11-07".into(),
            version: String::new(),
            update_date: String::new(),
            archives: Vec::new(),
            install_folder: "/games".into(),
            status: DeliveryStatus::NeedsReview,
            received_bytes: 0,
            problem: None,
            detail: Some("the launcher could not tell which program starts this work".into()),
            installation_id: Some(installation.clone()),
            update: None,
            own_folder: false,
            reading: None,
            created_at: now(),
            updated_at: now(),
        }
    }

    #[test]
    fn a_review_finished_in_the_library_shows_the_download_installed() {
        let library = Library::default();
        let (mut installation, unpacked) = archive(&["Game.exe"]);
        let job = stopped_for_review("one", &installation.id);
        let shown =
            |library: &Library| as_the_library_sees(vec![job.clone()], library, library).remove(0);

        // Unpacked, but the player has not reviewed it yet.
        installation.overrides.reviewed_at = None;
        library.holds(installation.clone(), Some(unpacked.clone()));
        assert_eq!(shown(&library), job);

        // Reviewed, and what was saved still needs something.
        installation.overrides.reviewed_at = Some(now());
        installation.status = InstallationStatus::NeedsReview;
        library.holds(installation.clone(), Some(unpacked.clone()));
        assert_eq!(shown(&library), job);

        // Reviewed and ready, but the archive is not unpacked: the Library
        // says the work is not installed.
        installation.status = InstallationStatus::Ready;
        library.holds(installation.clone(), None);
        assert_eq!(shown(&library), job);

        library.holds(installation.clone(), Some(unpacked.clone()));
        assert_eq!(
            shown(&library),
            DeliveryJob {
                status: DeliveryStatus::Installed,
                detail: None,
                ..job.clone()
            }
        );

        // The review undone asks for it again.
        installation.status = InstallationStatus::NeedsReview;
        library.holds(installation.clone(), Some(unpacked.clone()));
        assert_eq!(shown(&library), job);

        // A Library that cannot be read, and a work removed from it, show
        // the job as it is stored.
        installation.status = InstallationStatus::Ready;
        library.holds(installation, Some(unpacked));
        library.unreadable.store(true, Ordering::SeqCst);
        assert_eq!(shown(&library), job);
        library.unreadable.store(false, Ordering::SeqCst);
        library.installations.lock().unwrap().clear();
        assert_eq!(shown(&library), job);
    }

    #[test]
    fn only_a_download_that_stopped_for_a_review_is_shown_as_the_library_sees_it() {
        let library = Library::default();
        let (installation, unpacked) = archive(&["Game.exe"]);
        let ready = installation.id.clone();
        library.holds(installation, Some(unpacked));
        let update = DeliveryJob {
            update: Some(GameUpdateRequest {
                installation_id: ready.clone(),
                keep_old: false,
            }),
            ..stopped_for_review("update", &ready)
        };
        let unknown = DeliveryJob {
            installation_id: None,
            ..stopped_for_review("unknown", &ready)
        };
        let others = [
            DeliveryStatus::Queued,
            DeliveryStatus::Downloading,
            DeliveryStatus::Installing,
            DeliveryStatus::Paused,
            DeliveryStatus::Installed,
            DeliveryStatus::Failed,
            DeliveryStatus::Cancelled,
        ]
        .map(|status| DeliveryJob {
            status,
            ..stopped_for_review(&format!("{status:?}"), &ready)
        });
        let jobs = [update, unknown]
            .into_iter()
            .chain(others)
            .collect::<Vec<_>>();
        assert_eq!(as_the_library_sees(jobs.clone(), &library, &library), jobs);
    }

    /// Writes archives to disk, and removes a staging folder the way the
    /// real transfer does: only a work's folder directly inside the staging
    /// folder.
    #[derive(Default)]
    struct DiskTransfer {
        discarded: Mutex<Vec<String>>,
    }

    impl DeliveryTransfer for DiskTransfer {
        fn fetch(
            &self,
            archive: &DeliveryArchive,
            folder: &str,
            control: &dyn DeliveryControl,
            progress: &mut dyn FnMut(DeliveryPhase, u64),
        ) -> Result<(), DeliveryError> {
            control.check()?;
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(Path::new(folder).join(&archive.file_name), b"archive").unwrap();
            progress(DeliveryPhase::Verifying, archive.size);
            Ok(())
        }
        fn clear(
            &self,
            folder: &str,
            keep: &[DeliveryArchive],
            in_use: &[String],
        ) -> Result<bool, DeliveryError> {
            let folder = Path::new(folder);
            let staging = folder.parent().unwrap();
            assert_eq!(
                staging.file_name(),
                Some(std::ffi::OsStr::new(STAGING_FOLDER))
            );
            if keep.is_empty() {
                self.discarded
                    .lock()
                    .unwrap()
                    .push(folder.to_string_lossy().into_owned());
            }
            let mut shared = false;
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if in_use.iter().any(|used| path.starts_with(used)) {
                    shared = true;
                } else if !keep
                    .iter()
                    .any(|archive| entry.file_name() == *archive.file_name)
                {
                    std::fs::remove_file(&path).unwrap();
                }
            }
            std::fs::remove_dir(folder).ok();
            std::fs::remove_dir(staging).ok();
            Ok(shared)
        }
    }

    /// Answers each install with the next outcome it was given.
    struct Outcomes(Mutex<Vec<LocalInstallOutcome>>);

    impl LocalInstaller for Outcomes {
        fn install(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: &[DeliveryArchive],
            _: Option<&GameUpdateRequest>,
            _: &dyn JobReading,
            _: &dyn DeliveryControl,
            _: InstallProgress<'_>,
        ) -> Result<LocalInstallOutcome, DeliveryError> {
            Ok(self.0.lock().unwrap().remove(0))
        }
    }

    #[test]
    fn no_cleanup_touches_the_files_of_a_download_reviewed_later() {
        let root = tempfile::tempdir().unwrap();
        let games = root.path().join("games");
        let work = games.join("Work");
        std::fs::create_dir_all(work.join("save")).unwrap();
        std::fs::write(work.join("Game.exe"), b"game").unwrap();
        std::fs::write(work.join("save").join("file1.sav"), b"save").unwrap();
        let untouched = || {
            assert_eq!(std::fs::read(work.join("Game.exe")).unwrap(), b"game");
            assert_eq!(
                std::fs::read(work.join("save").join("file1.sav")).unwrap(),
                b"save"
            );
        };
        let install = games.to_string_lossy().into_owned();
        let (mut installation, mut unpacked) = archive(&["Game.exe"]);
        installation.overrides.reviewed_at = None;
        unpacked.destination_root = work.to_string_lossy().into_owned();
        let library = Arc::new(Library::default());
        library.holds(installation.clone(), Some(unpacked.clone()));
        let store = Arc::new(Store::default());
        let transfer = Arc::new(DiskTransfer::default());
        let service = DeliveryService::new(
            Arc::new(Catalog(vec![rom("RJ00000101.zip", "100", 'a', "", "")])),
            store.clone(),
            Arc::new(Folders::default()),
            Arc::new(Locator::default()),
            transfer.clone(),
            Arc::new(Outcomes(Mutex::new(vec![
                LocalInstallOutcome::NeedsReview(
                    installation.id.clone(),
                    "the launcher could not tell which program starts this work".into(),
                ),
                LocalInstallOutcome::NeedsReview(
                    InstallationId("second".into()),
                    "the destination folder is taken".into(),
                ),
                LocalInstallOutcome::Installed(InstallationId("third".into())),
            ]))),
            Arc::new(LibraryStagedFiles::new(library.clone(), library.clone())),
        );
        let shown = |job: &str| {
            as_the_library_sees(service.jobs().unwrap(), library.as_ref(), library.as_ref())
                .into_iter()
                .find(|shown| shown.id == id(job))
                .map(|shown| shown.status)
        };
        let download = |job: &str, control: &dyn DeliveryControl| {
            service
                .queue("RJ00000101", &install, id(job), &now())
                .unwrap();
            service
                .run(&id(job), control, &Sink::default(), &now)
                .unwrap()
                .status
        };

        assert_eq!(
            download("first", &Control::never()),
            DeliveryStatus::NeedsReview
        );
        assert_eq!(shown("first"), Some(DeliveryStatus::NeedsReview));

        // The player finishes Set up.
        installation.overrides.reviewed_at = Some(now());
        library.holds(installation, Some(unpacked));
        assert_eq!(shown("first"), Some(DeliveryStatus::Installed));
        assert_eq!(
            store.0.lock().unwrap()[&id("first")].status,
            DeliveryStatus::NeedsReview
        );
        untouched();

        // A restart.
        assert_eq!(service.reconcile_after_restart(&now()).unwrap(), 0);
        assert_eq!(shown("first"), Some(DeliveryStatus::Installed));
        untouched();

        // The same work downloaded again: stopped for a review, installed,
        // cancelled while it waits, and cancelled while it runs.
        assert_eq!(
            download("second", &Control::never()),
            DeliveryStatus::NeedsReview
        );
        untouched();
        assert_eq!(
            download("third", &Control::never()),
            DeliveryStatus::Installed
        );
        untouched();
        service
            .queue("RJ00000101", &install, id("fourth"), &now())
            .unwrap();
        assert_eq!(
            service.cancel(&id("fourth"), &now()).unwrap().status,
            DeliveryStatus::Cancelled
        );
        untouched();
        let stop = Control {
            checks: AtomicUsize::new(0),
            after: 1,
            then: || DeliveryError::Cancelled,
        };
        assert_eq!(download("fifth", &stop), DeliveryStatus::Cancelled);
        untouched();
        assert_eq!(shown("first"), Some(DeliveryStatus::Installed));

        // Remove from list, then Clear list, which keeps the rows that still
        // need a review.
        service.remove(&id("first")).unwrap();
        untouched();
        for job in as_the_library_sees(service.jobs().unwrap(), library.as_ref(), library.as_ref())
        {
            if job.status != DeliveryStatus::NeedsReview {
                service.remove(&job.id).unwrap();
            }
        }
        untouched();
        assert_eq!(
            service
                .jobs()
                .unwrap()
                .into_iter()
                .map(|job| job.id)
                .collect::<Vec<_>>(),
            [id("second")]
        );

        // Only the work's staging folder was ever removed.
        let staging = staging_folder(&install, "RJ00000101");
        assert_eq!(
            *transfer.discarded.lock().unwrap(),
            vec![staging.clone(); 3]
        );
        assert!(!Path::new(&staging).exists());
        assert!(work.join("Game.exe").exists());
    }

    #[test]
    fn the_library_names_what_it_uses_in_staging_folders() {
        let staging = staging_folder("/games", "RJ00000001");
        let library = Arc::new(Library::default());
        let in_use = LibraryStagedFiles::new(library.clone(), library.clone());
        let installation = |name: &str, root: &str| {
            let (mut installation, prepared) = archive(&["Game.exe"]);
            installation.id = InstallationId(name.to_owned());
            installation.root_path = root.to_owned();
            let prepared = PreparedPackageInstallation {
                installation_id: installation.id.clone(),
                ..prepared
            };
            (installation, prepared)
        };

        // Unpacked from a download, its archives deleted: nothing in staging.
        let (done, mut unpacked) = installation("done", &staging);
        unpacked.sources_deleted = true;
        library.holds(done, Some(unpacked));
        assert!(in_use.staged_files_in_use(None).unwrap().is_empty());

        // A download whose unpack failed: its archives are its content.
        let (review, _) = installation("review", &format!("{staging}-a"));
        library.holds(review, None);
        // Unpacked from the Library with its archives kept for Repair.
        let (kept, unpacked) = installation("kept", &format!("{staging}-b"));
        library.holds(kept, Some(unpacked));
        // Unpacked into a staging folder, its archives gone.
        let (inside, mut unpacked) = installation("inside", "/elsewhere");
        unpacked.sources_deleted = true;
        unpacked.destination_root = format!("{staging}-c/Work");
        library.holds(inside, Some(unpacked));
        // Added from a folder above the staging folder.
        let (above, mut unpacked) = installation("above", "/games");
        unpacked.source_set.volumes = vec![SourceArtifact {
            relative_path: path(".dla-downloads/RJ00000001-d/RJ00000001.zip"),
            ..above.detection.package_inspection.clone().unwrap().source
        }];
        let mut above = above;
        above.detection.content_items = ["Game/readme.txt", ".DLA-Downloads/RJ00000001-e/Data.bin"]
            .into_iter()
            .map(|file| ContentItem {
                relative_path: path(file),
                path_key: file.to_ascii_lowercase(),
                media_type: MediaType::Unknown,
                size_bytes: None,
                modified_at: None,
                confidence: InferenceConfidence::High,
                reason_codes: Vec::new(),
            })
            .collect();
        library.holds(above, Some(unpacked));

        let mut used = in_use.staged_files_in_use(None).unwrap();
        used.sort();
        let under = |relative: &str| {
            Path::new("/games")
                .join(relative)
                .to_string_lossy()
                .into_owned()
        };
        let mut expected = vec![
            format!("{staging}-a"),
            format!("{staging}-b"),
            format!("{staging}-c/Work"),
            under(".dla-downloads/RJ00000001-d/RJ00000001.zip"),
            under(".DLA-Downloads/RJ00000001-e/Data.bin"),
        ];
        expected.sort();
        assert_eq!(used, expected);

        // A job's own entry leaves out its archives and their folder, never
        // a folder it was unpacked into.
        let without = |own: &str| {
            let mut used = in_use
                .staged_files_in_use(Some(&InstallationId(own.to_owned())))
                .unwrap();
            used.sort();
            used
        };
        assert_eq!(
            without("review"),
            expected
                .iter()
                .filter(|path| **path != format!("{staging}-a"))
                .cloned()
                .collect::<Vec<_>>()
        );
        assert_eq!(without("inside"), expected);

        // The entry a job read from its folder and never unpacked, found at
        // or after the time the job was queued.
        let found = |folder: &str, since: &str| in_use.reading_in(folder, since).unwrap();
        assert_eq!(
            found(&format!("{staging}-a"), "2026-12-10T00:00:00Z"),
            Some(InstallationId("review".to_owned()))
        );
        assert_eq!(found(&format!("{staging}-a"), "2026-12-12T00:00:00Z"), None);
        assert_eq!(found(&format!("{staging}-b"), "2026-12-10T00:00:00Z"), None);

        library.unreadable.store(true, Ordering::SeqCst);
        assert!(matches!(
            in_use.staged_files_in_use(None),
            Err(DeliveryError::Persistence(_))
        ));
    }

    #[test]
    fn a_download_takes_a_folder_of_its_own_while_the_library_uses_the_usual_one() {
        let f = fixture(LocalInstallOutcome::Installed(InstallationId("i".into())));
        let usual = staging_folder("/games", "RJ00000101");
        let own = |job: &str| format!("{usual}-{job}");
        *f.in_use.paths.lock().unwrap() = vec![usual.clone()];

        // Installed.
        f.service
            .queue("RJ00000101", "/games", id("one"), "t")
            .unwrap();
        let done = f
            .service
            .run(&id("one"), &Control::never(), &Sink::default(), &now)
            .unwrap();
        assert_eq!(done.status, DeliveryStatus::Installed);
        assert!(done.own_folder);
        assert_eq!(
            *f.transfer.moved.lock().unwrap(),
            [(usual.clone(), own("one"))]
        );
        assert!(
            f.transfer
                .fetched_into
                .lock()
                .unwrap()
                .iter()
                .all(|folder| *folder == own("one"))
        );
        assert_eq!(*f.transfer.discarded.lock().unwrap(), [own("one")]);

        // Cancelled while it waits: it never ran, so its usual folder is
        // cleared, sparing what the Library uses.
        f.service
            .queue("RJ00000101", "/games", id("two"), "u")
            .unwrap();
        f.service.cancel(&id("two"), "u").unwrap();
        // Cancelled while it runs, and cut short by a closed launcher.
        f.service
            .queue("RJ00000101", "/games", id("three"), "v")
            .unwrap();
        let control = Control {
            checks: AtomicUsize::new(0),
            after: 1,
            then: || DeliveryError::Cancelled,
        };
        let stopped = f
            .service
            .run(&id("three"), &control, &Sink::default(), &now)
            .unwrap();
        assert_eq!(stopped.status, DeliveryStatus::Cancelled);
        let mut cut = f
            .service
            .queue("RJ00000101", "/games", id("four"), "w")
            .unwrap();
        cut.own_folder = true;
        cut.status = DeliveryStatus::Cancelled;
        f.store.save_delivery_job(&cut).unwrap();
        f.service.reconcile_after_restart("x").unwrap();

        assert_eq!(
            *f.transfer.discarded.lock().unwrap(),
            [own("one"), usual.clone(), own("three"), own("four")]
        );
        assert_eq!(
            f.store
                .0
                .lock()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
            [id("one")]
        );

        // A job stored before there was a choice keeps the usual folder.
        *f.in_use.paths.lock().unwrap() = Vec::new();
        let mut paused = f
            .service
            .queue("RJ00000101", "/games", id("five"), "y")
            .unwrap();
        paused.status = DeliveryStatus::Paused;
        let stored = serde_json::to_value(&paused).unwrap();
        assert!(stored.get("ownFolder").is_none());
        f.store
            .save_delivery_job(&serde_json::from_value(stored).unwrap())
            .unwrap();
        f.service.resume(&id("five"), "z").unwrap();
        f.service
            .run(&id("five"), &Control::never(), &Sink::default(), &now)
            .unwrap();
        assert_eq!(f.transfer.fetched_into.lock().unwrap().last(), Some(&usual));
    }

    #[test]
    fn nothing_is_deleted_while_the_library_cannot_be_read() {
        let f = fixture(LocalInstallOutcome::Installed(InstallationId("i".into())));
        f.in_use.unreadable.store(true, Ordering::SeqCst);
        f.service
            .queue("RJ00000101", "/games", id("one"), "t")
            .unwrap();
        let stopped = f
            .service
            .run(&id("one"), &Control::never(), &Sink::default(), &now)
            .unwrap();
        assert_eq!(
            (stopped.status, stopped.problem),
            (DeliveryStatus::Failed, Some(DeliveryProblem::Unavailable))
        );
        assert!(f.transfer.fetched.lock().unwrap().is_empty());

        assert!(f.service.cancel(&id("one"), "u").is_err());
        let kept = f.service.jobs().unwrap().remove(0);
        assert_eq!(
            (kept.status, kept.problem),
            (DeliveryStatus::Failed, Some(DeliveryProblem::Unavailable))
        );
        assert!(f.transfer.tidied.lock().unwrap().is_empty());
        assert!(f.transfer.discarded.lock().unwrap().is_empty());

        f.in_use.unreadable.store(false, Ordering::SeqCst);
        f.service.cancel(&id("one"), "v").unwrap();
        assert!(f.service.jobs().unwrap().is_empty());
    }

    #[test]
    fn a_job_keeps_the_entry_its_reading_made_and_goes_on_with_it() {
        let store = Arc::new(Store::default());
        let in_use = Arc::new(InUse::default());
        let installer = Arc::new(ReadingInstaller {
            store: store.clone(),
            then: Mutex::new(vec![
                Err(DeliveryError::Paused),
                Ok(LocalInstallOutcome::Installed(InstallationId(
                    "read".into(),
                ))),
                Err(DeliveryError::Paused),
                Err(DeliveryError::Paused),
                Err(DeliveryError::Paused),
                Err(DeliveryError::Paused),
            ]),
            made: Mutex::new(Vec::new()),
            cut_short: Mutex::new(Vec::new()),
            stuck: AtomicBool::new(false),
        });
        let transfer = Arc::new(Transfer::default());
        let service = DeliveryService::new(
            Arc::new(Catalog(vec![rom("RJ00000101.zip", "100", 'a', "", "")])),
            store.clone(),
            Arc::new(Folders::default()),
            Arc::new(Locator::default()),
            transfer.clone(),
            installer.clone(),
            in_use.clone(),
        );
        let read = InstallationId("read".into());
        let run = |job: &str| {
            service
                .run(&id(job), &Control::never(), &Sink::default(), &now)
                .unwrap()
        };

        // Paused while it unpacks, then resumed: the same entry goes on.
        service
            .queue("RJ00000101", "/games", id("one"), "t")
            .unwrap();
        let paused = run("one");
        assert_eq!(
            (paused.status, paused.reading.as_ref()),
            (DeliveryStatus::Paused, Some(&read))
        );
        assert_eq!(
            store.0.lock().unwrap()[&id("one")].reading,
            Some(read.clone())
        );
        service.resume(&id("one"), "u").unwrap();
        assert_eq!(run("one").status, DeliveryStatus::Installed);
        assert_eq!(*installer.made.lock().unwrap(), [None, Some(read.clone())]);
        assert_eq!(transfer.fetched.lock().unwrap().len(), 1);
        // The tidy of the second run left the entry's own archives to it;
        // every deletion asked about everything.
        assert!(
            in_use
                .excepted
                .lock()
                .unwrap()
                .contains(&Some(read.clone()))
        );
        assert!(in_use.forgotten.lock().unwrap().is_empty());

        // Cancelled once its reading made an entry: what its unpack left
        // goes, then the entry.
        service
            .queue("RJ00000101", "/games", id("two"), "v")
            .unwrap();
        run("two");
        service.cancel(&id("two"), "w").unwrap();
        assert_eq!(
            *installer.cut_short.lock().unwrap(),
            [("/games".to_owned(), Some(read.clone()))]
        );
        assert_eq!(
            *in_use.forgotten.lock().unwrap(),
            std::slice::from_ref(&read)
        );
        assert!(!store.0.lock().unwrap().contains_key(&id("two")));

        // When that cannot go, the job stays, stopped with the reason, and
        // so do the entry and its archives.
        service
            .queue("RJ00000101", "/games", id("stuck"), "v")
            .unwrap();
        run("stuck");
        installer.stuck.store(true, Ordering::SeqCst);
        assert!(service.cancel(&id("stuck"), "w").is_err());
        let stuck = store.0.lock().unwrap()[&id("stuck")].clone();
        assert_eq!(
            (stuck.status, stuck.problem),
            (DeliveryStatus::Failed, Some(DeliveryProblem::InstallFolder))
        );
        assert_eq!(in_use.forgotten.lock().unwrap().len(), 1);
        installer.stuck.store(false, Ordering::SeqCst);
        service.cancel(&id("stuck"), "w").unwrap();
        assert_eq!(in_use.forgotten.lock().unwrap().len(), 2);

        // A job stored before jobs kept their entry, paused once its archives
        // were in, takes the entry read from its folder since it was queued.
        let mut legacy = service
            .queue("RJ00000101", "/games", id("three"), "x")
            .unwrap();
        legacy.status = DeliveryStatus::Paused;
        for archive in &mut legacy.archives {
            archive.complete = true;
            archive.remote_path = Some("/dlsite/RJ00000101.zip".into());
        }
        store.save_delivery_job(&legacy).unwrap();
        let earlier = InstallationId("earlier".into());
        *in_use.found.lock().unwrap() = Some(earlier.clone());
        service.resume(&id("three"), "y").unwrap();
        run("three");
        assert_eq!(
            in_use.looked_in.lock().unwrap().last(),
            Some(&(staging_folder("/games", "RJ00000101"), "x".to_owned()))
        );
        assert_eq!(
            store.0.lock().unwrap()[&id("three")].reading,
            Some(earlier.clone())
        );
        assert_eq!(
            installer.made.lock().unwrap().last(),
            Some(&Some(earlier.clone()))
        );
        service.cancel(&id("three"), "z").unwrap();

        // Unless another download names that entry: then it is not the job's.
        let reviewed = DeliveryJob {
            id: id("reviewed"),
            status: DeliveryStatus::NeedsReview,
            installation_id: Some(earlier.clone()),
            ..legacy.clone()
        };
        store.save_delivery_job(&reviewed).unwrap();
        let other = DeliveryJob {
            id: id("four"),
            ..legacy
        };
        store.save_delivery_job(&other).unwrap();
        service.resume(&id("four"), "y").unwrap();
        run("four");
        assert_eq!(store.0.lock().unwrap()[&id("four")].reading, Some(read));
        assert_eq!(installer.made.lock().unwrap().last(), Some(&None));
    }
}
