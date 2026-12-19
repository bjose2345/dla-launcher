use crate::cancellation::{CancellationToken, Cancelled};
use std::sync::Arc;

use dla_detection::{sole_executable, unpacked_setup_start};
use dla_domain::{
    installation::{Installation, InstallationId, ManualCatalogIdentity, RelativePath},
    package::{
        ArchiveRetentionPolicy, CatalogPackageRelease, InnerUnpack, InnerUnpackFile,
        PackageInspection, PackageLaunchCandidate, PackagePreparationCounters,
        PackagePreparationProgress, PackagePreparationStage, PackageSafety, PackageSourceSet,
        PackageSourceSetKind, PreparedPackageInstallation,
    },
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    installation::{InstallationLibrary, InstallationLibraryError, InstallationStore},
    package_inspection::PackageManifestReader,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExecutePackagePreparationRequest {
    pub operation_id: String,
    pub installation_id: InstallationId,
    pub destination_parent: String,
    pub destination_conflict_policy: PackageDestinationConflictPolicy,
    pub archive_retention: ArchiveRetentionPolicy,
    pub prepared_at: String,
    /// An update: the work is installed, and its newer release, whose
    /// archives are in this folder, goes into a folder of its own beside
    /// the one in use, which is left as it is.
    pub update_from: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageInstallExecution {
    pub operation_id: String,
    pub installation_id: InstallationId,
    pub source_root: String,
    pub destination_parent: String,
    pub destination_name: String,
    pub destination_conflict_policy: PackageDestinationConflictPolicy,
    pub replace_managed_installation_id: Option<InstallationId>,
    pub inspection: PackageInspection,
    pub source_set: PackageSourceSet,
    pub setup_unpack: SetupUnpack,
}

/// Whether an installer the package holds is unpacked as data, in place of
/// itself, while the package is prepared. The installer is never run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SetupUnpack {
    Off,
    /// The package holds only this program: unpack it when it is an
    /// installer the launcher knows, else install the package as it is.
    WhenRecognized(RelativePath),
    /// Unpack the installer again into exactly the files it gave before.
    Redo {
        record: InnerUnpack,
        files: Vec<InnerUnpackFile>,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PackageDestinationConflictPolicy {
    Refuse,
    KeepBoth,
    ReplaceExisting,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageDestinationState {
    Available,
    OccupiedUnknown,
    ManagedSameInstallation,
    ManagedOtherInstallation,
    ManagedOrphanedInstallation,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageDestinationPreview {
    pub state: PackageDestinationState,
    pub destination_name: String,
    pub keep_both_destination_name: Option<String>,
    #[serde(skip)]
    pub managed_installation_id: Option<InstallationId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageDestinationInspection {
    pub installation_id: InstallationId,
    pub destination_parent: String,
    pub destination_name: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageExtractionResult {
    pub destination_root: String,
    pub installed_file_count: u64,
    pub installed_bytes: u64,
    pub unpacked_setup: Option<UnpackedSetup>,
    /// For a package installed as its files: the program the install
    /// information file directly in its content root names, when the file
    /// is accepted and the program is one of the installed files.
    pub install_information_start: Option<PackageLaunchCandidate>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnpackedSetup {
    pub record: InnerUnpack,
    /// The final tree of the installation, sorted by path.
    pub files: Vec<InnerUnpackFile>,
    /// The program the installer's own settings start, as written there.
    pub start_command: Option<String>,
}

pub type PackagePreparationCancellationToken = CancellationToken<PackagePreparationError>;

impl Cancelled for PackagePreparationError {
    fn cancelled() -> Self {
        Self::Cancelled
    }
}

#[derive(Debug, Error)]
pub enum PackagePreparationError {
    #[error("another package preparation is already running")]
    AlreadyRunning,
    #[error("package preparation was cancelled")]
    Cancelled,
    #[error("installation has no inspected package")]
    MissingInspection,
    #[error("package inspection is unsafe")]
    UnsafePackage,
    #[error("package source set is empty")]
    EmptySourceSet,
    #[error("package has already been prepared at {0}")]
    AlreadyPrepared(String),
    #[error("package installation adapter failed: {0}")]
    Adapter(String),
    #[error("package installation persistence failed: {0}")]
    Persistence(String),
    #[error(transparent)]
    Library(#[from] InstallationLibraryError),
}

impl PackagePreparationError {
    pub fn adapter(error: impl std::fmt::Display) -> Self {
        Self::Adapter(error.to_string())
    }

    pub fn persistence(error: impl std::fmt::Display) -> Self {
        Self::Persistence(error.to_string())
    }
}

pub trait PackagePreparationProgressSink: Send + Sync {
    fn publish(&self, progress: &PackagePreparationProgress)
    -> Result<(), PackagePreparationError>;
}

pub trait PackageInstaller: Send + Sync {
    fn inspect_destination(
        &self,
        request: &PackageDestinationInspection,
    ) -> Result<PackageDestinationPreview, PackagePreparationError>;

    fn extract(
        &self,
        request: &PackageInstallExecution,
        cancellation: &PackagePreparationCancellationToken,
        progress: &dyn PackagePreparationProgressSink,
    ) -> Result<PackageExtractionResult, PackagePreparationError>;

    fn rollback(&self, destination_root: &str) -> Result<(), PackagePreparationError>;

    fn commit(&self, _destination_root: &str) -> Result<(), PackagePreparationError> {
        Ok(())
    }

    fn delete_sources(
        &self,
        source_root: &str,
        source_set: &PackageSourceSet,
    ) -> Result<(), PackagePreparationError>;

    fn repair(
        &self,
        _request: &PackageInstallExecution,
        _destination_root: &str,
        _cancellation: &PackagePreparationCancellationToken,
        _progress: &dyn PackagePreparationProgressSink,
    ) -> Result<PackageExtractionResult, PackagePreparationError> {
        Err(PackagePreparationError::adapter(
            "package repair is not supported by this installer",
        ))
    }

    /// Deletes what unpacks of the installation that were cut short left in
    /// `destination_parent`, all but the stage of the `running` operation,
    /// and returns how many went.
    fn remove_cut_short_unpacks(
        &self,
        _destination_parent: &str,
        _installation_id: &InstallationId,
        _running: Option<&str>,
    ) -> Result<usize, PackagePreparationError> {
        Ok(0)
    }
}

pub trait PackagePreparationStore: Send + Sync {
    fn read_prepared_package(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Option<PreparedPackageInstallation>, PackagePreparationError>;

    fn read_prepared_packages(
        &self,
        installation_ids: &[InstallationId],
    ) -> Result<Vec<PreparedPackageInstallation>, PackagePreparationError> {
        let mut prepared = Vec::with_capacity(installation_ids.len());
        for installation_id in installation_ids {
            if let Some(package) = self.read_prepared_package(installation_id)? {
                prepared.push(package);
            }
        }
        Ok(prepared)
    }

    fn save_prepared_package(
        &self,
        prepared: &PreparedPackageInstallation,
    ) -> Result<(), PackagePreparationError>;
}

/// The files an installer was unpacked into, stored apart from the prepared
/// record so that reading prepared records never carries them. A plain save
/// of the record leaves them as they are.
pub trait UnpackedFileStore: Send + Sync {
    /// Saves the record of a finished install or repair and replaces the
    /// files stored for it with `unpacked_files`, in one transaction. A
    /// package installed as it is passes none.
    fn save_installed_package(
        &self,
        prepared: &PreparedPackageInstallation,
        unpacked_files: &[InnerUnpackFile],
    ) -> Result<(), PackagePreparationError>;

    /// Sorted by path; empty when no installer was unpacked.
    fn read_unpacked_files(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<InnerUnpackFile>, PackagePreparationError>;
}

pub struct PackagePreparationService {
    installations: InstallationLibrary,
    preparations: Arc<dyn PackagePreparationStore>,
    unpacked_files: Arc<dyn UnpackedFileStore>,
    manifests: Arc<dyn PackageManifestReader>,
    installer: Arc<dyn PackageInstaller>,
}

impl PackagePreparationService {
    pub fn new(
        installations: Arc<dyn InstallationStore>,
        preparations: Arc<dyn PackagePreparationStore>,
        unpacked_files: Arc<dyn UnpackedFileStore>,
        manifests: Arc<dyn PackageManifestReader>,
        installer: Arc<dyn PackageInstaller>,
    ) -> Self {
        Self {
            installations: InstallationLibrary::new(installations),
            preparations,
            unpacked_files,
            manifests,
            installer,
        }
    }

    /// Deletes what unpacks of the installation that were cut short left in
    /// `destination_parent`. The caller makes sure no preparation of it runs.
    pub fn remove_cut_short_unpacks(
        &self,
        installation_id: &InstallationId,
        destination_parent: &str,
    ) -> Result<usize, PackagePreparationError> {
        self.installer
            .remove_cut_short_unpacks(destination_parent, installation_id, None)
    }

    pub fn execute(
        &self,
        request: ExecutePackagePreparationRequest,
        cancellation: &PackagePreparationCancellationToken,
        progress: &dyn PackagePreparationProgressSink,
    ) -> Result<PreparedPackageInstallation, PackagePreparationError> {
        let installation = self
            .installations
            .read(&request.installation_id)?
            .ok_or_else(|| InstallationLibraryError::NotFound(request.installation_id.0.clone()))?;
        let inspection = installation
            .detection
            .package_inspection
            .clone()
            .ok_or(PackagePreparationError::MissingInspection)?;
        match (
            self.preparations
                .read_prepared_package(&request.installation_id)?,
            request.update_from.is_some(),
        ) {
            (Some(prepared), false) => {
                return Err(PackagePreparationError::AlreadyPrepared(
                    prepared.destination_root,
                ));
            }
            (None, true) => {
                return Err(PackagePreparationError::adapter(
                    "the work to update is not installed",
                ));
            }
            _ => {}
        }
        if inspection.safety != PackageSafety::Safe {
            return Err(PackagePreparationError::UnsafePackage);
        }
        let source_set = inspection.source_set.clone().unwrap_or(PackageSourceSet {
            kind: PackageSourceSetKind::SingleArchive,
            volumes: vec![inspection.source.clone()],
        });
        if source_set.volumes.is_empty() {
            return Err(PackagePreparationError::EmptySourceSet);
        }
        cancellation.check()?;
        progress.publish(&progress_value(
            &request,
            PackagePreparationStage::Validating,
            &inspection,
            None,
            "Validating destination, package volumes, and available disk space",
        ))?;

        let destination_name = match request.update_from {
            Some(_) => versioned_destination_name(&installation, &inspection),
            None => destination_name(&installation, &inspection),
        };
        // An update's archives were downloaded apart from where the work
        // was first added from.
        let source_root = request
            .update_from
            .clone()
            .unwrap_or_else(|| installation.root_path.clone());
        let destination_preview =
            self.inspect_destination_preview(PackageDestinationInspection {
                installation_id: request.installation_id.clone(),
                destination_parent: request.destination_parent.clone(),
                destination_name: destination_name.clone(),
            })?;
        let replace_managed_installation_id = match (
            request.destination_conflict_policy,
            destination_preview.state,
        ) {
            (
                PackageDestinationConflictPolicy::ReplaceExisting,
                PackageDestinationState::ManagedOrphanedInstallation,
            ) => destination_preview.managed_installation_id,
            _ => None,
        };
        let setup_unpack = self.setup_unpack(&source_root, &inspection, &source_set)?;
        let execution = PackageInstallExecution {
            operation_id: request.operation_id.clone(),
            installation_id: request.installation_id.clone(),
            source_root: source_root.clone(),
            destination_parent: request.destination_parent.clone(),
            destination_name,
            destination_conflict_policy: request.destination_conflict_policy,
            replace_managed_installation_id,
            inspection: inspection.clone(),
            source_set: source_set.clone(),
            setup_unpack,
        };
        // One preparation runs at a time, so a stage of this installation
        // that is not this operation's was left by an unpack cut short. It
        // never stops this one.
        self.installer
            .remove_cut_short_unpacks(
                &request.destination_parent,
                &request.installation_id,
                Some(&request.operation_id),
            )
            .ok();
        let extracted = self.installer.extract(&execution, cancellation, progress)?;
        if let Err(error) = cancellation.check() {
            let _ = self.installer.rollback(&extracted.destination_root);
            return Err(error);
        }
        let (content_root, preferred_action, inner_unpack, unpacked_files) =
            match extracted.unpacked_setup {
                Some(unpacked) => {
                    let start = unpacked_setup_start(
                        unpacked.start_command.as_deref(),
                        &unpacked.record,
                        &unpacked.files,
                    );
                    (
                        start.content_root,
                        start.preferred_action,
                        Some(unpacked.record),
                        unpacked.files,
                    )
                }
                None => (
                    inspection.install_plan.content_root.clone(),
                    extracted
                        .install_information_start
                        .or_else(|| inspection.install_plan.preferred_action.clone()),
                    None,
                    Vec::new(),
                ),
            };
        let mut prepared = PreparedPackageInstallation {
            installation_id: request.installation_id.clone(),
            destination_root: extracted.destination_root,
            content_root,
            preferred_action,
            source_set,
            archive_retention: request.archive_retention,
            sources_deleted: false,
            source_cleanup_error: None,
            installed_file_count: extracted.installed_file_count,
            installed_bytes: extracted.installed_bytes,
            prepared_at: request.prepared_at,
            version: inspection
                .catalog_release
                .as_ref()
                .and_then(CatalogPackageRelease::game_version),
            inner_unpack,
        };
        if let Err(error) = self
            .unpacked_files
            .save_installed_package(&prepared, &unpacked_files)
        {
            let _ = self.installer.rollback(&prepared.destination_root);
            return Err(error);
        }
        self.installer.commit(&prepared.destination_root)?;

        if request.archive_retention == ArchiveRetentionPolicy::DeleteAfterVerifiedInstall {
            progress.publish(&PackagePreparationProgress {
                operation_id: request.operation_id.clone(),
                installation_id: request.installation_id.clone(),
                stage: PackagePreparationStage::CleaningSources,
                counters: completed_counters(&prepared),
                current_path: None,
                detail: "Removing the complete verified source-volume set".to_owned(),
            })?;
            match self
                .installer
                .delete_sources(&source_root, &prepared.source_set)
            {
                Ok(()) => prepared.sources_deleted = true,
                Err(error) => prepared.source_cleanup_error = Some(error.to_string()),
            }
            self.preparations.save_prepared_package(&prepared)?;
        }
        progress.publish(&PackagePreparationProgress {
            operation_id: request.operation_id,
            installation_id: request.installation_id,
            stage: PackagePreparationStage::Completed,
            counters: completed_counters(&prepared),
            current_path: None,
            detail: prepared.source_cleanup_error.clone().map_or_else(
                || "Package prepared and verified".to_owned(),
                |error| format!("Package prepared; source cleanup needs attention: {error}"),
            ),
        })?;
        Ok(prepared)
    }

    pub fn inspect_destination(
        &self,
        installation_id: &InstallationId,
        destination_parent: String,
    ) -> Result<PackageDestinationPreview, PackagePreparationError> {
        let installation = self
            .installations
            .read(installation_id)?
            .ok_or_else(|| InstallationLibraryError::NotFound(installation_id.0.clone()))?;
        let inspection = installation
            .detection
            .package_inspection
            .as_ref()
            .ok_or(PackagePreparationError::MissingInspection)?;
        if let Some(prepared) = self.preparations.read_prepared_package(installation_id)? {
            return Err(PackagePreparationError::AlreadyPrepared(
                prepared.destination_root,
            ));
        }
        self.inspect_destination_preview(PackageDestinationInspection {
            installation_id: installation_id.clone(),
            destination_parent,
            destination_name: destination_name(&installation, inspection),
        })
    }

    /// A package that holds one program and nothing else may be an
    /// installer; the installer adapter tells whether it is one it knows.
    fn setup_unpack(
        &self,
        source_root: &str,
        inspection: &PackageInspection,
        source_set: &PackageSourceSet,
    ) -> Result<SetupUnpack, PackagePreparationError> {
        if inspection.file_count != 1 {
            return Ok(SetupUnpack::Off);
        }
        let manifest = self
            .manifests
            .read_manifest(source_root, source_set)
            .map_err(PackagePreparationError::adapter)?;
        Ok(sole_executable(&manifest)
            .cloned()
            .map_or(SetupUnpack::Off, SetupUnpack::WhenRecognized))
    }

    fn inspect_destination_preview(
        &self,
        request: PackageDestinationInspection,
    ) -> Result<PackageDestinationPreview, PackagePreparationError> {
        let mut preview = self.installer.inspect_destination(&request)?;
        if preview.state == PackageDestinationState::ManagedOtherInstallation
            && let Some(owner) = preview.managed_installation_id.as_ref()
            && self.installations.read(owner)?.is_none()
        {
            preview.state = PackageDestinationState::ManagedOrphanedInstallation;
        }
        Ok(preview)
    }
}

/// The folder of a newer release beside the one in use: always named by
/// its version, so it is never the folder the work is played from now.
fn versioned_destination_name(
    installation: &Installation,
    inspection: &PackageInspection,
) -> String {
    let named = destination_name(installation, inspection);
    let Some(release) = inspection.catalog_release.as_ref() else {
        return named;
    };
    if release.rom_count > 1 && release.rom_position > 0 {
        return named;
    }
    let label = [release.version.as_str(), release.update_date.as_str()]
        .into_iter()
        .find(|value| !value.trim().is_empty())
        .map(str::trim)
        .map(sanitize_directory_name)
        .unwrap_or_else(|| "update".to_owned());
    sanitize_directory_name(&format!("{named} ({label})"))
}

fn destination_name(installation: &Installation, inspection: &PackageInspection) -> String {
    let identity = match installation.overrides.catalog_identity.as_ref() {
        Some(ManualCatalogIdentity::CatalogWork { work_code }) => Some(work_code.as_str()),
        Some(ManualCatalogIdentity::Unidentified) => None,
        None => installation
            .detection
            .catalog_identity
            .as_ref()
            .map(|identity| identity.work_code.as_str()),
    };
    let fallback = inspection
        .source
        .relative_path
        .as_str()
        .rsplit('/')
        .next()
        .unwrap_or("DLA Work")
        .split('.')
        .next()
        .unwrap_or("DLA Work");
    let base = sanitize_directory_name(identity.unwrap_or(fallback));
    let Some(release) = inspection.catalog_release.as_ref() else {
        return base;
    };
    if release.rom_count <= 1 || release.rom_position == 0 {
        return base;
    }
    let label = [release.version.as_str(), release.update_date.as_str()]
        .into_iter()
        .find(|value| !value.trim().is_empty())
        .map(str::trim)
        .map(sanitize_directory_name)
        .filter(|value| value != "DLA Work")
        .unwrap_or_else(|| format!("Package {}", release.rom_position + 1));
    sanitize_directory_name(&format!("{base} ({label})"))
}

pub(crate) fn sanitize_directory_name(value: &str) -> String {
    let sanitized = value
        .chars()
        .map(|character| match character {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
            _ => character,
        })
        .collect::<String>();
    let sanitized = sanitized.trim().trim_end_matches(['.', ' ']);
    if sanitized.is_empty() {
        "DLA Work".to_owned()
    } else {
        sanitized.to_owned()
    }
}

fn progress_value(
    request: &ExecutePackagePreparationRequest,
    stage: PackagePreparationStage,
    inspection: &PackageInspection,
    current_path: Option<String>,
    detail: &str,
) -> PackagePreparationProgress {
    PackagePreparationProgress {
        operation_id: request.operation_id.clone(),
        installation_id: request.installation_id.clone(),
        stage,
        counters: PackagePreparationCounters {
            total_bytes: inspection.total_uncompressed_bytes,
            total_files: inspection.file_count,
            ..PackagePreparationCounters::default()
        },
        current_path,
        detail: detail.to_owned(),
    }
}

fn completed_counters(prepared: &PreparedPackageInstallation) -> PackagePreparationCounters {
    PackagePreparationCounters {
        total_bytes: prepared.installed_bytes,
        processed_bytes: prepared.installed_bytes,
        total_files: prepared.installed_file_count,
        processed_files: prepared.installed_file_count,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use dla_domain::{
        installation::{
            InstallationDetection, InstallationOverrides, InstallationPlatform, InstallationStatus,
            RelativePath,
        },
        package::{
            ArchiveFormat, GameVersion, InnerUnpackFile, InnerUnpackSetup, InstallPlan,
            PackageClassification, PackageContentKind, PackageLaunchCandidate, PackageManifest,
            PackageManifestEntry, PackageSourceSetKind, SelfExtractorFamily, SourceArtifact,
            SourceArtifactKind,
        },
        scanner::ScanEntryId,
    };

    use crate::package_inspection::PackageManifestError;

    use super::*;

    struct MemoryInstallations {
        installation: Installation,
    }

    impl InstallationStore for MemoryInstallations {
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

    struct MemoryPreparations {
        saved: Mutex<Vec<PreparedPackageInstallation>>,
        fail_next_save: std::sync::atomic::AtomicBool,
    }

    impl PackagePreparationStore for MemoryPreparations {
        fn read_prepared_package(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Option<PreparedPackageInstallation>, PackagePreparationError> {
            Ok(self.saved.lock().expect("preparations").last().cloned())
        }

        fn save_prepared_package(
            &self,
            prepared: &PreparedPackageInstallation,
        ) -> Result<(), PackagePreparationError> {
            if self.fail_next_save.swap(false, Ordering::AcqRel) {
                return Err(PackagePreparationError::persistence("fixture failure"));
            }
            self.saved
                .lock()
                .expect("preparations")
                .push(prepared.clone());
            Ok(())
        }
    }

    /// Saves the record through the preparations fake and keeps the files.
    struct MemoryUnpackedFiles {
        preparations: Arc<MemoryPreparations>,
        files: Mutex<Vec<InnerUnpackFile>>,
    }

    impl MemoryUnpackedFiles {
        fn new(preparations: &Arc<MemoryPreparations>) -> Arc<Self> {
            Arc::new(Self {
                preparations: Arc::clone(preparations),
                files: Mutex::new(Vec::new()),
            })
        }
    }

    impl UnpackedFileStore for MemoryUnpackedFiles {
        fn save_installed_package(
            &self,
            prepared: &PreparedPackageInstallation,
            unpacked_files: &[InnerUnpackFile],
        ) -> Result<(), PackagePreparationError> {
            self.preparations.save_prepared_package(prepared)?;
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

    struct FixedManifest {
        paths: Vec<&'static str>,
        reads: AtomicUsize,
    }

    impl PackageManifestReader for FixedManifest {
        fn read_manifest(
            &self,
            _root_path: &str,
            _source_set: &PackageSourceSet,
        ) -> Result<PackageManifest, PackageManifestError> {
            self.reads.fetch_add(1, Ordering::AcqRel);
            let entries = self
                .paths
                .iter()
                .enumerate()
                .map(|(index, path)| PackageManifestEntry {
                    entry_index: index as u64,
                    relative_path: Some(RelativePath::parse(*path).expect("manifest path")),
                    raw_name: (*path).to_owned(),
                    is_directory: false,
                    is_symlink: false,
                    encrypted: false,
                    compressed_size: 1,
                    uncompressed_size: 1,
                    crc32: 0,
                })
                .collect::<Vec<_>>();
            Ok(PackageManifest {
                format: ArchiveFormat::Zip,
                file_count: entries.len() as u64,
                directory_count: 0,
                total_compressed_bytes: entries.len() as u64,
                total_uncompressed_bytes: entries.len() as u64,
                entries,
                common_root: None,
                safety: PackageSafety::Safe,
                issues: Vec::new(),
            })
        }
    }

    struct RecordingProgress {
        published: Mutex<Vec<PackagePreparationProgress>>,
    }

    impl PackagePreparationProgressSink for RecordingProgress {
        fn publish(
            &self,
            progress: &PackagePreparationProgress,
        ) -> Result<(), PackagePreparationError> {
            self.published
                .lock()
                .expect("published")
                .push(progress.clone());
            Ok(())
        }
    }

    struct RecordingInstaller {
        cancel_after_extract: bool,
        delete_error: bool,
        unpacked_setup: Mutex<Option<UnpackedSetup>>,
        install_information_start: Mutex<Option<PackageLaunchCandidate>>,
        rollbacks: Mutex<Vec<String>>,
        executions: Mutex<Vec<PackageInstallExecution>>,
        destination_preview: Mutex<Option<PackageDestinationPreview>>,
        commits: AtomicUsize,
        deletes: AtomicUsize,
        deleted_from: Mutex<Vec<String>>,
        cut_short: Mutex<Vec<(String, InstallationId, Option<String>)>>,
    }

    impl PackageInstaller for RecordingInstaller {
        /// Fails, as a folder that cannot be deleted does.
        fn remove_cut_short_unpacks(
            &self,
            destination_parent: &str,
            installation_id: &InstallationId,
            running: Option<&str>,
        ) -> Result<usize, PackagePreparationError> {
            self.cut_short.lock().expect("cut short").push((
                destination_parent.to_owned(),
                installation_id.clone(),
                running.map(str::to_owned),
            ));
            Err(PackagePreparationError::adapter("permission denied"))
        }

        fn inspect_destination(
            &self,
            request: &PackageDestinationInspection,
        ) -> Result<PackageDestinationPreview, PackagePreparationError> {
            if let Some(preview) = self
                .destination_preview
                .lock()
                .expect("destination preview")
                .clone()
            {
                return Ok(preview);
            }
            Ok(PackageDestinationPreview {
                state: PackageDestinationState::Available,
                destination_name: request.destination_name.clone(),
                keep_both_destination_name: None,
                managed_installation_id: None,
            })
        }

        fn extract(
            &self,
            request: &PackageInstallExecution,
            cancellation: &PackagePreparationCancellationToken,
            _progress: &dyn PackagePreparationProgressSink,
        ) -> Result<PackageExtractionResult, PackagePreparationError> {
            self.executions
                .lock()
                .expect("executions")
                .push(request.clone());
            if self.cancel_after_extract {
                cancellation.cancel();
            }
            let unpacked_setup = self.unpacked_setup.lock().expect("unpacked setup").clone();
            let (installed_file_count, installed_bytes) = match &unpacked_setup {
                Some(unpacked) => (
                    unpacked.files.len() as u64,
                    unpacked.files.iter().map(|file| file.size_bytes).sum(),
                ),
                None => (2, 7),
            };
            Ok(PackageExtractionResult {
                destination_root: "/library/RJ000001".to_owned(),
                installed_file_count,
                installed_bytes,
                unpacked_setup,
                install_information_start: self
                    .install_information_start
                    .lock()
                    .expect("install information start")
                    .clone(),
            })
        }

        fn rollback(&self, destination_root: &str) -> Result<(), PackagePreparationError> {
            self.rollbacks
                .lock()
                .expect("rollbacks")
                .push(destination_root.to_owned());
            Ok(())
        }

        fn commit(&self, _destination_root: &str) -> Result<(), PackagePreparationError> {
            self.commits.fetch_add(1, Ordering::AcqRel);
            Ok(())
        }

        fn delete_sources(
            &self,
            source_root: &str,
            _source_set: &PackageSourceSet,
        ) -> Result<(), PackagePreparationError> {
            self.deletes.fetch_add(1, Ordering::AcqRel);
            self.deleted_from
                .lock()
                .expect("deleted from")
                .push(source_root.to_owned());
            if self.delete_error {
                Err(PackagePreparationError::adapter("cleanup fixture failure"))
            } else {
                Ok(())
            }
        }
    }

    struct NoopProgress;

    impl PackagePreparationProgressSink for NoopProgress {
        fn publish(
            &self,
            _progress: &PackagePreparationProgress,
        ) -> Result<(), PackagePreparationError> {
            Ok(())
        }
    }

    #[test]
    fn destination_names_never_preserve_native_path_metacharacters() {
        assert_eq!(sanitize_directory_name("RJ:01/Bad*Name"), "RJ_01_Bad_Name");
        assert_eq!(sanitize_directory_name("..."), "DLA Work");
    }

    #[test]
    fn exact_catalog_releases_use_stable_versioned_destination_names() {
        let mut installation = installation();
        installation.detection.catalog_identity = Some(dla_domain::installation::CatalogIdentity {
            work_code: "RJ00000110".to_owned(),
            confidence: dla_domain::scanner::ScanMatchConfidence::Exact,
            reason_codes: vec!["archive_sha256_match".to_owned()],
        });
        installation
            .detection
            .package_inspection
            .as_mut()
            .expect("inspection")
            .catalog_release = Some(CatalogPackageRelease {
            rom_position: 0,
            rom_count: 2,
            name: "RJ00000110.zip".to_owned(),
            version: "2.0".to_owned(),
            update_date: "2026-08-24".to_owned(),
        });
        let inspection = installation
            .detection
            .package_inspection
            .as_ref()
            .expect("inspection");
        assert_eq!(destination_name(&installation, inspection), "RJ00000110");

        installation
            .detection
            .package_inspection
            .as_mut()
            .expect("inspection")
            .catalog_release = Some(CatalogPackageRelease {
            rom_position: 1,
            rom_count: 2,
            name: "RJ00000110-old.zip".to_owned(),
            version: String::new(),
            update_date: "2020-02-02".to_owned(),
        });
        assert_eq!(
            destination_name(
                &installation,
                installation
                    .detection
                    .package_inspection
                    .as_ref()
                    .expect("inspection"),
            ),
            "RJ00000110 (2020-02-02)"
        );
    }

    #[test]
    fn orphaned_managed_destinations_require_explicit_replacement_authorization() {
        let preparations = Arc::new(MemoryPreparations {
            saved: Mutex::new(Vec::new()),
            fail_next_save: std::sync::atomic::AtomicBool::new(false),
        });
        let installer = Arc::new(recording_installer(false, false));
        *installer
            .destination_preview
            .lock()
            .expect("destination preview") = Some(PackageDestinationPreview {
            state: PackageDestinationState::ManagedOtherInstallation,
            destination_name: "RJ000001".to_owned(),
            keep_both_destination_name: Some("RJ000001 (2)".to_owned()),
            managed_installation_id: Some(InstallationId("removed-installation".to_owned())),
        });
        let service = service(Arc::clone(&preparations), Arc::clone(&installer));
        let preview = service
            .inspect_destination(
                &InstallationId("installation".to_owned()),
                "/library".to_owned(),
            )
            .expect("preview");
        assert_eq!(
            preview.state,
            PackageDestinationState::ManagedOrphanedInstallation
        );

        let mut replacement = request(ArchiveRetentionPolicy::Keep);
        replacement.destination_conflict_policy = PackageDestinationConflictPolicy::ReplaceExisting;
        service
            .execute(
                replacement,
                &PackagePreparationCancellationToken::default(),
                &NoopProgress,
            )
            .expect("replacement");
        assert_eq!(
            installer.executions.lock().expect("executions")[0]
                .replace_managed_installation_id
                .as_ref()
                .map(|id| id.0.as_str()),
            Some("removed-installation")
        );
    }

    #[test]
    fn rolls_back_activation_when_persistence_fails() {
        let preparations = Arc::new(MemoryPreparations {
            saved: Mutex::new(Vec::new()),
            fail_next_save: std::sync::atomic::AtomicBool::new(true),
        });
        let installer = Arc::new(recording_installer(false, false));
        let service = service(Arc::clone(&preparations), Arc::clone(&installer));

        let error = service
            .execute(
                request(ArchiveRetentionPolicy::Keep),
                &PackagePreparationCancellationToken::default(),
                &NoopProgress,
            )
            .expect_err("persistence failure");

        assert!(matches!(error, PackagePreparationError::Persistence(_)));
        assert_eq!(
            installer.rollbacks.lock().expect("rollbacks").as_slice(),
            ["/library/RJ000001"]
        );
        assert_eq!(installer.commits.load(Ordering::Acquire), 0);
    }

    #[test]
    fn rolls_back_when_cancellation_arrives_before_persistence() {
        let preparations = Arc::new(MemoryPreparations {
            saved: Mutex::new(Vec::new()),
            fail_next_save: std::sync::atomic::AtomicBool::new(false),
        });
        let installer = Arc::new(recording_installer(true, false));
        let service = service(Arc::clone(&preparations), Arc::clone(&installer));

        let error = service
            .execute(
                request(ArchiveRetentionPolicy::Keep),
                &PackagePreparationCancellationToken::default(),
                &NoopProgress,
            )
            .expect_err("cancelled preparation");

        assert!(matches!(error, PackagePreparationError::Cancelled));
        assert!(preparations.saved.lock().expect("preparations").is_empty());
        assert_eq!(installer.rollbacks.lock().expect("rollbacks").len(), 1);
    }

    #[test]
    fn preserves_a_verified_installation_when_optional_source_cleanup_fails() {
        let preparations = Arc::new(MemoryPreparations {
            saved: Mutex::new(Vec::new()),
            fail_next_save: std::sync::atomic::AtomicBool::new(false),
        });
        let installer = Arc::new(recording_installer(false, true));
        let service = service(Arc::clone(&preparations), Arc::clone(&installer));

        let prepared = service
            .execute(
                request(ArchiveRetentionPolicy::DeleteAfterVerifiedInstall),
                &PackagePreparationCancellationToken::default(),
                &NoopProgress,
            )
            .expect("verified installation");

        assert!(!prepared.sources_deleted);
        assert!(prepared.source_cleanup_error.is_some());
        assert_eq!(installer.deletes.load(Ordering::Acquire), 1);
        assert!(installer.rollbacks.lock().expect("rollbacks").is_empty());
        assert_eq!(installer.commits.load(Ordering::Acquire), 1);
        assert_eq!(preparations.saved.lock().expect("preparations").len(), 2);
    }

    #[test]
    fn an_update_unpacks_the_download_beside_the_folder_in_use_and_keeps_its_version() {
        let preparations = Arc::new(MemoryPreparations {
            saved: Mutex::new(Vec::new()),
            fail_next_save: std::sync::atomic::AtomicBool::new(false),
        });
        let installer = Arc::new(recording_installer(false, false));
        service(Arc::clone(&preparations), Arc::clone(&installer))
            .execute(
                request(ArchiveRetentionPolicy::Keep),
                &PackagePreparationCancellationToken::default(),
                &NoopProgress,
            )
            .expect("first installation");
        let mut newer = installation();
        newer
            .detection
            .package_inspection
            .as_mut()
            .expect("inspection")
            .catalog_release = Some(CatalogPackageRelease {
            rom_position: 0,
            rom_count: 1,
            name: "RJ000001.zip".to_owned(),
            version: "1.12".to_owned(),
            update_date: "2026-12-01".to_owned(),
        });
        let service = PackagePreparationService::new(
            Arc::new(MemoryInstallations {
                installation: newer,
            }),
            Arc::clone(&preparations) as Arc<dyn PackagePreparationStore>,
            MemoryUnpackedFiles::new(&preparations),
            Arc::new(two_file_manifest()),
            Arc::clone(&installer) as Arc<dyn PackageInstaller>,
        );

        let updated = service
            .execute(
                ExecutePackagePreparationRequest {
                    update_from: Some("/library/.dla-downloads/RJ000001".to_owned()),
                    ..request(ArchiveRetentionPolicy::DeleteAfterVerifiedInstall)
                },
                &PackagePreparationCancellationToken::default(),
                &NoopProgress,
            )
            .expect("update");

        let executions = installer.executions.lock().expect("executions");
        assert_eq!(
            executions[1].source_root,
            "/library/.dla-downloads/RJ000001"
        );
        assert_eq!(executions[1].destination_name, "RJ000001 (1.12)");
        // Before each unpack, what one of the same entry cut short beside it
        // goes, and a folder that cannot go stops nothing.
        let cut_short = (
            "/library".to_owned(),
            InstallationId("installation".to_owned()),
            Some("operation".to_owned()),
        );
        assert_eq!(
            *installer.cut_short.lock().expect("cut short"),
            [cut_short.clone(), cut_short]
        );
        // The archives the work was first added from are the user's own.
        assert_eq!(
            installer
                .deleted_from
                .lock()
                .expect("deleted from")
                .as_slice(),
            ["/library/.dla-downloads/RJ000001"]
        );
        assert_eq!(
            updated.version,
            Some(GameVersion {
                day: "2026-12-01".to_owned(),
                version: Some("1.12".to_owned()),
            })
        );
    }

    #[test]
    fn an_update_needs_the_work_unpacked() {
        let preparations = Arc::new(MemoryPreparations {
            saved: Mutex::new(Vec::new()),
            fail_next_save: std::sync::atomic::AtomicBool::new(false),
        });
        let installer = Arc::new(recording_installer(false, false));

        let error = service(preparations, Arc::clone(&installer))
            .execute(
                ExecutePackagePreparationRequest {
                    update_from: Some("/library/.dla-downloads/RJ000001".to_owned()),
                    ..request(ArchiveRetentionPolicy::Keep)
                },
                &PackagePreparationCancellationToken::default(),
                &NoopProgress,
            )
            .expect_err("nothing to update");

        assert!(matches!(error, PackagePreparationError::Adapter(_)));
        assert!(installer.executions.lock().expect("executions").is_empty());
    }

    #[test]
    fn a_package_of_more_than_one_file_is_unpacked_as_it_is() {
        let preparations = Arc::new(MemoryPreparations {
            saved: Mutex::new(Vec::new()),
            fail_next_save: std::sync::atomic::AtomicBool::new(false),
        });
        let installer = Arc::new(recording_installer(false, false));
        let manifests = Arc::new(two_file_manifest());
        let unpacked_files = MemoryUnpackedFiles::new(&preparations);
        PackagePreparationService::new(
            Arc::new(MemoryInstallations {
                installation: installation(),
            }),
            preparations,
            Arc::clone(&unpacked_files) as Arc<dyn UnpackedFileStore>,
            Arc::clone(&manifests) as Arc<dyn PackageManifestReader>,
            Arc::clone(&installer) as Arc<dyn PackageInstaller>,
        )
        .execute(
            request(ArchiveRetentionPolicy::Keep),
            &PackagePreparationCancellationToken::default(),
            &NoopProgress,
        )
        .expect("installation");

        assert_eq!(manifests.reads.load(Ordering::Acquire), 0);
        assert_eq!(
            installer.executions.lock().expect("executions")[0].setup_unpack,
            SetupUnpack::Off
        );
    }

    #[test]
    fn a_package_installed_as_its_files_starts_what_its_install_information_names() {
        let preparations = Arc::new(MemoryPreparations {
            saved: Mutex::new(Vec::new()),
            fail_next_save: std::sync::atomic::AtomicBool::new(false),
        });
        let installer = Arc::new(recording_installer(false, false));
        let named = PackageLaunchCandidate {
            action: dla_domain::installation::LaunchActionKind::LaunchExecutable,
            relative_path: RelativePath::parse("Work/Sample.exe").expect("program"),
            supported_platforms: vec![InstallationPlatform::Windows],
            confidence: dla_domain::installation::InferenceConfidence::High,
            reason_codes: vec!["install_information_execute_file".to_owned()],
            expected_sha256: None,
        };
        *installer
            .install_information_start
            .lock()
            .expect("install information start") = Some(named.clone());
        let unpacked_files = MemoryUnpackedFiles::new(&preparations);

        let prepared = PackagePreparationService::new(
            Arc::new(MemoryInstallations {
                installation: installation(),
            }),
            preparations,
            Arc::clone(&unpacked_files) as Arc<dyn UnpackedFileStore>,
            Arc::new(two_file_manifest()),
            Arc::clone(&installer) as Arc<dyn PackageInstaller>,
        )
        .execute(
            request(ArchiveRetentionPolicy::Keep),
            &PackagePreparationCancellationToken::default(),
            &NoopProgress,
        )
        .expect("installation");

        assert_eq!(prepared.preferred_action, Some(named));
        assert_eq!(prepared.content_root, None);
        assert_eq!(prepared.inner_unpack, None);
    }

    #[test]
    fn an_unpacked_installer_gives_the_start_program_and_counts_of_its_files() {
        let preparations = Arc::new(MemoryPreparations {
            saved: Mutex::new(Vec::new()),
            fail_next_save: std::sync::atomic::AtomicBool::new(false),
        });
        let installer = Arc::new(recording_installer(false, false));
        let record = InnerUnpack {
            family: SelfExtractorFamily::LhaSfx,
            setup: InnerUnpackSetup {
                relative_path: RelativePath::parse("Disk/VIPER.exe").expect("setup"),
                size_bytes: 40,
                sha256: "a".repeat(64),
            },
        };
        let files = ["Disk/Bin/SGS.DAT", "Disk/Bin/SGS.EXE", "Disk/Game.exe"]
            .into_iter()
            .map(|path| InnerUnpackFile {
                relative_path: RelativePath::parse(path).expect("file"),
                size_bytes: 10,
            })
            .collect::<Vec<_>>();
        *installer.unpacked_setup.lock().expect("unpacked setup") = Some(UnpackedSetup {
            record: record.clone(),
            files: files.clone(),
            start_command: Some("Bin\\sgs.exe".to_owned()),
        });
        let progress = RecordingProgress {
            published: Mutex::new(Vec::new()),
        };
        let unpacked_files = MemoryUnpackedFiles::new(&preparations);

        let prepared = setup_service(&unpacked_files, Arc::clone(&installer))
            .execute(
                request(ArchiveRetentionPolicy::DeleteAfterVerifiedInstall),
                &PackagePreparationCancellationToken::default(),
                &progress,
            )
            .expect("installation");

        assert_eq!(
            installer.executions.lock().expect("executions")[0].setup_unpack,
            SetupUnpack::WhenRecognized(RelativePath::parse("Disk/VIPER.exe").expect("setup"))
        );
        let action = prepared.preferred_action.as_ref().expect("start program");
        assert_eq!(action.relative_path.as_str(), "Disk/Bin/SGS.EXE");
        assert_eq!(action.reason_codes, vec!["setup_command"]);
        assert_eq!(
            prepared.content_root.as_ref().map(RelativePath::as_str),
            Some("Disk/Bin")
        );
        assert_eq!(prepared.inner_unpack.as_ref(), Some(&record));
        assert_eq!(
            (prepared.installed_file_count, prepared.installed_bytes),
            (3, 30)
        );
        assert_eq!(
            preparations.saved.lock().expect("saved").last(),
            Some(&prepared)
        );
        assert_eq!(*unpacked_files.files.lock().expect("files"), files);
        let published = progress.published.lock().expect("published");
        for stage in [
            PackagePreparationStage::CleaningSources,
            PackagePreparationStage::Completed,
        ] {
            let counters = &published
                .iter()
                .find(|progress| progress.stage == stage)
                .expect("stage published")
                .counters;
            assert_eq!(
                (counters.total_files, counters.processed_bytes),
                (3, 30),
                "{stage:?}"
            );
        }
    }

    #[test]
    fn an_installer_the_adapter_does_not_know_is_installed_as_it_is() {
        let preparations = Arc::new(MemoryPreparations {
            saved: Mutex::new(Vec::new()),
            fail_next_save: std::sync::atomic::AtomicBool::new(false),
        });
        let installer = Arc::new(recording_installer(false, false));
        let unpacked_files = MemoryUnpackedFiles::new(&preparations);
        unpacked_files
            .files
            .lock()
            .expect("files")
            .push(InnerUnpackFile {
                relative_path: RelativePath::parse("Disk/Old.exe").expect("file"),
                size_bytes: 1,
            });

        let prepared = setup_service(&unpacked_files, Arc::clone(&installer))
            .execute(
                request(ArchiveRetentionPolicy::Keep),
                &PackagePreparationCancellationToken::default(),
                &NoopProgress,
            )
            .expect("installation");

        assert!(matches!(
            installer.executions.lock().expect("executions")[0].setup_unpack,
            SetupUnpack::WhenRecognized(_)
        ));
        assert_eq!(prepared.inner_unpack, None);
        assert_eq!(
            prepared
                .preferred_action
                .map(|action| action.relative_path.as_str().to_owned()),
            Some("Disk/VIPER.exe".to_owned())
        );
        assert_eq!(
            prepared.content_root.as_ref().map(RelativePath::as_str),
            Some("Disk")
        );
        assert!(unpacked_files.files.lock().expect("files").is_empty());
    }

    /// A package of one program, which its inspection takes for the game.
    fn setup_service(
        unpacked_files: &Arc<MemoryUnpackedFiles>,
        installer: Arc<RecordingInstaller>,
    ) -> PackagePreparationService {
        let mut installation = installation();
        let inspection = installation
            .detection
            .package_inspection
            .as_mut()
            .expect("inspection");
        inspection.entry_count = 1;
        inspection.file_count = 1;
        inspection.install_plan.content_root = Some(RelativePath::parse("Disk").expect("root"));
        inspection.install_plan.preferred_action = Some(PackageLaunchCandidate {
            action: dla_domain::installation::LaunchActionKind::LaunchExecutable,
            relative_path: RelativePath::parse("Disk/VIPER.exe").expect("program"),
            supported_platforms: vec![InstallationPlatform::Windows],
            confidence: dla_domain::installation::InferenceConfidence::Low,
            reason_codes: vec!["windows_executable".to_owned()],
            expected_sha256: None,
        });
        PackagePreparationService::new(
            Arc::new(MemoryInstallations { installation }),
            Arc::clone(&unpacked_files.preparations) as Arc<dyn PackagePreparationStore>,
            Arc::clone(unpacked_files) as Arc<dyn UnpackedFileStore>,
            Arc::new(FixedManifest {
                paths: vec!["Disk/VIPER.exe"],
                reads: AtomicUsize::new(0),
            }),
            installer,
        )
    }

    fn two_file_manifest() -> FixedManifest {
        FixedManifest {
            paths: vec!["Work/Game.exe", "Work/data.bin"],
            reads: AtomicUsize::new(0),
        }
    }

    fn service(
        preparations: Arc<MemoryPreparations>,
        installer: Arc<RecordingInstaller>,
    ) -> PackagePreparationService {
        PackagePreparationService::new(
            Arc::new(MemoryInstallations {
                installation: installation(),
            }),
            Arc::clone(&preparations) as Arc<dyn PackagePreparationStore>,
            MemoryUnpackedFiles::new(&preparations),
            Arc::new(two_file_manifest()),
            installer,
        )
    }

    fn recording_installer(cancel_after_extract: bool, delete_error: bool) -> RecordingInstaller {
        RecordingInstaller {
            cancel_after_extract,
            delete_error,
            unpacked_setup: Mutex::new(None),
            install_information_start: Mutex::new(None),
            rollbacks: Mutex::new(Vec::new()),
            executions: Mutex::new(Vec::new()),
            destination_preview: Mutex::new(None),
            commits: AtomicUsize::new(0),
            deletes: AtomicUsize::new(0),
            deleted_from: Mutex::new(Vec::new()),
            cut_short: Mutex::new(Vec::new()),
        }
    }

    fn request(archive_retention: ArchiveRetentionPolicy) -> ExecutePackagePreparationRequest {
        ExecutePackagePreparationRequest {
            update_from: None,
            operation_id: "operation".to_owned(),
            installation_id: InstallationId("installation".to_owned()),
            destination_parent: "/library".to_owned(),
            destination_conflict_policy: PackageDestinationConflictPolicy::Refuse,
            archive_retention,
            prepared_at: "2026-08-08T00:01:00Z".to_owned(),
        }
    }

    fn installation() -> Installation {
        let source = SourceArtifact {
            scan_entry_id: ScanEntryId("archive".to_owned()),
            kind: SourceArtifactKind::Archive,
            relative_path: RelativePath::parse("RJ000001.zip").expect("source path"),
            size_bytes: Some(5),
            sha256: None,
        };
        let source_set = PackageSourceSet {
            kind: PackageSourceSetKind::SingleArchive,
            volumes: vec![source.clone()],
        };
        Installation {
            id: InstallationId("installation".to_owned()),
            scan_root_id: None,
            root_path: "/incoming".to_owned(),
            platform: InstallationPlatform::Linux,
            status: InstallationStatus::NeedsReview,
            detection: InstallationDetection {
                source_scan_session_id: None,
                catalog_identity: None,
                suggested_status: InstallationStatus::NeedsReview,
                content_items: Vec::new(),
                launch_candidates: Vec::new(),
                package_inspection: Some(PackageInspection {
                    source,
                    source_set: Some(source_set),
                    catalog_release: None,
                    format: ArchiveFormat::Zip,
                    safety: PackageSafety::Safe,
                    entry_count: 2,
                    file_count: 2,
                    directory_count: 0,
                    total_compressed_bytes: 5,
                    total_uncompressed_bytes: 7,
                    common_root: None,
                    issues: Vec::new(),
                    classification: PackageClassification {
                        content_kind: PackageContentKind::Unknown,
                        engine: None,
                        platform: InstallationPlatform::Linux,
                        confidence: dla_domain::installation::InferenceConfidence::Low,
                        reason_codes: vec!["fixture".to_owned()],
                        content_root: None,
                        launch_candidates: Vec::new(),
                    },
                    install_plan: InstallPlan {
                        requires_extraction: true,
                        content_root: None,
                        preferred_action: None,
                        archive_retention: ArchiveRetentionPolicy::Keep,
                    },
                    inspected_at: "2026-08-08T00:00:00Z".to_owned(),
                }),
            },
            overrides: InstallationOverrides::default(),
            discovered_at: "2026-08-08T00:00:00Z".to_owned(),
            updated_at: "2026-08-08T00:00:00Z".to_owned(),
        }
    }
}
