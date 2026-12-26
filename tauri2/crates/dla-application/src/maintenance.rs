use std::{collections::HashSet, path::Path, sync::Arc};

use dla_detection::{MediaClassificationRequest, classify_media};
use dla_domain::{
    fix::{AppliedFixFile, FixFileChange},
    installation::{
        Installation, InstallationId, InstallationPlatform, InstallationStatus, RelativePath,
    },
    maintenance::{
        ExpectedInstallationFile, FileNameFix, FileNameReport, FilesystemHealthSnapshot,
        InstallationHealthIssue, InstallationHealthIssueKind, InstallationHealthReport,
        InstallationHealthState, InstallationInventoryEntry, LibraryFileNameReport,
        MaintenanceCleanupReport,
    },
    package::{PackageManifest, PackagePreparationProgress, PreparedPackageInstallation},
    scanner::{
        ScanEntry, ScanEntryId, ScanEntryKind, ScanEntryPresence, ScanRootId, ScanSessionId,
    },
    translation::{GameFileChange, GameFileChangeKind},
};
use thiserror::Error;

use crate::{
    addons::AddonWorks,
    installation::{InstallationLibrary, InstallationLibraryError, InstallationStore},
    launch::FixAtStart,
    package_inspection::{PackageManifestError, PackageManifestReader},
    package_preparation::{
        PackageDestinationConflictPolicy, PackageInstallExecution, PackageInstaller,
        PackagePreparationCancellationToken, PackagePreparationError,
        PackagePreparationProgressSink, PackagePreparationStore, SetupUnpack, UnpackedFileStore,
    },
    start_program::{StartFiles, effective_start},
};

#[derive(Debug, Error)]
pub enum LibraryMaintenanceError {
    #[error("installation was not found: {0}")]
    NotFound(String),
    #[error("installation is currently in use")]
    InstallationInUse,
    #[error("installation is not managed by DLA Launcher")]
    NotManaged,
    #[error("the original package source is unavailable, so this installation cannot be repaired")]
    SourceUnavailable,
    #[error("the selected folder does not belong to this installation: {0}")]
    InvalidLocation(String),
    #[error("library maintenance adapter failed: {0}")]
    Adapter(String),
    #[error("library maintenance persistence failed: {0}")]
    Persistence(String),
    #[error(transparent)]
    Library(#[from] InstallationLibraryError),
    #[error(transparent)]
    Preparation(#[from] PackagePreparationError),
    #[error(transparent)]
    Manifest(#[from] PackageManifestError),
}

impl LibraryMaintenanceError {
    pub fn adapter(error: impl std::fmt::Display) -> Self {
        Self::Adapter(error.to_string())
    }

    pub fn persistence(error: impl std::fmt::Display) -> Self {
        Self::Persistence(error.to_string())
    }
}

pub trait LibraryMaintenanceStore: Send + Sync {
    fn read_installation_health(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Option<InstallationHealthReport>, LibraryMaintenanceError>;

    fn read_installation_healths(
        &self,
        installation_ids: &[InstallationId],
    ) -> Result<Vec<InstallationHealthReport>, LibraryMaintenanceError> {
        installation_ids
            .iter()
            .map(|id| self.read_installation_health(id))
            .filter_map(Result::transpose)
            .collect()
    }

    fn save_installation_health(
        &self,
        report: &InstallationHealthReport,
    ) -> Result<(), LibraryMaintenanceError>;

    fn replace_installation_root(
        &self,
        installation_id: &InstallationId,
        root_path: &str,
        updated_at: &str,
    ) -> Result<(), LibraryMaintenanceError>;

    fn remove_installation(
        &self,
        installation_id: &InstallationId,
    ) -> Result<(), LibraryMaintenanceError>;

    /// Removes the installation, in one step with the check, while it is
    /// only what a scan read: never unpacked, its overrides as a scan leaves
    /// them, and no other record of it, such as play time, options, saves,
    /// translations, cheats or fixes. Returns whether it went.
    fn remove_unused_reading(
        &self,
        _installation_id: &InstallationId,
    ) -> Result<bool, LibraryMaintenanceError> {
        Ok(false)
    }

    /// Whether the game or a medium is in use, or a fix is being applied to
    /// or undone from the installation.
    fn installation_is_active(
        &self,
        installation_id: &InstallationId,
    ) -> Result<bool, LibraryMaintenanceError>;

    /// Whether a fix is being applied to or undone from the installation.
    fn installation_fix_changing(
        &self,
        installation_id: &InstallationId,
    ) -> Result<bool, LibraryMaintenanceError>;
}

/// What the launcher put into installations, a fix (ADR 0094) or add-ons
/// (ADR 0120), as maintenance meets it.
pub trait InstallationFixes: Send + Sync {
    /// Takes the folder aside of a fix applied to the installation along,
    /// when its folder was moved from `from_root` to `to_root`. An error
    /// leaves the fix applied, with Undo unable to find the originals.
    fn relocated(
        &self,
        installation_id: &InstallationId,
        from_root: &str,
        to_root: &str,
    ) -> Result<(), String>;

    /// The files written by the fix applied to the release the package
    /// unpacked; none for a record of another release.
    fn written(
        &self,
        prepared: &PreparedPackageInstallation,
    ) -> Result<Vec<AppliedFixFile>, String>;

    /// After Repair rebuilt the folder from the package, which has none of
    /// the fix's files: the record and the folder aside go.
    fn repaired(&self, installation_id: &InstallationId, root: &str) -> Result<(), String>;

    /// After Uninstall deleted the folder: its folder aside goes too. The
    /// record goes with the installation; a folder aside left behind is
    /// deleted by the start-up cleanup.
    fn uninstalled(&self, installation_id: &InstallationId, root: &str);
}

/// Files the launcher itself added to or changed in a game to translate it.
/// The file check counts neither as damage.
pub trait LauncherFileChanges: Send + Sync {
    fn launcher_file_changes(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<GameFileChange>, LibraryMaintenanceError>;
}

/// File names an older install read wrongly: the ZIP stored Japanese names
/// in Shift-JIS, and they were read as CP437.
pub trait InstalledFileNames: Send + Sync {
    /// The files under `root` with such a name, and the name they should have.
    fn find(&self, root: &str) -> Result<Vec<FileNameFix>, LibraryMaintenanceError>;

    /// Renames the files, all or none, and removes the folders left empty.
    fn fix(&self, root: &str, fixes: &[FileNameFix]) -> Result<(), LibraryMaintenanceError>;

    /// What a path the launcher stored becomes, when it has such a name.
    fn fixed_path(&self, path: &str) -> Option<String>;
}

/// Everything the launcher stored that names a path inside a work: the file
/// list and start-file choices found in it, the chosen start file, the
/// install's folders, reading and listening progress, launches and
/// translations.
pub trait InstalledPathStore: Send + Sync {
    fn rename_paths(
        &self,
        installation_id: &InstallationId,
        rename: &dyn Fn(&str) -> Option<String>,
    ) -> Result<(), LibraryMaintenanceError>;
}

pub trait LibraryMaintenanceFilesystem: Send + Sync {
    /// `ignored` files, and everything inside `ignored` folders, are left
    /// out of the check.
    #[allow(clippy::too_many_arguments)]
    fn verify(
        &self,
        root_path: &str,
        installation_id: &InstallationId,
        managed: bool,
        expected_files: &[ExpectedInstallationFile],
        expected_file_count: u64,
        expected_bytes: u64,
        ignored: &[RelativePath],
    ) -> Result<FilesystemHealthSnapshot, LibraryMaintenanceError>;

    fn inventory(
        &self,
        root_path: &str,
    ) -> Result<Vec<InstallationInventoryEntry>, LibraryMaintenanceError>;

    fn uninstall_managed(
        &self,
        root_path: &str,
        installation_id: &InstallationId,
    ) -> Result<(), LibraryMaintenanceError>;

    fn cleanup_abandoned(
        &self,
        source_roots: &[String],
        managed_destinations: &[String],
        known_installations: &[InstallationId],
    ) -> Result<MaintenanceCleanupReport, LibraryMaintenanceError>;
}

pub struct LibraryMaintenanceService {
    installations: InstallationLibrary,
    preparations: Arc<dyn PackagePreparationStore>,
    unpacked_files: Arc<dyn UnpackedFileStore>,
    maintenance: Arc<dyn LibraryMaintenanceStore>,
    filesystem: Arc<dyn LibraryMaintenanceFilesystem>,
    manifests: Arc<dyn PackageManifestReader>,
    installer: Arc<dyn PackageInstaller>,
    launcher_changes: Option<Arc<dyn LauncherFileChanges>>,
    file_names: Option<(Arc<dyn InstalledFileNames>, Arc<dyn InstalledPathStore>)>,
    /// In the order they went into a game.
    fixes: Vec<Arc<dyn InstallationFixes>>,
    start_files: Option<Arc<dyn StartFiles>>,
    addons: Option<Arc<dyn AddonWorks>>,
}

impl LibraryMaintenanceService {
    pub fn new(
        installation_store: Arc<dyn InstallationStore>,
        preparations: Arc<dyn PackagePreparationStore>,
        unpacked_files: Arc<dyn UnpackedFileStore>,
        maintenance: Arc<dyn LibraryMaintenanceStore>,
        filesystem: Arc<dyn LibraryMaintenanceFilesystem>,
        manifests: Arc<dyn PackageManifestReader>,
        installer: Arc<dyn PackageInstaller>,
    ) -> Self {
        Self {
            installations: InstallationLibrary::new(Arc::clone(&installation_store)),
            preparations,
            unpacked_files,
            maintenance,
            filesystem,
            manifests,
            installer,
            launcher_changes: None,
            file_names: None,
            fixes: Vec::new(),
            start_files: None,
            addons: None,
        }
    }

    pub fn with_start_files(mut self, files: Arc<dyn StartFiles>) -> Self {
        self.start_files = Some(files);
        self
    }

    pub fn with_addons(mut self, addons: Arc<dyn AddonWorks>) -> Self {
        self.addons = Some(addons);
        self
    }

    pub fn with_fixes(mut self, fixes: Arc<dyn InstallationFixes>) -> Self {
        self.fixes.push(fixes);
        self
    }

    pub fn with_launcher_changes(mut self, changes: Arc<dyn LauncherFileChanges>) -> Self {
        self.launcher_changes = Some(changes);
        self
    }

    pub fn with_file_names(
        mut self,
        names: Arc<dyn InstalledFileNames>,
        paths: Arc<dyn InstalledPathStore>,
    ) -> Self {
        self.file_names = Some((names, paths));
        self
    }

    /// The files the fix applied to the package wrote, as Play sees them. A
    /// record that cannot be read counts as no fix: the check only keeps a
    /// work ready.
    fn fix_at_start(&self, prepared: &PreparedPackageInstallation) -> FixAtStart {
        let written =
            self.fixes
                .iter()
                .filter_map(|fixes| fixes.written(prepared).ok())
                .flatten()
                .filter_map(|file| match file.change {
                    FixFileChange::Added { written, .. }
                    | FixFileChange::Replaced { written, .. } => Some((file.path, written.sha256)),
                    FixFileChange::Folder => None,
                })
                .collect::<Vec<_>>();
        if written.is_empty() {
            FixAtStart::None
        } else {
            FixAtStart::Applied { written }
        }
    }

    /// How many of the work's file names an older install read wrongly.
    pub fn check_file_names(
        &self,
        installation_id: &InstallationId,
    ) -> Result<FileNameReport, LibraryMaintenanceError> {
        let (names, _) = self.file_name_ports()?;
        let installation = self.installation(installation_id)?;
        let prepared = self.preparations.read_prepared_package(installation_id)?;
        let wrong = names
            .find(effective_root(&installation, prepared.as_ref()))?
            .len() as u64;
        Ok(FileNameReport {
            installation_id: installation_id.clone(),
            wrong,
            fixed: 0,
        })
    }

    /// Gives the work's files back their Japanese names, updates what the
    /// launcher stored about them, and reads the file list again.
    pub fn fix_file_names(
        &self,
        installation_id: &InstallationId,
        updated_at: String,
    ) -> Result<FileNameReport, LibraryMaintenanceError> {
        let (names, paths) = self.file_name_ports()?;
        self.ensure_idle(installation_id)?;
        let installation = self.installation(installation_id)?;
        let prepared = self.preparations.read_prepared_package(installation_id)?;
        let root = effective_root(&installation, prepared.as_ref()).to_owned();
        let fixes = names.find(&root)?;
        if !fixes.is_empty() {
            names.fix(&root, &fixes)?;
            // Renamed, not scanned again: a scan would guess the start file
            // anew and could send a work that was set up back to review.
            paths.rename_paths(installation_id, &|path| names.fixed_path(path))?;
            self.verify(installation_id, updated_at)?;
        }
        Ok(FileNameReport {
            installation_id: installation_id.clone(),
            wrong: 0,
            fixed: fixes.len() as u64,
        })
    }

    /// Fixes the wrongly read file names of every work. A work in use, or
    /// one whose names cannot all be given back, is left as it was.
    pub fn fix_all_file_names(
        &self,
        updated_at: String,
    ) -> Result<LibraryFileNameReport, LibraryMaintenanceError> {
        let (names, _) = self.file_name_ports()?;
        let mut report = LibraryFileNameReport::default();
        for installation in self.installations.list()? {
            let prepared = self.preparations.read_prepared_package(&installation.id)?;
            let Ok(fixes) = names.find(effective_root(&installation, prepared.as_ref())) else {
                continue;
            };
            if fixes.is_empty() {
                continue;
            }
            match self.fix_file_names(&installation.id, updated_at.clone()) {
                Ok(fixed) => {
                    report.works += 1;
                    report.files += fixed.fixed;
                }
                Err(_) => report.skipped += 1,
            }
        }
        Ok(report)
    }

    fn file_name_ports(
        &self,
    ) -> Result<(&dyn InstalledFileNames, &dyn InstalledPathStore), LibraryMaintenanceError> {
        self.file_names
            .as_ref()
            .map(|(names, paths)| (names.as_ref(), paths.as_ref()))
            .ok_or_else(|| LibraryMaintenanceError::adapter("file names cannot be fixed here"))
    }

    pub fn read_health(
        &self,
        installation_id: &InstallationId,
    ) -> Result<InstallationHealthReport, LibraryMaintenanceError> {
        if let Some(report) = self.maintenance.read_installation_health(installation_id)? {
            return Ok(report);
        }
        let installation = self.installation(installation_id)?;
        let prepared = self.preparations.read_prepared_package(installation_id)?;
        Ok(unknown_report(&installation, prepared.as_ref()))
    }

    pub fn read_healths(
        &self,
        installation_ids: &[InstallationId],
    ) -> Result<Vec<InstallationHealthReport>, LibraryMaintenanceError> {
        let stored = self
            .maintenance
            .read_installation_healths(installation_ids)?
            .into_iter()
            .map(|report| (report.installation_id.clone(), report))
            .collect::<std::collections::HashMap<_, _>>();
        let mut reports = Vec::with_capacity(installation_ids.len());
        for installation_id in installation_ids {
            if let Some(report) = stored.get(installation_id) {
                reports.push(report.clone());
            } else {
                let installation = self.installation(installation_id)?;
                let prepared = self.preparations.read_prepared_package(installation_id)?;
                reports.push(unknown_report(&installation, prepared.as_ref()));
            }
        }
        Ok(reports)
    }

    pub fn verify(
        &self,
        installation_id: &InstallationId,
        checked_at: String,
    ) -> Result<InstallationHealthReport, LibraryMaintenanceError> {
        // Files switch while a fix is applied or undone; a check then would
        // report damage that is not there.
        if self
            .maintenance
            .installation_fix_changing(installation_id)?
        {
            return Err(LibraryMaintenanceError::InstallationInUse);
        }
        let installation = self.installation(installation_id)?;
        let prepared = self.preparations.read_prepared_package(installation_id)?;
        let report = self.verify_at_root(
            &installation,
            prepared.as_ref(),
            effective_root(&installation, prepared.as_ref()),
            checked_at,
        )?;
        self.maintenance.save_installation_health(&report)?;
        Ok(report)
    }

    pub fn relocate(
        &self,
        installation_id: &InstallationId,
        selected_root: String,
        updated_at: String,
    ) -> Result<InstallationHealthReport, LibraryMaintenanceError> {
        self.ensure_idle(installation_id)?;
        let installation = self.installation(installation_id)?;
        let mut prepared = self.preparations.read_prepared_package(installation_id)?;
        let report = self.verify_at_root(
            &installation,
            prepared.as_ref(),
            &selected_root,
            updated_at.clone(),
        )?;
        let valid = report.state != InstallationHealthState::Moved
            && report.state != InstallationHealthState::Inaccessible
            && location_has_identity_evidence(&report, prepared.is_some());
        if !valid {
            return Err(LibraryMaintenanceError::InvalidLocation(
                report
                    .issues
                    .first()
                    .map(|issue| issue.detail.clone())
                    .unwrap_or_else(|| "folder does not contain this installation".to_owned()),
            ));
        }
        if let Some(prepared) = prepared.as_mut() {
            let from_root = std::mem::replace(&mut prepared.destination_root, selected_root);
            self.preparations.save_prepared_package(prepared)?;
            for fixes in &self.fixes {
                // The fix stays applied either way; only Undo needs the
                // folder aside.
                let _ = fixes.relocated(installation_id, &from_root, &prepared.destination_root);
            }
        } else {
            self.maintenance.replace_installation_root(
                installation_id,
                &selected_root,
                &updated_at,
            )?;
        }
        self.maintenance.save_installation_health(&report)?;
        Ok(report)
    }

    pub fn rescan(
        &self,
        installation_id: &InstallationId,
        updated_at: String,
    ) -> Result<InstallationHealthReport, LibraryMaintenanceError> {
        self.ensure_idle(installation_id)?;
        let installation = self.installation(installation_id)?;
        let prepared = self.preparations.read_prepared_package(installation_id)?;
        let root = effective_root(&installation, prepared.as_ref()).to_owned();
        let inventory = self.filesystem.inventory(&root)?;
        let entries = scan_entries(&inventory, &installation, &updated_at);
        let mut detection = classify_media(MediaClassificationRequest {
            source_scan_session_id: None,
            catalog_identity: installation.detection.catalog_identity.clone(),
            entries: &entries,
        })
        .map_err(LibraryMaintenanceError::adapter)?;
        detection.package_inspection = installation.detection.package_inspection.clone();
        // A work the launcher unpacked starts with the program Play picks
        // for it (ADR 0095). While that file is there, the work stays ready,
        // even when its pictures or music would make a new scan ask what
        // Play opens.
        let start_file = prepared
            .as_ref()
            .and_then(|prepared| {
                let fix = self.fix_at_start(prepared);
                effective_start(
                    &installation,
                    Some(prepared),
                    &fix,
                    self.start_files.as_deref(),
                )
                .ok()
            })
            .map(|start| match installation.platform {
                InstallationPlatform::Windows => start.path.as_str().to_lowercase(),
                _ => start.path.as_str().to_owned(),
            });
        let identified = detection.catalog_identity.is_some()
            || installation.overrides.catalog_identity.is_some();
        // An add-on starts nothing by itself (ADR 0106), unpacked or added
        // as a folder.
        let addon = installation
            .effective_catalog_work_code()
            .zip(self.addons.as_ref())
            .is_some_and(|(work, addons)| addons.needs_a_base(work));
        if identified
            && (addon
                || start_file.is_some_and(|key| {
                    detection
                        .content_items
                        .iter()
                        .any(|item| item.path_key == key)
                }))
        {
            detection.suggested_status = InstallationStatus::Ready;
        }
        self.installations
            .replace_detection(installation_id, detection, updated_at.clone())?;
        self.verify(installation_id, updated_at)
    }

    pub fn repair(
        &self,
        installation_id: &InstallationId,
        operation_id: String,
        repaired_at: String,
    ) -> Result<InstallationHealthReport, LibraryMaintenanceError> {
        self.ensure_idle(installation_id)?;
        let installation = self.installation(installation_id)?;
        let mut prepared = self
            .preparations
            .read_prepared_package(installation_id)?
            .ok_or(LibraryMaintenanceError::NotManaged)?;
        if prepared.sources_deleted {
            return Err(LibraryMaintenanceError::SourceUnavailable);
        }
        let inspection = installation
            .detection
            .package_inspection
            .clone()
            .ok_or(LibraryMaintenanceError::SourceUnavailable)?;
        self.manifests
            .read_manifest(&installation.root_path, &prepared.source_set)
            .map_err(|_| LibraryMaintenanceError::SourceUnavailable)?;
        let setup_unpack = match prepared.inner_unpack.clone() {
            Some(record) => {
                let files = self.unpacked_files.read_unpacked_files(installation_id)?;
                if files.is_empty() {
                    return Err(LibraryMaintenanceError::persistence(UNPACKED_LIST_MISSING));
                }
                SetupUnpack::Redo { record, files }
            }
            None => SetupUnpack::Off,
        };
        let destination = Path::new(&prepared.destination_root);
        let parent = destination
            .parent()
            .ok_or_else(|| LibraryMaintenanceError::adapter("managed destination has no parent"))?;
        let name = destination
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| {
                LibraryMaintenanceError::adapter("managed destination has no portable name")
            })?;
        let execution = PackageInstallExecution {
            operation_id,
            installation_id: installation_id.clone(),
            source_root: installation.root_path.clone(),
            destination_parent: parent.to_string_lossy().into_owned(),
            destination_name: name.to_owned(),
            destination_conflict_policy: PackageDestinationConflictPolicy::Refuse,
            replace_managed_installation_id: None,
            inspection,
            source_set: prepared.source_set.clone(),
            setup_unpack,
        };
        let extracted = self.installer.repair(
            &execution,
            &prepared.destination_root,
            &PackagePreparationCancellationToken::default(),
            &SilentProgress,
        )?;
        prepared.destination_root = extracted.destination_root;
        prepared.installed_file_count = extracted.installed_file_count;
        prepared.installed_bytes = extracted.installed_bytes;
        prepared.prepared_at = repaired_at.clone();
        let unpacked_files = extracted
            .unpacked_setup
            .map(|unpacked| unpacked.files)
            .unwrap_or_default();
        self.unpacked_files
            .save_installed_package(&prepared, &unpacked_files)?;
        for fixes in &self.fixes {
            fixes
                .repaired(installation_id, &prepared.destination_root)
                .map_err(LibraryMaintenanceError::adapter)?;
        }
        self.rescan(installation_id, repaired_at)
    }

    pub fn remove_from_library(
        &self,
        installation_id: &InstallationId,
    ) -> Result<(), LibraryMaintenanceError> {
        self.ensure_idle(installation_id)?;
        self.installation(installation_id)?;
        self.maintenance.remove_installation(installation_id)
    }

    /// Removes an installation that is only what a scan read, as
    /// `LibraryMaintenanceStore::remove_unused_reading` says; one that is
    /// gone already is not removed again.
    pub fn remove_unused_reading(
        &self,
        installation_id: &InstallationId,
    ) -> Result<bool, LibraryMaintenanceError> {
        if self.installations.read(installation_id)?.is_none() {
            return Ok(false);
        }
        self.ensure_idle(installation_id)?;
        self.maintenance.remove_unused_reading(installation_id)
    }

    pub fn uninstall(
        &self,
        installation_id: &InstallationId,
    ) -> Result<(), LibraryMaintenanceError> {
        self.ensure_idle(installation_id)?;
        self.installation(installation_id)?;
        let prepared = self
            .preparations
            .read_prepared_package(installation_id)?
            .ok_or(LibraryMaintenanceError::NotManaged)?;
        self.filesystem
            .uninstall_managed(&prepared.destination_root, installation_id)?;
        for fixes in &self.fixes {
            fixes.uninstalled(installation_id, &prepared.destination_root);
        }
        self.maintenance.remove_installation(installation_id)
    }

    pub fn cleanup_abandoned(&self) -> Result<MaintenanceCleanupReport, LibraryMaintenanceError> {
        let installations = self.installations.list()?;
        let ids = installations
            .iter()
            .map(|installation| installation.id.clone())
            .collect::<Vec<_>>();
        let prepared = self.preparations.read_prepared_packages(&ids)?;
        let source_roots = installations
            .into_iter()
            .map(|installation| installation.root_path)
            .collect::<Vec<_>>();
        let destinations = prepared
            .into_iter()
            .map(|prepared| prepared.destination_root)
            .collect::<Vec<_>>();
        self.filesystem
            .cleanup_abandoned(&source_roots, &destinations, &ids)
    }

    fn verify_at_root(
        &self,
        installation: &Installation,
        prepared: Option<&PreparedPackageInstallation>,
        root: &str,
        checked_at: String,
    ) -> Result<InstallationHealthReport, LibraryMaintenanceError> {
        let ExpectedFiles {
            files: mut expected,
            source_available,
            unpacked_list_missing,
        } = self.expected_files(installation, prepared)?;
        let changes = match &self.launcher_changes {
            Some(reader) => reader.launcher_file_changes(&installation.id)?,
            None => Vec::new(),
        };
        let mut fixed = Vec::new();
        if let Some(prepared) = prepared {
            for fixes in &self.fixes {
                fixed.extend(
                    fixes
                        .written(prepared)
                        .map_err(LibraryMaintenanceError::adapter)?,
                );
            }
        }
        // A fix's files are expected as it wrote them. A translation or
        // cheats row for the same path was made after the fix and wins: it
        // follows here, or the file is not checked at all.
        let mut added_files = 0_u64;
        let mut size_change = 0_i64;
        for file in &fixed {
            if changes
                .iter()
                .any(|change| change.covers(file.path.as_str()))
            {
                continue;
            }
            match &file.change {
                FixFileChange::Replaced {
                    written, original, ..
                } => {
                    size_change += written.bytes as i64 - original.bytes as i64;
                    for expected in expected
                        .iter_mut()
                        .filter(|expected| expected.relative_path == file.path)
                    {
                        expected.size_bytes = Some(written.bytes);
                    }
                }
                FixFileChange::Added { written, .. } => {
                    added_files += 1;
                    size_change += written.bytes as i64;
                    // Without a list the folder is checked by count and size.
                    if !expected.is_empty() {
                        expected.push(ExpectedInstallationFile {
                            relative_path: file.path.clone(),
                            size_bytes: Some(written.bytes),
                        });
                    }
                }
                FixFileChange::Folder => {}
            }
        }
        // A rescan made while translation was on lists the plugin's files.
        expected.retain(|file| {
            !changes
                .iter()
                .any(|change| change.covers(file.relative_path.as_str()))
        });
        // The game's own files the launcher moved aside are checked where
        // they are now.
        for file in &mut expected {
            if let Some(moved) = changes
                .iter()
                .find_map(|change| change.moved(file.relative_path.as_str()))
            {
                file.relative_path = moved;
            }
        }
        for change in &changes {
            let sizes = match &change.kind {
                GameFileChangeKind::Added
                | GameFileChangeKind::Moved { .. }
                | GameFileChangeKind::Unpacked { .. } => None,
                GameFileChangeKind::Changed {
                    original,
                    written_bytes,
                    ..
                } => Some((original.len() as u64, *written_bytes)),
                GameFileChangeKind::Patched {
                    original_bytes,
                    written_bytes,
                    ..
                } => Some((*original_bytes, *written_bytes)),
            };
            if let Some((original_bytes, written_bytes)) = sizes {
                size_change += written_bytes as i64 - original_bytes as i64;
                for file in expected
                    .iter_mut()
                    .filter(|file| file.relative_path == change.path)
                {
                    file.size_bytes = Some(written_bytes);
                }
            }
        }
        let ignored = changes
            .iter()
            .filter(|change| {
                matches!(
                    change.kind,
                    GameFileChangeKind::Added
                        | GameFileChangeKind::Moved { .. }
                        | GameFileChangeKind::Unpacked { .. }
                )
            })
            .map(|change| change.path.clone())
            .collect::<Vec<_>>();
        let expected_count = prepared
            .map(|value| value.installed_file_count + added_files)
            .unwrap_or(expected.len() as u64);
        let expected_bytes = prepared
            .map(|value| value.installed_bytes.saturating_add_signed(size_change))
            .unwrap_or_else(|| expected.iter().filter_map(|file| file.size_bytes).sum());
        let mut snapshot = self.filesystem.verify(
            root,
            &installation.id,
            prepared.is_some(),
            &expected,
            expected_count,
            expected_bytes,
            &ignored,
        )?;
        if unpacked_list_missing {
            snapshot.issues.insert(
                0,
                InstallationHealthIssue {
                    kind: InstallationHealthIssueKind::Missing,
                    relative_path: None,
                    detail: UNPACKED_LIST_MISSING.to_owned(),
                },
            );
        }
        let repairable = prepared.is_some()
            && source_available
            && !unpacked_list_missing
            && !prepared.is_some_and(|value| value.sources_deleted)
            && snapshot.root_exists
            && snapshot.root_accessible
            && snapshot.ownership_marker_valid
            && (snapshot.missing_files > 0 || snapshot.modified_files > 0);
        // Without its list the installation is checked by count and size
        // only, and can be neither confirmed whole nor repaired.
        let state = match health_state(installation, &snapshot, repairable) {
            InstallationHealthState::Healthy
            | InstallationHealthState::NeedsReview
            | InstallationHealthState::ModifiedFiles
                if unpacked_list_missing =>
            {
                InstallationHealthState::MissingFiles
            }
            state => state,
        };
        Ok(InstallationHealthReport {
            installation_id: installation.id.clone(),
            state,
            managed: prepared.is_some(),
            repairable,
            checked_root: root.to_owned(),
            expected_files: expected_count,
            present_files: snapshot.present_files,
            missing_files: snapshot.missing_files,
            modified_files: snapshot.modified_files,
            inaccessible_files: snapshot.inaccessible_files,
            unexpected_files: snapshot.unexpected_files,
            issues: snapshot.issues,
            checked_at,
        })
    }

    fn expected_files(
        &self,
        installation: &Installation,
        prepared: Option<&PreparedPackageInstallation>,
    ) -> Result<ExpectedFiles, LibraryMaintenanceError> {
        let Some(prepared) = prepared else {
            return Ok(ExpectedFiles {
                files: installation
                    .detection
                    .content_items
                    .iter()
                    .filter(|item| {
                        item.media_type != dla_domain::installation::MediaType::Directory
                    })
                    .map(|item| ExpectedInstallationFile {
                        relative_path: item.relative_path.clone(),
                        size_bytes: item.size_bytes,
                    })
                    .collect(),
                source_available: false,
                unpacked_list_missing: false,
            });
        };
        let manifest = (!prepared.sources_deleted)
            .then(|| {
                self.manifests
                    .read_manifest(&installation.root_path, &prepared.source_set)
                    .ok()
            })
            .flatten();
        // An unpacked installer is no longer in the folder: the files it gave
        // are, and they are known without the package.
        if prepared.inner_unpack.is_some() {
            let files = self
                .unpacked_files
                .read_unpacked_files(&installation.id)?
                .into_iter()
                .map(|file| ExpectedInstallationFile {
                    relative_path: file.relative_path,
                    size_bytes: Some(file.size_bytes),
                })
                .collect::<Vec<_>>();
            return Ok(ExpectedFiles {
                unpacked_list_missing: files.is_empty(),
                files,
                source_available: manifest.is_some(),
            });
        }
        Ok(match manifest {
            Some(manifest) => ExpectedFiles {
                files: manifest_expected_files(&manifest),
                source_available: true,
                unpacked_list_missing: false,
            },
            None => ExpectedFiles {
                files: Vec::new(),
                source_available: false,
                unpacked_list_missing: false,
            },
        })
    }

    fn installation(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Installation, LibraryMaintenanceError> {
        self.installations
            .read(installation_id)?
            .ok_or_else(|| LibraryMaintenanceError::NotFound(installation_id.0.clone()))
    }

    fn ensure_idle(&self, installation_id: &InstallationId) -> Result<(), LibraryMaintenanceError> {
        if self.maintenance.installation_is_active(installation_id)? {
            Err(LibraryMaintenanceError::InstallationInUse)
        } else {
            Ok(())
        }
    }
}

/// An installation that an installer was unpacked into keeps the list of
/// the files it gave; without it, it cannot be checked file by file or
/// unpacked again.
const UNPACKED_LIST_MISSING: &str =
    "the list of the files the installer was unpacked into is missing";

struct ExpectedFiles {
    files: Vec<ExpectedInstallationFile>,
    source_available: bool,
    unpacked_list_missing: bool,
}

struct SilentProgress;

impl PackagePreparationProgressSink for SilentProgress {
    fn publish(
        &self,
        _progress: &PackagePreparationProgress,
    ) -> Result<(), PackagePreparationError> {
        Ok(())
    }
}

fn manifest_expected_files(manifest: &PackageManifest) -> Vec<ExpectedInstallationFile> {
    manifest
        .entries
        .iter()
        .filter(|entry| !entry.is_directory)
        .filter_map(|entry| {
            entry
                .relative_path
                .clone()
                .map(|relative_path| ExpectedInstallationFile {
                    relative_path,
                    size_bytes: Some(entry.uncompressed_size),
                })
        })
        .collect()
}

fn effective_root<'a>(
    installation: &'a Installation,
    prepared: Option<&'a PreparedPackageInstallation>,
) -> &'a str {
    prepared
        .map(|prepared| prepared.destination_root.as_str())
        .unwrap_or(&installation.root_path)
}

fn health_state(
    installation: &Installation,
    snapshot: &FilesystemHealthSnapshot,
    repairable: bool,
) -> InstallationHealthState {
    if !snapshot.root_exists {
        return InstallationHealthState::Moved;
    }
    if !snapshot.root_accessible || snapshot.inaccessible_files > 0 {
        return InstallationHealthState::Inaccessible;
    }
    if repairable {
        return InstallationHealthState::Repairable;
    }
    if snapshot.missing_files > 0 || !snapshot.ownership_marker_valid {
        return InstallationHealthState::MissingFiles;
    }
    if snapshot.modified_files > 0 {
        return InstallationHealthState::ModifiedFiles;
    }
    if installation.status == InstallationStatus::NeedsReview {
        return InstallationHealthState::NeedsReview;
    }
    InstallationHealthState::Healthy
}

fn location_has_identity_evidence(report: &InstallationHealthReport, managed: bool) -> bool {
    if managed {
        return !report
            .issues
            .iter()
            .any(|issue| issue.kind == InstallationHealthIssueKind::InvalidOwnershipMarker);
    }
    report.expected_files > 0 && report.expected_files.saturating_sub(report.missing_files) > 0
}

fn unknown_report(
    installation: &Installation,
    prepared: Option<&PreparedPackageInstallation>,
) -> InstallationHealthReport {
    InstallationHealthReport {
        installation_id: installation.id.clone(),
        state: if installation.status == InstallationStatus::NeedsReview {
            InstallationHealthState::NeedsReview
        } else {
            InstallationHealthState::Unknown
        },
        managed: prepared.is_some(),
        repairable: false,
        checked_root: effective_root(installation, prepared).to_owned(),
        expected_files: prepared
            .map_or(installation.detection.content_items.len() as u64, |value| {
                value.installed_file_count
            }),
        present_files: 0,
        missing_files: 0,
        modified_files: 0,
        inaccessible_files: 0,
        unexpected_files: 0,
        issues: Vec::new(),
        checked_at: String::new(),
    }
}

fn scan_entries(
    inventory: &[InstallationInventoryEntry],
    installation: &Installation,
    timestamp: &str,
) -> Vec<ScanEntry> {
    let root_id = installation
        .scan_root_id
        .clone()
        .unwrap_or_else(|| ScanRootId(format!("maintenance-{}", installation.id.0)));
    let session_id = ScanSessionId(format!("maintenance-{}", timestamp));
    let mut seen = HashSet::new();
    inventory
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let path_key = match installation.platform {
                dla_domain::installation::InstallationPlatform::Windows => {
                    item.relative_path.as_str().to_lowercase()
                }
                _ => item.relative_path.as_str().to_owned(),
            };
            seen.insert(path_key.clone()).then(|| ScanEntry {
                id: ScanEntryId(format!("maintenance-entry-{index}")),
                root_id: root_id.clone(),
                relative_path: item.relative_path.as_str().to_owned(),
                path_key,
                kind: ScanEntryKind::File,
                extension: Path::new(item.relative_path.as_str())
                    .extension()
                    .and_then(|value| value.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase(),
                size: Some(item.size_bytes.to_string()),
                modified_at: item.modified_at.clone(),
                presence: ScanEntryPresence::Present,
                first_seen_session_id: Some(session_id.clone()),
                last_seen_session_id: Some(session_id.clone()),
                created_at: timestamp.to_owned(),
                updated_at: timestamp.to_owned(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };

    use dla_domain::{
        installation::{InstallationDetection, InstallationOverrides, InstallationPlatform},
        package::{
            ArchiveFormat, ArchiveRetentionPolicy, InnerUnpack, InnerUnpackFile, InnerUnpackSetup,
            InstallPlan, PackageClassification, PackageContentKind, PackageInspection,
            PackageManifestEntry, PackageSafety, PackageSourceSet, PackageSourceSetKind,
            SelfExtractorFamily, SourceArtifact, SourceArtifactKind,
        },
    };

    use crate::package_preparation::{
        PackageDestinationInspection, PackageDestinationPreview, PackageExtractionResult,
    };

    use super::*;

    #[test]
    fn health_state_prioritizes_recovery_conditions_deterministically() {
        let ready = installation(InstallationStatus::Ready);
        let needs_review = installation(InstallationStatus::NeedsReview);

        assert_eq!(
            health_state(&ready, &snapshot(false, false, false, 0, 0, 0), false,),
            InstallationHealthState::Moved,
        );
        assert_eq!(
            health_state(&ready, &snapshot(true, false, false, 0, 0, 1), false,),
            InstallationHealthState::Inaccessible,
        );
        assert_eq!(
            health_state(&ready, &snapshot(true, true, true, 1, 0, 0), true,),
            InstallationHealthState::Repairable,
        );
        assert_eq!(
            health_state(&ready, &snapshot(true, true, true, 1, 0, 0), false,),
            InstallationHealthState::MissingFiles,
        );
        assert_eq!(
            health_state(&ready, &snapshot(true, true, true, 0, 1, 0), false,),
            InstallationHealthState::ModifiedFiles,
        );
        assert_eq!(
            health_state(&needs_review, &snapshot(true, true, true, 0, 0, 0), false,),
            InstallationHealthState::NeedsReview,
        );
        assert_eq!(
            health_state(&ready, &snapshot(true, true, true, 0, 0, 0), false,),
            InstallationHealthState::Healthy,
        );
    }

    #[test]
    fn an_invalid_managed_marker_is_missing_not_repairable() {
        let state = health_state(
            &installation(InstallationStatus::Ready),
            &snapshot(true, true, false, 0, 0, 0),
            false,
        );

        assert_eq!(state, InstallationHealthState::MissingFiles);
    }

    #[test]
    fn relocation_requires_a_marker_or_matching_indexed_content() {
        let installation = installation(InstallationStatus::Ready);
        let mut report = unknown_report(&installation, None);
        report.expected_files = 2;
        report.missing_files = 2;
        assert!(!location_has_identity_evidence(&report, false));

        report.missing_files = 1;
        assert!(location_has_identity_evidence(&report, false));

        report
            .issues
            .push(dla_domain::maintenance::InstallationHealthIssue {
                kind: InstallationHealthIssueKind::InvalidOwnershipMarker,
                relative_path: None,
                detail: "wrong installation id".to_owned(),
            });
        assert!(!location_has_identity_evidence(&report, true));
    }

    #[test]
    fn repair_unpacks_the_installer_again_and_verify_checks_the_files_it_gave() {
        let record = unpacked_record();
        let fixture = MaintenanceFixture::new(Some(record.clone()), unpacked_files(), false);
        {
            let mut stale = fixture.preparations.prepared.lock().expect("prepared");
            stale.installed_file_count = 9;
            stale.installed_bytes = 99;
        }

        fixture
            .service
            .repair(
                &InstallationId("installation-1".to_owned()),
                "repair".to_owned(),
                "2026-12-06T00:00:00Z".to_owned(),
            )
            .expect("repair");

        let executions = fixture.installer.repairs.lock().expect("repairs");
        assert_eq!(
            executions[0].setup_unpack,
            SetupUnpack::Redo {
                record: record.clone(),
                files: unpacked_files(),
            }
        );
        let saved = fixture
            .preparations
            .prepared
            .lock()
            .expect("prepared")
            .clone();
        assert_eq!((saved.installed_file_count, saved.installed_bytes), (2, 30));
        assert_eq!(saved.inner_unpack, Some(record));
        assert_eq!(
            *fixture.preparations.files.lock().expect("files"),
            unpacked_files()
        );
        assert_eq!(
            *fixture.filesystem.expected.lock().expect("expected"),
            expected_files(&unpacked_files())
        );
    }

    #[test]
    fn verify_checks_the_unpacked_files_after_the_package_is_deleted() {
        let fixture = MaintenanceFixture::new(Some(unpacked_record()), unpacked_files(), true);

        let report = fixture
            .service
            .verify(
                &InstallationId("installation-1".to_owned()),
                "2026-12-06T00:00:00Z".to_owned(),
            )
            .expect("verify");

        assert!(!report.repairable);
        assert_eq!(report.expected_files, 2);
        assert_eq!(
            *fixture.filesystem.expected.lock().expect("expected"),
            expected_files(&unpacked_files())
        );
    }

    #[test]
    fn an_unpacked_installation_whose_file_list_is_lost_is_reported_and_not_repaired() {
        let fixture = MaintenanceFixture::new(Some(unpacked_record()), Vec::new(), false);
        let id = InstallationId("installation-1".to_owned());

        let report = fixture
            .service
            .verify(&id, "2026-12-06T00:00:00Z".to_owned())
            .expect("verify");

        assert_eq!(report.state, InstallationHealthState::MissingFiles);
        assert!(!report.repairable);
        assert_eq!(report.expected_files, 2);
        assert_eq!(*fixture.filesystem.counted.lock().expect("counted"), 2);
        assert_eq!(report.issues[0].kind, InstallationHealthIssueKind::Missing);
        assert_eq!(report.issues[0].relative_path, None);
        assert!(report.issues[0].detail.contains("list of the files"));

        let error = fixture
            .service
            .repair(&id, "repair".to_owned(), "2026-12-06T00:01:00Z".to_owned())
            .expect_err("no list to unpack into");
        assert!(
            matches!(error, LibraryMaintenanceError::Persistence(_)),
            "{error}"
        );
        assert!(
            fixture
                .installer
                .repairs
                .lock()
                .expect("repairs")
                .is_empty()
        );
    }

    struct Addon(&'static str);

    impl AddonWorks for Addon {
        fn needs_a_base(&self, work_code: &str) -> bool {
            work_code == self.0
        }
    }

    #[test]
    fn a_refresh_keeps_an_unpacked_add_on_ready_without_a_program() {
        let id = InstallationId("installation-1".to_owned());
        let now = || "2026-12-18T00:00:00Z".to_owned();
        let refreshed = |addon: &'static str| {
            let MaintenanceFixture { service, .. } =
                MaintenanceFixture::new(None, Vec::new(), false);
            let service = service.with_addons(Arc::new(Addon(addon)));
            let read = || {
                service
                    .installations
                    .read(&id)
                    .expect("read")
                    .expect("installation")
            };
            let mut detection = read().detection;
            detection.catalog_identity = Some(dla_domain::installation::CatalogIdentity {
                work_code: "VJ000001".to_owned(),
                confidence: dla_domain::scanner::ScanMatchConfidence::Exact,
                reason_codes: vec!["archive_sha256_match".to_owned()],
            });
            service
                .installations
                .replace_detection(&id, detection, now())
                .expect("identity");
            service.rescan(&id, now()).expect("refresh");
            read().detection.suggested_status
        };
        assert_eq!(refreshed("VJ000001"), InstallationStatus::Ready);
        assert_eq!(refreshed("VJ000002"), InstallationStatus::NeedsReview);
    }

    /// A work added as a folder: nothing of it was unpacked.
    struct NotUnpacked;

    impl PackagePreparationStore for NotUnpacked {
        fn read_prepared_package(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Option<PreparedPackageInstallation>, PackagePreparationError> {
            Ok(None)
        }

        fn save_prepared_package(
            &self,
            _prepared: &PreparedPackageInstallation,
        ) -> Result<(), PackagePreparationError> {
            unreachable!()
        }
    }

    impl UnpackedFileStore for NotUnpacked {
        fn save_installed_package(
            &self,
            _prepared: &PreparedPackageInstallation,
            _unpacked_files: &[InnerUnpackFile],
        ) -> Result<(), PackagePreparationError> {
            unreachable!()
        }

        fn read_unpacked_files(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Vec<InnerUnpackFile>, PackagePreparationError> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn a_refresh_keeps_an_add_on_added_as_a_folder_ready_without_a_program() {
        let id = InstallationId("installation-1".to_owned());
        let refreshed = |addon: &'static str| {
            let mut folder = installation(InstallationStatus::Ready);
            folder.detection.catalog_identity = Some(dla_domain::installation::CatalogIdentity {
                work_code: "VJ000001".to_owned(),
                confidence: dla_domain::scanner::ScanMatchConfidence::Exact,
                reason_codes: vec!["code_in_directory_name".to_owned()],
            });
            let installations = Arc::new(FixtureInstallations {
                installation: Mutex::new(folder),
            });
            let service = LibraryMaintenanceService::new(
                Arc::clone(&installations) as Arc<dyn InstallationStore>,
                Arc::new(NotUnpacked),
                Arc::new(NotUnpacked),
                Arc::new(FixtureMaintenance::default()),
                Arc::new(FixtureFilesystem {
                    expected: Mutex::new(Vec::new()),
                    counted: Mutex::new(0),
                    bytes: Mutex::new(0),
                }),
                Arc::new(SetupManifest),
                Arc::new(FixtureInstaller {
                    repairs: Mutex::new(Vec::new()),
                    result: (0, 0),
                }),
            )
            .with_addons(Arc::new(Addon(addon)));
            service
                .rescan(&id, "2026-12-18T00:00:00Z".to_owned())
                .expect("refresh");
            installations
                .installation
                .lock()
                .expect("installation")
                .detection
                .suggested_status
        };
        assert_eq!(refreshed("VJ000001"), InstallationStatus::Ready);
        assert_eq!(refreshed("VJ000002"), InstallationStatus::NeedsReview);
    }

    #[test]
    fn repair_of_a_plain_package_unpacks_no_installer() {
        let fixture = MaintenanceFixture::new(None, Vec::new(), false);

        fixture
            .service
            .repair(
                &InstallationId("installation-1".to_owned()),
                "repair".to_owned(),
                "2026-12-06T00:00:00Z".to_owned(),
            )
            .expect("repair");

        let executions = fixture.installer.repairs.lock().expect("repairs");
        assert_eq!(executions[0].setup_unpack, SetupUnpack::Off);
        let expected = fixture
            .filesystem
            .expected
            .lock()
            .expect("expected")
            .clone();
        assert_eq!(
            expected
                .iter()
                .map(|file| file.relative_path.as_str())
                .collect::<Vec<_>>(),
            ["Work/Setup.exe"]
        );
    }

    fn unpacked_record() -> InnerUnpack {
        InnerUnpack {
            family: SelfExtractorFamily::LhaSfx,
            setup: InnerUnpackSetup {
                relative_path: RelativePath::parse("Work/Setup.exe").expect("path"),
                size_bytes: 40,
                sha256: "a".repeat(64),
            },
        }
    }

    fn unpacked_files() -> Vec<InnerUnpackFile> {
        [("Work/DATA/readme.txt", 12), ("Work/GAME.EXE", 18)]
            .into_iter()
            .map(|(path, size_bytes)| InnerUnpackFile {
                relative_path: RelativePath::parse(path).expect("path"),
                size_bytes,
            })
            .collect()
    }

    fn expected_files(files: &[InnerUnpackFile]) -> Vec<ExpectedInstallationFile> {
        files
            .iter()
            .map(|file| ExpectedInstallationFile {
                relative_path: file.relative_path.clone(),
                size_bytes: Some(file.size_bytes),
            })
            .collect()
    }

    struct MaintenanceFixture {
        service: LibraryMaintenanceService,
        preparations: Arc<FixturePreparations>,
        filesystem: Arc<FixtureFilesystem>,
        installer: Arc<FixtureInstaller>,
        maintenance: Arc<FixtureMaintenance>,
    }

    impl MaintenanceFixture {
        fn new(
            inner_unpack: Option<InnerUnpack>,
            stored_files: Vec<InnerUnpackFile>,
            sources_deleted: bool,
        ) -> Self {
            let source = SourceArtifact {
                scan_entry_id: ScanEntryId("archive".to_owned()),
                kind: SourceArtifactKind::Archive,
                relative_path: RelativePath::parse("VJ000001.zip").expect("source"),
                size_bytes: Some(40),
                sha256: None,
            };
            let source_set = PackageSourceSet {
                kind: PackageSourceSetKind::SingleArchive,
                volumes: vec![source.clone()],
            };
            let mut installation = installation(InstallationStatus::Ready);
            installation.detection.package_inspection = Some(PackageInspection {
                source,
                source_set: Some(source_set.clone()),
                catalog_release: None,
                format: ArchiveFormat::Zip,
                safety: PackageSafety::Safe,
                entry_count: 1,
                file_count: 1,
                directory_count: 0,
                total_compressed_bytes: 40,
                total_uncompressed_bytes: 40,
                common_root: None,
                issues: Vec::new(),
                classification: PackageClassification {
                    content_kind: PackageContentKind::Unknown,
                    engine: None,
                    platform: InstallationPlatform::Windows,
                    confidence: dla_domain::installation::InferenceConfidence::Low,
                    reason_codes: Vec::new(),
                    content_root: None,
                    launch_candidates: Vec::new(),
                },
                install_plan: InstallPlan {
                    requires_extraction: true,
                    content_root: None,
                    preferred_action: None,
                    archive_retention: ArchiveRetentionPolicy::Keep,
                },
                inspected_at: "2026-12-06T00:00:00Z".to_owned(),
            });
            let (installed_file_count, installed_bytes) = match &inner_unpack {
                Some(_) => (2, 30),
                None => (1, 40),
            };
            let preparations = Arc::new(FixturePreparations {
                prepared: Mutex::new(PreparedPackageInstallation {
                    installation_id: installation.id.clone(),
                    destination_root: "/library/VJ000001".to_owned(),
                    content_root: None,
                    preferred_action: None,
                    source_set,
                    archive_retention: ArchiveRetentionPolicy::Keep,
                    sources_deleted,
                    source_cleanup_error: None,
                    installed_file_count,
                    installed_bytes,
                    prepared_at: "2026-12-06T00:00:00Z".to_owned(),
                    version: None,
                    inner_unpack,
                }),
                files: Mutex::new(stored_files),
            });
            let filesystem = Arc::new(FixtureFilesystem {
                expected: Mutex::new(Vec::new()),
                counted: Mutex::new(0),
                bytes: Mutex::new(0),
            });
            let installer = Arc::new(FixtureInstaller {
                repairs: Mutex::new(Vec::new()),
                result: (installed_file_count, installed_bytes),
            });
            let maintenance = Arc::new(FixtureMaintenance::default());
            let service = LibraryMaintenanceService::new(
                Arc::new(FixtureInstallations {
                    installation: Mutex::new(installation),
                }),
                Arc::clone(&preparations) as Arc<dyn PackagePreparationStore>,
                Arc::clone(&preparations) as Arc<dyn UnpackedFileStore>,
                Arc::clone(&maintenance) as Arc<dyn LibraryMaintenanceStore>,
                Arc::clone(&filesystem) as Arc<dyn LibraryMaintenanceFilesystem>,
                Arc::new(SetupManifest),
                Arc::clone(&installer) as Arc<dyn PackageInstaller>,
            );
            Self {
                service,
                preparations,
                filesystem,
                installer,
                maintenance,
            }
        }
    }

    struct FixtureInstallations {
        installation: Mutex<Installation>,
    }

    impl InstallationStore for FixtureInstallations {
        fn create(&self, _installation: &Installation) -> Result<(), InstallationLibraryError> {
            Ok(())
        }

        fn create_or_refresh(
            &self,
            installation: &Installation,
        ) -> Result<Installation, InstallationLibraryError> {
            Ok(installation.clone())
        }

        fn read(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Option<Installation>, InstallationLibraryError> {
            Ok(Some(
                self.installation.lock().expect("installation").clone(),
            ))
        }

        fn list(&self) -> Result<Vec<Installation>, InstallationLibraryError> {
            Ok(vec![
                self.installation.lock().expect("installation").clone(),
            ])
        }

        fn replace_detection(
            &self,
            _installation_id: &InstallationId,
            detection: &InstallationDetection,
            _status: InstallationStatus,
            _updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            self.installation.lock().expect("installation").detection = detection.clone();
            Ok(())
        }

        fn replace_overrides(
            &self,
            _installation_id: &InstallationId,
            _overrides: &InstallationOverrides,
            _status: InstallationStatus,
            _updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            Ok(())
        }
    }

    struct FixturePreparations {
        prepared: Mutex<PreparedPackageInstallation>,
        files: Mutex<Vec<InnerUnpackFile>>,
    }

    impl UnpackedFileStore for FixturePreparations {
        fn save_installed_package(
            &self,
            prepared: &PreparedPackageInstallation,
            unpacked_files: &[InnerUnpackFile],
        ) -> Result<(), PackagePreparationError> {
            *self.prepared.lock().expect("prepared") = prepared.clone();
            *self.files.lock().expect("files") = unpacked_files.to_vec();
            Ok(())
        }

        fn read_unpacked_files(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Vec<InnerUnpackFile>, PackagePreparationError> {
            Ok(self.files.lock().expect("files").clone())
        }
    }

    impl PackagePreparationStore for FixturePreparations {
        fn read_prepared_package(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Option<PreparedPackageInstallation>, PackagePreparationError> {
            Ok(Some(self.prepared.lock().expect("prepared").clone()))
        }

        fn save_prepared_package(
            &self,
            prepared: &PreparedPackageInstallation,
        ) -> Result<(), PackagePreparationError> {
            *self.prepared.lock().expect("prepared") = prepared.clone();
            Ok(())
        }
    }

    #[derive(Default)]
    struct FixtureMaintenance {
        fix_changing: AtomicBool,
    }

    impl LibraryMaintenanceStore for FixtureMaintenance {
        fn read_installation_health(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Option<InstallationHealthReport>, LibraryMaintenanceError> {
            Ok(None)
        }

        fn save_installation_health(
            &self,
            _report: &InstallationHealthReport,
        ) -> Result<(), LibraryMaintenanceError> {
            Ok(())
        }

        fn replace_installation_root(
            &self,
            _installation_id: &InstallationId,
            _root_path: &str,
            _updated_at: &str,
        ) -> Result<(), LibraryMaintenanceError> {
            Ok(())
        }

        fn remove_installation(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<(), LibraryMaintenanceError> {
            Ok(())
        }

        fn installation_is_active(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<bool, LibraryMaintenanceError> {
            Ok(self.fix_changing.load(Ordering::SeqCst))
        }

        fn installation_fix_changing(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<bool, LibraryMaintenanceError> {
            Ok(self.fix_changing.load(Ordering::SeqCst))
        }
    }

    #[derive(Default)]
    struct RecordingFixes(Mutex<Vec<(String, String)>>, Vec<AppliedFixFile>);

    impl InstallationFixes for RecordingFixes {
        fn relocated(
            &self,
            _installation_id: &InstallationId,
            from_root: &str,
            to_root: &str,
        ) -> Result<(), String> {
            self.0
                .lock()
                .expect("relocations")
                .push((from_root.to_owned(), to_root.to_owned()));
            Err("another drive".to_owned())
        }

        fn written(
            &self,
            _prepared: &PreparedPackageInstallation,
        ) -> Result<Vec<AppliedFixFile>, String> {
            Ok(self.1.clone())
        }

        fn repaired(&self, _installation_id: &InstallationId, root: &str) -> Result<(), String> {
            self.0
                .lock()
                .expect("calls")
                .push(("repaired".to_owned(), root.to_owned()));
            Ok(())
        }

        fn uninstalled(&self, _installation_id: &InstallationId, root: &str) {
            self.0
                .lock()
                .expect("calls")
                .push(("uninstalled".to_owned(), root.to_owned()));
        }
    }

    /// Translation rows read by Verify.
    struct Rows(Vec<GameFileChange>);

    impl LauncherFileChanges for Rows {
        fn launcher_file_changes(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Vec<GameFileChange>, LibraryMaintenanceError> {
            Ok(self.0.clone())
        }
    }

    #[test]
    fn verify_expects_the_fixs_files_as_written_and_a_translation_row_for_the_same_path_wins() {
        let mut fixture = MaintenanceFixture::new(Some(unpacked_record()), unpacked_files(), false);
        let path = |value: &str| RelativePath::parse(value).expect("path");
        let hash = |bytes| dla_domain::fix::FileHash {
            sha256: "a".repeat(64),
            bytes,
        };
        let fixed = vec![
            AppliedFixFile {
                path: path("Work/GAME.EXE"),
                change: FixFileChange::Replaced {
                    slot: 0,
                    written: hash(20),
                    original: hash(18),
                },
            },
            AppliedFixFile {
                path: path("Work/DATA/patch.dat"),
                change: FixFileChange::Added {
                    slot: 1,
                    written: hash(5),
                },
            },
            AppliedFixFile {
                path: path("Work/plugins"),
                change: FixFileChange::Folder,
            },
            AppliedFixFile {
                path: path("Work/plugins/Fix.js"),
                change: FixFileChange::Added {
                    slot: 2,
                    written: hash(7),
                },
            },
        ];
        fixture.service = fixture
            .service
            .with_fixes(Arc::new(RecordingFixes(Mutex::default(), fixed)))
            .with_launcher_changes(Arc::new(Rows(vec![
                // Translation changed the fixed program after the fix.
                GameFileChange {
                    path: path("Work/GAME.EXE"),
                    kind: GameFileChangeKind::Changed {
                        original: vec![0; 20],
                        written_sha256: "b".repeat(64),
                        written_bytes: 25,
                    },
                },
                // And put its own folder where the fix's file lies.
                GameFileChange {
                    path: path("Work/plugins"),
                    kind: GameFileChangeKind::Added,
                },
            ])));
        let id = InstallationId("installation-1".to_owned());

        fixture
            .service
            .verify(&id, "2026-12-10T00:00:00Z".to_owned())
            .expect("verify");

        let expected = fixture
            .filesystem
            .expected
            .lock()
            .expect("expected")
            .iter()
            .map(|file| (file.relative_path.as_str().to_owned(), file.size_bytes))
            .collect::<Vec<_>>();
        assert_eq!(
            expected,
            [
                ("Work/DATA/readme.txt".to_owned(), Some(12)),
                ("Work/GAME.EXE".to_owned(), Some(25)),
                ("Work/DATA/patch.dat".to_owned(), Some(5)),
            ]
        );
        assert_eq!(*fixture.filesystem.counted.lock().expect("counted"), 3);
        assert_eq!(
            *fixture.filesystem.bytes.lock().expect("bytes"),
            30 + (20 - 18) + 5 + (25 - 20)
        );
    }

    #[test]
    fn repair_and_uninstall_drop_the_fix_after_the_folder_is_rebuilt_or_gone() {
        let mut fixture = MaintenanceFixture::new(None, Vec::new(), false);
        let fixes = Arc::new(RecordingFixes::default());
        fixture.service = fixture
            .service
            .with_fixes(Arc::clone(&fixes) as Arc<dyn InstallationFixes>);
        let id = InstallationId("installation-1".to_owned());

        fixture
            .service
            .repair(&id, "repair".to_owned(), "2026-12-10T00:00:00Z".to_owned())
            .expect("repair");
        assert_eq!(fixture.installer.repairs.lock().expect("repairs").len(), 1);
        fixture.service.uninstall(&id).expect("uninstall");

        assert_eq!(
            *fixes.0.lock().expect("calls"),
            [
                ("repaired".to_owned(), "/library/VJ000001".to_owned()),
                ("uninstalled".to_owned(), "/library/VJ000001".to_owned())
            ]
        );
    }

    #[test]
    fn verify_repair_uninstall_and_relocate_wait_while_a_fix_is_applied_or_undone() {
        let fixture = MaintenanceFixture::new(None, Vec::new(), false);
        let id = InstallationId("installation-1".to_owned());
        fixture
            .maintenance
            .fix_changing
            .store(true, Ordering::SeqCst);
        let now = || "2026-12-10T00:00:00Z".to_owned();

        let refused = [
            fixture.service.verify(&id, now()).map(|_| ()),
            fixture
                .service
                .repair(&id, "repair".to_owned(), now())
                .map(|_| ()),
            fixture.service.uninstall(&id),
            fixture
                .service
                .relocate(&id, "/moved/VJ000001".to_owned(), now())
                .map(|_| ()),
            fixture.service.rescan(&id, now()).map(|_| ()),
            fixture.service.remove_from_library(&id),
        ];
        for result in refused {
            assert!(matches!(
                result,
                Err(LibraryMaintenanceError::InstallationInUse)
            ));
        }
        assert!(
            fixture
                .installer
                .repairs
                .lock()
                .expect("repairs")
                .is_empty()
        );

        fixture
            .maintenance
            .fix_changing
            .store(false, Ordering::SeqCst);
        fixture.service.verify(&id, now()).expect("verify");
    }

    #[test]
    fn relocate_takes_the_folder_aside_of_an_applied_fix_along() {
        let mut fixture = MaintenanceFixture::new(None, Vec::new(), false);
        let fixes = Arc::new(RecordingFixes::default());
        fixture.service = fixture
            .service
            .with_fixes(Arc::clone(&fixes) as Arc<dyn InstallationFixes>);
        let id = InstallationId("installation-1".to_owned());

        fixture
            .service
            .relocate(
                &id,
                "/moved/VJ000001".to_owned(),
                "2026-12-10T00:00:00Z".to_owned(),
            )
            .expect("a failed carry leaves Relocate done");

        assert_eq!(
            *fixes.0.lock().expect("relocations"),
            [("/library/VJ000001".to_owned(), "/moved/VJ000001".to_owned())]
        );
        assert_eq!(
            fixture
                .preparations
                .prepared
                .lock()
                .expect("prepared")
                .destination_root,
            "/moved/VJ000001"
        );
    }

    struct FixtureFilesystem {
        expected: Mutex<Vec<ExpectedInstallationFile>>,
        counted: Mutex<u64>,
        bytes: Mutex<u64>,
    }

    impl LibraryMaintenanceFilesystem for FixtureFilesystem {
        fn verify(
            &self,
            _root_path: &str,
            _installation_id: &InstallationId,
            _managed: bool,
            expected_files: &[ExpectedInstallationFile],
            expected_file_count: u64,
            expected_bytes: u64,
            _ignored: &[RelativePath],
        ) -> Result<FilesystemHealthSnapshot, LibraryMaintenanceError> {
            *self.expected.lock().expect("expected") = expected_files.to_vec();
            *self.counted.lock().expect("counted") = expected_file_count;
            *self.bytes.lock().expect("bytes") = expected_bytes;
            Ok(snapshot(true, true, true, 0, 0, 0))
        }

        fn inventory(
            &self,
            _root_path: &str,
        ) -> Result<Vec<InstallationInventoryEntry>, LibraryMaintenanceError> {
            Ok(Vec::new())
        }

        fn uninstall_managed(
            &self,
            _root_path: &str,
            _installation_id: &InstallationId,
        ) -> Result<(), LibraryMaintenanceError> {
            Ok(())
        }

        fn cleanup_abandoned(
            &self,
            _source_roots: &[String],
            _managed_destinations: &[String],
            _known_installations: &[InstallationId],
        ) -> Result<MaintenanceCleanupReport, LibraryMaintenanceError> {
            Err(LibraryMaintenanceError::adapter("not used here"))
        }
    }

    /// The package of the fixture: one installer in a folder.
    struct SetupManifest;

    impl PackageManifestReader for SetupManifest {
        fn read_manifest(
            &self,
            _root_path: &str,
            _source_set: &PackageSourceSet,
        ) -> Result<PackageManifest, PackageManifestError> {
            Ok(PackageManifest {
                format: ArchiveFormat::Zip,
                entries: vec![PackageManifestEntry {
                    entry_index: 0,
                    relative_path: Some(RelativePath::parse("Work/Setup.exe").expect("path")),
                    raw_name: "Work/Setup.exe".to_owned(),
                    is_directory: false,
                    is_symlink: false,
                    encrypted: false,
                    compressed_size: 40,
                    uncompressed_size: 40,
                    crc32: 0,
                }],
                file_count: 1,
                directory_count: 0,
                total_compressed_bytes: 40,
                total_uncompressed_bytes: 40,
                common_root: None,
                safety: PackageSafety::Safe,
                issues: Vec::new(),
            })
        }
    }

    struct FixtureInstaller {
        repairs: Mutex<Vec<PackageInstallExecution>>,
        result: (u64, u64),
    }

    impl PackageInstaller for FixtureInstaller {
        fn inspect_destination(
            &self,
            _request: &PackageDestinationInspection,
        ) -> Result<PackageDestinationPreview, PackagePreparationError> {
            Err(PackagePreparationError::adapter("not used here"))
        }

        fn extract(
            &self,
            _request: &PackageInstallExecution,
            _cancellation: &PackagePreparationCancellationToken,
            _progress: &dyn PackagePreparationProgressSink,
        ) -> Result<PackageExtractionResult, PackagePreparationError> {
            Err(PackagePreparationError::adapter("not used here"))
        }

        fn rollback(&self, _destination_root: &str) -> Result<(), PackagePreparationError> {
            Ok(())
        }

        fn delete_sources(
            &self,
            _source_root: &str,
            _source_set: &PackageSourceSet,
        ) -> Result<(), PackagePreparationError> {
            Ok(())
        }

        fn repair(
            &self,
            request: &PackageInstallExecution,
            destination_root: &str,
            _cancellation: &PackagePreparationCancellationToken,
            _progress: &dyn PackagePreparationProgressSink,
        ) -> Result<PackageExtractionResult, PackagePreparationError> {
            self.repairs.lock().expect("repairs").push(request.clone());
            let unpacked_setup = match &request.setup_unpack {
                SetupUnpack::Redo { record, files } => {
                    Some(crate::package_preparation::UnpackedSetup {
                        record: record.clone(),
                        files: files.clone(),
                        start_command: None,
                    })
                }
                _ => None,
            };
            Ok(PackageExtractionResult {
                destination_root: destination_root.to_owned(),
                installed_file_count: self.result.0,
                installed_bytes: self.result.1,
                unpacked_setup,
                install_information_start: None,
            })
        }
    }

    fn installation(status: InstallationStatus) -> Installation {
        Installation {
            id: InstallationId("installation-1".to_owned()),
            scan_root_id: None,
            root_path: "/library/work".to_owned(),
            platform: InstallationPlatform::Linux,
            status,
            detection: InstallationDetection {
                source_scan_session_id: None,
                catalog_identity: None,
                suggested_status: status,
                content_items: Vec::new(),
                launch_candidates: Vec::new(),
                package_inspection: None,
            },
            overrides: InstallationOverrides::default(),
            discovered_at: "2026-08-16T00:00:00Z".to_owned(),
            updated_at: "2026-08-16T00:00:00Z".to_owned(),
        }
    }

    fn snapshot(
        root_exists: bool,
        root_accessible: bool,
        ownership_marker_valid: bool,
        missing_files: u64,
        modified_files: u64,
        inaccessible_files: u64,
    ) -> FilesystemHealthSnapshot {
        FilesystemHealthSnapshot {
            root_exists,
            root_accessible,
            ownership_marker_valid,
            present_files: 1,
            present_bytes: 1,
            missing_files,
            modified_files,
            inaccessible_files,
            unexpected_files: 0,
            issues: Vec::new(),
        }
    }
}
