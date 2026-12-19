use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use dla_application::{
    package_inspection::PackageManifestReader,
    package_preparation::{
        PackageDestinationConflictPolicy, PackageDestinationInspection, PackageDestinationPreview,
        PackageDestinationState, PackageExtractionResult, PackageInstallExecution,
        PackageInstaller, PackagePreparationCancellationToken, PackagePreparationError,
        PackagePreparationProgressSink,
    },
};
use dla_domain::package::{
    ArchiveFormat, PackageManifest, PackagePreparationCounters, PackagePreparationProgress,
    PackagePreparationStage, PackageSafety, PackageSourceSet,
};
use fs2::available_space;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use walkdir::WalkDir;
use zip::ZipArchive;

use crate::{
    DesktopPackageManifestReader,
    install_information::named_start,
    portable_path,
    rar_tool::{RarTool, RarToolKind, rar_tool_candidates},
    self_extractor::{SETUP_UNPACK_FOLDER, unpack_setup},
    source::resolve_source_files,
};

const COPY_BUFFER_BYTES: usize = 128 * 1024;
const MINIMUM_FREE_SPACE_MARGIN: u64 = 64 * 1024 * 1024;
pub(crate) const INSTALLATION_MARKER: &str = ".dla-installation.json";
pub(crate) const STAGING_MARKER: &str = ".dla-stage.json";
pub(crate) const SOURCE_CLEANUP_MARKER: &str = ".dla-source-cleanup.json";
pub(crate) const REPLACEMENT_MARKER: &str = ".dla-replacement.json";

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstallationMarker {
    pub operation_id: String,
    pub installation_id: dla_domain::installation::InstallationId,
    pub installed_file_count: u64,
    pub installed_bytes: u64,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StagingMarker {
    pub operation_id: String,
    pub installation_id: dla_domain::installation::InstallationId,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceCleanupMarker {
    pub file_names: Vec<String>,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReplacementMarker {
    pub operation_id: String,
    pub installation_id: dla_domain::installation::InstallationId,
    pub destination_name: String,
    pub backup_name: String,
}

#[derive(Default)]
pub struct DesktopPackageInstaller;

impl DesktopPackageInstaller {
    pub fn new() -> Self {
        Self
    }
}

impl PackageInstaller for DesktopPackageInstaller {
    fn inspect_destination(
        &self,
        request: &PackageDestinationInspection,
    ) -> Result<PackageDestinationPreview, PackagePreparationError> {
        let destination_parent = validate_destination_parent(&request.destination_parent)?;
        inspect_destination(
            &destination_parent,
            &request.destination_name,
            &request.installation_id,
        )
    }

    fn extract(
        &self,
        request: &PackageInstallExecution,
        cancellation: &PackagePreparationCancellationToken,
        progress: &dyn PackagePreparationProgressSink,
    ) -> Result<PackageExtractionResult, PackagePreparationError> {
        cancellation.check()?;
        let manifest = DesktopPackageManifestReader::new()
            .read_manifest(&request.source_root, &request.source_set)
            .map_err(PackagePreparationError::adapter)?;
        if manifest.safety != PackageSafety::Safe {
            return Err(PackagePreparationError::UnsafePackage);
        }
        validate_internal_paths(&manifest)?;
        validate_planned_paths(request, &manifest)?;
        let (_, sources) = resolve_source_files(&request.source_root, &request.source_set)
            .map_err(PackagePreparationError::adapter)?;
        validate_source_hashes(request, &sources, cancellation)?;
        let destination_parent = validate_destination_parent(&request.destination_parent)?;
        recover_uncommitted_replacement(
            &destination_parent.join(&request.destination_name),
            &request.installation_id,
        )?;
        let mut destination = select_destination(
            &destination_parent,
            &request.destination_name,
            &request.installation_id,
            request.destination_conflict_policy,
            request.replace_managed_installation_id.as_ref(),
        )?;
        validate_available_space(&destination_parent, manifest.total_uncompressed_bytes)?;
        let staging = destination_parent.join(format!(
            ".dla-stage-{}-{}",
            request.operation_id,
            Uuid::new_v4()
        ));
        fs::create_dir(&staging).map_err(PackagePreparationError::adapter)?;
        write_staging_marker(&staging, request)?;

        let result = (|| {
            match manifest.format {
                ArchiveFormat::Zip => extract_zip(
                    request,
                    &sources[0],
                    &staging,
                    &manifest,
                    cancellation,
                    progress,
                )?,
                ArchiveFormat::Rar => extract_rar(
                    request,
                    &sources[0],
                    &staging,
                    &manifest,
                    cancellation,
                    progress,
                )?,
                ArchiveFormat::Lzh => {
                    return Err(PackagePreparationError::adapter(
                        "an LZH archive is only unpacked from an installer the package holds",
                    ));
                }
            }
            let mut verified =
                verify_staging(request, &staging, &manifest, cancellation, progress)?;
            if let Some(unpacked) =
                unpack_setup(request, &staging, &manifest, cancellation, progress)?
            {
                verified.installed_file_count = unpacked.installed_file_count;
                verified.installed_bytes = unpacked.installed_bytes;
                verified.unpacked_setup = Some(unpacked.unpacked);
            } else {
                verified.install_information_start =
                    named_start(request, &staging, &manifest, cancellation)?;
            }
            fs::remove_file(staging.join(STAGING_MARKER))
                .map_err(PackagePreparationError::adapter)?;
            write_marker(&staging, request, &verified)?;
            publish(
                request,
                progress,
                PackagePreparationStage::Activating,
                completed_counters(&verified),
                None,
                "Activating the verified installation atomically",
            )?;
            cancellation.check()?;
            let replacement = if request.destination_conflict_policy
                == PackageDestinationConflictPolicy::ReplaceExisting
                && destination.exists()
            {
                Some(begin_replacement(
                    request,
                    &destination_parent,
                    &destination,
                    &staging,
                )?)
            } else {
                None
            };
            loop {
                match rename_directory_noreplace(&staging, &destination) {
                    Ok(()) => break,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::AlreadyExists
                            && request.destination_conflict_policy
                                == PackageDestinationConflictPolicy::KeepBoth =>
                    {
                        destination = destination_parent.join(next_available_destination_name(
                            &destination_parent,
                            &request.destination_name,
                        )?);
                    }
                    Err(error) => {
                        if let Some(marker) = replacement.as_ref() {
                            restore_replacement(&destination_parent, &staging, marker)?;
                        }
                        return Err(PackagePreparationError::adapter(error));
                    }
                }
            }
            Ok(PackageExtractionResult {
                destination_root: destination.to_string_lossy().into_owned(),
                installed_file_count: verified.installed_file_count,
                installed_bytes: verified.installed_bytes,
                unpacked_setup: verified.unpacked_setup,
                install_information_start: verified.install_information_start,
            })
        })();
        if result.is_err() && staging.exists() {
            let _ = fs::remove_dir_all(&staging);
        }
        result
    }

    fn remove_cut_short_unpacks(
        &self,
        destination_parent: &str,
        installation_id: &dla_domain::installation::InstallationId,
        running: Option<&str>,
    ) -> Result<usize, PackagePreparationError> {
        if fs::symlink_metadata(destination_parent)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(0);
        }
        let parent = validate_destination_parent(destination_parent)?;
        crate::maintenance::remove_cut_short_unpacks(&parent, installation_id, running)
            .map_err(PackagePreparationError::adapter)
    }

    fn rollback(&self, destination_root: &str) -> Result<(), PackagePreparationError> {
        let destination = Path::new(destination_root);
        let metadata =
            fs::symlink_metadata(destination).map_err(PackagePreparationError::adapter)?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(PackagePreparationError::adapter(
                "rollback target is not a regular installation directory",
            ));
        }
        if !destination.join(INSTALLATION_MARKER).is_file() {
            return Err(PackagePreparationError::adapter(
                "rollback target has no DLA installation marker",
            ));
        }
        if destination.join(REPLACEMENT_MARKER).is_file() {
            return rollback_replacement(destination);
        }
        fs::remove_dir_all(destination).map_err(PackagePreparationError::adapter)
    }

    fn commit(&self, destination_root: &str) -> Result<(), PackagePreparationError> {
        commit_replacement(Path::new(destination_root))
    }

    fn delete_sources(
        &self,
        source_root: &str,
        source_set: &PackageSourceSet,
    ) -> Result<(), PackagePreparationError> {
        let (_, sources) = resolve_source_files(source_root, source_set)
            .map_err(PackagePreparationError::adapter)?;
        quarantine_and_delete_sources(&sources)
    }

    fn repair(
        &self,
        request: &PackageInstallExecution,
        destination_root: &str,
        cancellation: &PackagePreparationCancellationToken,
        progress: &dyn PackagePreparationProgressSink,
    ) -> Result<PackageExtractionResult, PackagePreparationError> {
        let destination = Path::new(destination_root);
        validate_owned_installation(destination, &request.installation_id)?;
        let parent = destination
            .parent()
            .ok_or_else(|| PackagePreparationError::adapter("repair target has no parent"))?
            .canonicalize()
            .map_err(PackagePreparationError::adapter)?;
        let destination_name = destination
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| {
                PackagePreparationError::adapter("repair target has no portable name")
            })?;
        let repair_name = format!(".dla-repair-{}-{}", request.operation_id, Uuid::new_v4());
        let repair_request = PackageInstallExecution {
            operation_id: request.operation_id.clone(),
            installation_id: request.installation_id.clone(),
            source_root: request.source_root.clone(),
            destination_parent: parent.to_string_lossy().into_owned(),
            destination_name: repair_name,
            destination_conflict_policy: PackageDestinationConflictPolicy::Refuse,
            replace_managed_installation_id: None,
            inspection: request.inspection.clone(),
            source_set: request.source_set.clone(),
            setup_unpack: request.setup_unpack.clone(),
        };
        let repaired = self.extract(&repair_request, cancellation, progress)?;
        let repaired_path = PathBuf::from(&repaired.destination_root);
        let backup = parent.join(format!(
            ".dla-backup-{}-{}",
            request.operation_id,
            Uuid::new_v4()
        ));
        cancellation.check()?;
        if let Err(error) = fs::rename(destination, &backup) {
            let _ = fs::remove_dir_all(&repaired_path);
            return Err(PackagePreparationError::adapter(error));
        }
        if let Err(error) = fs::rename(&repaired_path, parent.join(destination_name)) {
            let restore = fs::rename(&backup, destination);
            let _ = fs::remove_dir_all(&repaired_path);
            return match restore {
                Ok(()) => Err(PackagePreparationError::adapter(error)),
                Err(restore_error) => Err(PackagePreparationError::adapter(format!(
                    "repair activation failed ({error}) and the previous installation could not be restored ({restore_error})"
                ))),
            };
        }
        if validate_owned_installation(&backup, &request.installation_id).is_ok() {
            let _ = fs::remove_dir_all(&backup);
        }
        Ok(PackageExtractionResult {
            destination_root: destination.to_string_lossy().into_owned(),
            installed_file_count: repaired.installed_file_count,
            installed_bytes: repaired.installed_bytes,
            unpacked_setup: repaired.unpacked_setup,
            install_information_start: repaired.install_information_start,
        })
    }
}

fn write_staging_marker(
    staging: &Path,
    request: &PackageInstallExecution,
) -> Result<(), PackagePreparationError> {
    let marker = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(staging.join(STAGING_MARKER))
        .map_err(PackagePreparationError::adapter)?;
    serde_json::to_writer(
        marker,
        &StagingMarker {
            operation_id: request.operation_id.clone(),
            installation_id: request.installation_id.clone(),
        },
    )
    .map_err(PackagePreparationError::adapter)
}

pub(crate) fn read_staging_marker(
    staging: &Path,
) -> Result<StagingMarker, PackagePreparationError> {
    let marker =
        File::open(staging.join(STAGING_MARKER)).map_err(PackagePreparationError::adapter)?;
    serde_json::from_reader(BufReader::new(marker)).map_err(PackagePreparationError::adapter)
}

fn quarantine_and_delete_sources(sources: &[PathBuf]) -> Result<(), PackagePreparationError> {
    let parent = sources
        .first()
        .and_then(|source| source.parent())
        .ok_or_else(|| PackagePreparationError::adapter("package source set is empty"))?;
    if sources.iter().any(|source| source.parent() != Some(parent)) {
        return Err(PackagePreparationError::adapter(
            "package source volumes do not share one directory",
        ));
    }
    let file_names = sources
        .iter()
        .map(|source| {
            source
                .file_name()
                .and_then(|value| value.to_str())
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| {
                    PackagePreparationError::adapter("package source has no portable file name")
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if file_names
        .iter()
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        != file_names.len()
    {
        return Err(PackagePreparationError::adapter(
            "package source set contains duplicate file names",
        ));
    }
    let quarantine = parent.join(format!(".dla-source-cleanup-{}", Uuid::new_v4()));
    fs::create_dir(&quarantine).map_err(PackagePreparationError::adapter)?;
    let marker = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(quarantine.join(SOURCE_CLEANUP_MARKER))
        .map_err(PackagePreparationError::adapter)?;
    serde_json::to_writer(marker, &SourceCleanupMarker { file_names })
        .map_err(PackagePreparationError::adapter)?;
    let mut moved = Vec::with_capacity(sources.len());
    for source in sources {
        let Some(file_name) = source.file_name() else {
            restore_quarantined_sources(&moved, &quarantine)?;
            return Err(PackagePreparationError::adapter(
                "package source has no file name",
            ));
        };
        let quarantined = quarantine.join(file_name);
        if let Err(error) = fs::rename(source, &quarantined) {
            restore_quarantined_sources(&moved, &quarantine)?;
            return Err(PackagePreparationError::adapter(error));
        }
        moved.push((source.clone(), quarantined));
    }
    if let Err(error) = fs::remove_dir_all(&quarantine) {
        restore_quarantined_sources(&moved, &quarantine)?;
        return Err(PackagePreparationError::adapter(error));
    }
    Ok(())
}

fn restore_quarantined_sources(
    moved: &[(PathBuf, PathBuf)],
    quarantine: &Path,
) -> Result<(), PackagePreparationError> {
    let mut failures = Vec::new();
    for (source, quarantined) in moved.iter().rev() {
        if let Err(error) = fs::rename(quarantined, source) {
            failures.push(format!("{}: {error}", source.display()));
        }
    }
    if failures.is_empty() {
        if quarantine.exists() {
            let marker = quarantine.join(SOURCE_CLEANUP_MARKER);
            if marker.exists() {
                fs::remove_file(marker).map_err(PackagePreparationError::adapter)?;
            }
            fs::remove_dir(quarantine).map_err(PackagePreparationError::adapter)?;
        }
        Ok(())
    } else {
        Err(PackagePreparationError::adapter(format!(
            "could not restore the complete source set: {}",
            failures.join("; ")
        )))
    }
}

fn validate_internal_paths(manifest: &PackageManifest) -> Result<(), PackagePreparationError> {
    if manifest.entries.iter().any(|entry| {
        entry
            .relative_path
            .as_ref()
            .is_some_and(|path| is_reserved_path(path.as_str()))
    }) {
        return Err(PackagePreparationError::adapter(
            "archive contains a path reserved for DLA installation metadata",
        ));
    }
    Ok(())
}

/// Paths at the top of an installation that belong to the launcher.
pub(crate) fn is_reserved_path(path: &str) -> bool {
    let unpack_folder = path
        .get(..SETUP_UNPACK_FOLDER.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(SETUP_UNPACK_FOLDER))
        && matches!(
            path.as_bytes().get(SETUP_UNPACK_FOLDER.len()),
            None | Some(b'/')
        );
    unpack_folder
        || [INSTALLATION_MARKER, STAGING_MARKER, REPLACEMENT_MARKER]
            .iter()
            .any(|reserved| path.eq_ignore_ascii_case(reserved))
}

/// The folder and the file to start come from the scan. An archive scanned
/// before the launcher read Shift-JIS names has them under names its files
/// no longer get, and would install without a way to start it.
fn validate_planned_paths(
    request: &PackageInstallExecution,
    manifest: &PackageManifest,
) -> Result<(), PackagePreparationError> {
    let plan = &request.inspection.install_plan;
    let paths = manifest
        .entries
        .iter()
        .filter_map(|entry| entry.relative_path.as_ref())
        .map(|path| path.as_str())
        .collect::<BTreeSet<_>>();
    let folder_found = plan.content_root.as_ref().is_none_or(|root| {
        let inside = format!("{}/", root.as_str());
        paths
            .iter()
            .any(|path| *path == root.as_str() || path.starts_with(&inside))
    });
    let start_found = plan
        .preferred_action
        .as_ref()
        .is_none_or(|action| paths.contains(action.relative_path.as_str()));
    if folder_found && start_found {
        Ok(())
    } else {
        Err(PackagePreparationError::adapter(
            "the archive's files changed since it was scanned; scan it again before installing",
        ))
    }
}

fn validate_destination_parent(path: &str) -> Result<PathBuf, PackagePreparationError> {
    let unresolved = Path::new(path);
    let metadata = fs::symlink_metadata(unresolved).map_err(PackagePreparationError::adapter)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(PackagePreparationError::adapter(
            "installation destination is not a regular directory",
        ));
    }
    unresolved
        .canonicalize()
        .map_err(PackagePreparationError::adapter)
}

fn inspect_destination(
    parent: &Path,
    destination_name: &str,
    installation_id: &dla_domain::installation::InstallationId,
) -> Result<PackageDestinationPreview, PackagePreparationError> {
    let destination = parent.join(destination_name);
    recover_uncommitted_replacement(&destination, installation_id)?;
    let metadata = match fs::symlink_metadata(&destination) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(PackageDestinationPreview {
                state: PackageDestinationState::Available,
                destination_name: destination_name.to_owned(),
                keep_both_destination_name: None,
                managed_installation_id: None,
            });
        }
        Err(error) => return Err(PackagePreparationError::adapter(error)),
    };
    let mut managed_installation_id = None;
    let state = if metadata.is_dir() && !metadata.file_type().is_symlink() {
        match read_installation_marker(&destination) {
            Ok(marker) if marker.installation_id == *installation_id => {
                managed_installation_id = Some(marker.installation_id);
                PackageDestinationState::ManagedSameInstallation
            }
            Ok(marker) => {
                managed_installation_id = Some(marker.installation_id);
                PackageDestinationState::ManagedOtherInstallation
            }
            Err(_) => PackageDestinationState::OccupiedUnknown,
        }
    } else {
        PackageDestinationState::OccupiedUnknown
    };
    let keep_both_destination_name = (state != PackageDestinationState::ManagedSameInstallation)
        .then(|| next_available_destination_name(parent, destination_name))
        .transpose()?;
    Ok(PackageDestinationPreview {
        state,
        destination_name: destination_name.to_owned(),
        keep_both_destination_name,
        managed_installation_id,
    })
}

fn select_destination(
    parent: &Path,
    destination_name: &str,
    installation_id: &dla_domain::installation::InstallationId,
    policy: PackageDestinationConflictPolicy,
    replace_managed_installation_id: Option<&dla_domain::installation::InstallationId>,
) -> Result<PathBuf, PackagePreparationError> {
    let preview = inspect_destination(parent, destination_name, installation_id)?;
    match (preview.state, policy) {
        (PackageDestinationState::Available, _) => Ok(parent.join(destination_name)),
        (PackageDestinationState::ManagedSameInstallation, _) => {
            Err(PackagePreparationError::adapter(
                "the destination is already managed for this installation",
            ))
        }
        (_, PackageDestinationConflictPolicy::Refuse) => Err(PackagePreparationError::adapter(
            format!("installation destination already contains {destination_name}"),
        )),
        (_, PackageDestinationConflictPolicy::KeepBoth) => {
            Ok(parent.join(next_available_destination_name(parent, destination_name)?))
        }
        (
            PackageDestinationState::OccupiedUnknown,
            PackageDestinationConflictPolicy::ReplaceExisting,
        ) => Ok(parent.join(destination_name)),
        (
            PackageDestinationState::ManagedOtherInstallation,
            PackageDestinationConflictPolicy::ReplaceExisting,
        ) if preview.managed_installation_id.as_ref() == replace_managed_installation_id => {
            Ok(parent.join(destination_name))
        }
        (_, PackageDestinationConflictPolicy::ReplaceExisting) => {
            Err(PackagePreparationError::adapter(
                "a DLA-managed destination cannot be replaced during package preparation",
            ))
        }
    }
}

fn begin_replacement(
    request: &PackageInstallExecution,
    parent: &Path,
    destination: &Path,
    staging: &Path,
) -> Result<ReplacementMarker, PackagePreparationError> {
    let preview = inspect_destination(parent, &request.destination_name, &request.installation_id)?;
    let authorized_managed_replacement = preview.state
        == PackageDestinationState::ManagedOtherInstallation
        && preview.managed_installation_id == request.replace_managed_installation_id;
    if preview.state != PackageDestinationState::OccupiedUnknown && !authorized_managed_replacement
    {
        return Err(PackagePreparationError::adapter(
            "only an unknown or explicitly authorized orphaned destination can be replaced",
        ));
    }
    let backup_name = format!(".dla-replaced-{}-{}", request.operation_id, Uuid::new_v4());
    let backup = parent.join(&backup_name);
    let marker = ReplacementMarker {
        operation_id: request.operation_id.clone(),
        installation_id: request.installation_id.clone(),
        destination_name: request.destination_name.clone(),
        backup_name,
    };
    fs::rename(destination, &backup).map_err(PackagePreparationError::adapter)?;
    if let Err(error) = write_replacement_marker(staging, &marker) {
        let _ = fs::rename(&backup, destination);
        return Err(error);
    }
    Ok(marker)
}

fn write_replacement_marker(
    root: &Path,
    marker: &ReplacementMarker,
) -> Result<(), PackagePreparationError> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(root.join(REPLACEMENT_MARKER))
        .map_err(PackagePreparationError::adapter)?;
    serde_json::to_writer(file, marker).map_err(PackagePreparationError::adapter)
}

fn read_replacement_marker(root: &Path) -> Result<ReplacementMarker, PackagePreparationError> {
    let file =
        File::open(root.join(REPLACEMENT_MARKER)).map_err(PackagePreparationError::adapter)?;
    let marker: ReplacementMarker =
        serde_json::from_reader(file).map_err(PackagePreparationError::adapter)?;
    validate_replacement_marker(&marker)?;
    Ok(marker)
}

fn validate_replacement_marker(marker: &ReplacementMarker) -> Result<(), PackagePreparationError> {
    let valid_name = |name: &str| !name.is_empty() && Path::new(name).components().count() == 1;
    if !valid_name(&marker.destination_name)
        || !valid_name(&marker.backup_name)
        || !marker.backup_name.starts_with(".dla-replaced-")
    {
        return Err(PackagePreparationError::adapter(
            "replacement marker contains an invalid destination",
        ));
    }
    Ok(())
}

fn restore_replacement(
    parent: &Path,
    staging: &Path,
    marker: &ReplacementMarker,
) -> Result<(), PackagePreparationError> {
    let marker_path = staging.join(REPLACEMENT_MARKER);
    if marker_path.exists() {
        fs::remove_file(marker_path).map_err(PackagePreparationError::adapter)?;
    }
    fs::rename(
        parent.join(&marker.backup_name),
        parent.join(&marker.destination_name),
    )
    .map_err(PackagePreparationError::adapter)
}

fn rollback_replacement(destination: &Path) -> Result<(), PackagePreparationError> {
    let marker = read_replacement_marker(destination)?;
    validate_replacement_owner(destination, &marker)?;
    let parent = destination
        .parent()
        .ok_or_else(|| PackagePreparationError::adapter("replacement destination has no parent"))?;
    let backup = parent.join(&marker.backup_name);
    if !backup.exists() {
        return Err(PackagePreparationError::adapter(
            "replacement backup is missing",
        ));
    }
    let rejected = parent.join(format!(
        ".dla-rejected-{}-{}",
        marker.operation_id,
        Uuid::new_v4()
    ));
    fs::rename(destination, &rejected).map_err(PackagePreparationError::adapter)?;
    let original = parent.join(marker.destination_name);
    if let Err(error) = fs::rename(&backup, &original) {
        let _ = fs::rename(&rejected, destination);
        return Err(PackagePreparationError::adapter(error));
    }
    let _ = fs::remove_dir_all(rejected);
    Ok(())
}

pub(crate) fn commit_replacement(destination: &Path) -> Result<(), PackagePreparationError> {
    let marker_path = destination.join(REPLACEMENT_MARKER);
    if !marker_path.is_file() {
        return Ok(());
    }
    let marker = read_replacement_marker(destination)?;
    validate_replacement_owner(destination, &marker)?;
    let parent = destination
        .parent()
        .ok_or_else(|| PackagePreparationError::adapter("replacement destination has no parent"))?;
    fs::remove_file(marker_path).map_err(PackagePreparationError::adapter)?;
    let backup = parent.join(marker.backup_name);
    if backup.exists() {
        let _ = remove_path(&backup);
    }
    Ok(())
}

fn validate_replacement_owner(
    destination: &Path,
    replacement: &ReplacementMarker,
) -> Result<(), PackagePreparationError> {
    let installation = read_installation_marker(destination)?;
    if installation.installation_id != replacement.installation_id
        || installation.operation_id != replacement.operation_id
    {
        return Err(PackagePreparationError::adapter(
            "replacement marker does not match the verified installation",
        ));
    }
    Ok(())
}

fn recover_uncommitted_replacement(
    destination: &Path,
    installation_id: &dla_domain::installation::InstallationId,
) -> Result<(), PackagePreparationError> {
    if !destination.join(REPLACEMENT_MARKER).is_file() {
        return Ok(());
    }
    let ownership = read_installation_marker(destination)?;
    if ownership.installation_id != *installation_id {
        return Err(PackagePreparationError::adapter(
            "interrupted replacement belongs to another installation",
        ));
    }
    rollback_replacement(destination)
}

fn remove_path(path: &Path) -> std::io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn next_available_destination_name(
    parent: &Path,
    destination_name: &str,
) -> Result<String, PackagePreparationError> {
    for ordinal in 2..=9_999 {
        let candidate = format!("{destination_name} ({ordinal})");
        if destination_is_available(&parent.join(&candidate))? {
            return Ok(candidate);
        }
    }
    Err(PackagePreparationError::adapter(
        "could not find an available keep-both destination name",
    ))
}

fn destination_is_available(path: &Path) -> Result<bool, PackagePreparationError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(PackagePreparationError::adapter(error)),
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn rename_directory_noreplace(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let source = CString::new(source.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "source contains NUL")
    })?;
    let destination = CString::new(destination.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "destination contains NUL")
    })?;
    // renameat2 with RENAME_NOREPLACE is the activation boundary: a concurrent
    // creator must turn into a conflict instead of being replaced.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            destination.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn rename_directory_noreplace(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let source = CString::new(source.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "source contains NUL")
    })?;
    let destination = CString::new(destination.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "destination contains NUL")
    })?;
    // renamex_np with RENAME_EXCL provides the same no-replace activation
    // invariant as Linux renameat2.
    let result =
        unsafe { libc::renamex_np(source.as_ptr(), destination.as_ptr(), libc::RENAME_EXCL) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn rename_directory_noreplace(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<u16>>()
    };
    let (source, destination) = (wide(source), wide(destination));
    // Without MOVEFILE_REPLACE_EXISTING any existing destination is a
    // conflict; std's rename replaces an empty directory.
    let moved = unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), 0) };
    if moved != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub(crate) fn rename_directory_noreplace(
    _source: &Path,
    _destination: &Path,
) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "atomic no-replace package activation is not available on this platform",
    ))
}

pub(crate) fn validate_available_space(
    parent: &Path,
    expanded_bytes: u64,
) -> Result<(), PackagePreparationError> {
    let margin = (expanded_bytes / 10).max(MINIMUM_FREE_SPACE_MARGIN);
    let required = expanded_bytes.saturating_add(margin);
    let available = available_space(parent).map_err(PackagePreparationError::adapter)?;
    if available < required {
        return Err(PackagePreparationError::adapter(format!(
            "insufficient disk space: {required} bytes required, {available} bytes available"
        )));
    }
    Ok(())
}

fn validate_source_hashes(
    request: &PackageInstallExecution,
    sources: &[PathBuf],
    cancellation: &PackagePreparationCancellationToken,
) -> Result<(), PackagePreparationError> {
    for (volume, source) in request.source_set.volumes.iter().zip(sources) {
        let Some(expected) = volume.sha256.as_deref() else {
            continue;
        };
        let actual = sha256_file(source, cancellation)?;
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(PackagePreparationError::adapter(format!(
                "package volume hash changed after scanning: {}",
                volume.relative_path
            )));
        }
    }
    Ok(())
}

fn extract_zip(
    request: &PackageInstallExecution,
    source: &Path,
    staging: &Path,
    manifest: &PackageManifest,
    cancellation: &PackagePreparationCancellationToken,
    progress: &dyn PackagePreparationProgressSink,
) -> Result<(), PackagePreparationError> {
    let file = File::open(source).map_err(PackagePreparationError::adapter)?;
    let mut archive =
        ZipArchive::new(BufReader::new(file)).map_err(PackagePreparationError::adapter)?;
    let mut counters = PackagePreparationCounters {
        total_bytes: manifest.total_uncompressed_bytes,
        total_files: manifest.file_count,
        ..PackagePreparationCounters::default()
    };
    for expected in &manifest.entries {
        cancellation.check()?;
        let relative = expected
            .relative_path
            .as_ref()
            .ok_or(PackagePreparationError::UnsafePackage)?;
        let output_path = staging.join(portable_path(relative));
        let mut entry = archive
            .by_index(expected.entry_index as usize)
            .map_err(PackagePreparationError::adapter)?;
        if entry.is_dir() {
            fs::create_dir_all(&output_path).map_err(PackagePreparationError::adapter)?;
            continue;
        }
        if entry.encrypted()
            || entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000)
            || entry.size() != expected.uncompressed_size
        {
            return Err(PackagePreparationError::UnsafePackage);
        }
        if let Some(parent) = output_path.parent() {
            fs::create_dir_all(parent).map_err(PackagePreparationError::adapter)?;
        }
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&output_path)
            .map_err(PackagePreparationError::adapter)?;
        let mut written = 0_u64;
        let mut buffer = [0_u8; COPY_BUFFER_BYTES];
        loop {
            cancellation.check()?;
            let count = entry
                .read(&mut buffer)
                .map_err(PackagePreparationError::adapter)?;
            if count == 0 {
                break;
            }
            written = written
                .checked_add(count as u64)
                .ok_or_else(|| PackagePreparationError::adapter("extracted size overflow"))?;
            if written > expected.uncompressed_size {
                return Err(PackagePreparationError::adapter(
                    "archive entry exceeded its declared size",
                ));
            }
            output
                .write_all(&buffer[..count])
                .map_err(PackagePreparationError::adapter)?;
            counters.processed_bytes = counters.processed_bytes.saturating_add(count as u64);
            publish(
                request,
                progress,
                PackagePreparationStage::Extracting,
                counters.clone(),
                Some(relative.to_string()),
                "Extracting ZIP content",
            )?;
        }
        if written != expected.uncompressed_size {
            return Err(PackagePreparationError::adapter(
                "archive entry size did not match its manifest",
            ));
        }
        counters.processed_files += 1;
    }
    Ok(())
}

fn extract_rar(
    request: &PackageInstallExecution,
    primary: &Path,
    staging: &Path,
    manifest: &PackageManifest,
    cancellation: &PackagePreparationCancellationToken,
    progress: &dyn PackagePreparationProgressSink,
) -> Result<(), PackagePreparationError> {
    let run = ToolExtraction {
        archive: primary,
        destination: staging,
        total_bytes: manifest.total_uncompressed_bytes,
        total_files: manifest.file_count,
        stage: PackagePreparationStage::Extracting,
        detail: "Extracting RAR volumes as archive data; executable volumes are never run",
    };
    run.publish(request, progress, 0, 0)?;
    let mut unavailable = Vec::new();
    for tool in rar_tool_candidates() {
        match run.run(request, &tool, cancellation, progress)? {
            ToolRun::Finished => return Ok(()),
            ToolRun::Unavailable => unavailable.push(tool.program().to_owned()),
        }
    }
    Err(PackagePreparationError::adapter(format!(
        "RAR support requires 7-Zip or UnRAR ({})",
        unavailable.join(", ")
    )))
}

pub(crate) enum ToolRun {
    Finished,
    Unavailable,
}

/// One archive extracted by an external tool, with its progress published
/// and the tool stopped when the work is cancelled.
pub(crate) struct ToolExtraction<'a> {
    pub archive: &'a Path,
    pub destination: &'a Path,
    pub total_bytes: u64,
    pub total_files: u64,
    pub stage: PackagePreparationStage,
    pub detail: &'a str,
}

impl ToolExtraction<'_> {
    pub(crate) fn run(
        &self,
        request: &PackageInstallExecution,
        tool: &RarTool,
        cancellation: &PackagePreparationCancellationToken,
        progress: &dyn PackagePreparationProgressSink,
    ) -> Result<ToolRun, PackagePreparationError> {
        let mut command = tool.extraction_command(self.archive, self.destination);
        let reports_percent = tool.kind() == RarToolKind::SevenZip;
        let mut child = match command
            .stdin(Stdio::null())
            .stdout(if reports_percent {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ToolRun::Unavailable);
            }
            Err(error) => return Err(PackagePreparationError::adapter(error)),
        };
        let percent = Arc::new(AtomicU64::new(0));
        if let Some(output) = child.stdout.take() {
            let percent = Arc::clone(&percent);
            thread::spawn(move || follow_percent(output, &percent));
        }
        let mut measured_at = Instant::now();
        loop {
            if cancellation.is_cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(PackagePreparationError::Cancelled);
            }
            match child.try_wait().map_err(PackagePreparationError::adapter)? {
                Some(status) if status.success() => return Ok(ToolRun::Finished),
                Some(status) => {
                    return Err(PackagePreparationError::adapter(format!(
                        "{} extraction failed with status {status}",
                        tool.label()
                    )));
                }
                None => {
                    if measured_at.elapsed() >= RAR_PROGRESS_INTERVAL {
                        measured_at = Instant::now();
                        // UnRAR reports nothing, so its progress is what it
                        // has written so far. 7-Zip sizes files before
                        // filling them, so its own percentage is used.
                        let (bytes, files) = if reports_percent {
                            let done = percent.load(Ordering::Relaxed);
                            (self.total_bytes * done / 100, self.total_files * done / 100)
                        } else {
                            extracted_so_far(self.destination)
                        };
                        if let Err(error) = self.publish(request, progress, bytes, files) {
                            let _ = child.kill();
                            let _ = child.wait();
                            return Err(error);
                        }
                    }
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }

    pub(crate) fn publish(
        &self,
        request: &PackageInstallExecution,
        progress: &dyn PackagePreparationProgressSink,
        bytes: u64,
        files: u64,
    ) -> Result<(), PackagePreparationError> {
        publish(
            request,
            progress,
            self.stage,
            PackagePreparationCounters {
                total_bytes: self.total_bytes,
                processed_bytes: bytes.min(self.total_bytes),
                total_files: self.total_files,
                processed_files: files.min(self.total_files),
            },
            Some(self.archive.to_string_lossy().into_owned()),
            self.detail,
        )
    }
}

const RAR_PROGRESS_INTERVAL: Duration = Duration::from_millis(500);

/// Follows 7-Zip's `-bsp1` progress, which redraws "NN% - name" with
/// backspaces, keeping the highest percentage. Digits in a name are skipped.
fn follow_percent(mut output: impl Read, percent: &AtomicU64) {
    let mut buffer = [0_u8; 4096];
    let mut digits: Option<u64> = None;
    let mut in_name = false;
    while let Ok(count) = output.read(&mut buffer) {
        if count == 0 {
            return;
        }
        for &byte in &buffer[..count] {
            match byte {
                b'\x08' | b'\r' | b'\n' => {
                    digits = None;
                    in_name = false;
                }
                b'0'..=b'9' if !in_name => {
                    let digit = u64::from(byte - b'0');
                    digits = Some(digits.unwrap_or(0).saturating_mul(10).saturating_add(digit));
                }
                b'%' if !in_name => {
                    if let Some(value) = digits.take().filter(|value| *value <= 100) {
                        percent.fetch_max(value, Ordering::Relaxed);
                    }
                    in_name = true;
                }
                _ => digits = None,
            }
        }
    }
}

/// Bytes and files an external tool has written into the staging folder.
fn extracted_so_far(staging: &Path) -> (u64, u64) {
    WalkDir::new(staging)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .fold((0, 0), |(bytes, files), entry| {
            let size = entry.metadata().map(|metadata| metadata.len()).unwrap_or(0);
            (bytes + size, files + 1)
        })
}

fn verify_staging(
    request: &PackageInstallExecution,
    staging: &Path,
    manifest: &PackageManifest,
    cancellation: &PackagePreparationCancellationToken,
    progress: &dyn PackagePreparationProgressSink,
) -> Result<PackageExtractionResult, PackagePreparationError> {
    let expected = manifest
        .entries
        .iter()
        .filter(|entry| !entry.is_directory)
        .map(|entry| {
            entry
                .relative_path
                .as_ref()
                .map(|path| (path.as_str().to_owned(), entry.uncompressed_size))
                .ok_or(PackagePreparationError::UnsafePackage)
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let mut counters = PackagePreparationCounters {
        total_bytes: manifest.total_uncompressed_bytes,
        total_files: manifest.file_count,
        ..PackagePreparationCounters::default()
    };
    verify_tree(
        staging,
        &expected,
        "extracted files do not match the inspected archive manifest",
        cancellation,
        |key, size| {
            counters.processed_files += 1;
            counters.processed_bytes = counters.processed_bytes.saturating_add(size);
            publish(
                request,
                progress,
                PackagePreparationStage::Verifying,
                counters.clone(),
                Some(key.to_owned()),
                "Verifying extracted files against the archive manifest",
            )
        },
    )?;
    if let Some(content_root) = request.inspection.install_plan.content_root.as_ref() {
        let root = staging.join(portable_path(content_root));
        if !root.is_dir() {
            return Err(PackagePreparationError::adapter(
                "detected content root is missing after extraction",
            ));
        }
    }
    if let Some(action) = request.inspection.install_plan.preferred_action.as_ref() {
        let target = staging.join(portable_path(&action.relative_path));
        if !target.is_file() {
            return Err(PackagePreparationError::adapter(
                "preferred action target is missing after extraction",
            ));
        }
        if let Some(expected_hash) = action.expected_sha256.as_deref() {
            let actual_hash = sha256_file(&target, cancellation)?;
            if !actual_hash.eq_ignore_ascii_case(expected_hash) {
                return Err(PackagePreparationError::adapter(
                    "preferred action hash does not match the catalog",
                ));
            }
        }
    }
    Ok(PackageExtractionResult {
        destination_root: staging.to_string_lossy().into_owned(),
        installed_file_count: counters.processed_files,
        installed_bytes: counters.processed_bytes,
        unpacked_setup: None,
        install_information_start: None,
    })
}

/// Checks that the regular files under `root` are exactly `expected`, by
/// path and size, and returns their count and bytes. The staging marker is
/// not counted; links and special entries are refused.
pub(crate) fn verify_tree(
    root: &Path,
    expected: &BTreeMap<String, u64>,
    mismatch: &str,
    cancellation: &PackagePreparationCancellationToken,
    mut on_file: impl FnMut(&str, u64) -> Result<(), PackagePreparationError>,
) -> Result<(u64, u64), PackagePreparationError> {
    let mut actual = BTreeMap::new();
    let mut bytes = 0_u64;
    for entry in WalkDir::new(root).follow_links(false).into_iter() {
        cancellation.check()?;
        let entry = entry.map_err(PackagePreparationError::adapter)?;
        if entry.path() == root {
            continue;
        }
        let metadata =
            fs::symlink_metadata(entry.path()).map_err(PackagePreparationError::adapter)?;
        if metadata.file_type().is_symlink() {
            return Err(PackagePreparationError::adapter(
                "extracted content contains a symbolic link",
            ));
        }
        if metadata.is_dir() {
            continue;
        }
        if !metadata.is_file() {
            return Err(PackagePreparationError::adapter(
                "extracted content contains a special filesystem entry",
            ));
        }
        let relative = entry
            .path()
            .strip_prefix(root)
            .map_err(PackagePreparationError::adapter)?;
        let key = relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if key == STAGING_MARKER {
            continue;
        }
        if actual.insert(key.clone(), metadata.len()).is_some() {
            return Err(PackagePreparationError::adapter(
                "extracted content contains duplicate paths",
            ));
        }
        bytes = bytes.saturating_add(metadata.len());
        on_file(&key, metadata.len())?;
    }
    if actual != *expected {
        return Err(PackagePreparationError::adapter(mismatch));
    }
    Ok((actual.len() as u64, bytes))
}

fn write_marker(
    staging: &Path,
    request: &PackageInstallExecution,
    verified: &PackageExtractionResult,
) -> Result<(), PackagePreparationError> {
    let body = InstallationMarker {
        operation_id: request.operation_id.clone(),
        installation_id: request.installation_id.clone(),
        installed_file_count: verified.installed_file_count,
        installed_bytes: verified.installed_bytes,
    };
    let marker = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(staging.join(INSTALLATION_MARKER))
        .map_err(PackagePreparationError::adapter)?;
    serde_json::to_writer(marker, &body).map_err(PackagePreparationError::adapter)
}

pub(crate) fn read_installation_marker(
    root: &Path,
) -> Result<InstallationMarker, PackagePreparationError> {
    let marker =
        File::open(root.join(INSTALLATION_MARKER)).map_err(PackagePreparationError::adapter)?;
    serde_json::from_reader(BufReader::new(marker)).map_err(PackagePreparationError::adapter)
}

pub(crate) fn validate_owned_installation(
    root: &Path,
    installation_id: &dla_domain::installation::InstallationId,
) -> Result<InstallationMarker, PackagePreparationError> {
    let metadata = fs::symlink_metadata(root).map_err(PackagePreparationError::adapter)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(PackagePreparationError::adapter(
            "target is not a regular installation directory",
        ));
    }
    let marker = read_installation_marker(root)?;
    if marker.installation_id != *installation_id {
        return Err(PackagePreparationError::adapter(
            "DLA installation marker belongs to a different installation",
        ));
    }
    Ok(marker)
}

pub(crate) fn sha256_file(
    path: &Path,
    cancellation: &PackagePreparationCancellationToken,
) -> Result<String, PackagePreparationError> {
    let mut file = File::open(path).map_err(PackagePreparationError::adapter)?;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; COPY_BUFFER_BYTES];
    loop {
        cancellation.check()?;
        let count = file
            .read(&mut buffer)
            .map_err(PackagePreparationError::adapter)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(hex::encode(digest.finalize()))
}

fn completed_counters(verified: &PackageExtractionResult) -> PackagePreparationCounters {
    PackagePreparationCounters {
        total_bytes: verified.installed_bytes,
        processed_bytes: verified.installed_bytes,
        total_files: verified.installed_file_count,
        processed_files: verified.installed_file_count,
    }
}

pub(crate) fn publish(
    request: &PackageInstallExecution,
    sink: &dyn PackagePreparationProgressSink,
    stage: PackagePreparationStage,
    counters: PackagePreparationCounters,
    current_path: Option<String>,
    detail: &str,
) -> Result<(), PackagePreparationError> {
    sink.publish(&PackagePreparationProgress {
        operation_id: request.operation_id.clone(),
        installation_id: request.installation_id.clone(),
        stage,
        counters,
        current_path,
        detail: detail.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use std::{io::Write, sync::Mutex};

    use dla_application::package_preparation::SetupUnpack;
    use dla_domain::{
        installation::{
            InferenceConfidence, InstallationId, InstallationPlatform, LaunchActionKind,
            RelativePath,
        },
        package::{
            ArchiveRetentionPolicy, InstallPlan, PackageClassification, PackageContentKind,
            PackageInspection, PackageLaunchCandidate, PackageSourceSetKind, SourceArtifact,
            SourceArtifactKind,
        },
        scanner::ScanEntryId,
    };
    use tempfile::tempdir;
    use zip::{ZipWriter, write::SimpleFileOptions};

    use super::*;

    struct Progress(Mutex<Vec<PackagePreparationStage>>);

    impl PackagePreparationProgressSink for Progress {
        fn publish(
            &self,
            value: &PackagePreparationProgress,
        ) -> Result<(), PackagePreparationError> {
            self.0.lock().expect("progress").push(value.stage);
            Ok(())
        }
    }

    #[test]
    fn rar_progress_follows_seven_zips_percentage_not_names() {
        let output: &[u8] =
            b"  0M Scan\x08\x08\x08\x08  0%\x08\x08\x08\x08 45% - g/50%.bin\x08\x08\x08 85% - g/9.bin\x08\x08";
        let percent = AtomicU64::new(0);
        follow_percent(output, &percent);
        assert_eq!(percent.load(Ordering::Relaxed), 85);
    }

    #[test]
    fn rar_progress_counts_what_the_tool_has_written() {
        let staging = tempdir().expect("temporary directory");
        assert_eq!(extracted_so_far(staging.path()), (0, 0));
        fs::create_dir_all(staging.path().join("elf/data")).unwrap();
        fs::write(staging.path().join("elf/elf.exe"), [0_u8; 300]).unwrap();
        fs::write(staging.path().join("elf/data/a.bin"), [0_u8; 200]).unwrap();
        assert_eq!(extracted_so_far(staging.path()), (500, 2));
    }

    #[test]
    fn extracts_verifies_and_activates_a_zip_without_overwriting() {
        let directory = tempdir().expect("temporary directory");
        let source = directory.path().join("RJ000001.zip");
        let file = File::create(&source).expect("archive");
        let mut writer = ZipWriter::new(file);
        writer
            .start_file("Work/Game.exe", SimpleFileOptions::default())
            .expect("entry");
        writer.write_all(b"fixture").expect("body");
        writer.finish().expect("finish");
        let source_set = PackageSourceSet {
            kind: PackageSourceSetKind::SingleArchive,
            volumes: vec![SourceArtifact {
                scan_entry_id: ScanEntryId("entry".to_owned()),
                kind: SourceArtifactKind::Archive,
                relative_path: RelativePath::parse("RJ000001.zip").expect("path"),
                size_bytes: Some(fs::metadata(&source).expect("metadata").len()),
                sha256: None,
            }],
        };
        let manifest = DesktopPackageManifestReader::new()
            .read_manifest(directory.path().to_str().expect("root"), &source_set)
            .expect("manifest");
        let action = PackageLaunchCandidate {
            action: LaunchActionKind::LaunchExecutable,
            relative_path: RelativePath::parse("Work/Game.exe").expect("target"),
            supported_platforms: vec![InstallationPlatform::Windows],
            confidence: InferenceConfidence::High,
            reason_codes: vec!["fixture".to_owned()],
            expected_sha256: None,
        };
        let request = PackageInstallExecution {
            operation_id: "operation".to_owned(),
            installation_id: InstallationId("installation".to_owned()),
            source_root: directory.path().to_string_lossy().into_owned(),
            destination_parent: directory.path().to_string_lossy().into_owned(),
            destination_name: "Installed".to_owned(),
            destination_conflict_policy: PackageDestinationConflictPolicy::Refuse,
            replace_managed_installation_id: None,
            inspection: PackageInspection {
                source: source_set.volumes[0].clone(),
                source_set: Some(source_set.clone()),
                catalog_release: None,
                format: ArchiveFormat::Zip,
                safety: PackageSafety::Safe,
                entry_count: manifest.entries.len() as u64,
                file_count: manifest.file_count,
                directory_count: manifest.directory_count,
                total_compressed_bytes: manifest.total_compressed_bytes,
                total_uncompressed_bytes: manifest.total_uncompressed_bytes,
                common_root: manifest.common_root.clone(),
                issues: vec![],
                classification: PackageClassification {
                    content_kind: PackageContentKind::WindowsGame,
                    engine: None,
                    platform: InstallationPlatform::Windows,
                    confidence: InferenceConfidence::High,
                    reason_codes: vec!["fixture".to_owned()],
                    content_root: manifest.common_root.clone(),
                    launch_candidates: vec![action.clone()],
                },
                install_plan: InstallPlan {
                    requires_extraction: true,
                    content_root: manifest.common_root,
                    preferred_action: Some(action),
                    archive_retention: ArchiveRetentionPolicy::Keep,
                },
                inspected_at: "2026-08-08T00:00:00Z".to_owned(),
            },
            source_set,
            setup_unpack: SetupUnpack::Off,
        };
        let progress = Progress(Mutex::new(Vec::new()));
        let result = DesktopPackageInstaller::new()
            .extract(
                &request,
                &PackagePreparationCancellationToken::default(),
                &progress,
            )
            .expect("extract");
        assert_eq!(result.installed_file_count, 1);
        assert!(
            Path::new(&result.destination_root)
                .join("Work/Game.exe")
                .is_file()
        );
        assert!(
            Path::new(&result.destination_root)
                .join(INSTALLATION_MARKER)
                .is_file()
        );
        assert!(
            progress
                .0
                .lock()
                .expect("progress")
                .contains(&PackagePreparationStage::Verifying)
        );

        // Scanned before Shift-JIS names were read: the file to start has a
        // name the archive's files no longer get.
        let mut stale = PackageInstallExecution {
            destination_name: "Stale".to_owned(),
            ..request.clone()
        };
        stale.inspection.install_plan.preferred_action = stale
            .inspection
            .install_plan
            .preferred_action
            .map(|action| PackageLaunchCandidate {
                relative_path: RelativePath::parse("Work/â^âC.exe").expect("garbled"),
                ..action
            });
        let error = DesktopPackageInstaller::new()
            .extract(
                &stale,
                &PackagePreparationCancellationToken::default(),
                &progress,
            )
            .expect_err("stale scan");
        assert!(error.to_string().contains("scan it again"), "{error}");
        assert!(!directory.path().join("Stale").exists());

        let occupied = directory.path().join("Occupied");
        fs::create_dir(&occupied).expect("occupied destination");
        fs::write(occupied.join("keep.txt"), b"existing").expect("existing file");
        let keep_both_request = PackageInstallExecution {
            operation_id: "keep-both-operation".to_owned(),
            destination_name: "Occupied".to_owned(),
            destination_conflict_policy: PackageDestinationConflictPolicy::KeepBoth,
            ..request.clone()
        };
        let kept_both = DesktopPackageInstaller::new()
            .extract(
                &keep_both_request,
                &PackagePreparationCancellationToken::default(),
                &progress,
            )
            .expect("keep both extraction");
        assert_eq!(
            fs::read(occupied.join("keep.txt")).expect("existing file"),
            b"existing"
        );
        assert_eq!(
            Path::new(&kept_both.destination_root)
                .file_name()
                .and_then(|name| name.to_str()),
            Some("Occupied (2)")
        );

        let replace = directory.path().join("Replace");
        fs::create_dir(&replace).expect("replace destination");
        fs::write(replace.join("save.dat"), b"existing progress").expect("existing progress");
        let replace_request = PackageInstallExecution {
            operation_id: Uuid::new_v4().to_string(),
            destination_name: "Replace".to_owned(),
            destination_conflict_policy: PackageDestinationConflictPolicy::ReplaceExisting,
            ..request.clone()
        };
        let installer = DesktopPackageInstaller::new();
        let replaced = installer
            .extract(
                &replace_request,
                &PackagePreparationCancellationToken::default(),
                &progress,
            )
            .expect("replace extraction");
        assert!(replace.join("Work/Game.exe").is_file());
        assert!(replace.join(REPLACEMENT_MARKER).is_file());
        installer
            .rollback(&replaced.destination_root)
            .expect("replacement rollback");
        assert_eq!(
            fs::read(replace.join("save.dat")).expect("restored progress"),
            b"existing progress"
        );
        assert!(!replace.join("Work/Game.exe").exists());

        let committed_request = PackageInstallExecution {
            operation_id: Uuid::new_v4().to_string(),
            ..replace_request
        };
        let committed = installer
            .extract(
                &committed_request,
                &PackagePreparationCancellationToken::default(),
                &progress,
            )
            .expect("committed replacement");
        installer
            .commit(&committed.destination_root)
            .expect("commit replacement");
        assert!(replace.join("Work/Game.exe").is_file());
        assert!(!replace.join("save.dat").exists());
        assert!(!replace.join(REPLACEMENT_MARKER).exists());

        let orphaned = directory.path().join("Orphaned");
        fs::create_dir(&orphaned).expect("orphaned destination");
        fs::write(orphaned.join("save.dat"), b"orphaned progress").expect("orphaned save");
        fs::write(
            orphaned.join(INSTALLATION_MARKER),
            serde_json::to_vec(&InstallationMarker {
                operation_id: "removed-operation".to_owned(),
                installation_id: InstallationId("removed-installation".to_owned()),
                installed_file_count: 1,
                installed_bytes: 17,
            })
            .expect("orphaned marker"),
        )
        .expect("orphaned marker");
        let orphaned_request = PackageInstallExecution {
            operation_id: Uuid::new_v4().to_string(),
            destination_name: "Orphaned".to_owned(),
            destination_conflict_policy: PackageDestinationConflictPolicy::ReplaceExisting,
            replace_managed_installation_id: Some(InstallationId(
                "removed-installation".to_owned(),
            )),
            ..request.clone()
        };
        let installed = installer
            .extract(
                &orphaned_request,
                &PackagePreparationCancellationToken::default(),
                &progress,
            )
            .expect("authorized orphan replacement");
        installer
            .commit(&installed.destination_root)
            .expect("commit orphan replacement");
        assert!(!orphaned.join("save.dat").exists());
        assert_eq!(
            read_installation_marker(&orphaned)
                .expect("replacement marker")
                .installation_id,
            InstallationId("installation".to_owned())
        );

        let protected = directory.path().join("Protected");
        fs::create_dir(&protected).expect("protected destination");
        fs::write(
            protected.join(INSTALLATION_MARKER),
            serde_json::to_vec(&InstallationMarker {
                operation_id: "active-operation".to_owned(),
                installation_id: InstallationId("active-installation".to_owned()),
                installed_file_count: 1,
                installed_bytes: 1,
            })
            .expect("protected marker"),
        )
        .expect("protected marker");
        let protected_request = PackageInstallExecution {
            operation_id: Uuid::new_v4().to_string(),
            destination_name: "Protected".to_owned(),
            destination_conflict_policy: PackageDestinationConflictPolicy::ReplaceExisting,
            replace_managed_installation_id: Some(InstallationId(
                "different-installation".to_owned(),
            )),
            ..request
        };
        let error = installer
            .extract(
                &protected_request,
                &PackagePreparationCancellationToken::default(),
                &progress,
            )
            .expect_err("active managed destination remains protected");
        assert!(error.to_string().contains("cannot be replaced"));
        assert!(protected.join(INSTALLATION_MARKER).is_file());
    }

    #[test]
    fn destination_inspection_distinguishes_unknown_and_managed_owners() {
        let directory = tempdir().expect("temporary directory");
        let unknown = directory.path().join("Unknown");
        fs::create_dir(&unknown).expect("unknown destination");
        let same = directory.path().join("Same");
        fs::create_dir(&same).expect("same destination");
        fs::write(
            same.join(INSTALLATION_MARKER),
            serde_json::to_vec(&InstallationMarker {
                operation_id: "operation".to_owned(),
                installation_id: InstallationId("installation".to_owned()),
                installed_file_count: 1,
                installed_bytes: 1,
            })
            .expect("marker"),
        )
        .expect("same marker");
        let other = directory.path().join("Other");
        fs::create_dir(&other).expect("other destination");
        fs::write(
            other.join(INSTALLATION_MARKER),
            serde_json::to_vec(&InstallationMarker {
                operation_id: "operation".to_owned(),
                installation_id: InstallationId("other-installation".to_owned()),
                installed_file_count: 1,
                installed_bytes: 1,
            })
            .expect("marker"),
        )
        .expect("other marker");
        let installer = DesktopPackageInstaller::new();
        let inspect = |destination_name: &str| {
            installer
                .inspect_destination(&PackageDestinationInspection {
                    installation_id: InstallationId("installation".to_owned()),
                    destination_parent: directory.path().to_string_lossy().into_owned(),
                    destination_name: destination_name.to_owned(),
                })
                .expect("destination preview")
        };

        assert_eq!(
            inspect("Available").state,
            PackageDestinationState::Available
        );
        assert_eq!(
            inspect("Unknown").state,
            PackageDestinationState::OccupiedUnknown
        );
        assert_eq!(
            inspect("Same").state,
            PackageDestinationState::ManagedSameInstallation
        );
        assert_eq!(
            inspect("Other").state,
            PackageDestinationState::ManagedOtherInstallation
        );
        assert_eq!(
            inspect("Other").keep_both_destination_name.as_deref(),
            Some("Other (2)")
        );
        assert_eq!(
            inspect("Other")
                .managed_installation_id
                .as_ref()
                .map(|id| id.0.as_str()),
            Some("other-installation")
        );
    }

    #[test]
    fn atomic_activation_never_replaces_an_existing_directory() {
        let directory = tempdir().expect("temporary directory");
        let source = directory.path().join("source");
        let destination = directory.path().join("destination");
        fs::create_dir(&source).expect("source");
        fs::create_dir(&destination).expect("destination");

        let error = rename_directory_noreplace(&source, &destination).expect_err("conflict");

        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(source.is_dir());
        assert!(destination.is_dir());
    }

    #[test]
    fn removes_a_complete_source_set_through_one_quarantine() {
        let directory = tempdir().expect("temporary directory");
        let first = directory.path().join("Work.part01.rar");
        let second = directory.path().join("Work.part02.rar");
        fs::write(&first, b"first").expect("first volume");
        fs::write(&second, b"second").expect("second volume");

        quarantine_and_delete_sources(&[first.clone(), second.clone()]).expect("delete source set");

        assert!(!first.exists());
        assert!(!second.exists());
        assert_eq!(
            fs::read_dir(directory.path()).expect("directory").count(),
            0
        );
    }

    #[test]
    fn restores_moved_volumes_when_quarantine_cannot_collect_the_whole_set() {
        let directory = tempdir().expect("temporary directory");
        let first = directory.path().join("Work.part01.rar");
        let missing = directory.path().join("Work.part02.rar");
        fs::write(&first, b"first").expect("first volume");

        quarantine_and_delete_sources(&[first.clone(), missing]).expect_err("missing volume");

        assert_eq!(fs::read(&first).expect("restored volume"), b"first");
        assert_eq!(
            fs::read_dir(directory.path()).expect("directory").count(),
            1
        );
    }

    #[test]
    fn rejects_archive_entries_reserved_for_launcher_metadata() {
        for reserved in [".DLA-INSTALLATION.JSON", ".DLA-REPLACEMENT.JSON"] {
            let manifest = PackageManifest {
                format: ArchiveFormat::Zip,
                entries: vec![dla_domain::package::PackageManifestEntry {
                    entry_index: 0,
                    relative_path: Some(RelativePath::parse(reserved).expect("reserved path")),
                    raw_name: reserved.to_owned(),
                    is_directory: false,
                    is_symlink: false,
                    encrypted: false,
                    compressed_size: 1,
                    uncompressed_size: 1,
                    crc32: 0,
                }],
                file_count: 1,
                directory_count: 0,
                total_compressed_bytes: 1,
                total_uncompressed_bytes: 1,
                common_root: None,
                safety: PackageSafety::Safe,
                issues: Vec::new(),
            };

            let error = validate_internal_paths(&manifest).expect_err("reserved path");

            assert!(error.to_string().contains("reserved"));
        }
    }
}
