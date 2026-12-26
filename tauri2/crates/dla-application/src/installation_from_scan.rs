use std::{
    collections::{BTreeSet, HashSet},
    sync::Arc,
};

use dla_detection::{
    MediaClassificationError, MediaClassificationRequest, PackageSourceSetError, classify_media,
    classify_media_type, classify_package, discover_package_source_set,
};
use dla_domain::{
    installation::{
        CatalogIdentity, Installation, InstallationId, InstallationOverrides, InstallationPlatform,
        InstallationStatus, MediaType, RelativePath, review_status,
    },
    package::{CatalogPackageContext, SourceArtifact},
    scanner::{
        ScanEntry, ScanEntryId, ScanEntryKind, ScanEntryPresence, ScanEvidenceKind,
        ScanMatchOutcome, ScanResult, ScanResultId, ScanRoot, ScanSession, ScanSessionId,
        ScanStatus,
    },
};
use thiserror::Error;

use crate::{
    catalog::{CatalogError, CatalogReader},
    installation::{InstallationLibrary, InstallationLibraryError, InstallationStore},
    package_inspection::{PackageManifestError, PackageManifestReader},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreateInstallationFromScanRequest {
    pub session_id: ScanSessionId,
    pub selected_result_id: ScanResultId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstallationScanSelection {
    pub root: ScanRoot,
    pub session: ScanSession,
    pub selected_result: ScanResult,
    pub entries: Vec<ScanEntry>,
    pub result_scopes: Vec<InstallationScanResultScope>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstallationScanResultScope {
    pub candidate_entry_id: ScanEntryId,
    pub matched_work_code: Option<String>,
}

#[derive(Debug, Error)]
pub enum InstallationScanSourceError {
    #[error("installation scan source failed: {0}")]
    Persistence(String),
}

impl InstallationScanSourceError {
    pub fn persistence(error: impl std::fmt::Display) -> Self {
        Self::Persistence(error.to_string())
    }
}

/// Every present entry and every result of one session, for listing what a
/// scan found. Results carry their candidates but not their evidence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstallationScanSnapshot {
    pub root: ScanRoot,
    pub session: ScanSession,
    pub entries: Vec<ScanEntry>,
    pub results: Vec<ScanResult>,
}

/// What of a session decides which of its findings hold one work.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkScanSnapshot {
    pub snapshot: InstallationScanSnapshot,
    /// The session matched other works too, so its root is not one work, and
    /// the snapshot holds only the top-level folders with a match of the
    /// work, and every top-level file when one of those matched it.
    pub partial: bool,
}

pub trait InstallationScanSource: Send + Sync {
    fn load(
        &self,
        session_id: &ScanSessionId,
        selected_result_id: &ScanResultId,
    ) -> Result<Option<InstallationScanSelection>, InstallationScanSourceError>;

    fn load_session(
        &self,
        session_id: &ScanSessionId,
    ) -> Result<Option<InstallationScanSnapshot>, InstallationScanSourceError>;

    /// `None` when there is no such session or it matched no file to
    /// `work_code`.
    fn load_work(
        &self,
        session_id: &ScanSessionId,
        _work_code: &str,
    ) -> Result<Option<WorkScanSnapshot>, InstallationScanSourceError> {
        Ok(self
            .load_session(session_id)?
            .map(|snapshot| WorkScanSnapshot {
                snapshot,
                partial: false,
            }))
    }
}

#[derive(Debug, Error)]
pub enum InstallationFromScanError {
    #[error("scan selection was not found")]
    SourceNotFound,
    #[error("scan session is not completed: {0}")]
    ScanNotCompleted(String),
    #[error("invalid scan selection: {0}")]
    InvalidSelection(String),
    #[error("selected installation scope contains multiple matched works: {0}")]
    MultipleMatchedWorks(String),
    #[error(transparent)]
    Source(#[from] InstallationScanSourceError),
    #[error(transparent)]
    Classification(#[from] MediaClassificationError),
    #[error(transparent)]
    PackageSourceSet(#[from] PackageSourceSetError),
    #[error(transparent)]
    PackageManifest(#[from] PackageManifestError),
    #[error(transparent)]
    Catalog(#[from] CatalogError),
    #[error(transparent)]
    Library(#[from] InstallationLibraryError),
}

pub struct InstallationFromScanService {
    source: Arc<dyn InstallationScanSource>,
    library: InstallationLibrary,
    package_inspection: Option<PackageInspectionDependencies>,
}

struct PackageInspectionDependencies {
    manifest_reader: Arc<dyn PackageManifestReader>,
    catalog_reader: Arc<dyn CatalogReader>,
}

/// A scan read once, from which any of its results can join the Library.
pub(crate) struct ScanContents {
    root: ScanRoot,
    session: ScanSession,
    entries: Vec<ScanEntry>,
    result_scopes: Vec<InstallationScanResultScope>,
    one_work: bool,
    entries_outside: bool,
    scopes_outside: bool,
}

impl ScanContents {
    pub(crate) fn new(
        root: ScanRoot,
        session: ScanSession,
        entries: Vec<ScanEntry>,
        result_scopes: Vec<InstallationScanResultScope>,
    ) -> Self {
        let ids = entries
            .iter()
            .map(|entry| &entry.id)
            .collect::<HashSet<_>>();
        let scopes_outside = result_scopes
            .iter()
            .any(|scope| !ids.contains(&scope.candidate_entry_id));
        Self {
            one_work: session_is_one_work(&entries, &result_scopes),
            entries_outside: entries.iter().any(|entry| {
                entry.root_id != root.id
                    || entry.presence != ScanEntryPresence::Present
                    || entry.last_seen_session_id.as_ref() != Some(&session.id)
            }),
            scopes_outside,
            root,
            session,
            entries,
            result_scopes,
        }
    }
}

struct InstallationScope {
    entries: Vec<ScanEntry>,
    key: Option<String>,
}

impl InstallationFromScanService {
    pub fn new(source: Arc<dyn InstallationScanSource>, store: Arc<dyn InstallationStore>) -> Self {
        Self {
            source,
            library: InstallationLibrary::new(store),
            package_inspection: None,
        }
    }

    pub fn with_package_inspection(
        source: Arc<dyn InstallationScanSource>,
        store: Arc<dyn InstallationStore>,
        manifest_reader: Arc<dyn PackageManifestReader>,
        catalog_reader: Arc<dyn CatalogReader>,
    ) -> Self {
        Self {
            source,
            library: InstallationLibrary::new(store),
            package_inspection: Some(PackageInspectionDependencies {
                manifest_reader,
                catalog_reader,
            }),
        }
    }

    pub fn create_or_refresh(
        &self,
        request: CreateInstallationFromScanRequest,
    ) -> Result<Installation, InstallationFromScanError> {
        let selection = self
            .source
            .load(&request.session_id, &request.selected_result_id)?
            .ok_or(InstallationFromScanError::SourceNotFound)?;
        self.create_or_refresh_from(
            &ScanContents::new(
                selection.root,
                selection.session,
                selection.entries,
                selection.result_scopes,
            ),
            &selection.selected_result,
            &request,
        )
    }

    /// The same from a scan already read.
    pub(crate) fn create_or_refresh_from(
        &self,
        scan: &ScanContents,
        selected_result: &ScanResult,
        request: &CreateInstallationFromScanRequest,
    ) -> Result<Installation, InstallationFromScanError> {
        validate_selection(request, scan, selected_result)?;

        let catalog_identity = selected_catalog_identity(selected_result)?;
        let scope = installation_scope(scan, selected_result, catalog_identity.as_ref())?;
        let installation_id =
            self.installation_id(scan, selected_result, &scope, catalog_identity.as_ref())?;
        let updated_at = scan
            .session
            .finished_at
            .clone()
            .ok_or_else(|| invalid_selection("completed scan has no finish timestamp"))?;
        let mut detection = classify_media(MediaClassificationRequest {
            source_scan_session_id: Some(scan.session.id.clone()),
            catalog_identity: catalog_identity.clone(),
            entries: &scope.entries,
        })?;
        if let Some(dependencies) = &self.package_inspection {
            detection.package_inspection = inspect_selected_package(
                dependencies,
                &scan.root,
                selected_result,
                &scope.entries,
                catalog_identity.as_ref(),
                &updated_at,
            )?;
        }
        // A package keeps the classifier's suggestion, so the identity the
        // user gives it makes it ready as a matched package is. Until then
        // `review_status` keeps a work without any identity in review.
        if detection.catalog_identity.is_none() && detection.package_inspection.is_none() {
            detection.suggested_status = InstallationStatus::NeedsReview;
        }
        // The classifier offers an archive only when it sees one, so the
        // volumes of a `.partN.rar` set leave it nothing. They are one
        // archive, ready as a single archive is.
        if detection.package_inspection.is_some() && detection.launch_candidates.is_empty() {
            detection.suggested_status = InstallationStatus::Ready;
        }

        let platform = installation_platform(&scan.root.platform);
        let overrides = InstallationOverrides::default();
        let installation = Installation {
            id: installation_id,
            scan_root_id: Some(scan.root.id.clone()),
            root_path: scan.root.display_path.clone(),
            platform,
            status: review_status(&detection, &overrides, platform),
            detection,
            overrides,
            discovered_at: scan.session.started_at.clone(),
            updated_at,
        };
        Ok(self.library.create_or_refresh(&installation)?)
    }

    fn installation_id(
        &self,
        scan: &ScanContents,
        selected_result: &ScanResult,
        scope: &InstallationScope,
        catalog_identity: Option<&CatalogIdentity>,
    ) -> Result<InstallationId, InstallationFromScanError> {
        let legacy_id = installation_id_for_scan_root(&scan.root);
        let Some(scope_key) = scope.key.as_deref() else {
            return Ok(legacy_id);
        };
        let selected_path_key = selected_result
            .candidate_entry_id
            .as_ref()
            .and_then(|entry_id| scan.entries.iter().find(|entry| &entry.id == entry_id))
            .map(|entry| entry.path_key.as_str());
        if let Some(existing) = self.library.read(&legacy_id)?
            && legacy_installation_matches(
                &existing,
                selected_path_key,
                catalog_identity.map(|identity| identity.work_code.as_str()),
            )
        {
            return Ok(legacy_id);
        }
        Ok(installation_id_for_scan_scope(&scan.root, scope_key))
    }
}

fn inspect_selected_package(
    dependencies: &PackageInspectionDependencies,
    root: &ScanRoot,
    selected_result: &ScanResult,
    entries: &[ScanEntry],
    catalog_identity: Option<&CatalogIdentity>,
    inspected_at: &str,
) -> Result<Option<dla_domain::package::PackageInspection>, InstallationFromScanError> {
    let candidate_entry_id = selected_result
        .candidate_entry_id
        .as_ref()
        .ok_or_else(|| invalid_selection("selected result has no candidate entry"))?;
    let selected_entry = entries
        .iter()
        .find(|entry| &entry.id == candidate_entry_id)
        .ok_or_else(|| invalid_selection("selected candidate entry is absent"))?;
    if selected_entry.kind != ScanEntryKind::File {
        return Ok(None);
    }
    let Some(mut source_set) = discover_package_source_set(candidate_entry_id, entries)? else {
        return Ok(None);
    };
    for volume in &mut source_set.volumes {
        volume.sha256 = selected_result
            .evidence
            .iter()
            .find(|evidence| {
                evidence.kind == ScanEvidenceKind::ArchiveSha256
                    && evidence.source_entry_id.as_ref() == Some(&volume.scan_entry_id)
            })
            .map(|evidence| evidence.normalized_value.to_ascii_lowercase());
    }
    let source = source_set
        .volumes
        .first()
        .cloned()
        .ok_or_else(|| invalid_selection("package source set is empty"))?;
    let primary_entry = entries
        .iter()
        .find(|entry| entry.id == source.scan_entry_id)
        .ok_or_else(|| invalid_selection("package primary volume is absent"))?;
    let manifest = dependencies
        .manifest_reader
        .read_manifest(&root.display_path, &source_set)?;
    let catalog = catalog_identity
        .map(|identity| catalog_package_context(dependencies, identity, primary_entry, &source))
        .transpose()?
        .flatten();
    let mut inspection =
        classify_package(source, manifest, catalog.as_ref(), inspected_at.to_owned());
    inspection.source_set = Some(source_set);
    Ok(Some(inspection))
}

fn catalog_package_context(
    dependencies: &PackageInspectionDependencies,
    identity: &CatalogIdentity,
    entry: &ScanEntry,
    source: &SourceArtifact,
) -> Result<Option<CatalogPackageContext>, InstallationFromScanError> {
    let Some(detail) = dependencies.catalog_reader.read(&identity.work_code)? else {
        return Ok(None);
    };
    let source_name = source
        .relative_path
        .as_str()
        .rsplit('/')
        .next()
        .unwrap_or(source.relative_path.as_str());
    let source_size = entry.size.as_deref().unwrap_or_default();
    let rom_position = detail
        .roms
        .iter()
        .position(|rom| {
            source.sha256.as_ref().is_some_and(|sha256| {
                !rom.sha256.is_empty() && rom.sha256.eq_ignore_ascii_case(sha256)
            }) || (rom.name.eq_ignore_ascii_case(source_name) && rom.size == source_size)
        })
        .or_else(|| (detail.roms.len() == 1).then_some(0));
    let Some(rom_position) = rom_position else {
        return Ok(None);
    };
    let contents = dependencies
        .catalog_reader
        .read_rom_contents(&identity.work_code, rom_position)?;
    let category_names = detail
        .work
        .categories
        .iter()
        .flat_map(|category| [category.name.clone(), category.name_english.clone()])
        .filter(|name| !name.is_empty())
        .collect();
    let file_format_names = detail
        .file_formats
        .iter()
        .flat_map(|format| [format.name.clone(), format.name_english.clone()])
        .filter(|name| !name.is_empty())
        .collect();
    Ok(Some(CatalogPackageContext {
        work_code: identity.work_code.clone(),
        category_names,
        file_format_names,
        rom_position,
        rom_count: detail.roms.len(),
        rom: detail.roms[rom_position].clone(),
        contents,
    }))
}

pub fn installation_id_for_scan_root(root: &ScanRoot) -> InstallationId {
    InstallationId(format!("installation-{}", root.id.0))
}

pub(crate) fn installation_id_for_scan_scope(root: &ScanRoot, scope_key: &str) -> InstallationId {
    let encoded = scope_key
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    InstallationId(format!("installation-{}-scope-{encoded}", root.id.0))
}

fn installation_scope(
    scan: &ScanContents,
    selected_result: &ScanResult,
    catalog_identity: Option<&CatalogIdentity>,
) -> Result<InstallationScope, InstallationFromScanError> {
    let selected_entry_id = selected_result
        .candidate_entry_id
        .as_ref()
        .ok_or_else(|| invalid_selection("selected result has no candidate entry"))?;
    let selected_entry = scan
        .entries
        .iter()
        .find(|entry| &entry.id == selected_entry_id)
        .ok_or_else(|| invalid_selection("selected candidate entry is absent"))?;
    if scan.one_work {
        return Ok(InstallationScope {
            entries: scan.entries.clone(),
            key: None,
        });
    }

    let (entry_ids, scope_key) = natural_scope(selected_entry, &scan.entries)?;
    let scoped_work_codes = result_scope_work_codes(&scan.result_scopes, Some(&entry_ids));
    if scoped_work_codes.len() > 1 {
        return Err(InstallationFromScanError::MultipleMatchedWorks(
            scoped_work_codes.into_iter().collect::<Vec<_>>().join(", "),
        ));
    }
    if let Some(identity) = catalog_identity
        && !scoped_work_codes.contains(&identity.work_code.trim().to_ascii_uppercase())
    {
        return Err(invalid_selection(
            "selected matched work is absent from its installation scope",
        ));
    }
    let entries = scan
        .entries
        .iter()
        .filter(|entry| entry_ids.contains(&entry.id))
        .cloned()
        .collect::<Vec<_>>();
    if entries.is_empty() {
        return Err(invalid_selection("selected installation scope is empty"));
    }
    Ok(InstallationScope {
        entries,
        key: Some(scope_key),
    })
}

pub(crate) fn result_scopes(results: &[ScanResult]) -> Vec<InstallationScanResultScope> {
    results
        .iter()
        .filter_map(|result| {
            result.candidate_entry_id.clone().map(|candidate_entry_id| {
                InstallationScanResultScope {
                    candidate_entry_id,
                    matched_work_code: (result.outcome == ScanMatchOutcome::Matched)
                        .then(|| result.selected_work_code.clone())
                        .flatten()
                        .map(|code| code.trim().to_ascii_uppercase()),
                }
            })
        })
        .collect()
}

/// Whether a session's whole root is one work. A root that holds several
/// works divides into one installation per archive set, top-level folder or
/// top-level file. The root is one work when it holds a single result, or
/// at most one matched work and loose content at its top level: a program,
/// audio, video or Android package, a matched file, or nothing but loose
/// files.
pub(crate) fn session_is_one_work(
    entries: &[ScanEntry],
    result_scopes: &[InstallationScanResultScope],
) -> bool {
    let work_codes = result_scope_work_codes(result_scopes, None);
    if work_codes.len() > 1 {
        return false;
    }
    if result_scopes.len() <= 1 {
        return true;
    }
    let loose = entries
        .iter()
        .filter(|entry| is_loose_top_level_file(entry, entries))
        .collect::<Vec<_>>();
    if loose.is_empty() {
        return false;
    }
    if loose.iter().any(|entry| is_playable(entry)) {
        return true;
    }
    if entries.len() == loose.len() {
        return true;
    }
    !work_codes.is_empty()
        && result_scopes.iter().any(|scope| {
            scope.matched_work_code.is_some()
                && loose
                    .iter()
                    .any(|entry| entry.id == scope.candidate_entry_id)
        })
}

/// The scope an entry belongs to when its root holds several works: its
/// whole archive set, its top-level folder, or the entry itself.
pub(crate) fn natural_scope(
    selected_entry: &ScanEntry,
    entries: &[ScanEntry],
) -> Result<(BTreeSet<ScanEntryId>, String), InstallationFromScanError> {
    if let Some(source_set) = discover_package_source_set(&selected_entry.id, entries)? {
        let primary = source_set
            .volumes
            .first()
            .ok_or_else(|| invalid_selection("package source set is empty"))?;
        if !entries
            .iter()
            .any(|entry| entry.id == primary.scan_entry_id)
        {
            return Err(invalid_selection("package primary volume is absent"));
        }
        let ids = source_set
            .volumes
            .iter()
            .map(|volume| volume.scan_entry_id.clone())
            .collect::<BTreeSet<_>>();
        return Ok((ids, package_scope_key(&primary.scan_entry_id)));
    }
    if let Some((directory, _)) = selected_entry.path_key.split_once('/') {
        let prefix = format!("{directory}/");
        let ids = entries
            .iter()
            .filter(|entry| entry.path_key == directory || entry.path_key.starts_with(&prefix))
            .map(|entry| entry.id.clone())
            .collect::<BTreeSet<_>>();
        return Ok((ids, directory_scope_key(directory)));
    }
    Ok((
        BTreeSet::from([selected_entry.id.clone()]),
        entry_scope_key(&selected_entry.id),
    ))
}

pub(crate) fn package_scope_key(primary: &ScanEntryId) -> String {
    format!("package:entry:{}", primary.0)
}

pub(crate) fn directory_scope_key(directory_path_key: &str) -> String {
    format!("directory:{directory_path_key}")
}

pub(crate) fn entry_scope_key(entry: &ScanEntryId) -> String {
    format!("entry:{}", entry.0)
}

/// A file directly below the root that is not a volume of an archive set.
fn is_loose_top_level_file(entry: &ScanEntry, entries: &[ScanEntry]) -> bool {
    entry.kind == ScanEntryKind::File
        && !entry.path_key.contains('/')
        && !is_legacy_rar_volume(entry)
        && (!may_be_package_volume(entry)
            || matches!(discover_package_source_set(&entry.id, entries), Ok(None)))
}

fn file_name(entry: &ScanEntry) -> String {
    entry
        .path_key
        .rsplit('/')
        .next()
        .unwrap_or(&entry.path_key)
        .to_ascii_lowercase()
}

/// Names that discover_package_source_set may read as an archive set.
pub(crate) fn may_be_package_volume(entry: &ScanEntry) -> bool {
    let name = file_name(entry);
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(extension, "zip" | "rar") || extension == "exe" && stem.contains(".part")
}

/// A `.r00`-style continuation volume, which belongs to the `.rar` beside it.
fn is_legacy_rar_volume(entry: &ScanEntry) -> bool {
    let name = file_name(entry);
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        extension.len() == 3
            && extension.starts_with('r')
            && extension[1..].bytes().all(|byte| byte.is_ascii_digit())
    })
}

fn is_playable(entry: &ScanEntry) -> bool {
    RelativePath::parse(entry.relative_path.clone()).is_ok_and(|path| {
        matches!(
            classify_media_type(&path),
            MediaType::Executable | MediaType::Audio | MediaType::Video | MediaType::AndroidPackage
        )
    })
}

pub(crate) fn result_scope_work_codes(
    result_scopes: &[InstallationScanResultScope],
    entry_ids: Option<&BTreeSet<ScanEntryId>>,
) -> BTreeSet<String> {
    result_scopes
        .iter()
        .filter(|scope| entry_ids.is_none_or(|ids| ids.contains(&scope.candidate_entry_id)))
        .filter_map(|scope| scope.matched_work_code.as_deref())
        .map(|code| code.trim().to_ascii_uppercase())
        .filter(|code| !code.is_empty())
        .collect()
}

pub(crate) fn legacy_installation_matches(
    installation: &Installation,
    selected_path_key: Option<&str>,
    work_code: Option<&str>,
) -> bool {
    let catalog_matches = work_code.is_some_and(|code| {
        installation
            .detection
            .catalog_identity
            .as_ref()
            .is_some_and(|existing| existing.work_code.eq_ignore_ascii_case(code.trim()))
    });
    catalog_matches
        || selected_path_key.is_some_and(|path_key| {
            installation
                .detection
                .content_items
                .iter()
                .any(|item| item.path_key == path_key)
        })
}

fn validate_selection(
    request: &CreateInstallationFromScanRequest,
    scan: &ScanContents,
    selected_result: &ScanResult,
) -> Result<(), InstallationFromScanError> {
    if scan.session.id != request.session_id
        || selected_result.id != request.selected_result_id
        || selected_result.session_id != scan.session.id
        || scan.root.id != scan.session.root_id
    {
        return Err(invalid_selection(
            "root, session, result, and request identities do not share one scope",
        ));
    }
    if scan.session.status != ScanStatus::Completed {
        return Err(InstallationFromScanError::ScanNotCompleted(format!(
            "{:?}",
            scan.session.status
        )));
    }
    if scan.root.display_path.trim().is_empty() {
        return Err(invalid_selection("scan root display path is empty"));
    }

    let candidate_entry_id = selected_result
        .candidate_entry_id
        .as_ref()
        .ok_or_else(|| invalid_selection("selected result has no candidate entry"))?;
    if !scan.entries.iter().any(|entry| {
        entry.id == *candidate_entry_id
            && entry.root_id == scan.root.id
            && entry.presence == ScanEntryPresence::Present
            && entry.last_seen_session_id.as_ref() == Some(&scan.session.id)
    }) {
        return Err(invalid_selection(
            "selected candidate is not a present entry from the completed session",
        ));
    }
    if scan.entries_outside {
        return Err(invalid_selection(
            "classification entries are outside the completed scan snapshot",
        ));
    }

    if scan.scopes_outside {
        return Err(invalid_selection(
            "scan result scope references an entry outside the completed snapshot",
        ));
    }
    if selected_result.outcome == ScanMatchOutcome::Matched {
        let selected_work_code = selected_result
            .selected_work_code
            .as_deref()
            .ok_or_else(|| invalid_selection("matched result has no selected work code"))?
            .trim()
            .to_ascii_uppercase();
        if !scan.result_scopes.iter().any(|scope| {
            scope.candidate_entry_id == *candidate_entry_id
                && scope
                    .matched_work_code
                    .as_deref()
                    .is_some_and(|code| code.trim().eq_ignore_ascii_case(&selected_work_code))
        }) {
            return Err(invalid_selection(
                "selected matched work is absent from the session identity set",
            ));
        }
    }
    Ok(())
}

fn selected_catalog_identity(
    result: &ScanResult,
) -> Result<Option<CatalogIdentity>, InstallationFromScanError> {
    if result.outcome != ScanMatchOutcome::Matched {
        return Ok(None);
    }
    let work_code = result
        .selected_work_code
        .as_deref()
        .ok_or_else(|| invalid_selection("matched result has no selected work code"))?
        .trim()
        .to_ascii_uppercase();
    let confidence = result
        .confidence
        .ok_or_else(|| invalid_selection("matched result has no identity confidence"))?;
    let candidate = result
        .candidates
        .iter()
        .find(|candidate| candidate.work_code.eq_ignore_ascii_case(&work_code))
        .ok_or_else(|| invalid_selection("matched result has no corresponding candidate"))?;
    if candidate.reason_codes.is_empty() {
        return Err(invalid_selection(
            "selected catalog candidate has no reason codes",
        ));
    }
    Ok(Some(CatalogIdentity {
        work_code,
        confidence,
        reason_codes: candidate.reason_codes.clone(),
    }))
}

fn installation_platform(platform: &str) -> InstallationPlatform {
    match platform.trim().to_ascii_lowercase().as_str() {
        "windows" => InstallationPlatform::Windows,
        "linux" => InstallationPlatform::Linux,
        "macos" => InstallationPlatform::Macos,
        "android" => InstallationPlatform::Android,
        "ios" => InstallationPlatform::Ios,
        _ => InstallationPlatform::Unknown,
    }
}

fn invalid_selection(message: impl Into<String>) -> InstallationFromScanError {
    InstallationFromScanError::InvalidSelection(message.into())
}

#[cfg(test)]
mod tests {
    use crate::work_sizes::WorkFolder;
    use std::sync::Mutex;

    use dla_domain::{
        CatalogRomContents, CatalogWorkDetail,
        installation::{
            ContentItemOverride, InstallationDetection, LaunchActionKind, LaunchTarget,
            ManualLaunchSelection, MediaType, RelativePath,
        },
        package::{
            ArchiveFormat, PackageManifest, PackageManifestEntry, PackageSafety, PackageSourceSet,
            PackageSourceSetKind,
        },
        scanner::{
            ScanCounters, ScanEntryId, ScanEntryKind, ScanMatchCandidate, ScanMatchConfidence,
            ScanOptions, ScanRootId,
        },
    };

    use crate::catalog::{CatalogContext, CatalogContextQuery, CatalogPage, CatalogQuery};

    use super::*;

    struct MemorySource {
        selection: Option<InstallationScanSelection>,
    }

    impl InstallationScanSource for MemorySource {
        fn load(
            &self,
            _session_id: &ScanSessionId,
            _selected_result_id: &ScanResultId,
        ) -> Result<Option<InstallationScanSelection>, InstallationScanSourceError> {
            Ok(self.selection.clone())
        }

        fn load_session(
            &self,
            _session_id: &ScanSessionId,
        ) -> Result<Option<InstallationScanSnapshot>, InstallationScanSourceError> {
            Ok(None)
        }
    }

    #[derive(Default)]
    struct MemoryStore {
        installation: Mutex<Option<Installation>>,
        writes: Mutex<usize>,
    }

    impl InstallationStore for MemoryStore {
        fn create(&self, installation: &Installation) -> Result<(), InstallationLibraryError> {
            *self.installation.lock().expect("installation") = Some(installation.clone());
            *self.writes.lock().expect("writes") += 1;
            Ok(())
        }

        fn create_or_refresh(
            &self,
            installation: &Installation,
        ) -> Result<Installation, InstallationLibraryError> {
            let mut guard = self.installation.lock().expect("installation");
            let stored = if let Some(mut existing) = guard.clone() {
                let updated_at = existing
                    .updated_at
                    .clone()
                    .max(installation.updated_at.clone());
                existing.replace_detection(installation.detection.clone(), updated_at)?;
                existing
            } else {
                installation.clone()
            };
            *guard = Some(stored.clone());
            *self.writes.lock().expect("writes") += 1;
            Ok(stored)
        }

        fn read(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Option<Installation>, InstallationLibraryError> {
            Ok(self.installation.lock().expect("installation").clone())
        }

        fn list(&self) -> Result<Vec<Installation>, InstallationLibraryError> {
            Ok(self
                .installation
                .lock()
                .expect("installation")
                .clone()
                .into_iter()
                .collect())
        }

        fn replace_detection(
            &self,
            _installation_id: &InstallationId,
            detection: &InstallationDetection,
            _status: InstallationStatus,
            updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            self.installation
                .lock()
                .expect("installation")
                .as_mut()
                .expect("stored installation")
                .replace_detection(detection.clone(), updated_at.to_owned())?;
            Ok(())
        }

        fn replace_overrides(
            &self,
            _installation_id: &InstallationId,
            overrides: &InstallationOverrides,
            _status: InstallationStatus,
            updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            self.installation
                .lock()
                .expect("installation")
                .as_mut()
                .expect("stored installation")
                .replace_overrides(overrides.clone(), updated_at.to_owned())?;
            Ok(())
        }
    }

    #[test]
    fn creates_a_ready_installation_from_one_completed_matched_scan() {
        let selection = selection(ScanStatus::Completed, ScanMatchOutcome::Matched);
        let store = Arc::new(MemoryStore::default());
        let installation = service(selection, store.clone())
            .create_or_refresh(request())
            .expect("create installation");

        assert_eq!(
            installation.id,
            InstallationId("installation-root-1".to_owned())
        );
        assert_eq!(installation.status, InstallationStatus::Ready);
        assert_eq!(installation.platform, InstallationPlatform::Windows);
        assert_eq!(installation.detection.content_items.len(), 1);
        assert_eq!(installation.detection.launch_candidates.len(), 1);
        assert_eq!(
            installation
                .detection
                .catalog_identity
                .as_ref()
                .map(|identity| identity.work_code.as_str()),
            Some("RJ00000104")
        );
        assert_eq!(*store.writes.lock().expect("writes"), 1);
    }

    #[test]
    fn unmatched_identity_requires_review_even_with_one_launch_candidate() {
        let selection = selection(ScanStatus::Completed, ScanMatchOutcome::Unmatched);
        let store = Arc::new(MemoryStore::default());
        let installation = service(selection, store)
            .create_or_refresh(request())
            .expect("create installation");

        assert_eq!(installation.status, InstallationStatus::NeedsReview);
        assert!(installation.detection.catalog_identity.is_none());
        assert_eq!(installation.detection.launch_candidates.len(), 1);
    }

    #[test]
    fn rejects_incomplete_scans_before_writing() {
        let selection = selection(ScanStatus::Running, ScanMatchOutcome::Matched);
        let store = Arc::new(MemoryStore::default());
        let error = service(selection, store.clone())
            .create_or_refresh(request())
            .expect_err("running scan must fail");

        assert!(matches!(
            error,
            InstallationFromScanError::ScanNotCompleted(_)
        ));
        assert_eq!(*store.writes.lock().expect("writes"), 0);
    }

    #[test]
    fn scopes_a_selected_result_inside_a_multi_work_root() {
        let mut selection = selection(ScanStatus::Completed, ScanMatchOutcome::Matched);
        let mut other_entry = selection.entries[0].clone();
        other_entry.id = ScanEntryId("entry-2".to_owned());
        other_entry.relative_path = "Other.exe".to_owned();
        other_entry.path_key = "other.exe".to_owned();
        selection.entries.push(other_entry);
        selection.result_scopes.push(InstallationScanResultScope {
            candidate_entry_id: ScanEntryId("entry-2".to_owned()),
            matched_work_code: Some("RJ00000108".to_owned()),
        });
        let store = Arc::new(MemoryStore::default());
        let expected_id = installation_id_for_scan_scope(&selection.root, "entry:entry-1");
        let installation = service(selection, store.clone())
            .create_or_refresh(request())
            .expect("selected work installation");

        assert_eq!(installation.id, expected_id);
        assert_eq!(installation.detection.content_items.len(), 1);
        assert_eq!(
            installation.detection.content_items[0]
                .relative_path
                .as_str(),
            "Game.exe"
        );
        assert_eq!(*store.writes.lock().expect("writes"), 1);
    }

    #[test]
    fn rejects_a_selected_directory_that_still_contains_multiple_matched_works() {
        let mut selection = selection(ScanStatus::Completed, ScanMatchOutcome::Matched);
        selection.entries[0].relative_path = "bundle/Game.exe".to_owned();
        selection.entries[0].path_key = "bundle/game.exe".to_owned();
        let mut other_entry = selection.entries[0].clone();
        other_entry.id = ScanEntryId("entry-2".to_owned());
        other_entry.relative_path = "bundle/Other.exe".to_owned();
        other_entry.path_key = "bundle/other.exe".to_owned();
        selection.entries.push(other_entry);
        selection.result_scopes.push(InstallationScanResultScope {
            candidate_entry_id: ScanEntryId("entry-2".to_owned()),
            matched_work_code: Some("RJ00000108".to_owned()),
        });
        let store = Arc::new(MemoryStore::default());
        let error = service(selection, store.clone())
            .create_or_refresh(request())
            .expect_err("mixed selected directory must fail");

        assert!(matches!(
            error,
            InstallationFromScanError::MultipleMatchedWorks(_)
        ));
        assert_eq!(*store.writes.lock().expect("writes"), 0);
    }

    #[test]
    fn rejects_entries_from_another_scan_snapshot_before_writing() {
        let mut selection = selection(ScanStatus::Completed, ScanMatchOutcome::Matched);
        selection.entries[0].last_seen_session_id = Some(ScanSessionId("session-old".to_owned()));
        let store = Arc::new(MemoryStore::default());
        let error = service(selection, store.clone())
            .create_or_refresh(request())
            .expect_err("stale scan entry must fail");

        assert!(matches!(
            error,
            InstallationFromScanError::InvalidSelection(_)
        ));
        assert_eq!(*store.writes.lock().expect("writes"), 0);
    }

    #[test]
    fn refresh_preserves_manual_overrides() {
        let selection = selection(ScanStatus::Completed, ScanMatchOutcome::Matched);
        let store = Arc::new(MemoryStore::default());
        let service = service(selection.clone(), store.clone());
        let mut existing = service
            .create_or_refresh(request())
            .expect("create installation");
        let game = RelativePath::parse("Game.exe").expect("game path");
        existing.overrides = InstallationOverrides {
            custom_title: Some("My game".to_owned()),
            preferred_action: Some(ManualLaunchSelection {
                action: LaunchActionKind::LaunchExecutable,
                target: LaunchTarget::RelativePath(game.clone()),
                chosen_by: Default::default(),
            }),
            content_items: vec![ContentItemOverride {
                relative_path: game,
                media_type: Some(MediaType::Executable),
                ignored: false,
                order: None,
            }],
            ..InstallationOverrides::default()
        };
        *store.installation.lock().expect("installation") = Some(existing.clone());

        let refreshed = service
            .create_or_refresh(request())
            .expect("refresh installation");

        assert_eq!(refreshed.overrides, existing.overrides);
        assert_eq!(refreshed.discovered_at, existing.discovered_at);
    }

    /// An archive holding one program.
    struct OneProgram;

    impl PackageManifestReader for OneProgram {
        fn read_manifest(
            &self,
            _root_path: &str,
            _source_set: &PackageSourceSet,
        ) -> Result<PackageManifest, PackageManifestError> {
            Ok(PackageManifest {
                format: ArchiveFormat::Rar,
                entries: vec![PackageManifestEntry {
                    entry_index: 0,
                    relative_path: Some(RelativePath::parse("Work/Game.exe").expect("path")),
                    raw_name: "Work/Game.exe".to_owned(),
                    is_directory: false,
                    is_symlink: false,
                    encrypted: false,
                    compressed_size: 7,
                    uncompressed_size: 7,
                    crc32: 0,
                }],
                file_count: 1,
                directory_count: 0,
                total_compressed_bytes: 7,
                total_uncompressed_bytes: 7,
                common_root: None,
                safety: PackageSafety::Safe,
                issues: Vec::new(),
            })
        }
    }

    struct NoReleases;

    impl CatalogReader for NoReleases {
        fn browse(&self, _: &CatalogQuery) -> Result<CatalogPage, CatalogError> {
            unimplemented!()
        }
        fn context(&self, _: &CatalogContextQuery) -> Result<CatalogContext, CatalogError> {
            unimplemented!()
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

    /// The two volumes of `sample-work.partN.rar`, the first one selected.
    fn volume_set(outcome: ScanMatchOutcome) -> InstallationScanSelection {
        let mut selection = selection(ScanStatus::Completed, outcome);
        let first = &mut selection.entries[0];
        first.relative_path = "sample-work.part1.rar".to_owned();
        first.path_key = "sample-work.part1.rar".to_owned();
        first.extension = "rar".to_owned();
        let mut second = first.clone();
        second.id = ScanEntryId("entry-2".to_owned());
        second.relative_path = "sample-work.part2.rar".to_owned();
        second.path_key = "sample-work.part2.rar".to_owned();
        selection.entries.push(second);
        let mut second_scope = selection.result_scopes[0].clone();
        second_scope.candidate_entry_id = ScanEntryId("entry-2".to_owned());
        selection.result_scopes.push(second_scope);
        selection
    }

    #[test]
    fn the_volumes_of_a_set_are_one_archive_ready_as_a_single_archive_is() {
        for (outcome, status) in [
            (ScanMatchOutcome::Matched, InstallationStatus::Ready),
            (ScanMatchOutcome::Unmatched, InstallationStatus::NeedsReview),
        ] {
            let source: Arc<dyn InstallationScanSource> = Arc::new(MemorySource {
                selection: Some(volume_set(outcome)),
            });
            let installation = InstallationFromScanService::with_package_inspection(
                source,
                Arc::new(MemoryStore::default()),
                Arc::new(OneProgram),
                Arc::new(NoReleases),
            )
            .create_or_refresh(request())
            .expect("installation");

            let detection = &installation.detection;
            assert_eq!(detection.content_items.len(), 2, "{outcome:?}");
            assert!(detection.launch_candidates.is_empty(), "{outcome:?}");
            assert_eq!(
                detection
                    .package_inspection
                    .as_ref()
                    .and_then(|inspection| inspection.source_set.as_ref())
                    .map(|set| (set.kind, set.volumes.len())),
                Some((PackageSourceSetKind::MultipartRar, 2))
            );
            assert_eq!(detection.suggested_status, InstallationStatus::Ready);
            // A work no catalog work matched waits for the identity the
            // install confirms.
            assert_eq!(installation.status, status, "{outcome:?}");
        }
    }

    /// The first volume of a self-extracting set is a program and the others
    /// are archives. That program is no game on the disk: until the set is
    /// unpacked there is no folder of the work to start in or to measure,
    /// only the root it shares with its neighbours.
    #[test]
    fn a_self_extracting_set_among_other_works_is_only_its_archive() {
        let mut selection = volume_set(ScanMatchOutcome::Matched);
        let first = &mut selection.entries[0];
        first.relative_path = "sample-work.part1.exe".to_owned();
        first.path_key = "sample-work.part1.exe".to_owned();
        first.extension = "exe".to_owned();
        for (id, path) in [
            ("entry-3", "sample-work.part3.rar"),
            ("entry-4", "Neighbour/Game.exe"),
        ] {
            let mut entry = selection.entries[1].clone();
            entry.id = ScanEntryId(id.to_owned());
            entry.relative_path = path.to_owned();
            entry.path_key = path.to_ascii_lowercase();
            selection.entries.push(entry);
            let mut scope = selection.result_scopes[0].clone();
            scope.candidate_entry_id = ScanEntryId(id.to_owned());
            if id == "entry-4" {
                scope.matched_work_code = Some("RJ00000108".to_owned());
            }
            selection.result_scopes.push(scope);
        }
        let root = selection.root.display_path.clone();
        let source: Arc<dyn InstallationScanSource> = Arc::new(MemorySource {
            selection: Some(selection),
        });
        let installation = InstallationFromScanService::with_package_inspection(
            source,
            Arc::new(MemoryStore::default()),
            Arc::new(OneProgram),
            Arc::new(NoReleases),
        )
        .create_or_refresh(request())
        .expect("installation");

        let detection = &installation.detection;
        assert_eq!(installation.status, InstallationStatus::Ready);
        assert_eq!(installation.root_path, root);
        assert_eq!(detection.content_items.len(), 3);
        assert_eq!(
            detection
                .launch_candidates
                .iter()
                .map(|candidate| candidate.action)
                .collect::<Vec<_>>(),
            [LaunchActionKind::LaunchExecutable]
        );
        assert!(detection.package_inspection.is_some());
        assert_eq!(WorkFolder::of(&installation, None), None);
    }

    fn service(
        selection: InstallationScanSelection,
        store: Arc<MemoryStore>,
    ) -> InstallationFromScanService {
        let source: Arc<dyn InstallationScanSource> = Arc::new(MemorySource {
            selection: Some(selection),
        });
        let store: Arc<dyn InstallationStore> = store;
        InstallationFromScanService::new(source, store)
    }

    fn request() -> CreateInstallationFromScanRequest {
        CreateInstallationFromScanRequest {
            session_id: ScanSessionId("session-1".to_owned()),
            selected_result_id: ScanResultId("result-1".to_owned()),
        }
    }

    fn selection(status: ScanStatus, outcome: ScanMatchOutcome) -> InstallationScanSelection {
        let session_id = ScanSessionId("session-1".to_owned());
        let root_id = ScanRootId("root-1".to_owned());
        let entry_id = ScanEntryId("entry-1".to_owned());
        let matched = outcome == ScanMatchOutcome::Matched;
        InstallationScanSelection {
            root: ScanRoot {
                id: root_id.clone(),
                platform: "windows".to_owned(),
                path_key: "c:/fixtures/game".to_owned(),
                display_path: "C:\\fixtures\\game".to_owned(),
                created_at: "2026-08-07T00:00:00Z".to_owned(),
                updated_at: "2026-08-07T00:01:00Z".to_owned(),
            },
            session: ScanSession {
                id: session_id.clone(),
                root_id: root_id.clone(),
                status,
                options: ScanOptions::default(),
                counters: ScanCounters {
                    discovered_files: 1,
                    inspected_files: 1,
                    matched: u64::from(matched),
                    unmatched: u64::from(!matched),
                    ..ScanCounters::default()
                },
                started_at: "2026-08-07T00:00:00Z".to_owned(),
                finished_at: (status == ScanStatus::Completed)
                    .then(|| "2026-08-07T00:01:00Z".to_owned()),
                fatal_error_code: None,
                fatal_error_message: None,
            },
            selected_result: ScanResult {
                id: ScanResultId("result-1".to_owned()),
                session_id: session_id.clone(),
                candidate_entry_id: Some(entry_id.clone()),
                outcome,
                selected_work_code: matched.then(|| "RJ00000104".to_owned()),
                confidence: matched.then_some(ScanMatchConfidence::Exact),
                candidates: if matched {
                    vec![ScanMatchCandidate {
                        work_code: "RJ00000104".to_owned(),
                        confidence: ScanMatchConfidence::Exact,
                        reason_codes: vec!["archive_sha256_match".to_owned()],
                        rank: 1,
                    }]
                } else {
                    Vec::new()
                },
                evidence: Vec::new(),
                created_at: "2026-08-07T00:00:30Z".to_owned(),
                updated_at: "2026-08-07T00:00:30Z".to_owned(),
            },
            entries: vec![ScanEntry {
                id: entry_id,
                root_id,
                relative_path: "Game.exe".to_owned(),
                path_key: "game.exe".to_owned(),
                kind: ScanEntryKind::File,
                extension: "exe".to_owned(),
                size: Some("7".to_owned()),
                modified_at: Some("2026-08-07T00:00:00Z".to_owned()),
                presence: ScanEntryPresence::Present,
                first_seen_session_id: Some(session_id.clone()),
                last_seen_session_id: Some(session_id),
                created_at: "2026-08-07T00:00:00Z".to_owned(),
                updated_at: "2026-08-07T00:00:30Z".to_owned(),
            }],
            result_scopes: vec![InstallationScanResultScope {
                candidate_entry_id: ScanEntryId("entry-1".to_owned()),
                matched_work_code: matched.then(|| "RJ00000104".to_owned()),
            }],
        }
    }
}
