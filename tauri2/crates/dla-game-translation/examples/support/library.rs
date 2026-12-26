//! A library of two made-up entries for the add-on tools: an add-on and its
//! base, each in a folder of its own.

use std::{collections::BTreeMap, fs, path::Path};

use dla_application::{
    addons::WorkRelationReader,
    catalog::{
        CatalogContext, CatalogContextQuery, CatalogError, CatalogPage, CatalogQuery, CatalogReader,
    },
    fixes::FixMarks,
    installation::InstallationStore,
    package_preparation::PackagePreparationStore,
};
use dla_domain::{
    CatalogRelation, CatalogRomContents, CatalogWorkDetail,
    installation::{
        CatalogIdentity, InferenceConfidence, Installation, InstallationDetection, InstallationId,
        InstallationOverrides, InstallationPlatform, InstallationStatus, LaunchActionKind,
        RelativePath,
    },
    package::{
        ArchiveRetentionPolicy, GameVersion, PackageLaunchCandidate, PackageSourceSet,
        PackageSourceSetKind, PreparedPackageInstallation, SourceArtifact, SourceArtifactKind,
    },
    scanner::{ScanEntryId, ScanMatchConfidence},
};
use dla_sqlite::SqliteLibraryStore;
use sha2::{Digest, Sha256};

pub const NOW: &str = "2026-12-20T00:00:00Z";

/// Knows only that the one work is an add-on of the other.
pub struct Catalog {
    pub addon: String,
    pub base: String,
}

impl WorkRelationReader for Catalog {
    fn read_work_relations(&self, _: &[String]) -> Result<Vec<CatalogRelation>, CatalogError> {
        Ok(vec![CatalogRelation {
            parent_work_code: self.base.clone(),
            child_work_code: self.addon.clone(),
            relation_type_code: "dlc".to_owned(),
            relation_type_label: String::new(),
        }])
    }
}

impl CatalogReader for Catalog {
    fn browse(&self, _: &CatalogQuery) -> Result<CatalogPage, CatalogError> {
        Err(CatalogError::NotFound(String::new()))
    }
    fn context(&self, _: &CatalogContextQuery) -> Result<CatalogContext, CatalogError> {
        Err(CatalogError::NotFound(String::new()))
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

/// Knows no file with a seller's mark.
pub struct NoMarks;

impl FixMarks for NoMarks {
    fn marked(&self, _: &str, _: &RelativePath) -> Result<bool, String> {
        Ok(false)
    }
}

/// Every folder, and every file with its size, content and permissions.
pub fn snapshot(root: &Path) -> Result<BTreeMap<String, String>, String> {
    let mut entries = BTreeMap::new();
    for entry in walkdir::WalkDir::new(root).min_depth(1) {
        let entry = entry.map_err(|error| error.to_string())?;
        let metadata = entry.metadata().map_err(|error| error.to_string())?;
        let mut value = format!("{:?}", metadata.permissions());
        if metadata.is_file() {
            let content = fs::read(entry.path()).map_err(|error| error.to_string())?;
            value = format!(
                "{} {} {value}",
                content.len(),
                hex::encode(Sha256::digest(content))
            );
        }
        entries.insert(entry.path().to_string_lossy().into_owned(), value);
    }
    Ok(entries)
}

/// How many entries of the two differ.
pub fn differences(one: &BTreeMap<String, String>, other: &BTreeMap<String, String>) -> usize {
    one.iter()
        .filter(|(path, value)| other.get(*path) != Some(*value))
        .count()
        + other.keys().filter(|path| !one.contains_key(*path)).count()
}

pub fn id(work: &str) -> InstallationId {
    InstallationId(format!("entry-{work}"))
}

pub fn add(
    store: &SqliteLibraryStore,
    work: &str,
    root: &str,
    start: Option<&str>,
    day: Option<&str>,
) -> Result<(), String> {
    let (mut files, mut bytes) = (0, 0);
    for entry in walkdir::WalkDir::new(root) {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.file_type().is_file() && entry.file_name() != ".dla-installation.json" {
            files += 1;
            bytes += entry.metadata().map_err(|error| error.to_string())?.len();
        }
    }
    store
        .create(&Installation {
            id: id(work),
            scan_root_id: None,
            root_path: root.to_owned(),
            platform: InstallationPlatform::Windows,
            status: InstallationStatus::Ready,
            detection: InstallationDetection {
                source_scan_session_id: None,
                catalog_identity: Some(CatalogIdentity {
                    work_code: work.to_owned(),
                    confidence: ScanMatchConfidence::Exact,
                    reason_codes: vec!["trial".to_owned()],
                }),
                suggested_status: InstallationStatus::Ready,
                content_items: Vec::new(),
                launch_candidates: Vec::new(),
                package_inspection: None,
            },
            overrides: InstallationOverrides {
                reviewed_at: Some(NOW.to_owned()),
                ..InstallationOverrides::default()
            },
            discovered_at: NOW.to_owned(),
            updated_at: NOW.to_owned(),
        })
        .map_err(|error| error.to_string())?;
    let preferred_action = start
        .map(|start| {
            Ok::<_, String>(PackageLaunchCandidate {
                action: LaunchActionKind::LaunchExecutable,
                relative_path: RelativePath::parse(start).map_err(|error| error.to_string())?,
                supported_platforms: vec![InstallationPlatform::Windows],
                confidence: InferenceConfidence::High,
                reason_codes: vec!["trial".to_owned()],
                expected_sha256: None,
            })
        })
        .transpose()?;
    store
        .save_prepared_package(&PreparedPackageInstallation {
            installation_id: id(work),
            destination_root: root.to_owned(),
            content_root: None,
            preferred_action,
            source_set: PackageSourceSet {
                kind: PackageSourceSetKind::SingleArchive,
                volumes: vec![SourceArtifact {
                    scan_entry_id: ScanEntryId("entry".to_owned()),
                    kind: SourceArtifactKind::Archive,
                    relative_path: RelativePath::parse("work.zip")
                        .map_err(|error| error.to_string())?,
                    size_bytes: None,
                    sha256: None,
                }],
            },
            archive_retention: ArchiveRetentionPolicy::Keep,
            sources_deleted: false,
            source_cleanup_error: None,
            installed_file_count: files,
            installed_bytes: bytes,
            prepared_at: NOW.to_owned(),
            version: day.map(|day| GameVersion {
                day: day.to_owned(),
                version: None,
            }),
            inner_unpack: None,
        })
        .map_err(|error| error.to_string())
}
