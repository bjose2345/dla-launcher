use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use dla_detection::{MultipartVolumeName, discover_package_source_set};
use dla_domain::{
    CatalogRom,
    installation::{Installation, InstallationId, InstallationStatus, ManualCatalogIdentity},
    package::{GameVersion, PackageInspection, PackageSafety},
    scanner::{
        ScanEntry, ScanEntryId, ScanEntryKind, ScanEvidenceKind, ScanMatchConfidence,
        ScanMatchOutcome, ScanResult, ScanResultId, ScanRootId, ScanSessionId, ScanStatus,
    },
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    catalog::{CatalogError, CatalogReader},
    delivery::newest_release,
    installation::{InstallationLibrary, InstallationLibraryError, InstallationStore},
    installation_from_scan::{
        CreateInstallationFromScanRequest, InstallationFromScanError, InstallationFromScanService,
        InstallationScanSnapshot, InstallationScanSource, InstallationScanSourceError,
        ScanContents, WorkScanSnapshot, directory_scope_key, entry_scope_key,
        installation_id_for_scan_root, installation_id_for_scan_scope, legacy_installation_matches,
        may_be_package_volume, package_scope_key, result_scopes, session_is_one_work,
    },
    installation_review::{
        InstallationReviewError, InstallationReviewRequest, InstallationReviewService,
    },
    package_preparation::{PackagePreparationError, PackagePreparationStore},
};

/// The key of the only finding of a root that is one work.
pub const ROOT_FINDING_KEY: &str = "root";
const CANDIDATE_LIMIT: usize = 6;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanFindingKind {
    Folder,
    Archive,
    File,
}

/// What adding a finding needs from the user.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanFindingState {
    /// One catalog work matches on strong or exact evidence.
    Ready,
    /// Several catalog works fit, or the only fit is weak.
    Choose,
    /// No catalog work fits.
    Unknown,
    /// Files of more than one catalog work share this folder.
    Mixed,
    /// An archive set with a missing or repeated volume.
    Incomplete,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanFindingCandidate {
    pub work_code: String,
    pub confidence: ScanMatchConfidence,
}

/// What is wrong with an archive set the scanner could not take as a whole.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IncompleteArchiveSet {
    /// Part numbers no file in the folder holds.
    pub missing_parts: Vec<u32>,
    /// Files that hold a part under a name 7-Zip cannot follow.
    pub renames: Vec<VolumeRename>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumeRename {
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanFindingInLibrary {
    pub installation_id: InstallationId,
    /// False when the Library holds another copy of the same work.
    pub same_files: bool,
    /// The catalog work the Library entry is matched to now.
    pub work_code: Option<String>,
    /// The version the Library entry has, when the launcher knows it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed: Option<GameVersion>,
    /// This archive holds a newer release of the unpacked work, which it
    /// can be updated to.
    pub update: bool,
}

/// One work a scan found: an archive set, a folder, a file, or the whole
/// root, with what the scanner could tell about its identity.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanFinding {
    pub key: String,
    /// Below the scan root; empty when the whole root is one work.
    pub relative_path: String,
    pub kind: ScanFindingKind,
    pub state: ScanFindingState,
    pub work_code: Option<String>,
    pub candidates: Vec<ScanFindingCandidate>,
    pub file_count: u64,
    pub size_bytes: u64,
    pub volume_count: usize,
    /// Set when the state is incomplete because of the set's volumes.
    pub incomplete_set: Option<IncompleteArchiveSet>,
    pub in_library: Option<ScanFindingInLibrary>,
    /// The release an archive holds, when the catalog knows the archive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release: Option<GameVersion>,
    pub ignored: bool,
    #[serde(skip)]
    archive: ArchiveFacts,
    #[serde(skip)]
    result_id: ScanResultId,
    /// The Library entry these files have, or would get.
    #[serde(skip)]
    installation_id: InstallationId,
    #[serde(skip)]
    identity_detected: bool,
    #[serde(skip)]
    files: Vec<String>,
}

/// What tells the catalog's releases apart for an archive: its hashes, and
/// its files' names with their sizes.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct ArchiveFacts {
    hashes: Vec<String>,
    files: Vec<(String, String)>,
}

/// An archive a scan found that holds a newer release of a work in the
/// Library.
pub struct FoundUpdate {
    pub installed: InstallationId,
    pub key: String,
    /// The finding's path below the scan root, or the root's own name.
    pub name: String,
    pub work_code: Option<String>,
    /// The scan root the finding is in, which with `key` names it.
    pub root_id: ScanRootId,
    /// The scanned folder, which the archive is read from.
    pub folder: String,
    /// The release the archive holds.
    pub release: GameVersion,
    /// The archive's files, below the scanned folder.
    pub files: Vec<String>,
    pub session_id: ScanSessionId,
    result_id: ScanResultId,
}

impl ScanFinding {
    /// The paths below the scan root of the files this finding holds.
    pub fn files(&self) -> &[String] {
        &self.files
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanFindingList {
    pub session_id: ScanSessionId,
    pub root_id: ScanRootId,
    pub root_path: String,
    pub findings: Vec<ScanFinding>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AddScanFinding {
    pub key: String,
    /// The catalog work the user picked, which a finding to choose needs.
    #[serde(default)]
    pub work_code: Option<String>,
    /// Adds the finding without a catalog work.
    #[serde(default)]
    pub unknown: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AddScanFindingsRequest {
    pub session_id: ScanSessionId,
    pub findings: Vec<AddScanFinding>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanFindingRefusal {
    NotFound,
    ChooseWork,
    Mixed,
    Incomplete,
    Failed,
    /// An add-on whose base the Library holds no entry of (ADR 0106).
    NeedsBase,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AddedScanFinding {
    Added {
        key: String,
        installation_id: InstallationId,
    },
    /// An archive joins the Library once it is installed; its identity is
    /// confirmed then.
    NeedsInstall {
        key: String,
        /// The scan root the finding is in, which with `key` names it.
        root_id: ScanRootId,
        installation_id: InstallationId,
        identity: Option<ManualCatalogIdentity>,
        /// The finding's path below the scan root, or the root's own name.
        name: String,
        work_code: Option<String>,
    },
    AlreadyInLibrary {
        key: String,
        installation_id: InstallationId,
    },
    Refused {
        key: String,
        reason: ScanFindingRefusal,
        detail: String,
    },
}

#[derive(Debug, Error)]
pub enum ScanFindingError {
    #[error("scan session was not found")]
    SessionNotFound,
    #[error("scan finding key is invalid: {0}")]
    InvalidKey(String),
    #[error(transparent)]
    Source(#[from] InstallationScanSourceError),
    #[error(transparent)]
    Library(#[from] InstallationLibraryError),
    #[error(transparent)]
    Preparation(#[from] PackagePreparationError),
    #[error("this archive is not a newer version of a work in the Library")]
    NotAnUpdate,
    #[error("{0}")]
    Failed(String),
}

/// Findings the user chose to leave out of later scans of the same root.
pub trait IgnoredScanFindingStore: Send + Sync {
    fn read_ignored_scan_findings(
        &self,
        root_id: &ScanRootId,
    ) -> Result<BTreeSet<String>, InstallationScanSourceError>;
    fn set_scan_finding_ignored(
        &self,
        root_id: &ScanRootId,
        key: &str,
        ignored: bool,
        now: &str,
    ) -> Result<(), InstallationScanSourceError>;
}

/// The base work an add-on needs, and whether the Library has it installed:
/// an entry of it with its files in place, in any state (ADR 0106). Not
/// installed, it may be being installed in either queue (ADR 0107).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AddonBase {
    pub code: String,
    pub installed: bool,
    pub installing: bool,
}

/// Whether an install may unpack now, by the add-on rule (ADR 0107).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallTurn {
    /// No add-on, or its base is installed.
    Go,
    /// Its base is being installed: it stays queued until that ends.
    Wait,
    /// Its base is not installed and nothing installs it.
    NeedsBase,
}

/// The base work each add-on needs, from the catalog's relations (ADR 0106).
pub trait AddonBases: Send + Sync {
    /// The base each add-on among `work_codes` needs, by the add-on's code
    /// in lower case. Works that are no add-on are left out.
    fn bases_of(&self, work_codes: &[String]) -> Result<HashMap<String, AddonBase>, CatalogError>;

    /// Whether an install of `work_code` may unpack now. A catalog that
    /// cannot say which works are add-ons lets it go.
    fn install_turn(&self, work_code: &str) -> InstallTurn {
        match self
            .bases_of(&[work_code.to_owned()])
            .map(|mut bases| bases.remove(&work_code.trim().to_lowercase()))
        {
            Ok(Some(base)) if base.installing => InstallTurn::Wait,
            Ok(Some(base)) if !base.installed => InstallTurn::NeedsBase,
            _ => InstallTurn::Go,
        }
    }
}

/// What of a work can be installed from this PC without a download
/// (ADR 0107).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkOnThisPc {
    /// The Library's entry of the work whose archive waits to be unpacked.
    pub pending: Option<PendingInstall>,
    /// The copy the newest scan found that the Library does not hold.
    pub copy: Option<FoundCopy>,
    /// The Archive's newest release, when the copy holds an older one.
    pub archive_newer: Option<GameVersion>,
}

impl WorkOnThisPc {
    pub fn pending_present(&self) -> bool {
        self.pending.as_ref().is_some_and(|pending| pending.present)
    }

    /// Whether anything here can be installed without a download.
    pub fn installable(&self) -> bool {
        self.pending_present() || self.copy.is_some()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingInstall {
    pub installation_id: InstallationId,
    /// Every file of its archive is still where it was added from.
    pub present: bool,
}

/// A copy of a work that a scan found ready to add, whose files are still
/// in place.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundCopy {
    pub session_id: ScanSessionId,
    pub key: String,
    pub kind: ScanFindingKind,
    /// The finding's path below the scan root, or the root's own name.
    pub name: String,
    pub file_count: u64,
    pub size_bytes: u64,
    pub volume_count: usize,
    /// The release its archive holds, when the catalog knows the archive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release: Option<GameVersion>,
}

pub struct ScanFindingService {
    source: Arc<dyn InstallationScanSource>,
    ignored: Arc<dyn IgnoredScanFindingStore>,
    library: InstallationLibrary,
    installations: Arc<InstallationFromScanService>,
    review: Arc<InstallationReviewService>,
    versions: Option<Versions>,
    addons: Option<Arc<dyn AddonBases>>,
}

/// What tells which release an archive holds and which one is unpacked.
struct Versions {
    catalog: Arc<dyn CatalogReader>,
    prepared: Arc<dyn PackagePreparationStore>,
}

impl ScanFindingService {
    pub fn new(
        source: Arc<dyn InstallationScanSource>,
        ignored: Arc<dyn IgnoredScanFindingStore>,
        store: Arc<dyn InstallationStore>,
        installations: Arc<InstallationFromScanService>,
        review: Arc<InstallationReviewService>,
    ) -> Self {
        Self {
            source,
            ignored,
            library: InstallationLibrary::new(store),
            installations,
            review,
            versions: None,
            addons: None,
        }
    }

    /// With these, the Scanner refuses an add-on whose base the Library
    /// lacks, and an add-on joins the Library ready without a program.
    pub fn with_addons(mut self, addons: Arc<dyn AddonBases>) -> Self {
        self.addons = Some(addons);
        self
    }

    /// With these, a finding says which release its archive holds and
    /// whether it is newer than the one in the Library.
    pub fn with_versions(
        mut self,
        catalog: Arc<dyn CatalogReader>,
        prepared: Arc<dyn PackagePreparationStore>,
    ) -> Self {
        self.versions = Some(Versions { catalog, prepared });
        self
    }

    /// A completed session's findings; a running or stopped session has none.
    pub fn list(&self, session_id: &ScanSessionId) -> Result<ScanFindingList, ScanFindingError> {
        Ok(self.read_list(session_id)?.0)
    }

    fn read_list(
        &self,
        session_id: &ScanSessionId,
    ) -> Result<(ScanFindingList, InstallationScanSnapshot), ScanFindingError> {
        let snapshot = self
            .source
            .load_session(session_id)?
            .ok_or(ScanFindingError::SessionNotFound)?;
        let findings = if snapshot.session.status == ScanStatus::Completed {
            let ignored = self.ignored.read_ignored_scan_findings(&snapshot.root.id)?;
            let installations = self.library.list()?;
            let mut findings = scan_findings(&snapshot, false, &ignored, &installations);
            self.add_versions(&mut findings, &installations)?;
            findings
        } else {
            Vec::new()
        };
        let list = ScanFindingList {
            session_id: snapshot.session.id.clone(),
            root_id: snapshot.root.id.clone(),
            root_path: snapshot.root.display_path.clone(),
            findings,
        };
        Ok((list, snapshot))
    }

    fn add_versions(
        &self,
        findings: &mut [ScanFinding],
        installations: &[Installation],
    ) -> Result<(), ScanFindingError> {
        let Some(versions) = &self.versions else {
            return Ok(());
        };
        let mut roms_by_work = HashMap::<String, Vec<CatalogRom>>::new();
        for finding in findings.iter_mut() {
            if finding.archive == ArchiveFacts::default() {
                continue;
            }
            let Some(code) = finding.work_code.as_deref() else {
                continue;
            };
            let roms = roms_by_work
                .entry(code.to_ascii_uppercase())
                .or_insert_with(|| match versions.catalog.read(code) {
                    Ok(Some(detail)) => detail.roms,
                    Ok(None) | Err(_) => Vec::new(),
                });
            finding.release = release_of(roms, &finding.archive);
        }

        let mut ids = Vec::new();
        for finding in findings.iter() {
            if let Some(in_library) = &finding.in_library
                && !ids.contains(&in_library.installation_id)
            {
                ids.push(in_library.installation_id.clone());
            }
        }
        let unpacked = versions.prepared.read_prepared_packages(&ids)?;
        for finding in findings.iter_mut() {
            let Some(in_library) = &mut finding.in_library else {
                continue;
            };
            let Some(installation) = installations
                .iter()
                .find(|installation| installation.id == in_library.installation_id)
            else {
                continue;
            };
            let unpacked = unpacked
                .iter()
                .find(|prepared| prepared.installation_id == in_library.installation_id);
            in_library.installed = installation.installed_version(unpacked);
            in_library.update = finding.kind == ScanFindingKind::Archive
                && unpacked.is_some()
                && matches!(
                    (&finding.release, &in_library.installed),
                    (Some(found), Some(installed)) if found.day > installed.day
                );
        }
        Ok(())
    }

    /// The archive of a finding that is a newer release of a work in the
    /// Library, checked again against the scan as it is now.
    pub fn found_update(
        &self,
        session_id: &ScanSessionId,
        key: &str,
    ) -> Result<FoundUpdate, ScanFindingError> {
        let list = self.list(session_id)?;
        list.findings
            .iter()
            .find(|finding| finding.key == key)
            .and_then(|finding| found_update(&list, finding))
            .ok_or(ScanFindingError::NotAnUpdate)
    }

    /// The newest archive the scan found that is a newer release of this
    /// work in the Library, if it found one.
    pub fn update_for(
        &self,
        session_id: &ScanSessionId,
        installation_id: &InstallationId,
    ) -> Result<Option<FoundUpdate>, ScanFindingError> {
        let list = self.list(session_id)?;
        Ok(list
            .findings
            .iter()
            .filter_map(|finding| found_update(&list, finding))
            .filter(|update| &update.installed == installation_id)
            .max_by(|left, right| left.release.day.cmp(&right.release.day)))
    }

    /// Reads the found archive as a work of its own, as adding it would:
    /// what it holds and how it unpacks.
    pub fn read_update(&self, update: &FoundUpdate) -> Result<Installation, ScanFindingError> {
        let read = self
            .installations
            .create_or_refresh(CreateInstallationFromScanRequest {
                session_id: update.session_id.clone(),
                selected_result_id: update.result_id.clone(),
            })
            .map_err(|error| ScanFindingError::Failed(error.to_string()))?;
        if read.detection.package_inspection.is_none() {
            return Err(ScanFindingError::NotAnUpdate);
        }
        Ok(read)
    }

    pub fn set_ignored(
        &self,
        root_id: &ScanRootId,
        key: &str,
        ignored: bool,
        now: &str,
    ) -> Result<(), ScanFindingError> {
        let valid = key == ROOT_FINDING_KEY
            || ["package:entry:", "directory:", "entry:"]
                .iter()
                .any(|prefix| key.len() > prefix.len() && key.starts_with(prefix));
        if !valid {
            return Err(ScanFindingError::InvalidKey(key.to_owned()));
        }
        self.ignored
            .set_scan_finding_ignored(root_id, key, ignored, now)?;
        Ok(())
    }

    /// Adds findings from the Scanner, as [`Self::add`] does, under the
    /// add-on rule of ADR 0106: an add-on whose base is not installed is
    /// refused, unless the same request adds that base. Such bases are added
    /// first, whatever the order asked. A base added as a folder or file is
    /// installed at once, so its add-ons follow; a base added as an archive
    /// only waits to be installed, so only an add-on that is an archive
    /// follows it, queued after it, and the install queue checks the base
    /// again before it unpacks the add-on. An archive add-on whose base is
    /// being installed already, downloaded or from this PC, is queued too
    /// and waits for it (ADR 0107). The outcomes come in the order the works
    /// were added. A catalog that cannot say which works are add-ons leaves
    /// adding as it was, as Install does.
    pub fn add_from_scanner(
        &self,
        request: AddScanFindingsRequest,
        reviewed_at: &str,
    ) -> Result<Vec<AddedScanFinding>, ScanFindingError> {
        if self.addons.is_none() {
            return self.add(request, reviewed_at);
        }
        let (list, snapshot) = self.read_list(&request.session_id)?;
        let scan = ReadScan::new(snapshot);
        let by_key = list
            .findings
            .iter()
            .map(|finding| (finding.key.as_str(), finding))
            .collect::<HashMap<_, _>>();
        let items = request.findings;
        let works = items
            .iter()
            .map(|item| {
                by_key
                    .get(item.key.as_str())
                    .and_then(|finding| work_to_add(finding, item))
            })
            .collect::<Vec<_>>();
        let codes = works
            .iter()
            .flatten()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let bases = self.addon_bases(&codes);
        let mut installed = bases
            .values()
            .filter(|base| base.installed)
            .map(|base| base.code.to_lowercase())
            .collect::<HashSet<_>>();
        // Bases being installed from an archive, by this request or before.
        let mut queued = bases
            .values()
            .filter(|base| base.installing)
            .map(|base| base.code.to_lowercase())
            .collect::<HashSet<_>>();
        let base_of = |index: usize| {
            works[index]
                .as_ref()
                .and_then(|code| bases.get(&code.to_lowercase()))
                .map(|base| base.code.to_lowercase())
        };
        let is_archive = |index: usize| {
            by_key
                .get(items[index].key.as_str())
                .is_some_and(|finding| finding.kind == ScanFindingKind::Archive)
        };
        let mut added = items.iter().map(|_| None).collect::<Vec<_>>();
        let mut order = Vec::with_capacity(items.len());
        let mut waiting = (0..items.len()).collect::<Vec<_>>();
        while !waiting.is_empty() {
            let mut later = Vec::new();
            for &index in &waiting {
                if let Some(base) = base_of(index)
                    && !installed.contains(&base)
                    && !(queued.contains(&base) && is_archive(index))
                {
                    let coming = (0..items.len()).any(|other| {
                        other != index
                            && added[other].is_none()
                            && works[other]
                                .as_ref()
                                .is_some_and(|code| code.eq_ignore_ascii_case(&base))
                    });
                    if coming {
                        later.push(index);
                    } else {
                        added[index] = Some(needs_base(&items[index]));
                        order.push(index);
                    }
                    continue;
                }
                let outcome = self.add_one(
                    &scan,
                    by_key.get(items[index].key.as_str()).copied(),
                    items[index].clone(),
                    reviewed_at,
                );
                if let Some(code) = &works[index] {
                    match outcome {
                        AddedScanFinding::Added { .. } => {
                            installed.insert(code.to_lowercase());
                        }
                        AddedScanFinding::NeedsInstall { .. } => {
                            queued.insert(code.to_lowercase());
                        }
                        AddedScanFinding::AlreadyInLibrary { .. }
                        | AddedScanFinding::Refused { .. } => {}
                    }
                }
                added[index] = Some(outcome);
                order.push(index);
            }
            // Add-ons that wait only on each other have no base to come.
            if later.len() == waiting.len() {
                for index in later {
                    added[index] = Some(needs_base(&items[index]));
                    order.push(index);
                }
                break;
            }
            waiting = later;
        }
        Ok(order
            .into_iter()
            .filter_map(|index| added[index].take())
            .collect())
    }

    /// Whether the Library's "+ Add" may bring `finding` in as `item` asks,
    /// checked before any of its files move, are copied or are unpacked
    /// (ADR 0045): the catalog work is chosen, and an add-on's base is
    /// installed (ADR 0106). A catalog or Library that cannot say which
    /// works are add-ons leaves adding as it was.
    pub fn check_before_adding(
        &self,
        finding: &ScanFinding,
        item: &AddScanFinding,
    ) -> Result<(), ScanFindingRefusal> {
        chosen_identity(finding, item)?;
        match work_to_add(finding, item) {
            Some(work) => self.check_base_of(&work),
            None => Ok(()),
        }
    }

    /// Whether the install queue may unpack the archive of `installation_id`
    /// now, asked when its turn comes and before anything is unpacked: an
    /// add-on is installed only once its base is, and waits while its base
    /// is being installed in either queue (ADR 0106, ADR 0107). `identity`
    /// is the one the add chose, which the install will confirm; without one
    /// the entry's own work counts, and a work added as unknown is held to
    /// none.
    pub fn install_turn(
        &self,
        installation_id: &InstallationId,
        identity: Option<&ManualCatalogIdentity>,
    ) -> InstallTurn {
        let work = match identity {
            Some(ManualCatalogIdentity::CatalogWork { work_code }) => Some(work_code.clone()),
            Some(ManualCatalogIdentity::Unidentified) => None,
            None => self
                .library
                .read(installation_id)
                .ok()
                .flatten()
                .and_then(|installation| {
                    installation
                        .effective_catalog_work_code()
                        .map(str::to_owned)
                }),
        };
        match (work, &self.addons) {
            (Some(work), Some(addons)) => addons.install_turn(&work),
            _ => InstallTurn::Go,
        }
    }

    /// What of `work_code` can be installed from this PC (ADR 0107): the
    /// Library's entry whose archive waits to be unpacked, and the copy the
    /// scan `session_id` found that suits best. A work the Library has
    /// installed has nothing to install. Only files `exists` still finds,
    /// by folder and path below it, count; a scan that has not completed
    /// found nothing.
    pub fn on_this_pc(
        &self,
        work_code: &str,
        session_id: Option<&ScanSessionId>,
        exists: &dyn Fn(&str, &str) -> bool,
    ) -> Result<WorkOnThisPc, ScanFindingError> {
        let code = work_code.trim();
        if code.is_empty() {
            return Ok(WorkOnThisPc::default());
        }
        let entries = self.library.find_by_work_code(code)?;
        if entries
            .iter()
            .any(|entry| entry.detection.package_inspection.is_none())
        {
            return Ok(WorkOnThisPc::default());
        }
        let ids = entries
            .iter()
            .map(|entry| entry.id.clone())
            .collect::<Vec<_>>();
        let unpacked = match &self.versions {
            Some(versions) if !ids.is_empty() => versions.prepared.read_prepared_packages(&ids)?,
            _ => Vec::new(),
        };
        if !unpacked.is_empty() {
            return Ok(WorkOnThisPc::default());
        }
        let pending = entries
            .iter()
            .filter_map(|entry| {
                let inspection = entry.detection.package_inspection.as_ref()?;
                (inspection.safety == PackageSafety::Safe).then(|| PendingInstall {
                    installation_id: entry.id.clone(),
                    present: archive_paths(inspection)
                        .iter()
                        .all(|path| exists(&entry.root_path, path)),
                })
            })
            .reduce(|first, other| if first.present { first } else { other });

        let found = match session_id {
            Some(session_id) => self.copy_in_scan(code, session_id, &entries, exists)?,
            None => None,
        };
        let Some((copy, newest)) = found else {
            return Ok(WorkOnThisPc {
                pending,
                ..WorkOnThisPc::default()
            });
        };
        let archive_newer = match (&copy.release, newest) {
            (Some(found), Some(newest)) if found.day < newest.day => Some(newest),
            _ => None,
        };
        Ok(WorkOnThisPc {
            pending,
            copy: Some(copy),
            archive_newer,
        })
    }

    /// The copy of `code` the scan found that suits best, with the newest
    /// release the Archive can give. `of_work` holds the Library's entries of
    /// the work.
    fn copy_in_scan(
        &self,
        code: &str,
        session_id: &ScanSessionId,
        of_work: &[Installation],
        exists: &dyn Fn(&str, &str) -> bool,
    ) -> Result<Option<(FoundCopy, Option<GameVersion>)>, ScanFindingError> {
        let Some(WorkScanSnapshot { snapshot, partial }) =
            self.source.load_work(session_id, code)?
        else {
            return Ok(None);
        };
        if snapshot.session.status != ScanStatus::Completed {
            return Ok(None);
        }
        let root = &snapshot.root;
        let ignored = self.ignored.read_ignored_scan_findings(&root.id)?;
        let mut known = of_work.to_vec();
        known.extend(self.library.read(&installation_id_for_scan_root(root))?);
        let mut copies = Vec::new();
        for finding in scan_findings(&snapshot, partial, &ignored, &known) {
            let ready = finding.state == ScanFindingState::Ready
                && !finding.ignored
                && finding.in_library.is_none()
                && finding
                    .work_code
                    .as_deref()
                    .is_some_and(|found| found.eq_ignore_ascii_case(code))
                && !finding.files.is_empty()
                && finding
                    .files
                    .iter()
                    .all(|file| exists(&root.display_path, file));
            // `known` lacks an entry of these files that the player gave
            // another identity.
            if ready
                && self
                    .library
                    .read(&finding.installation_id)?
                    .is_none_or(|entry| entry.overrides.reviewed_at.is_none())
            {
                copies.push(finding);
            }
        }
        if copies.is_empty() {
            return Ok(None);
        }
        let roms = self
            .versions
            .as_ref()
            .and_then(|versions| versions.catalog.read(code).ok()?)
            .map_or_else(Vec::new, |detail| detail.roms);
        let newest = newest_archive_release(&roms);
        for finding in &mut copies {
            if finding.archive != ArchiveFacts::default() {
                finding.release = release_of(&roms, &finding.archive);
            }
        }
        Ok(copies
            .into_iter()
            .min_by_key(|finding| copy_rank(finding.release.as_ref(), newest.as_ref()))
            .map(|finding| {
                let copy = FoundCopy {
                    session_id: snapshot.session.id.clone(),
                    key: finding.key,
                    kind: finding.kind,
                    name: if finding.relative_path.is_empty() {
                        root_name(&root.display_path)
                    } else {
                        finding.relative_path
                    },
                    file_count: finding.file_count,
                    size_bytes: finding.size_bytes,
                    volume_count: finding.volume_count,
                    release: finding.release,
                };
                (copy, newest)
            }))
    }

    fn check_base_of(&self, work: &str) -> Result<(), ScanFindingRefusal> {
        match self
            .addon_bases(&[work.to_owned()])
            .remove(&work.to_lowercase())
        {
            Some(base) if !base.installed => Err(ScanFindingRefusal::NeedsBase),
            _ => Ok(()),
        }
    }

    /// The base each add-on among `work_codes` needs, by the add-on's code in
    /// lower case; none without the catalog's relations or when the catalog
    /// cannot say.
    pub fn addon_bases(&self, work_codes: &[String]) -> HashMap<String, AddonBase> {
        match &self.addons {
            Some(addons) if !work_codes.is_empty() => {
                addons.bases_of(work_codes).unwrap_or_default()
            }
            _ => HashMap::new(),
        }
    }

    /// Adds findings in one step: a folder or file joins the Library at once
    /// with its recommended start action; an archive is created and waits to
    /// be installed.
    pub fn add(
        &self,
        request: AddScanFindingsRequest,
        reviewed_at: &str,
    ) -> Result<Vec<AddedScanFinding>, ScanFindingError> {
        let (list, snapshot) = self.read_list(&request.session_id)?;
        let scan = ReadScan::new(snapshot);
        let by_key = list
            .findings
            .iter()
            .map(|finding| (finding.key.as_str(), finding))
            .collect::<HashMap<_, _>>();
        Ok(request
            .findings
            .into_iter()
            .map(|item| {
                let finding = by_key.get(item.key.as_str()).copied();
                self.add_one(&scan, finding, item, reviewed_at)
            })
            .collect())
    }

    fn add_one(
        &self,
        scan: &ReadScan,
        finding: Option<&ScanFinding>,
        item: AddScanFinding,
        reviewed_at: &str,
    ) -> AddedScanFinding {
        let refused = |reason, detail: String| AddedScanFinding::Refused {
            key: item.key.clone(),
            reason,
            detail,
        };
        let Some(finding) = finding else {
            return refused(
                ScanFindingRefusal::NotFound,
                "the scan no longer lists this finding".to_owned(),
            );
        };
        if let Some(in_library) = &finding.in_library
            && in_library.same_files
        {
            return AddedScanFinding::AlreadyInLibrary {
                key: item.key,
                installation_id: in_library.installation_id.clone(),
            };
        }
        let identity = match chosen_identity(finding, &item) {
            Ok(identity) => identity,
            Err(reason) => return refused(reason, String::new()),
        };
        let installation = match scan.add(&self.installations, &finding.result_id) {
            Ok(installation) => installation,
            Err(error) => return refused(ScanFindingRefusal::Failed, error.to_string()),
        };
        if installation.detection.package_inspection.is_some() {
            let work_code = match &identity {
                Some(ManualCatalogIdentity::CatalogWork { work_code }) => Some(work_code.clone()),
                Some(ManualCatalogIdentity::Unidentified) => None,
                None => finding.work_code.clone(),
            };
            let name = if finding.relative_path.is_empty() {
                root_name(&installation.root_path)
            } else {
                finding.relative_path.clone()
            };
            return AddedScanFinding::NeedsInstall {
                key: item.key,
                root_id: scan.root_id.clone(),
                installation_id: installation.id,
                identity,
                name,
                work_code,
            };
        }
        match self.confirm(&installation, identity, reviewed_at) {
            Ok(saved) => AddedScanFinding::Added {
                key: item.key,
                installation_id: saved.id,
            },
            Err(error) => refused(ScanFindingRefusal::Failed, error.to_string()),
        }
    }

    /// Saves the review a one-step add implies: the chosen identity and, for
    /// files that need no installing, the recommended start action. What the
    /// user already set is kept.
    pub fn confirm(
        &self,
        installation: &Installation,
        identity: Option<ManualCatalogIdentity>,
        reviewed_at: &str,
    ) -> Result<Installation, InstallationReviewError> {
        let overrides = &installation.overrides;
        let preferred_action = overrides.preferred_action.clone().or_else(|| {
            installation
                .detection
                .package_inspection
                .is_none()
                .then(|| installation.detection.recommended_launch())
                .flatten()
        });
        let catalog_identity = identity.or_else(|| overrides.catalog_identity.clone());
        self.ready_addon(installation, catalog_identity.as_ref(), reviewed_at)?;
        self.review.save(
            InstallationReviewRequest {
                installation_id: installation.id.clone(),
                catalog_identity,
                custom_title: overrides.custom_title.clone(),
                preferred_action,
                content_items: overrides.content_items.clone(),
            },
            reviewed_at.to_owned(),
        )
    }

    /// An add-on starts nothing by itself (ADR 0106): one whose files hold
    /// no program joins the Library ready, as a downloaded one does, and
    /// does not wait for a review.
    fn ready_addon(
        &self,
        installation: &Installation,
        identity: Option<&ManualCatalogIdentity>,
        updated_at: &str,
    ) -> Result<(), InstallationLibraryError> {
        let Some(addons) = &self.addons else {
            return Ok(());
        };
        let work_code = match identity {
            Some(ManualCatalogIdentity::CatalogWork { work_code }) => work_code.as_str(),
            Some(ManualCatalogIdentity::Unidentified) => return Ok(()),
            None => match &installation.detection.catalog_identity {
                Some(detected) => detected.work_code.as_str(),
                None => return Ok(()),
            },
        };
        let addon = addons
            .bases_of(&[work_code.to_owned()])
            .is_ok_and(|bases| bases.contains_key(&work_code.trim().to_lowercase()));
        if !addon {
            return Ok(());
        }
        let Some(current) = self.library.read(&installation.id)? else {
            return Ok(());
        };
        if current.detection.suggested_status == InstallationStatus::Ready {
            return Ok(());
        }
        let mut detection = current.detection;
        detection.suggested_status = InstallationStatus::Ready;
        self.library
            .replace_detection(&installation.id, detection, updated_at.to_owned())?;
        Ok(())
    }
}

/// The catalog work adding `item` would give the Library an entry of: none
/// when the Library holds these files already, when the finding cannot be
/// added as asked, or when it is added as an unknown work.
pub fn work_to_add(finding: &ScanFinding, item: &AddScanFinding) -> Option<String> {
    if finding
        .in_library
        .as_ref()
        .is_some_and(|in_library| in_library.same_files)
    {
        return None;
    }
    match chosen_identity(finding, item).ok()? {
        Some(ManualCatalogIdentity::CatalogWork { work_code }) => Some(work_code),
        Some(ManualCatalogIdentity::Unidentified) => None,
        None => finding.work_code.clone(),
    }
}

fn needs_base(item: &AddScanFinding) -> AddedScanFinding {
    AddedScanFinding::Refused {
        key: item.key.clone(),
        reason: ScanFindingRefusal::NeedsBase,
        detail: String::new(),
    }
}

fn found_update(list: &ScanFindingList, finding: &ScanFinding) -> Option<FoundUpdate> {
    let in_library = finding
        .in_library
        .as_ref()
        .filter(|in_library| in_library.update)?;
    Some(FoundUpdate {
        installed: in_library.installation_id.clone(),
        key: finding.key.clone(),
        name: if finding.relative_path.is_empty() {
            root_name(&list.root_path)
        } else {
            finding.relative_path.clone()
        },
        work_code: finding.work_code.clone(),
        root_id: list.root_id.clone(),
        folder: list.root_path.clone(),
        release: finding.release.clone()?,
        files: finding.files.clone(),
        session_id: list.session_id.clone(),
        result_id: finding.result_id.clone(),
    })
}

/// The newest release the Archive can give of a work: the catalog's newest
/// complete one.
fn newest_archive_release(roms: &[CatalogRom]) -> Option<GameVersion> {
    let release = newest_release(roms).ok()?;
    let version = release.version.trim();
    let found = GameVersion {
        day: release.update_date.trim().get(..10)?.to_owned(),
        version: (!version.is_empty()).then(|| version.to_owned()),
    };
    found.is_sound().then_some(found)
}

/// The release whose archive this is. Hashes decide when the scan took
/// them; a name with its size stands in when it did not. Archives of two
/// releases in one finding tell nothing.
fn release_of(roms: &[CatalogRom], archive: &ArchiveFacts) -> Option<GameVersion> {
    let mut found = None::<GameVersion>;
    for rom in roms {
        let this_archive = if archive.hashes.is_empty() {
            archive
                .files
                .iter()
                .any(|(name, size)| rom.name.eq_ignore_ascii_case(name) && rom.size == *size)
        } else {
            !rom.sha256.is_empty()
                && archive
                    .hashes
                    .iter()
                    .any(|hash| rom.sha256.eq_ignore_ascii_case(hash))
        };
        if !this_archive {
            continue;
        }
        let number = rom.version.trim();
        let release = GameVersion {
            day: rom.update_date.trim().get(..10)?.to_owned(),
            version: (!number.is_empty()).then(|| number.to_owned()),
        };
        if !release.is_sound() || found.as_ref().is_some_and(|other| other.day != release.day) {
            return None;
        }
        found = Some(release);
    }
    found
}

/// How well a found copy suits installing from this PC, the best first:
/// the Archive's newest release or a later one, then a copy of a version
/// the launcher cannot tell, then older releases, the newest first.
fn copy_rank(
    release: Option<&GameVersion>,
    newest: Option<&GameVersion>,
) -> (u8, std::cmp::Reverse<String>) {
    match (release, newest) {
        (Some(found), Some(newest)) if found.day < newest.day => {
            (2, std::cmp::Reverse(found.day.clone()))
        }
        (Some(found), _) => (0, std::cmp::Reverse(found.day.clone())),
        (None, _) => (1, std::cmp::Reverse(String::new())),
    }
}

/// The paths below the entry's folder of every file of its archive.
fn archive_paths(inspection: &PackageInspection) -> Vec<String> {
    match &inspection.source_set {
        Some(set) if !set.volumes.is_empty() => set
            .volumes
            .iter()
            .map(|volume| volume.relative_path.as_str().to_owned())
            .collect(),
        _ => vec![inspection.source.relative_path.as_str().to_owned()],
    }
}

fn root_name(root_path: &str) -> String {
    root_path
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(root_path)
        .to_owned()
}

fn chosen_identity(
    finding: &ScanFinding,
    item: &AddScanFinding,
) -> Result<Option<ManualCatalogIdentity>, ScanFindingRefusal> {
    match finding.state {
        ScanFindingState::Mixed => return Err(ScanFindingRefusal::Mixed),
        ScanFindingState::Incomplete => return Err(ScanFindingRefusal::Incomplete),
        _ => {}
    }
    if item.unknown {
        return Ok(Some(ManualCatalogIdentity::Unidentified));
    }
    if let Some(code) = item.work_code.as_deref().map(str::trim)
        && !code.is_empty()
    {
        let detected = finding.identity_detected
            && finding
                .work_code
                .as_deref()
                .is_some_and(|work_code| work_code.eq_ignore_ascii_case(code));
        return Ok((!detected).then(|| ManualCatalogIdentity::CatalogWork {
            work_code: code.to_ascii_uppercase(),
        }));
    }
    match (finding.state, &finding.work_code) {
        (ScanFindingState::Ready, Some(code)) => {
            Ok(
                (!finding.identity_detected).then(|| ManualCatalogIdentity::CatalogWork {
                    work_code: code.clone(),
                }),
            )
        }
        _ => Err(ScanFindingRefusal::ChooseWork),
    }
}

/// The scan findings are added from, read once for all of them.
struct ReadScan {
    session_id: ScanSessionId,
    root_id: ScanRootId,
    contents: ScanContents,
    results: HashMap<ScanResultId, ScanResult>,
}

impl ReadScan {
    fn new(snapshot: InstallationScanSnapshot) -> Self {
        let scopes = result_scopes(&snapshot.results);
        Self {
            session_id: snapshot.session.id.clone(),
            root_id: snapshot.root.id.clone(),
            contents: ScanContents::new(snapshot.root, snapshot.session, snapshot.entries, scopes),
            results: snapshot
                .results
                .into_iter()
                .map(|result| (result.id.clone(), result))
                .collect(),
        }
    }

    fn add(
        &self,
        installations: &InstallationFromScanService,
        result_id: &ScanResultId,
    ) -> Result<Installation, InstallationFromScanError> {
        let result = self
            .results
            .get(result_id)
            .ok_or(InstallationFromScanError::SourceNotFound)?;
        installations.create_or_refresh_from(
            &self.contents,
            result,
            &CreateInstallationFromScanRequest {
                session_id: self.session_id.clone(),
                selected_result_id: result_id.clone(),
            },
        )
    }
}

struct Group<'a> {
    key: String,
    relative_path: String,
    kind: ScanFindingKind,
    incomplete: Option<IncompleteArchiveSet>,
    volume_count: usize,
    primary: Option<ScanEntryId>,
    files: Vec<&'a ScanEntry>,
}

fn scan_findings(
    snapshot: &InstallationScanSnapshot,
    partial: bool,
    ignored: &BTreeSet<String>,
    installations: &[Installation],
) -> Vec<ScanFinding> {
    let result_by_entry = snapshot
        .results
        .iter()
        .filter_map(|result| {
            result
                .candidate_entry_id
                .as_ref()
                .map(|entry_id| (entry_id, result))
        })
        .collect::<HashMap<_, _>>();
    let one_work =
        !partial && session_is_one_work(&snapshot.entries, &result_scopes(&snapshot.results));
    let mut groups = group_files(&snapshot.entries);
    if one_work && !groups.is_empty() {
        let group = if groups.len() == 1 {
            groups.remove(0)
        } else {
            Group {
                key: String::new(),
                relative_path: String::new(),
                kind: ScanFindingKind::Folder,
                incomplete: None,
                volume_count: 0,
                primary: None,
                files: groups.into_iter().flat_map(|group| group.files).collect(),
            }
        };
        groups = vec![Group {
            key: ROOT_FINDING_KEY.to_owned(),
            ..group
        }];
    }

    let by_id = installations
        .iter()
        .map(|installation| (&installation.id, installation))
        .collect::<HashMap<_, _>>();
    let mut reviewed_by_code = HashMap::new();
    for installation in installations {
        if installation.overrides.reviewed_at.is_some()
            && let Some(code) = installation.effective_catalog_work_code()
        {
            reviewed_by_code
                .entry(code.to_ascii_uppercase())
                .or_insert_with(|| installation.id.clone());
        }
    }
    let legacy_id = installation_id_for_scan_root(&snapshot.root);

    let mut findings = groups
        .into_iter()
        .filter(|group| !is_incidental(group))
        .filter_map(|group| {
            let results = group
                .files
                .iter()
                .filter_map(|entry| result_by_entry.get(&entry.id).copied())
                .collect::<Vec<_>>();
            let representative = representative(&group, &results, &result_by_entry)?;
            let archive = if group.kind == ScanFindingKind::Archive {
                ArchiveFacts {
                    hashes: results
                        .iter()
                        .flat_map(|result| &result.evidence)
                        .filter(|evidence| evidence.kind == ScanEvidenceKind::ArchiveSha256)
                        .map(|evidence| evidence.normalized_value.clone())
                        .collect(),
                    files: group
                        .files
                        .iter()
                        .filter_map(|entry| {
                            let name = entry.relative_path.rsplit('/').next()?;
                            Some((name.to_owned(), entry.size.clone()?))
                        })
                        .collect(),
                }
            } else {
                ArchiveFacts::default()
            };
            let mut matched = BTreeMap::<String, ScanMatchConfidence>::new();
            let mut candidates = BTreeMap::<String, ScanMatchConfidence>::new();
            for result in &results {
                if result.outcome == ScanMatchOutcome::Matched
                    && let (Some(code), Some(confidence)) =
                        (&result.selected_work_code, result.confidence)
                {
                    raise(&mut matched, code, confidence);
                }
                for candidate in &result.candidates {
                    raise(&mut candidates, &candidate.work_code, candidate.confidence);
                }
            }
            let work_code = (matched.len() == 1)
                .then(|| matched.keys().next().cloned())
                .flatten();
            let state = if group.incomplete.is_some() {
                ScanFindingState::Incomplete
            } else if matched.len() > 1 {
                ScanFindingState::Mixed
            } else if matched
                .values()
                .next()
                .is_some_and(|confidence| *confidence >= ScanMatchConfidence::Strong)
            {
                ScanFindingState::Ready
            } else if !candidates.is_empty() {
                ScanFindingState::Choose
            } else {
                ScanFindingState::Unknown
            };
            let mut candidates = candidates
                .into_iter()
                .map(|(work_code, confidence)| ScanFindingCandidate {
                    work_code,
                    confidence,
                })
                .collect::<Vec<_>>();
            candidates.sort_by(|left, right| {
                right
                    .confidence
                    .cmp(&left.confidence)
                    .then_with(|| left.work_code.cmp(&right.work_code))
            });
            candidates.truncate(CANDIDATE_LIMIT);
            let identity_detected = representative.outcome == ScanMatchOutcome::Matched
                && representative
                    .selected_work_code
                    .as_deref()
                    .zip(work_code.as_deref())
                    .is_some_and(|(selected, code)| selected.eq_ignore_ascii_case(code));

            let representative_path = representative
                .candidate_entry_id
                .as_ref()
                .and_then(|entry_id| group.files.iter().find(|entry| &entry.id == entry_id))
                .map(|entry| entry.path_key.as_str());
            let reuses_legacy = group.key == ROOT_FINDING_KEY
                || by_id.get(&legacy_id).is_some_and(|existing| {
                    legacy_installation_matches(existing, representative_path, work_code.as_deref())
                });
            let installation_id = if reuses_legacy {
                legacy_id.clone()
            } else {
                installation_id_for_scan_scope(&snapshot.root, &group.key)
            };
            let in_library = by_id
                .get(&installation_id)
                .filter(|installation| installation.overrides.reviewed_at.is_some())
                .map(|installation| ScanFindingInLibrary {
                    installation_id: installation.id.clone(),
                    same_files: true,
                    work_code: installation
                        .effective_catalog_work_code()
                        .map(str::to_owned),
                    installed: None,
                    update: false,
                })
                .or_else(|| {
                    let code = work_code.as_deref()?.to_ascii_uppercase();
                    let installation_id = reviewed_by_code.get(&code)?;
                    Some(ScanFindingInLibrary {
                        installation_id: installation_id.clone(),
                        same_files: false,
                        work_code: Some(code),
                        installed: None,
                        update: false,
                    })
                });

            Some(ScanFinding {
                ignored: ignored.contains(&group.key),
                key: group.key,
                relative_path: group.relative_path,
                kind: group.kind,
                state,
                work_code,
                candidates,
                file_count: group.files.len() as u64,
                size_bytes: group
                    .files
                    .iter()
                    .filter_map(|entry| entry.size.as_deref()?.parse::<u64>().ok())
                    .sum(),
                volume_count: group.volume_count,
                incomplete_set: group.incomplete,
                in_library,
                release: None,
                archive,
                result_id: representative.id.clone(),
                installation_id,
                identity_detected,
                files: group
                    .files
                    .iter()
                    .map(|entry| entry.relative_path.clone())
                    .collect(),
            })
        })
        .collect::<Vec<_>>();
    findings.sort_by(|left, right| {
        left.relative_path
            .to_lowercase()
            .cmp(&right.relative_path.to_lowercase())
            .then_with(|| left.key.cmp(&right.key))
    });
    findings
}

/// Groups files the way installation scopes divide a root of several works:
/// archive sets first, then top-level folders, then top-level files.
fn group_files(entries: &[ScanEntry]) -> Vec<Group<'_>> {
    let by_id = entries
        .iter()
        .map(|entry| (&entry.id, entry))
        .collect::<HashMap<_, _>>();
    let files = entries
        .iter()
        .filter(|entry| entry.kind == ScanEntryKind::File)
        .collect::<Vec<_>>();
    let mut groups = Vec::new();
    let mut index_by_key = HashMap::new();
    let mut assigned = BTreeSet::<&ScanEntryId>::new();

    // Named volumes go first, so a set claims a misnamed volume before that
    // file is read as an archive of its own.
    let mut volumes = files
        .iter()
        .copied()
        .filter(|entry| may_be_package_volume(entry))
        .collect::<Vec<_>>();
    volumes.sort_by_key(|entry| MultipartVolumeName::parse(&entry.relative_path).is_none());
    for entry in volumes {
        if assigned.contains(&entry.id) {
            continue;
        }
        let discovered = discover_package_source_set(&entry.id, entries);
        let name = MultipartVolumeName::parse(&entry.relative_path);
        let (set_files, incomplete) = match (discovered, name) {
            (Ok(Some(source_set)), name) => {
                let set_files = source_set
                    .volumes
                    .iter()
                    .filter_map(|volume| by_id.get(&volume.scan_entry_id).copied())
                    .collect::<Vec<_>>();
                match name {
                    Some(name) => {
                        let (misnamed, problem) =
                            volume_problems(&name, &set_files, &files, &assigned);
                        if misnamed.is_empty() && problem.missing_parts.is_empty() {
                            (set_files, None)
                        } else {
                            ([set_files, misnamed].concat(), Some(problem))
                        }
                    }
                    None => (set_files, None),
                }
            }
            (Ok(None), _) => continue,
            (Err(_), Some(name)) => {
                let mut set_files = files
                    .iter()
                    .copied()
                    .filter(|file| !assigned.contains(&file.id))
                    .filter_map(|file| {
                        let part = MultipartVolumeName::parse(&file.relative_path)
                            .filter(|other| other.same_set(&name))?
                            .part;
                        Some((part, file))
                    })
                    .collect::<Vec<_>>();
                set_files.sort_by_key(|(part, _)| *part);
                let set_files = set_files
                    .into_iter()
                    .map(|(_, file)| file)
                    .collect::<Vec<_>>();
                let (misnamed, problem) = volume_problems(&name, &set_files, &files, &assigned);
                ([set_files, misnamed].concat(), Some(problem))
            }
            (Err(_), None) => {
                let index = place(
                    &mut groups,
                    &mut index_by_key,
                    entry_scope_key(&entry.id),
                    |key| Group {
                        key,
                        relative_path: entry.relative_path.clone(),
                        kind: ScanFindingKind::Archive,
                        incomplete: Some(IncompleteArchiveSet::default()),
                        volume_count: 1,
                        primary: Some(entry.id.clone()),
                        files: Vec::new(),
                    },
                );
                assigned.insert(&entry.id);
                groups[index].files.push(entry);
                continue;
            }
        };
        let Some(primary) = set_files.first().copied() else {
            continue;
        };
        let index = place(
            &mut groups,
            &mut index_by_key,
            package_scope_key(&primary.id),
            |key| Group {
                key,
                relative_path: primary.relative_path.clone(),
                kind: ScanFindingKind::Archive,
                incomplete,
                volume_count: set_files.len(),
                primary: Some(primary.id.clone()),
                files: Vec::new(),
            },
        );
        for file in set_files {
            if assigned.insert(&file.id) {
                groups[index].files.push(file);
            }
        }
    }

    for entry in files {
        if assigned.contains(&entry.id) {
            continue;
        }
        let index = match entry.path_key.split_once('/') {
            Some((directory, _)) => place(
                &mut groups,
                &mut index_by_key,
                directory_scope_key(directory),
                |key| Group {
                    key,
                    relative_path: entry
                        .relative_path
                        .split_once('/')
                        .map_or(directory, |(name, _)| name)
                        .to_owned(),
                    kind: ScanFindingKind::Folder,
                    incomplete: None,
                    volume_count: 0,
                    primary: None,
                    files: Vec::new(),
                },
            ),
            None => place(
                &mut groups,
                &mut index_by_key,
                entry_scope_key(&entry.id),
                |key| Group {
                    key,
                    relative_path: entry.relative_path.clone(),
                    kind: ScanFindingKind::File,
                    incomplete: None,
                    volume_count: 0,
                    primary: None,
                    files: Vec::new(),
                },
            ),
        };
        groups[index].files.push(entry);
    }
    groups
}

/// The parts a multipart set lacks, and the files beside it that hold one of
/// those parts under a name 7-Zip cannot follow.
fn volume_problems<'a>(
    name: &MultipartVolumeName,
    set_files: &[&'a ScanEntry],
    files: &[&'a ScanEntry],
    assigned: &BTreeSet<&ScanEntryId>,
) -> (Vec<&'a ScanEntry>, IncompleteArchiveSet) {
    let present = set_files
        .iter()
        .filter_map(|file| MultipartVolumeName::parse(&file.relative_path))
        .map(|volume| volume.part)
        .collect::<BTreeSet<_>>();
    let mut misnamed = Vec::new();
    let mut renamed = BTreeSet::new();
    let mut renames = Vec::new();
    for file in files {
        if assigned.contains(&file.id) {
            continue;
        }
        let Some(part) = name.misnamed_part(&file.relative_path) else {
            continue;
        };
        if present.contains(&part) || !renamed.insert(part) {
            continue;
        }
        let from = file
            .relative_path
            .rsplit('/')
            .next()
            .unwrap_or(&file.relative_path);
        let extension = from
            .rsplit_once('.')
            .map_or("rar".to_owned(), |(_, extension)| {
                extension.to_ascii_lowercase()
            });
        renames.push(VolumeRename {
            from: from.to_owned(),
            to: name.volume_file_name(part, &extension),
        });
        misnamed.push(*file);
    }
    let last = present.iter().chain(&renamed).max().copied().unwrap_or(0);
    let missing_parts = (1..=last)
        .filter(|part| !present.contains(part) && !renamed.contains(part))
        .collect();
    (
        misnamed,
        IncompleteArchiveSet {
            missing_parts,
            renames,
        },
    )
}

fn place<'a>(
    groups: &mut Vec<Group<'a>>,
    index_by_key: &mut HashMap<String, usize>,
    key: String,
    make: impl FnOnce(String) -> Group<'a>,
) -> usize {
    if let Some(index) = index_by_key.get(&key) {
        return *index;
    }
    groups.push(make(key.clone()));
    index_by_key.insert(key, groups.len() - 1);
    groups.len() - 1
}

/// System and hidden files, such as `desktop.ini` or the launcher's own
/// `.dla-*` folders, are never works.
fn is_incidental(group: &Group<'_>) -> bool {
    if group.key != ROOT_FINDING_KEY && group.relative_path.starts_with('.') {
        return true;
    }
    group.files.iter().all(|entry| {
        let name = entry
            .path_key
            .rsplit('/')
            .next()
            .unwrap_or(&entry.path_key)
            .to_ascii_lowercase();
        name.starts_with('.') || matches!(name.as_str(), "desktop.ini" | "thumbs.db")
    })
}

/// The result an installation is created from: an archive set's first
/// volume, otherwise the most confident match, otherwise the first file.
fn representative<'a>(
    group: &Group<'_>,
    results: &[&'a ScanResult],
    result_by_entry: &HashMap<&ScanEntryId, &'a ScanResult>,
) -> Option<&'a ScanResult> {
    if let Some(primary) = &group.primary
        && let Some(result) = result_by_entry.get(primary)
    {
        return Some(result);
    }
    results
        .iter()
        .copied()
        .filter(|result| result.outcome == ScanMatchOutcome::Matched)
        .max_by(|left, right| left.confidence.cmp(&right.confidence))
        .or_else(|| results.first().copied())
}

fn raise(
    best: &mut BTreeMap<String, ScanMatchConfidence>,
    code: &str,
    confidence: ScanMatchConfidence,
) {
    let code = code.trim().to_ascii_uppercase();
    if code.is_empty() {
        return;
    }
    let current = best.entry(code).or_insert(confidence);
    if confidence > *current {
        *current = confidence;
    }
}

#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;

    pub(crate) fn finding(
        key: &str,
        relative_path: &str,
        kind: ScanFindingKind,
        work_code: Option<&str>,
    ) -> ScanFinding {
        ScanFinding {
            key: key.to_owned(),
            relative_path: relative_path.to_owned(),
            kind,
            state: if work_code.is_some() {
                ScanFindingState::Ready
            } else {
                ScanFindingState::Unknown
            },
            work_code: work_code.map(str::to_owned),
            candidates: Vec::new(),
            file_count: 1,
            size_bytes: 1,
            volume_count: 0,
            incomplete_set: None,
            in_library: None,
            release: None,
            ignored: false,
            archive: ArchiveFacts::default(),
            result_id: ScanResultId("result-1".to_owned()),
            installation_id: InstallationId("installation-1".to_owned()),
            identity_detected: work_code.is_some(),
            files: vec![relative_path.to_owned()],
        }
    }

    pub(crate) fn set_files(finding: &mut ScanFinding, files: &[&str]) {
        finding.files = files.iter().map(|file| (*file).to_owned()).collect();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use dla_domain::{
        CatalogRomContents, CatalogWork, CatalogWorkDetail,
        installation::{
            InstallationDetection, InstallationOverrides, InstallationPlatform, InstallationStatus,
            LaunchActionKind, LaunchTarget, RelativePath,
        },
        package::{
            ArchiveFormat, ArchiveRetentionPolicy, PackageManifest, PackageManifestEntry,
            PackageSafety, PackageSourceSet, PackageSourceSetKind, PreparedPackageInstallation,
        },
        scanner::{
            ScanCounters, ScanEntryPresence, ScanMatchCandidate, ScanOptions, ScanRoot, ScanSession,
        },
    };

    use crate::{
        catalog::{CatalogContext, CatalogContextQuery, CatalogError, CatalogPage, CatalogQuery},
        identity::{
            ArchiveHash, CatalogArchiveIdentity, CatalogIdentityError, CatalogIdentityReader,
        },
        installation_from_scan::{InstallationScanResultScope, InstallationScanSelection},
        package_inspection::{PackageManifestError, PackageManifestReader},
    };

    use super::*;

    const SESSION: &str = "session-1";

    struct MemorySource {
        snapshot: InstallationScanSnapshot,
    }

    impl InstallationScanSource for MemorySource {
        fn load(
            &self,
            _session_id: &ScanSessionId,
            selected_result_id: &ScanResultId,
        ) -> Result<Option<InstallationScanSelection>, InstallationScanSourceError> {
            let snapshot = &self.snapshot;
            Ok(snapshot
                .results
                .iter()
                .find(|result| &result.id == selected_result_id)
                .map(|selected| InstallationScanSelection {
                    root: snapshot.root.clone(),
                    session: snapshot.session.clone(),
                    selected_result: selected.clone(),
                    entries: snapshot.entries.clone(),
                    result_scopes: snapshot
                        .results
                        .iter()
                        .map(|result| InstallationScanResultScope {
                            candidate_entry_id: result
                                .candidate_entry_id
                                .clone()
                                .expect("fixture entry"),
                            matched_work_code: result.selected_work_code.clone(),
                        })
                        .collect(),
                }))
        }

        fn load_session(
            &self,
            _session_id: &ScanSessionId,
        ) -> Result<Option<InstallationScanSnapshot>, InstallationScanSourceError> {
            Ok(Some(self.snapshot.clone()))
        }
    }

    #[derive(Default)]
    struct MemoryIgnored {
        keys: Mutex<BTreeSet<String>>,
    }

    impl IgnoredScanFindingStore for MemoryIgnored {
        fn read_ignored_scan_findings(
            &self,
            _root_id: &ScanRootId,
        ) -> Result<BTreeSet<String>, InstallationScanSourceError> {
            Ok(self.keys.lock().expect("keys").clone())
        }

        fn set_scan_finding_ignored(
            &self,
            _root_id: &ScanRootId,
            key: &str,
            ignored: bool,
            _now: &str,
        ) -> Result<(), InstallationScanSourceError> {
            let mut keys = self.keys.lock().expect("keys");
            if ignored {
                keys.insert(key.to_owned());
            } else {
                keys.remove(key);
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct MemoryStore {
        installations: Mutex<Vec<Installation>>,
    }

    impl InstallationStore for MemoryStore {
        fn create(&self, installation: &Installation) -> Result<(), InstallationLibraryError> {
            self.installations
                .lock()
                .expect("installations")
                .push(installation.clone());
            Ok(())
        }

        fn create_or_refresh(
            &self,
            installation: &Installation,
        ) -> Result<Installation, InstallationLibraryError> {
            let mut installations = self.installations.lock().expect("installations");
            if let Some(existing) = installations
                .iter_mut()
                .find(|existing| existing.id == installation.id)
            {
                existing.replace_detection(
                    installation.detection.clone(),
                    installation.updated_at.clone(),
                )?;
                return Ok(existing.clone());
            }
            installations.push(installation.clone());
            Ok(installation.clone())
        }

        fn read(
            &self,
            installation_id: &InstallationId,
        ) -> Result<Option<Installation>, InstallationLibraryError> {
            Ok(self
                .installations
                .lock()
                .expect("installations")
                .iter()
                .find(|installation| &installation.id == installation_id)
                .cloned())
        }

        fn list(&self) -> Result<Vec<Installation>, InstallationLibraryError> {
            Ok(self.installations.lock().expect("installations").clone())
        }

        fn replace_detection(
            &self,
            installation_id: &InstallationId,
            detection: &InstallationDetection,
            _status: InstallationStatus,
            updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            let mut installations = self.installations.lock().expect("installations");
            let installation = installations
                .iter_mut()
                .find(|installation| &installation.id == installation_id)
                .ok_or_else(|| InstallationLibraryError::NotFound(installation_id.0.clone()))?;
            installation.replace_detection(detection.clone(), updated_at.to_owned())?;
            Ok(())
        }

        fn replace_overrides(
            &self,
            installation_id: &InstallationId,
            overrides: &InstallationOverrides,
            _status: InstallationStatus,
            updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            let mut installations = self.installations.lock().expect("installations");
            let installation = installations
                .iter_mut()
                .find(|installation| &installation.id == installation_id)
                .ok_or_else(|| InstallationLibraryError::NotFound(installation_id.0.clone()))?;
            installation.replace_overrides(overrides.clone(), updated_at.to_owned())?;
            Ok(())
        }
    }

    struct MemoryCatalog;

    impl CatalogIdentityReader for MemoryCatalog {
        fn read_works_by_codes(
            &self,
            work_codes: &[String],
        ) -> Result<Vec<CatalogWork>, CatalogIdentityError> {
            Ok(work_codes.iter().map(|code| work(code)).collect())
        }

        fn resolve_archive_hash(
            &self,
            _hash: &ArchiveHash,
        ) -> Result<Vec<CatalogWork>, CatalogIdentityError> {
            Ok(Vec::new())
        }

        fn find_archive_candidates_by_size(
            &self,
            _size: &str,
            _limit: usize,
        ) -> Result<Vec<CatalogArchiveIdentity>, CatalogIdentityError> {
            Ok(Vec::new())
        }
    }

    struct Fixture {
        service: ScanFindingService,
        store: Arc<MemoryStore>,
        ignored: Arc<MemoryIgnored>,
    }

    fn fixture(snapshot: InstallationScanSnapshot) -> Fixture {
        let source: Arc<dyn InstallationScanSource> = Arc::new(MemorySource { snapshot });
        let store = Arc::new(MemoryStore::default());
        let ignored = Arc::new(MemoryIgnored::default());
        let installations = Arc::new(InstallationFromScanService::new(
            Arc::clone(&source),
            store.clone(),
        ));
        let review = Arc::new(InstallationReviewService::new(
            Arc::new(MemoryCatalog),
            store.clone(),
        ));
        Fixture {
            service: ScanFindingService::new(
                source,
                ignored.clone(),
                store.clone(),
                installations,
                review,
            ),
            store,
            ignored,
        }
    }

    struct FileSpec {
        path: &'static str,
        outcome: Option<(&'static str, ScanMatchConfidence)>,
        candidates: &'static [&'static str],
    }

    fn file(path: &'static str) -> FileSpec {
        FileSpec {
            path,
            outcome: None,
            candidates: &[],
        }
    }

    fn matched(
        path: &'static str,
        code: &'static str,
        confidence: ScanMatchConfidence,
    ) -> FileSpec {
        FileSpec {
            path,
            outcome: Some((code, confidence)),
            candidates: &[],
        }
    }

    fn ambiguous(path: &'static str, candidates: &'static [&'static str]) -> FileSpec {
        FileSpec {
            path,
            outcome: None,
            candidates,
        }
    }

    fn snapshot(files: &[FileSpec]) -> InstallationScanSnapshot {
        let session_id = ScanSessionId(SESSION.to_owned());
        let root_id = ScanRootId("root-1".to_owned());
        let now = "2026-10-08T00:00:00Z".to_owned();
        let mut entries = Vec::new();
        let mut results = Vec::new();
        let mut directories = BTreeSet::new();
        for (index, spec) in files.iter().enumerate() {
            let entry_id = ScanEntryId(format!("entry-{index}"));
            if let Some((directory, _)) = spec.path.split_once('/') {
                directories.insert(directory);
            }
            entries.push(ScanEntry {
                id: entry_id.clone(),
                root_id: root_id.clone(),
                relative_path: spec.path.to_owned(),
                path_key: spec.path.to_lowercase(),
                kind: ScanEntryKind::File,
                extension: spec
                    .path
                    .rsplit_once('.')
                    .map_or("", |(_, extension)| extension)
                    .to_lowercase(),
                size: Some("100".to_owned()),
                modified_at: None,
                presence: ScanEntryPresence::Present,
                first_seen_session_id: Some(session_id.clone()),
                last_seen_session_id: Some(session_id.clone()),
                created_at: now.clone(),
                updated_at: now.clone(),
            });
            let mut candidates = spec
                .candidates
                .iter()
                .enumerate()
                .map(|(rank, code)| ScanMatchCandidate {
                    work_code: (*code).to_owned(),
                    confidence: ScanMatchConfidence::Strong,
                    reason_codes: vec!["product_code_directory".to_owned()],
                    rank: rank as u32 + 1,
                })
                .collect::<Vec<_>>();
            if let Some((code, confidence)) = spec.outcome {
                candidates.push(ScanMatchCandidate {
                    work_code: code.to_owned(),
                    confidence,
                    reason_codes: vec!["archive_sha256_match".to_owned()],
                    rank: 1,
                });
            }
            results.push(ScanResult {
                id: ScanResultId(format!("result-{index}")),
                session_id: session_id.clone(),
                candidate_entry_id: Some(entry_id),
                outcome: match (spec.outcome, spec.candidates.len()) {
                    (Some(_), _) => ScanMatchOutcome::Matched,
                    (None, 0) => ScanMatchOutcome::Unmatched,
                    (None, _) => ScanMatchOutcome::Ambiguous,
                },
                selected_work_code: spec.outcome.map(|(code, _)| code.to_owned()),
                confidence: spec.outcome.map(|(_, confidence)| confidence),
                candidates,
                evidence: Vec::new(),
                created_at: now.clone(),
                updated_at: now.clone(),
            });
        }
        for (index, directory) in directories.into_iter().enumerate() {
            entries.push(ScanEntry {
                id: ScanEntryId(format!("directory-{index}")),
                root_id: root_id.clone(),
                relative_path: directory.to_owned(),
                path_key: directory.to_lowercase(),
                kind: ScanEntryKind::Directory,
                extension: String::new(),
                size: None,
                modified_at: None,
                presence: ScanEntryPresence::Present,
                first_seen_session_id: Some(session_id.clone()),
                last_seen_session_id: Some(session_id.clone()),
                created_at: now.clone(),
                updated_at: now.clone(),
            });
        }
        InstallationScanSnapshot {
            root: ScanRoot {
                id: root_id.clone(),
                platform: "windows".to_owned(),
                path_key: "c:/fixtures/works".to_owned(),
                display_path: "C:\\fixtures\\works".to_owned(),
                created_at: now.clone(),
                updated_at: now.clone(),
            },
            session: ScanSession {
                id: session_id,
                root_id,
                status: ScanStatus::Completed,
                options: ScanOptions::default(),
                counters: ScanCounters::default(),
                started_at: now.clone(),
                finished_at: Some(now),
                fatal_error_code: None,
                fatal_error_message: None,
            },
            entries,
            results,
        }
    }

    fn collection() -> InstallationScanSnapshot {
        snapshot(&[
            matched("RJ01000001.zip", "RJ01000001", ScanMatchConfidence::Exact),
            file("KUMQUAT MOTHS/Game.exe"),
            file("KUMQUAT MOTHS/data/map.dat"),
            matched(
                "RJ01000002 voice/01.mp3",
                "RJ01000002",
                ScanMatchConfidence::Strong,
            ),
            matched(
                "RJ01000002 voice/02.mp3",
                "RJ01000002",
                ScanMatchConfidence::Strong,
            ),
            ambiguous("kanojo/kanojo.exe", &["RJ01000003", "RJ01000004"]),
            matched(
                "bundle/RJ01000005.txt",
                "RJ01000005",
                ScanMatchConfidence::Strong,
            ),
            matched(
                "bundle/RJ01000006.txt",
                "RJ01000006",
                ScanMatchConfidence::Strong,
            ),
            file("RJ01000007.part2.rar"),
            file("desktop.ini"),
            file(".dla-downloads/RJ01000008/RJ01000008.zip"),
        ])
    }

    fn finding<'a>(list: &'a ScanFindingList, path: &str) -> &'a ScanFinding {
        list.findings
            .iter()
            .find(|finding| finding.relative_path == path)
            .unwrap_or_else(|| panic!("no finding at {path}"))
    }

    fn session() -> ScanSessionId {
        ScanSessionId(SESSION.to_owned())
    }

    #[test]
    fn a_self_extracting_set_is_one_work() {
        let list = fixture(snapshot(&[
            matched("RJ01000001.zip", "RJ01000001", ScanMatchConfidence::Exact),
            matched(
                "RJ01000009.part3.rar",
                "RJ01000009",
                ScanMatchConfidence::Exact,
            ),
            matched(
                "RJ01000009.part1.exe",
                "RJ01000009",
                ScanMatchConfidence::Exact,
            ),
            matched(
                "RJ01000009.part2.rar",
                "RJ01000009",
                ScanMatchConfidence::Exact,
            ),
        ]))
        .service
        .list(&session())
        .expect("findings");

        assert_eq!(list.findings.len(), 2);
        let set = finding(&list, "RJ01000009.part1.exe");
        assert_eq!(set.state, ScanFindingState::Ready);
        assert_eq!(set.volume_count, 3);
        assert_eq!(set.incomplete_set, None);
    }

    #[test]
    fn a_misnamed_volume_joins_its_set_with_the_name_it_needs() {
        let list = fixture(snapshot(&[
            matched(
                "RJ01000009part2.rar",
                "RJ01000009",
                ScanMatchConfidence::Exact,
            ),
            matched("RJ01000001.zip", "RJ01000001", ScanMatchConfidence::Exact),
            matched(
                "RJ01000009.part1.exe",
                "RJ01000009",
                ScanMatchConfidence::Exact,
            ),
        ]))
        .service
        .list(&session())
        .expect("findings");

        assert_eq!(list.findings.len(), 2);
        let set = finding(&list, "RJ01000009.part1.exe");
        assert_eq!(set.state, ScanFindingState::Incomplete);
        assert_eq!(set.volume_count, 2);
        assert_eq!(
            set.incomplete_set,
            Some(IncompleteArchiveSet {
                missing_parts: Vec::new(),
                renames: vec![VolumeRename {
                    from: "RJ01000009part2.rar".to_owned(),
                    to: "RJ01000009.part2.rar".to_owned(),
                }],
            })
        );
    }

    #[test]
    fn a_set_with_a_gap_is_one_incomplete_work_naming_the_missing_part() {
        let list = fixture(snapshot(&[
            matched("RJ01000001.zip", "RJ01000001", ScanMatchConfidence::Exact),
            matched(
                "RJ01000009.part1.exe",
                "RJ01000009",
                ScanMatchConfidence::Exact,
            ),
            matched(
                "RJ01000009.part3.rar",
                "RJ01000009",
                ScanMatchConfidence::Exact,
            ),
        ]))
        .service
        .list(&session())
        .expect("findings");

        assert_eq!(list.findings.len(), 2);
        let set = finding(&list, "RJ01000009.part1.exe");
        assert_eq!(set.state, ScanFindingState::Incomplete);
        assert_eq!(set.volume_count, 2);
        assert_eq!(
            set.incomplete_set,
            Some(IncompleteArchiveSet {
                missing_parts: vec![2],
                renames: Vec::new(),
            })
        );
    }

    #[test]
    fn lists_one_finding_per_work_in_a_collection_root() {
        let list = fixture(collection())
            .service
            .list(&session())
            .expect("findings");

        let paths = list
            .findings
            .iter()
            .map(|finding| (finding.relative_path.as_str(), finding.kind, finding.state))
            .collect::<Vec<_>>();
        assert_eq!(
            paths,
            vec![
                ("bundle", ScanFindingKind::Folder, ScanFindingState::Mixed),
                ("kanojo", ScanFindingKind::Folder, ScanFindingState::Choose),
                (
                    "KUMQUAT MOTHS",
                    ScanFindingKind::Folder,
                    ScanFindingState::Unknown
                ),
                (
                    "RJ01000001.zip",
                    ScanFindingKind::Archive,
                    ScanFindingState::Ready
                ),
                (
                    "RJ01000002 voice",
                    ScanFindingKind::Folder,
                    ScanFindingState::Ready
                ),
                (
                    "RJ01000007.part2.rar",
                    ScanFindingKind::Archive,
                    ScanFindingState::Incomplete
                ),
            ]
        );
        let voice = finding(&list, "RJ01000002 voice");
        assert_eq!(voice.work_code.as_deref(), Some("RJ01000002"));
        assert_eq!(voice.file_count, 2);
        assert_eq!(voice.size_bytes, 200);
        let kanojo = finding(&list, "kanojo");
        assert_eq!(
            kanojo
                .candidates
                .iter()
                .map(|candidate| candidate.work_code.as_str())
                .collect::<Vec<_>>(),
            vec!["RJ01000003", "RJ01000004"]
        );
    }

    #[test]
    fn a_root_with_loose_program_files_is_one_work() {
        let list = fixture(snapshot(&[
            file("Game.exe"),
            file("data/map.dat"),
            file("save/slot1.sav"),
        ]))
        .service
        .list(&session())
        .expect("findings");

        assert_eq!(list.findings.len(), 1);
        let root = &list.findings[0];
        assert_eq!(root.key, ROOT_FINDING_KEY);
        assert_eq!(root.relative_path, "");
        assert_eq!(root.state, ScanFindingState::Unknown);
        assert_eq!(root.file_count, 3);
    }

    #[test]
    fn adding_a_folder_reviews_it_with_its_recommended_program() {
        let fixture = fixture(collection());
        let added = fixture
            .service
            .add(
                AddScanFindingsRequest {
                    session_id: session(),
                    findings: vec![AddScanFinding {
                        key: "directory:kumquat moths".to_owned(),
                        work_code: None,
                        unknown: true,
                    }],
                },
                "2026-10-08T01:00:00Z",
            )
            .expect("add");

        let [
            AddedScanFinding::Added {
                installation_id, ..
            },
        ] = added.as_slice()
        else {
            panic!("unexpected outcome: {added:?}");
        };
        let installation = fixture
            .store
            .read(installation_id)
            .expect("read")
            .expect("installation");
        assert_eq!(installation.status, InstallationStatus::Ready);
        assert_eq!(
            installation.overrides.catalog_identity,
            Some(ManualCatalogIdentity::Unidentified)
        );
        let preferred = installation
            .overrides
            .preferred_action
            .expect("recommended program");
        assert_eq!(preferred.action, LaunchActionKind::LaunchExecutable);
        assert!(matches!(
            preferred.target,
            LaunchTarget::RelativePath(path) if path.as_str() == "KUMQUAT MOTHS/Game.exe"
        ));

        let listed = fixture.service.list(&session()).expect("findings");
        assert_eq!(
            finding(&listed, "KUMQUAT MOTHS").in_library,
            Some(ScanFindingInLibrary {
                installation_id: installation.id.clone(),
                same_files: true,
                work_code: None,
                installed: None,
                update: false,
            })
        );
    }

    #[test]
    fn a_finding_to_choose_needs_a_work_and_keeps_the_chosen_one() {
        let fixture = fixture(collection());
        let request = |work_code: Option<&str>| AddScanFindingsRequest {
            session_id: session(),
            findings: vec![AddScanFinding {
                key: "directory:kanojo".to_owned(),
                work_code: work_code.map(str::to_owned),
                unknown: false,
            }],
        };

        let refused = fixture
            .service
            .add(request(None), "2026-10-08T01:00:00Z")
            .expect("add");
        assert!(matches!(
            refused.as_slice(),
            [AddedScanFinding::Refused {
                reason: ScanFindingRefusal::ChooseWork,
                ..
            }]
        ));

        let added = fixture
            .service
            .add(request(Some("rj01000004")), "2026-10-08T01:00:00Z")
            .expect("add");
        let [
            AddedScanFinding::Added {
                installation_id, ..
            },
        ] = added.as_slice()
        else {
            panic!("unexpected outcome: {added:?}");
        };
        let installation = fixture
            .store
            .read(installation_id)
            .expect("read")
            .expect("installation");
        assert_eq!(
            installation.effective_catalog_work_code(),
            Some("RJ01000004")
        );
    }

    #[test]
    fn mixed_and_incomplete_findings_are_refused() {
        let fixture = fixture(collection());
        let added = fixture
            .service
            .add(
                AddScanFindingsRequest {
                    session_id: session(),
                    findings: vec![
                        AddScanFinding {
                            key: "directory:bundle".to_owned(),
                            work_code: None,
                            unknown: true,
                        },
                        AddScanFinding {
                            key: "entry:missing".to_owned(),
                            work_code: None,
                            unknown: false,
                        },
                    ],
                },
                "2026-10-08T01:00:00Z",
            )
            .expect("add");

        assert!(matches!(
            added.as_slice(),
            [
                AddedScanFinding::Refused {
                    reason: ScanFindingRefusal::Mixed,
                    ..
                },
                AddedScanFinding::Refused {
                    reason: ScanFindingRefusal::NotFound,
                    ..
                }
            ]
        ));
        assert!(fixture.store.list().expect("list").is_empty());
    }

    #[test]
    fn a_work_already_in_the_library_is_marked_as_another_copy() {
        let fixture = fixture(collection());
        fixture
            .store
            .create(&Installation {
                id: InstallationId("installation-elsewhere".to_owned()),
                scan_root_id: None,
                root_path: "/elsewhere".to_owned(),
                platform: InstallationPlatform::Linux,
                status: InstallationStatus::NeedsReview,
                detection: InstallationDetection {
                    source_scan_session_id: None,
                    catalog_identity: None,
                    suggested_status: InstallationStatus::NeedsReview,
                    content_items: Vec::new(),
                    launch_candidates: Vec::new(),
                    package_inspection: None,
                },
                overrides: InstallationOverrides {
                    catalog_identity: Some(ManualCatalogIdentity::CatalogWork {
                        work_code: "RJ01000002".to_owned(),
                    }),
                    reviewed_at: Some("2026-10-01T00:00:00Z".to_owned()),
                    ..InstallationOverrides::default()
                },
                discovered_at: "2026-10-01T00:00:00Z".to_owned(),
                updated_at: "2026-10-01T00:00:00Z".to_owned(),
            })
            .expect("existing");

        let list = fixture.service.list(&session()).expect("findings");
        assert_eq!(
            finding(&list, "RJ01000002 voice").in_library,
            Some(ScanFindingInLibrary {
                installation_id: InstallationId("installation-elsewhere".to_owned()),
                same_files: false,
                work_code: Some("RJ01000002".to_owned()),
                installed: None,
                update: false,
            })
        );
    }

    /// The catalog's add-on relations, each add-on with the base it needs.
    /// A base is installed when the Library holds an entry of it with no
    /// archive left to unpack, as the add-on service counts it.
    struct Bases {
        pairs: &'static [(&'static str, &'static str)],
        store: Arc<MemoryStore>,
        /// Bases being installed in a queue.
        installing: &'static [&'static str],
    }

    impl AddonBases for Bases {
        fn bases_of(
            &self,
            work_codes: &[String],
        ) -> Result<HashMap<String, AddonBase>, CatalogError> {
            let installed = self
                .store
                .list()
                .expect("library")
                .iter()
                .filter(|installation| installation.detection.package_inspection.is_none())
                .filter_map(|installation| installation.effective_catalog_work_code())
                .map(str::to_lowercase)
                .collect::<HashSet<_>>();
            Ok(self
                .pairs
                .iter()
                .filter(|(addon, _)| {
                    work_codes
                        .iter()
                        .any(|code| code.eq_ignore_ascii_case(addon))
                })
                .map(|(addon, base)| {
                    (
                        addon.to_lowercase(),
                        AddonBase {
                            code: (*base).to_owned(),
                            installed: installed.contains(&base.to_lowercase()),
                            installing: !installed.contains(&base.to_lowercase())
                                && self.installing.contains(base),
                        },
                    )
                })
                .collect())
        }
    }

    struct Unreadable;

    impl AddonBases for Unreadable {
        fn bases_of(
            &self,
            _work_codes: &[String],
        ) -> Result<HashMap<String, AddonBase>, CatalogError> {
            Err(CatalogError::persistence("catalog closed"))
        }
    }

    /// Archives that hold one file, so an added archive waits to be
    /// installed.
    struct OneFile;

    impl PackageManifestReader for OneFile {
        fn read_manifest(
            &self,
            _root_path: &str,
            _source_set: &PackageSourceSet,
        ) -> Result<PackageManifest, PackageManifestError> {
            Ok(PackageManifest {
                format: ArchiveFormat::Zip,
                entries: vec![PackageManifestEntry {
                    entry_index: 0,
                    relative_path: Some(RelativePath::parse("data.dat").expect("path")),
                    raw_name: "data.dat".to_owned(),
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

    /// A base with a program, add-ons that hold none, and a plain work.
    fn shelf() -> InstallationScanSnapshot {
        snapshot(&[
            matched(
                "RJ01000001 base/Game.exe",
                "RJ01000001",
                ScanMatchConfidence::Strong,
            ),
            matched(
                "RJ01000002 dlc/data.dat",
                "RJ01000002",
                ScanMatchConfidence::Strong,
            ),
            matched(
                "RJ01000003 dlc/data.dat",
                "RJ01000003",
                ScanMatchConfidence::Strong,
            ),
            matched(
                "RJ01000004 plain/Game.exe",
                "RJ01000004",
                ScanMatchConfidence::Strong,
            ),
        ])
    }

    fn shelf_with(pairs: &'static [(&'static str, &'static str)]) -> Fixture {
        with_bases(fixture(shelf()), pairs)
    }

    fn with_unreadable_catalog() -> Fixture {
        let mut fixture = fixture(shelf());
        fixture.service = fixture.service.with_addons(Arc::new(Unreadable));
        fixture
    }

    fn with_bases(fixture: Fixture, pairs: &'static [(&'static str, &'static str)]) -> Fixture {
        with_bases_installing(fixture, pairs, &[])
    }

    fn with_bases_installing(
        mut fixture: Fixture,
        pairs: &'static [(&'static str, &'static str)],
        installing: &'static [&'static str],
    ) -> Fixture {
        let bases = Bases {
            pairs,
            store: Arc::clone(&fixture.store),
            installing,
        };
        fixture.service = fixture.service.with_addons(Arc::new(bases));
        fixture
    }

    /// As [`fixture`], with archives that wait to be installed once added.
    fn fixture_with_archives(snapshot: InstallationScanSnapshot) -> Fixture {
        let source: Arc<dyn InstallationScanSource> = Arc::new(MemorySource { snapshot });
        let store = Arc::new(MemoryStore::default());
        let ignored = Arc::new(MemoryIgnored::default());
        let installations = Arc::new(InstallationFromScanService::with_package_inspection(
            Arc::clone(&source),
            store.clone(),
            Arc::new(OneFile),
            Arc::new(NoReleases),
        ));
        let review = Arc::new(InstallationReviewService::new(
            Arc::new(MemoryCatalog),
            store.clone(),
        ));
        Fixture {
            service: ScanFindingService::new(
                source,
                ignored.clone(),
                store.clone(),
                installations,
                review,
            ),
            store,
            ignored,
        }
    }

    /// An entry of `work_code` from an archive that is not unpacked.
    fn not_unpacked(work_code: &str) -> Installation {
        let (mut installation, _) = crate::start_program::tests::archive(&[]);
        installation.id = InstallationId(format!("archive-{work_code}"));
        installation.overrides.catalog_identity = Some(ManualCatalogIdentity::CatalogWork {
            work_code: work_code.to_owned(),
        });
        installation
    }

    fn adding(keys: &[&str]) -> AddScanFindingsRequest {
        AddScanFindingsRequest {
            session_id: session(),
            findings: keys
                .iter()
                .map(|key| AddScanFinding {
                    key: format!("directory:{key}"),
                    work_code: None,
                    unknown: false,
                })
                .collect(),
        }
    }

    fn refusals(added: &[AddedScanFinding]) -> Vec<Option<ScanFindingRefusal>> {
        added
            .iter()
            .map(|added| match added {
                AddedScanFinding::Refused { reason, .. } => Some(*reason),
                _ => None,
            })
            .collect()
    }

    fn library_works(fixture: &Fixture) -> Vec<String> {
        fixture
            .store
            .list()
            .expect("list")
            .iter()
            .filter_map(|installation| {
                installation
                    .effective_catalog_work_code()
                    .map(str::to_owned)
            })
            .collect()
    }

    fn held(work_code: &str, status: InstallationStatus) -> Installation {
        Installation {
            id: InstallationId(format!("installation-{work_code}")),
            scan_root_id: None,
            root_path: format!("/elsewhere/{work_code}"),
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
            overrides: InstallationOverrides {
                catalog_identity: Some(ManualCatalogIdentity::CatalogWork {
                    work_code: work_code.to_owned(),
                }),
                ..InstallationOverrides::default()
            },
            discovered_at: "2026-12-01T00:00:00Z".to_owned(),
            updated_at: "2026-12-01T00:00:00Z".to_owned(),
        }
    }

    const NOW: &str = "2026-12-18T00:00:00Z";

    #[test]
    fn the_scanner_refuses_an_add_on_whose_base_the_library_lacks() {
        let fixture = shelf_with(&[("RJ01000003", "RJ01000009")]);

        let added = fixture
            .service
            .add_from_scanner(adding(&["rj01000003 dlc", "rj01000004 plain"]), NOW)
            .expect("add");

        assert_eq!(
            refusals(&added),
            [Some(ScanFindingRefusal::NeedsBase), None]
        );
        assert_eq!(library_works(&fixture), ["RJ01000004"]);
    }

    #[test]
    fn an_installed_base_in_any_state_lets_its_add_on_join_ready_without_a_program() {
        let scanner = shelf_with(&[("RJ01000003", "RJ01000009")]);
        scanner
            .store
            .create(&held("rj01000009", InstallationStatus::NeedsReview))
            .expect("base");

        let added = scanner
            .service
            .add_from_scanner(adding(&["rj01000003 dlc"]), NOW)
            .expect("add");

        let [
            AddedScanFinding::Added {
                installation_id, ..
            },
        ] = added.as_slice()
        else {
            panic!("unexpected outcome: {added:?}");
        };
        let addon = scanner
            .store
            .read(installation_id)
            .expect("read")
            .expect("add-on");
        assert_eq!(addon.status, InstallationStatus::Ready);
        assert_eq!(addon.overrides.preferred_action, None);

        // The same folder of a work that is no add-on waits for a program.
        let plain = fixture(shelf());
        let added = plain
            .service
            .add(adding(&["rj01000003 dlc"]), NOW)
            .expect("add");
        let [
            AddedScanFinding::Added {
                installation_id, ..
            },
        ] = added.as_slice()
        else {
            panic!("unexpected outcome: {added:?}");
        };
        let folder = plain
            .store
            .read(installation_id)
            .expect("read")
            .expect("folder");
        assert_eq!(folder.status, InstallationStatus::NeedsReview);
    }

    #[test]
    fn a_base_added_with_its_add_ons_is_added_first_whatever_the_order_asked() {
        let fixture = shelf_with(&[("RJ01000002", "RJ01000001"), ("RJ01000003", "RJ01000002")]);

        let added = fixture
            .service
            .add_from_scanner(
                adding(&[
                    "rj01000003 dlc",
                    "rj01000002 dlc",
                    "rj01000004 plain",
                    "rj01000001 base",
                ]),
                NOW,
            )
            .expect("add");

        assert_eq!(refusals(&added), [None, None, None, None]);
        // In the order added, so a base's archive would be queued first.
        let key = |added: &AddedScanFinding| match added {
            AddedScanFinding::Added { key, .. }
            | AddedScanFinding::NeedsInstall { key, .. }
            | AddedScanFinding::AlreadyInLibrary { key, .. }
            | AddedScanFinding::Refused { key, .. } => key.clone(),
        };
        assert_eq!(
            added.iter().map(key).collect::<Vec<_>>(),
            [
                "directory:rj01000004 plain",
                "directory:rj01000001 base",
                "directory:rj01000002 dlc",
                "directory:rj01000003 dlc"
            ]
        );
        assert_eq!(
            library_works(&fixture),
            ["RJ01000004", "RJ01000001", "RJ01000002", "RJ01000003"]
        );
        let ready = fixture
            .store
            .list()
            .expect("list")
            .iter()
            .all(|installation| installation.status == InstallationStatus::Ready);
        assert!(ready);
    }

    #[test]
    fn add_ons_whose_base_is_not_coming_are_refused() {
        let fixture = shelf_with(&[("RJ01000002", "RJ01000003"), ("RJ01000003", "RJ01000002")]);
        let added = fixture
            .service
            .add_from_scanner(adding(&["rj01000002 dlc", "rj01000003 dlc"]), NOW)
            .expect("add");
        assert_eq!(
            refusals(&added),
            [
                Some(ScanFindingRefusal::NeedsBase),
                Some(ScanFindingRefusal::NeedsBase)
            ]
        );
        assert!(library_works(&fixture).is_empty());

        // The base's folder is added as another work.
        let fixture = shelf_with(&[("RJ01000002", "RJ01000001")]);
        let mut request = adding(&["rj01000002 dlc", "rj01000001 base"]);
        request.findings[1].work_code = Some("RJ01000005".to_owned());
        let added = fixture.service.add_from_scanner(request, NOW).expect("add");
        assert_eq!(
            refusals(&added),
            [Some(ScanFindingRefusal::NeedsBase), None]
        );
        assert_eq!(library_works(&fixture), ["RJ01000005"]);
    }

    #[test]
    fn a_work_picked_by_hand_is_held_to_its_base_and_an_unknown_one_to_none() {
        let fixture = shelf_with(&[("RJ01000003", "RJ01000009")]);

        let mut picked = adding(&["rj01000004 plain"]);
        picked.findings[0].work_code = Some("rj01000003".to_owned());
        let added = fixture.service.add_from_scanner(picked, NOW).expect("add");
        assert_eq!(refusals(&added), [Some(ScanFindingRefusal::NeedsBase)]);

        let mut unknown = adding(&["rj01000003 dlc"]);
        unknown.findings[0].unknown = true;
        let added = fixture.service.add_from_scanner(unknown, NOW).expect("add");
        assert_eq!(refusals(&added), [None]);
    }

    #[test]
    fn a_catalog_that_cannot_say_which_works_are_add_ons_leaves_adding_as_it_was() {
        let fixture = with_unreadable_catalog();

        let added = fixture
            .service
            .add_from_scanner(adding(&["rj01000003 dlc"]), NOW)
            .expect("add");

        assert_eq!(refusals(&added), [None]);
        assert_eq!(library_works(&fixture), ["RJ01000003"]);
    }

    #[test]
    fn plus_add_asks_for_the_base_of_an_add_on_before_anything_moves() {
        let fixture = shelf_with(&[("RJ01000003", "RJ01000009")]);
        let list = fixture.service.list(&session()).expect("findings");
        let dlc = finding(&list, "RJ01000003 dlc");
        let plain = finding(&list, "RJ01000004 plain");
        let item = |key: &str| AddScanFinding {
            key: key.to_owned(),
            work_code: None,
            unknown: false,
        };

        assert_eq!(
            fixture.service.check_before_adding(dlc, &item(&dlc.key)),
            Err(ScanFindingRefusal::NeedsBase)
        );
        assert_eq!(
            fixture
                .service
                .check_before_adding(plain, &item(&plain.key)),
            Ok(())
        );
        let mut picked = item(&plain.key);
        picked.work_code = Some("rj01000003".to_owned());
        assert_eq!(
            fixture.service.check_before_adding(plain, &picked),
            Err(ScanFindingRefusal::NeedsBase)
        );
        let mut unknown = item(&dlc.key);
        unknown.unknown = true;
        assert_eq!(fixture.service.check_before_adding(dlc, &unknown), Ok(()));
        assert!(fixture.store.list().expect("list").is_empty());

        // A base whose install failed or was cancelled before its archive
        // was unpacked has an entry, but is not installed.
        fixture
            .store
            .create(&not_unpacked("RJ01000009"))
            .expect("base archive");
        assert_eq!(
            fixture.service.check_before_adding(dlc, &item(&dlc.key)),
            Err(ScanFindingRefusal::NeedsBase)
        );

        fixture
            .store
            .create(&held("RJ01000009", InstallationStatus::Ready))
            .expect("base");
        assert_eq!(
            fixture.service.check_before_adding(dlc, &item(&dlc.key)),
            Ok(())
        );
    }

    #[test]
    fn the_scanner_refuses_an_add_on_whose_base_is_in_the_library_but_not_installed() {
        let fixture = shelf_with(&[("RJ01000003", "RJ01000009")]);
        fixture
            .store
            .create(&not_unpacked("RJ01000009"))
            .expect("base archive");

        let added = fixture
            .service
            .add_from_scanner(adding(&["rj01000003 dlc"]), NOW)
            .expect("add");

        assert_eq!(refusals(&added), [Some(ScanFindingRefusal::NeedsBase)]);
        assert_eq!(library_works(&fixture), ["RJ01000009"]);
    }

    #[test]
    fn an_archive_base_takes_along_only_add_ons_that_wait_in_the_install_queue_after_it() {
        let fixture = with_bases(
            fixture_with_archives(snapshot(&[
                matched("RJ01000001.zip", "RJ01000001", ScanMatchConfidence::Exact),
                matched("RJ01000002.zip", "RJ01000002", ScanMatchConfidence::Exact),
                matched(
                    "RJ01000003 dlc/data.dat",
                    "RJ01000003",
                    ScanMatchConfidence::Strong,
                ),
            ])),
            &[("RJ01000002", "RJ01000001"), ("RJ01000003", "RJ01000001")],
        );
        let list = fixture.service.list(&session()).expect("findings");
        let request = AddScanFindingsRequest {
            session_id: session(),
            findings: ["RJ01000002.zip", "RJ01000003 dlc", "RJ01000001.zip"]
                .iter()
                .map(|path| AddScanFinding {
                    key: finding(&list, path).key.clone(),
                    work_code: None,
                    unknown: false,
                })
                .collect(),
        };

        let added = fixture.service.add_from_scanner(request, NOW).expect("add");

        // The base is queued first and its archive add-on after it; the
        // folder add-on cannot wait for an install and is refused untouched.
        assert_eq!(
            refusals(&added),
            [None, None, Some(ScanFindingRefusal::NeedsBase)]
        );
        let queued = added
            .iter()
            .filter_map(|added| match added {
                AddedScanFinding::NeedsInstall {
                    installation_id,
                    work_code,
                    ..
                } => Some((installation_id.clone(), work_code.clone())),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            queued
                .iter()
                .map(|(_, code)| code.as_deref())
                .collect::<Vec<_>>(),
            [Some("RJ01000001"), Some("RJ01000002")]
        );
        assert_eq!(library_works(&fixture), ["RJ01000001", "RJ01000002"]);

        // When the add-on's turn comes, the queue asks again before it
        // unpacks anything: a base whose install failed or was cancelled
        // refuses it, a work queued as unknown is held to none.
        let addon = &queued[1].0;
        assert_eq!(
            fixture.service.install_turn(addon, None),
            InstallTurn::NeedsBase
        );
        assert_eq!(
            fixture
                .service
                .install_turn(addon, Some(&ManualCatalogIdentity::Unidentified)),
            InstallTurn::Go
        );
        let picked = ManualCatalogIdentity::CatalogWork {
            work_code: "RJ01000003".to_owned(),
        };
        assert_eq!(
            fixture.service.install_turn(addon, Some(&picked)),
            InstallTurn::NeedsBase
        );

        // Once the base is installed, the add-on goes on.
        fixture
            .store
            .create(&held("RJ01000001", InstallationStatus::Ready))
            .expect("installed base");
        assert_eq!(fixture.service.install_turn(addon, None), InstallTurn::Go);
    }

    #[test]
    fn an_archive_add_on_waits_for_a_base_another_queue_installs() {
        let fixture = with_bases_installing(
            fixture_with_archives(snapshot(&[
                matched("RJ01000002.zip", "RJ01000002", ScanMatchConfidence::Exact),
                matched(
                    "RJ01000003 dlc/data.dat",
                    "RJ01000003",
                    ScanMatchConfidence::Strong,
                ),
            ])),
            &[("RJ01000002", "RJ01000001"), ("RJ01000003", "RJ01000001")],
            &["RJ01000001"],
        );
        let list = fixture.service.list(&session()).expect("findings");
        let request = AddScanFindingsRequest {
            session_id: session(),
            findings: ["RJ01000002.zip", "RJ01000003 dlc"]
                .iter()
                .map(|path| AddScanFinding {
                    key: finding(&list, path).key.clone(),
                    work_code: None,
                    unknown: false,
                })
                .collect(),
        };

        let added = fixture.service.add_from_scanner(request, NOW).expect("add");

        // The archive waits in the queue for the base being downloaded; the
        // folder would be in place at once and is refused.
        assert_eq!(
            refusals(&added),
            [None, Some(ScanFindingRefusal::NeedsBase)]
        );
        let AddedScanFinding::NeedsInstall {
            installation_id, ..
        } = &added[0]
        else {
            panic!("queued: {added:?}");
        };
        assert_eq!(
            fixture.service.install_turn(installation_id, None),
            InstallTurn::Wait
        );
    }

    #[test]
    fn plus_add_still_asks_for_a_choice_and_adds_as_before_when_the_catalog_cannot_answer() {
        let fixture = fixture(collection());
        let list = fixture.service.list(&session()).expect("findings");
        let to_choose = finding(&list, "kanojo");
        assert_eq!(
            fixture.service.check_before_adding(
                to_choose,
                &AddScanFinding {
                    key: to_choose.key.clone(),
                    work_code: None,
                    unknown: false,
                },
            ),
            Err(ScanFindingRefusal::ChooseWork)
        );

        let unreadable = with_unreadable_catalog();
        let list = unreadable.service.list(&session()).expect("findings");
        let dlc = finding(&list, "RJ01000003 dlc");
        let item = AddScanFinding {
            key: dlc.key.clone(),
            work_code: None,
            unknown: false,
        };
        assert_eq!(unreadable.service.check_before_adding(dlc, &item), Ok(()));
    }

    #[test]
    fn ignoring_a_finding_is_remembered_for_its_root() {
        let fixture = fixture(collection());
        let root_id = ScanRootId("root-1".to_owned());
        fixture
            .service
            .set_ignored(&root_id, "directory:kumquat moths", true, "now")
            .expect("ignore");
        assert!(
            fixture
                .service
                .set_ignored(&root_id, "../etc", true, "now")
                .is_err()
        );

        let list = fixture.service.list(&session()).expect("findings");
        assert!(finding(&list, "KUMQUAT MOTHS").ignored);
        assert!(!finding(&list, "kanojo").ignored);
        assert_eq!(fixture.ignored.keys.lock().expect("keys").len(), 1);
    }

    /// The catalog's releases of RJ01000001.
    struct Releases(Vec<CatalogRom>);

    impl CatalogReader for Releases {
        fn browse(&self, _: &CatalogQuery) -> Result<CatalogPage, CatalogError> {
            unimplemented!()
        }
        fn context(&self, _: &CatalogContextQuery) -> Result<CatalogContext, CatalogError> {
            unimplemented!()
        }
        fn read(&self, code: &str) -> Result<Option<CatalogWorkDetail>, CatalogError> {
            Ok((code == "RJ01000001").then(|| CatalogWorkDetail {
                work: work(code),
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

    struct Unpacked(Vec<PreparedPackageInstallation>);

    impl PackagePreparationStore for Unpacked {
        fn read_prepared_package(
            &self,
            installation_id: &InstallationId,
        ) -> Result<Option<PreparedPackageInstallation>, PackagePreparationError> {
            Ok(self
                .0
                .iter()
                .find(|prepared| &prepared.installation_id == installation_id)
                .cloned())
        }
        fn save_prepared_package(
            &self,
            _: &PreparedPackageInstallation,
        ) -> Result<(), PackagePreparationError> {
            unimplemented!()
        }
    }

    fn release(name: &str, day: &str, version: &str) -> CatalogRom {
        CatalogRom {
            name: name.to_owned(),
            size: "100".to_owned(),
            crc: String::new(),
            md5: String::new(),
            sha1: String::new(),
            sha256: String::new(),
            file_count: None,
            update_date: day.to_owned(),
            version: version.to_owned(),
        }
    }

    fn version(day: &str, number: &str) -> GameVersion {
        GameVersion {
            day: day.to_owned(),
            version: Some(number.to_owned()),
        }
    }

    /// A Library with RJ01000001 unpacked as its release of 2026-01-10, and
    /// a scan of a folder that holds that archive, a newer one and one the
    /// catalog does not list.
    fn versions_fixture() -> Fixture {
        let mut fixture = fixture(snapshot(&[
            matched("first.zip", "RJ01000001", ScanMatchConfidence::Exact),
            matched("second.zip", "RJ01000001", ScanMatchConfidence::Exact),
            matched("unlisted.zip", "RJ01000001", ScanMatchConfidence::Exact),
            matched("other.zip", "RJ01000002", ScanMatchConfidence::Exact),
        ]));
        let installed = InstallationId("installation-installed".to_owned());
        fixture
            .store
            .create(&Installation {
                id: installed.clone(),
                scan_root_id: None,
                root_path: "/elsewhere".to_owned(),
                platform: InstallationPlatform::Linux,
                status: InstallationStatus::Ready,
                detection: InstallationDetection {
                    source_scan_session_id: None,
                    catalog_identity: None,
                    suggested_status: InstallationStatus::Ready,
                    content_items: Vec::new(),
                    launch_candidates: Vec::new(),
                    package_inspection: None,
                },
                overrides: InstallationOverrides {
                    catalog_identity: Some(ManualCatalogIdentity::CatalogWork {
                        work_code: "RJ01000001".to_owned(),
                    }),
                    reviewed_at: Some("2026-10-01T00:00:00Z".to_owned()),
                    ..InstallationOverrides::default()
                },
                discovered_at: "2026-10-01T00:00:00Z".to_owned(),
                updated_at: "2026-10-01T00:00:00Z".to_owned(),
            })
            .expect("installed work");
        fixture.service = fixture.service.with_versions(
            Arc::new(Releases(vec![
                release("first.zip", "2026-01-10", "1.0"),
                release("second.zip", "2026-02-20", "1.1"),
            ])),
            Arc::new(Unpacked(vec![PreparedPackageInstallation {
                installation_id: installed,
                destination_root: "/library/RJ01000001".to_owned(),
                content_root: None,
                preferred_action: None,
                source_set: PackageSourceSet {
                    kind: PackageSourceSetKind::SingleArchive,
                    volumes: Vec::new(),
                },
                archive_retention: ArchiveRetentionPolicy::Keep,
                sources_deleted: false,
                source_cleanup_error: None,
                installed_file_count: 1,
                installed_bytes: 1,
                prepared_at: "2026-10-01T00:00:00Z".to_owned(),
                version: Some(version("2026-01-10", "1.0")),
                inner_unpack: None,
            }])),
        );
        fixture
    }

    #[test]
    fn an_archive_says_its_release_and_whether_it_is_newer_than_the_one_unpacked() {
        let fixture = versions_fixture();
        let list = fixture.service.list(&session()).expect("findings");

        let first = finding(&list, "first.zip");
        assert_eq!(first.release, Some(version("2026-01-10", "1.0")));
        let in_library = first.in_library.as_ref().expect("in the Library");
        assert_eq!(in_library.installed, Some(version("2026-01-10", "1.0")));
        assert!(!in_library.update);

        let second = finding(&list, "second.zip");
        assert_eq!(second.release, Some(version("2026-02-20", "1.1")));
        let in_library = second.in_library.as_ref().expect("in the Library");
        assert!(!in_library.same_files);
        assert!(in_library.update);

        let unlisted = finding(&list, "unlisted.zip");
        assert_eq!(unlisted.release, None);
        assert!(!unlisted.in_library.as_ref().expect("in the Library").update);

        assert_eq!(finding(&list, "other.zip").release, None);
    }

    #[test]
    fn only_a_newer_archive_of_an_unpacked_work_is_an_update() {
        let fixture = versions_fixture();
        let list = fixture.service.list(&session()).expect("findings");
        let key = |path: &str| finding(&list, path).key.clone();

        let update = fixture
            .service
            .found_update(&session(), &key("second.zip"))
            .expect("an update");
        assert_eq!(
            update.installed,
            InstallationId("installation-installed".to_owned())
        );
        assert_eq!(update.name, "second.zip");
        assert_eq!(update.work_code.as_deref(), Some("RJ01000001"));
        assert_eq!(update.root_id, ScanRootId("root-1".to_owned()));
        assert_eq!(update.release, version("2026-02-20", "1.1"));
        assert_eq!(update.files, ["second.zip"]);

        let installed = InstallationId("installation-installed".to_owned());
        let found = fixture
            .service
            .update_for(&session(), &installed)
            .expect("looked")
            .expect("the newer archive");
        assert_eq!(found.key, key("second.zip"));
        assert!(
            fixture
                .service
                .update_for(&session(), &InstallationId("installation-other".to_owned()))
                .expect("looked")
                .is_none()
        );

        for path in ["first.zip", "unlisted.zip", "other.zip"] {
            assert!(matches!(
                fixture.service.found_update(&session(), &key(path)),
                Err(ScanFindingError::NotAnUpdate)
            ));
        }
    }

    #[test]
    fn a_work_on_this_pc_is_its_best_copy_and_an_older_one_names_the_newer_release() {
        let mut fixture = fixture(snapshot(&[
            matched("first.zip", "RJ01000001", ScanMatchConfidence::Exact),
            matched("second.zip", "RJ01000001", ScanMatchConfidence::Exact),
            matched("unlisted.zip", "RJ01000001", ScanMatchConfidence::Exact),
            matched("other.zip", "RJ01000002", ScanMatchConfidence::Exact),
        ]));
        let mut first = release("first.zip", "2026-01-10", "1.0");
        first.sha256 = "a".repeat(64);
        let mut second = release("second.zip", "2026-02-20", "");
        second.sha256 = "b".repeat(64);
        fixture.service = fixture.service.with_versions(
            Arc::new(Releases(vec![first, second])),
            Arc::new(Unpacked(Vec::new())),
        );
        let newest = GameVersion {
            day: "2026-02-20".to_owned(),
            version: None,
        };
        let found = |present: &[&str]| {
            let present = present.to_vec();
            fixture
                .service
                .on_this_pc("RJ01000001", Some(&session()), &|_, path| {
                    present.contains(&path)
                })
                .expect("looked")
        };

        let all = found(&["first.zip", "second.zip", "unlisted.zip"]);
        let copy = all.copy.expect("a copy");
        assert_eq!(
            (copy.name.as_str(), copy.release),
            ("second.zip", Some(newest.clone()))
        );
        assert_eq!(all.archive_newer, None);

        let unknown = found(&["first.zip", "unlisted.zip"]);
        let copy = unknown.copy.expect("a copy");
        assert_eq!((copy.name.as_str(), copy.release), ("unlisted.zip", None));
        assert_eq!(unknown.archive_newer, None);

        let older = found(&["first.zip"]);
        assert_eq!(older.copy.expect("a copy").name, "first.zip");
        assert_eq!(older.archive_newer, Some(newest));

        assert_eq!(found(&[]), WorkOnThisPc::default());
        assert_eq!(
            fixture
                .service
                .on_this_pc("RJ01000001", None, &|_, _| true)
                .expect("looked"),
            WorkOnThisPc::default()
        );
    }

    #[test]
    fn an_entry_waiting_to_be_installed_is_on_this_pc_while_its_archive_is_there() {
        let fixture = fixture_with_archives(snapshot(&[matched(
            "RJ01000001.zip",
            "RJ01000001",
            ScanMatchConfidence::Exact,
        )]));
        let list = fixture.service.list(&session()).expect("findings");
        let added = fixture
            .service
            .add(
                AddScanFindingsRequest {
                    session_id: session(),
                    findings: vec![AddScanFinding {
                        key: finding(&list, "RJ01000001.zip").key.clone(),
                        work_code: None,
                        unknown: false,
                    }],
                },
                NOW,
            )
            .expect("add");
        let AddedScanFinding::NeedsInstall {
            installation_id, ..
        } = &added[0]
        else {
            panic!("waits to be installed: {added:?}");
        };

        let here = fixture
            .service
            .on_this_pc("RJ01000001", None, &|_, _| true)
            .expect("looked");
        assert_eq!(
            here.pending,
            Some(PendingInstall {
                installation_id: installation_id.clone(),
                present: true,
            })
        );
        assert!(here.installable());
        let gone = fixture
            .service
            .on_this_pc("RJ01000001", None, &|_, _| false)
            .expect("looked");
        assert!(!gone.installable());

        fixture
            .store
            .create(&held("RJ01000001", InstallationStatus::Ready))
            .expect("installed as a folder");
        assert_eq!(
            fixture
                .service
                .on_this_pc("RJ01000001", None, &|_, _| true)
                .expect("looked"),
            WorkOnThisPc::default()
        );
    }

    #[test]
    fn hashes_decide_the_release_when_the_scan_took_them() {
        let mut same_name = release("game.zip", "2026-02-20", "1.1");
        same_name.sha256 = "b".repeat(64);
        let mut by_hash = release("game.zip", "2026-01-10", "1.0");
        by_hash.sha256 = "a".repeat(64);
        let roms = [same_name, by_hash];

        let hashed = ArchiveFacts {
            hashes: vec!["A".repeat(64)],
            files: vec![("renamed.zip".to_owned(), "7".to_owned())],
        };
        assert_eq!(
            release_of(&roms, &hashed),
            Some(version("2026-01-10", "1.0"))
        );

        let named = ArchiveFacts {
            hashes: Vec::new(),
            files: vec![("game.zip".to_owned(), "100".to_owned())],
        };
        assert_eq!(release_of(&roms, &named), None, "two releases fit");
    }

    fn work(code: &str) -> CatalogWork {
        CatalogWork {
            code: code.to_ascii_uppercase(),
            source_code: code.to_ascii_uppercase(),
            title: "Fixture work".to_owned(),
            title_english: String::new(),
            added_date: "2026-08-07".to_owned(),
            release_date: "2026-08-07".to_owned(),
            updated_date: "2026-08-07".to_owned(),
            age_rating: "all_ages".to_owned(),
            release_type: "game".to_owned(),
            main_image_urls: Vec::new(),
            thumbnail_urls: Vec::new(),
            circles: Vec::new(),
            categories: Vec::new(),
            tags: Vec::new(),
            synthetic: true,
            latest_update: None,
        }
    }
}
