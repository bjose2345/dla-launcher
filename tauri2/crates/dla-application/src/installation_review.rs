use std::{collections::BTreeSet, sync::Arc};

use dla_detection::suggested_status;
use dla_domain::{
    installation::{
        ContentItemOverride, Installation, InstallationDetection, InstallationId,
        InstallationOverrides, InstallationStatus, LaunchActionKind, LaunchTarget,
        ManualCatalogIdentity, ManualLaunchSelection, StartChooser,
    },
    start_correction::usable_start_program,
};
use serde::Deserialize;
use thiserror::Error;

use crate::{
    identity::{CatalogIdentityError, CatalogIdentityReader},
    installation::{InstallationLibrary, InstallationLibraryError, InstallationStore},
};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InstallationReviewRequest {
    pub installation_id: InstallationId,
    pub catalog_identity: Option<ManualCatalogIdentity>,
    pub custom_title: Option<String>,
    pub preferred_action: Option<ManualLaunchSelection>,
    pub content_items: Vec<ContentItemOverride>,
}

#[derive(Debug, Error)]
pub enum InstallationReviewError {
    #[error("catalog work was not found: {0}")]
    CatalogWorkNotFound(String),
    #[error("a work unpacked from an archive starts with one of its programs")]
    InvalidStartProgram,
    #[error(transparent)]
    Catalog(#[from] CatalogIdentityError),
    #[error(transparent)]
    Library(#[from] InstallationLibraryError),
}

pub struct InstallationReviewService {
    catalog: Arc<dyn CatalogIdentityReader>,
    library: InstallationLibrary,
}

impl InstallationReviewService {
    pub fn new(catalog: Arc<dyn CatalogIdentityReader>, store: Arc<dyn InstallationStore>) -> Self {
        Self {
            catalog,
            library: InstallationLibrary::new(store),
        }
    }

    pub fn list(&self) -> Result<Vec<Installation>, InstallationReviewError> {
        Ok(self.library.list()?)
    }

    pub fn list_for_work(
        &self,
        work_code: &str,
    ) -> Result<Vec<Installation>, InstallationReviewError> {
        Ok(self.library.find_by_work_code(work_code)?)
    }

    pub fn read(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Installation, InstallationReviewError> {
        self.library
            .read(installation_id)?
            .ok_or_else(|| InstallationLibraryError::NotFound(installation_id.0.clone()).into())
    }

    pub fn save(
        &self,
        mut request: InstallationReviewRequest,
        reviewed_at: String,
    ) -> Result<Installation, InstallationReviewError> {
        request.custom_title = request
            .custom_title
            .map(|title| title.trim().to_owned())
            .filter(|title| !title.is_empty());
        request.catalog_identity = self.validate_catalog_identity(request.catalog_identity)?;
        let current = self.read(&request.installation_id)?;
        request.preferred_action = with_chooser(&current, request.preferred_action)?;
        self.lift_held_package_review(
            &request.installation_id,
            request.catalog_identity.is_some(),
            &reviewed_at,
        )?;
        let overrides = InstallationOverrides {
            catalog_identity: request.catalog_identity,
            custom_title: request.custom_title,
            preferred_action: request.preferred_action,
            content_items: request.content_items,
            reviewed_at: Some(reviewed_at.clone()),
        };
        Ok(self
            .library
            .replace_overrides(&request.installation_id, overrides, reviewed_at)?)
    }

    /// Before 2026-12-08 two kinds of package were stored with `needs_review`
    /// as their suggestion, so the identity a work has never made it ready:
    ///
    /// - A package no catalog work matched, held for want of an identity. The
    ///   classifier suggests ready for exactly one launch candidate, so
    ///   `needs_review` with one candidate can only be that held suggestion.
    /// - A set of `.partN.rar` volumes, which left the classifier no
    ///   candidate. Its record still holds the scan's view of the set: a scan
    ///   session, and no file but the set's volumes. Refresh the file list
    ///   lists the unpacked files and never names a scan session, so a
    ///   refresh that found nothing to start keeps its answer.
    ///
    /// Either becomes ready, as a package is now. Any other suggestion is the
    /// classifier's or a refresh's and stays.
    fn lift_held_package_review(
        &self,
        installation_id: &InstallationId,
        identity_saved: bool,
        updated_at: &str,
    ) -> Result<(), InstallationReviewError> {
        let Some(installation) = self.library.read(installation_id)? else {
            return Ok(());
        };
        let detection = &installation.detection;
        let held_for_an_identity = identity_saved
            && detection.catalog_identity.is_none()
            && suggested_status(&detection.launch_candidates) == InstallationStatus::Ready;
        let held_volume_set = (identity_saved || detection.catalog_identity.is_some())
            && scanned_volume_set(detection);
        if detection.package_inspection.is_none()
            || detection.suggested_status != InstallationStatus::NeedsReview
            || !(held_for_an_identity || held_volume_set)
        {
            return Ok(());
        }
        let mut detection = installation.detection;
        detection.suggested_status = InstallationStatus::Ready;
        self.library
            .replace_detection(installation_id, detection, updated_at.to_owned())?;
        Ok(())
    }

    fn validate_catalog_identity(
        &self,
        identity: Option<ManualCatalogIdentity>,
    ) -> Result<Option<ManualCatalogIdentity>, InstallationReviewError> {
        let Some(ManualCatalogIdentity::CatalogWork { work_code }) = identity else {
            return Ok(identity);
        };
        let normalized = work_code.trim().to_ascii_uppercase();
        let works = self
            .catalog
            .read_works_by_codes(std::slice::from_ref(&normalized))?;
        let Some(work) = works
            .into_iter()
            .find(|work| work.code.eq_ignore_ascii_case(&normalized))
        else {
            return Err(InstallationReviewError::CatalogWorkNotFound(normalized));
        };
        Ok(Some(ManualCatalogIdentity::CatalogWork {
            work_code: work.code,
        }))
    }
}

/// Who chose the program Play starts (ADR 0095); the screen never says. A
/// selection kept as it was keeps its chooser. For a work added as a folder,
/// the launcher's own pick stays the launcher's and any other is the
/// player's. A work unpacked from an archive takes one of its programs as
/// the player's choice, and no selection leaves Play to pick.
fn with_chooser(
    installation: &Installation,
    selection: Option<ManualLaunchSelection>,
) -> Result<Option<ManualLaunchSelection>, InstallationReviewError> {
    let Some(mut selection) = selection else {
        return Ok(None);
    };
    let same = |other: &ManualLaunchSelection| {
        other.action == selection.action && other.target == selection.target
    };
    if let Some(kept) = installation
        .overrides
        .preferred_action
        .as_ref()
        .filter(|kept| same(kept))
    {
        selection.chosen_by = kept.chosen_by;
        return Ok(Some(selection));
    }
    if installation.detection.package_inspection.is_some() {
        let usable = selection.action == LaunchActionKind::LaunchExecutable
            && matches!(&selection.target, LaunchTarget::RelativePath(path) if usable_start_program(path));
        if !usable {
            return Err(InstallationReviewError::InvalidStartProgram);
        }
        selection.chosen_by = StartChooser::Player;
        return Ok(Some(selection));
    }
    selection.chosen_by = if installation
        .detection
        .recommended_launch()
        .is_some_and(|recommended| same(&recommended))
    {
        StartChooser::Launcher
    } else {
        StartChooser::Player
    };
    Ok(Some(selection))
}

/// Whether the detection is the scan's view of a set of volumes, which
/// leaves no launch candidate, and not a refresh of unpacked files.
fn scanned_volume_set(detection: &InstallationDetection) -> bool {
    let Some(set) = detection
        .package_inspection
        .as_ref()
        .and_then(|inspection| inspection.source_set.as_ref())
    else {
        return false;
    };
    let volumes = set
        .volumes
        .iter()
        .map(|volume| &volume.relative_path)
        .collect::<BTreeSet<_>>();
    let items = detection
        .content_items
        .iter()
        .map(|item| &item.relative_path)
        .collect::<BTreeSet<_>>();
    detection.source_scan_session_id.is_some()
        && detection.launch_candidates.is_empty()
        && volumes.len() > 1
        && items == volumes
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use dla_domain::{
        CatalogWork,
        installation::{
            CatalogIdentity, ContentItem, InferenceConfidence, InstallationDetection,
            InstallationPlatform, InstallationStatus, LaunchActionKind, LaunchCandidate,
            LaunchCandidateId, LaunchTarget, MediaType, RelativePath, review_status,
        },
        package::{
            ArchiveFormat, ArchiveRetentionPolicy, InstallPlan, PackageClassification,
            PackageContentKind, PackageInspection, PackageSafety, PackageSourceSet,
            PackageSourceSetKind, SourceArtifact, SourceArtifactKind,
        },
        scanner::{ScanEntryId, ScanMatchConfidence, ScanSessionId},
    };

    use crate::{
        identity::{ArchiveHash, CatalogArchiveIdentity},
        installation::InstallationLibraryError,
    };

    use super::*;

    struct MemoryCatalog {
        work: CatalogWork,
    }

    impl CatalogIdentityReader for MemoryCatalog {
        fn read_works_by_codes(
            &self,
            work_codes: &[String],
        ) -> Result<Vec<CatalogWork>, CatalogIdentityError> {
            Ok(work_codes
                .iter()
                .any(|code| code.eq_ignore_ascii_case(&self.work.code))
                .then(|| self.work.clone())
                .into_iter()
                .collect())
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

    struct MemoryStore {
        installation: Mutex<Installation>,
        detection_writes: Mutex<u32>,
    }

    impl InstallationStore for MemoryStore {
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
            let installation = self.installation.lock().expect("installation").clone();
            Ok((installation.id == *installation_id).then_some(installation))
        }

        fn list(&self) -> Result<Vec<Installation>, InstallationLibraryError> {
            Ok(vec![
                self.installation.lock().expect("installation").clone(),
            ])
        }

        fn replace_detection(
            &self,
            installation_id: &InstallationId,
            detection: &InstallationDetection,
            status: InstallationStatus,
            updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            let mut installation = self.installation.lock().expect("installation");
            assert_eq!(installation.id, *installation_id);
            installation.detection = detection.clone();
            installation.status = status;
            installation.updated_at = updated_at.to_owned();
            *self.detection_writes.lock().expect("detection writes") += 1;
            Ok(())
        }

        fn replace_overrides(
            &self,
            installation_id: &InstallationId,
            overrides: &InstallationOverrides,
            status: InstallationStatus,
            updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            let mut installation = self.installation.lock().expect("installation");
            assert_eq!(installation.id, *installation_id);
            installation.overrides = overrides.clone();
            installation.status = status;
            installation.updated_at = updated_at.to_owned();
            Ok(())
        }
    }

    fn work(code: &str) -> CatalogWork {
        CatalogWork {
            code: code.to_owned(),
            source_code: code.to_owned(),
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

    fn installation() -> Installation {
        Installation {
            id: InstallationId("installation-review".to_owned()),
            scan_root_id: None,
            root_path: "/synthetic/review".to_owned(),
            platform: InstallationPlatform::Linux,
            status: InstallationStatus::Ready,
            detection: InstallationDetection {
                source_scan_session_id: None,
                catalog_identity: Some(CatalogIdentity {
                    work_code: "RJ01326398".to_owned(),
                    confidence: ScanMatchConfidence::Strong,
                    reason_codes: vec!["code_in_directory_name".to_owned()],
                }),
                suggested_status: InstallationStatus::Ready,
                content_items: Vec::new(),
                launch_candidates: Vec::new(),
                package_inspection: None,
            },
            overrides: InstallationOverrides::default(),
            discovered_at: "2026-08-07T00:00:00Z".to_owned(),
            updated_at: "2026-08-07T00:00:00Z".to_owned(),
        }
    }

    fn service() -> InstallationReviewService {
        service_for(installation()).0
    }

    fn service_for(installation: Installation) -> (InstallationReviewService, Arc<MemoryStore>) {
        let store = Arc::new(MemoryStore {
            installation: Mutex::new(installation),
            detection_writes: Mutex::new(0),
        });
        (
            InstallationReviewService::new(
                Arc::new(MemoryCatalog {
                    work: work("RJ09999999"),
                }),
                store.clone(),
            ),
            store,
        )
    }

    fn path(value: &str) -> RelativePath {
        RelativePath::parse(value).expect("valid fixture path")
    }

    fn package_inspection() -> PackageInspection {
        PackageInspection {
            source: SourceArtifact {
                scan_entry_id: ScanEntryId("entry-archive".to_owned()),
                kind: SourceArtifactKind::Archive,
                relative_path: path("sample-work.zip"),
                size_bytes: Some(40),
                sha256: None,
            },
            source_set: None,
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
                content_kind: PackageContentKind::WindowsGame,
                engine: None,
                platform: InstallationPlatform::Windows,
                confidence: InferenceConfidence::Medium,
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
            inspected_at: "2026-12-08T00:00:00Z".to_owned(),
        }
    }

    /// An installation no catalog work matched, holding `files`, the first
    /// `candidates` of them offered as what Play opens.
    fn unmatched(
        files: &[&str],
        candidates: usize,
        suggested_status: InstallationStatus,
        package: bool,
        overrides: InstallationOverrides,
    ) -> Installation {
        let kind = |value: &str| match value.ends_with(".exe") {
            true => (MediaType::Executable, LaunchActionKind::LaunchExecutable),
            false => (MediaType::Archive, LaunchActionKind::OpenArchive),
        };
        let detection = InstallationDetection {
            source_scan_session_id: None,
            catalog_identity: None,
            suggested_status,
            content_items: files
                .iter()
                .map(|value| ContentItem {
                    relative_path: path(value),
                    path_key: value.to_lowercase(),
                    media_type: kind(value).0,
                    size_bytes: Some(40),
                    modified_at: None,
                    confidence: InferenceConfidence::High,
                    reason_codes: vec!["fixture".to_owned()],
                })
                .collect(),
            launch_candidates: files
                .iter()
                .take(candidates)
                .map(|value| LaunchCandidate {
                    id: LaunchCandidateId(format!("start-{value}")),
                    action: kind(value).1,
                    target: LaunchTarget::RelativePath(path(value)),
                    supported_platforms: vec![InstallationPlatform::Windows],
                    confidence: InferenceConfidence::Medium,
                    reason_codes: vec!["fixture".to_owned()],
                })
                .collect(),
            package_inspection: package.then(package_inspection),
        };
        let status = review_status(&detection, &overrides, InstallationPlatform::Windows);
        Installation {
            id: InstallationId("installation-review".to_owned()),
            scan_root_id: None,
            root_path: "/synthetic/works".to_owned(),
            platform: InstallationPlatform::Windows,
            status,
            detection,
            overrides,
            discovered_at: "2026-12-08T00:00:00Z".to_owned(),
            updated_at: "2026-12-08T00:00:00Z".to_owned(),
        }
    }

    fn reviewed_as(identity: ManualCatalogIdentity) -> InstallationOverrides {
        InstallationOverrides {
            catalog_identity: Some(identity),
            reviewed_at: Some("2026-12-08T00:01:00Z".to_owned()),
            ..InstallationOverrides::default()
        }
    }

    /// What Edit details sends for an installed archive: the identity and no
    /// start choice, since the package names the start file.
    fn edit_details(identity: Option<ManualCatalogIdentity>) -> InstallationReviewRequest {
        InstallationReviewRequest {
            installation_id: InstallationId("installation-review".to_owned()),
            catalog_identity: identity,
            custom_title: None,
            preferred_action: None,
            content_items: Vec::new(),
        }
    }

    #[test]
    fn saving_an_identity_readies_a_package_held_in_review_for_want_of_one() {
        for identity in [
            ManualCatalogIdentity::Unidentified,
            ManualCatalogIdentity::CatalogWork {
                work_code: "RJ09999999".to_owned(),
            },
        ] {
            let held = unmatched(
                &["sample-work.zip"],
                1,
                InstallationStatus::NeedsReview,
                true,
                reviewed_as(ManualCatalogIdentity::Unidentified),
            );
            assert_eq!(held.status, InstallationStatus::NeedsReview);
            let (service, store) = service_for(held);

            let saved = service
                .save(
                    edit_details(Some(identity.clone())),
                    "2026-12-08T00:02:00Z".to_owned(),
                )
                .expect("save review");

            assert_eq!(saved.status, InstallationStatus::Ready, "{identity:?}");
            assert_eq!(saved.detection.suggested_status, InstallationStatus::Ready);
            assert_eq!(saved.overrides.catalog_identity, Some(identity));
            assert_eq!(*store.detection_writes.lock().expect("writes"), 1);
        }
    }

    /// A set of two volumes as stored before 2026-12-08: in review, its
    /// detection the scan's view of the set, or, without a scan session, a
    /// refresh of unpacked files that happen to be two archives.
    fn volume_set(scan_session: Option<&str>, detected: bool) -> Installation {
        let volumes = ["sample-work.part1.rar", "sample-work.part2.rar"];
        let mut installation = unmatched(
            &volumes,
            0,
            InstallationStatus::NeedsReview,
            true,
            if detected {
                InstallationOverrides {
                    reviewed_at: Some("2026-12-08T00:01:00Z".to_owned()),
                    ..InstallationOverrides::default()
                }
            } else {
                reviewed_as(ManualCatalogIdentity::Unidentified)
            },
        );
        let detection = &mut installation.detection;
        detection.source_scan_session_id = scan_session.map(|id| ScanSessionId(id.to_owned()));
        if detected {
            detection.catalog_identity = Some(CatalogIdentity {
                work_code: "RJ09999999".to_owned(),
                confidence: ScanMatchConfidence::Strong,
                reason_codes: vec!["code_in_filename".to_owned()],
            });
        }
        let inspection = detection
            .package_inspection
            .as_mut()
            .expect("package inspection");
        inspection.source_set = Some(PackageSourceSet {
            kind: PackageSourceSetKind::MultipartRar,
            volumes: volumes
                .iter()
                .map(|volume| SourceArtifact {
                    relative_path: path(volume),
                    ..inspection.source.clone()
                })
                .collect(),
        });
        installation.status = review_status(
            &installation.detection,
            &installation.overrides,
            installation.platform,
        );
        assert_eq!(installation.status, InstallationStatus::NeedsReview);
        installation
    }

    #[test]
    fn saving_readies_a_set_of_volumes_held_in_review_since_its_scan() {
        for (detected, identity) in [
            (false, Some(ManualCatalogIdentity::Unidentified)),
            (true, None),
        ] {
            let (service, store) = service_for(volume_set(Some("session-1"), detected));

            let saved = service
                .save(edit_details(identity), "2026-12-08T00:02:00Z".to_owned())
                .expect("save review");

            assert_eq!(saved.status, InstallationStatus::Ready, "{detected}");
            assert_eq!(saved.detection.suggested_status, InstallationStatus::Ready);
            assert_eq!(*store.detection_writes.lock().expect("writes"), 1);
        }
    }

    #[test]
    fn a_refresh_that_found_nothing_to_start_keeps_the_package_in_review() {
        for detected in [false, true] {
            let (service, store) = service_for(volume_set(None, detected));

            let saved = service
                .save(
                    edit_details((!detected).then_some(ManualCatalogIdentity::Unidentified)),
                    "2026-12-08T00:02:00Z".to_owned(),
                )
                .expect("save review");

            assert_eq!(saved.status, InstallationStatus::NeedsReview, "{detected}");
            assert_eq!(*store.detection_writes.lock().expect("writes"), 0);
        }
    }

    #[test]
    fn a_set_of_volumes_without_any_identity_stays_in_review() {
        let mut installation = volume_set(Some("session-1"), false);
        installation.overrides = InstallationOverrides::default();
        let (service, store) = service_for(installation);

        let saved = service
            .save(edit_details(None), "2026-12-08T00:02:00Z".to_owned())
            .expect("save review");

        assert_eq!(saved.status, InstallationStatus::NeedsReview);
        assert_eq!(*store.detection_writes.lock().expect("writes"), 0);
    }

    #[test]
    fn saving_never_lowers_what_a_refresh_of_an_unpacked_package_suggested() {
        let (service, store) = service_for(unmatched(
            &["Work/Config.exe", "Work/Game.exe"],
            2,
            InstallationStatus::Ready,
            true,
            reviewed_as(ManualCatalogIdentity::Unidentified),
        ));

        let saved = service
            .save(
                edit_details(Some(ManualCatalogIdentity::Unidentified)),
                "2026-12-08T00:02:00Z".to_owned(),
            )
            .expect("save review");

        assert_eq!(saved.status, InstallationStatus::Ready);
        assert_eq!(*store.detection_writes.lock().expect("writes"), 0);
    }

    #[test]
    fn a_package_saved_without_any_identity_stays_in_review() {
        let (service, store) = service_for(unmatched(
            &["sample-work.zip"],
            1,
            InstallationStatus::NeedsReview,
            true,
            InstallationOverrides::default(),
        ));

        let saved = service
            .save(edit_details(None), "2026-12-08T00:02:00Z".to_owned())
            .expect("save review");

        assert_eq!(saved.status, InstallationStatus::NeedsReview);
        assert_eq!(*store.detection_writes.lock().expect("writes"), 0);
    }

    #[test]
    fn a_folder_keeps_its_suggestion_when_an_identity_is_saved() {
        let (service, store) = service_for(unmatched(
            &["Game.exe"],
            1,
            InstallationStatus::NeedsReview,
            false,
            InstallationOverrides::default(),
        ));

        let saved = service
            .save(
                edit_details(Some(ManualCatalogIdentity::Unidentified)),
                "2026-12-08T00:02:00Z".to_owned(),
            )
            .expect("save review");

        assert_eq!(saved.status, InstallationStatus::NeedsReview);
        assert_eq!(
            saved.detection.suggested_status,
            InstallationStatus::NeedsReview
        );
        assert_eq!(*store.detection_writes.lock().expect("writes"), 0);
    }

    #[test]
    fn review_validates_and_canonicalizes_manual_catalog_identity() {
        let service = service();
        let saved = service
            .save(
                InstallationReviewRequest {
                    installation_id: InstallationId("installation-review".to_owned()),
                    catalog_identity: Some(ManualCatalogIdentity::CatalogWork {
                        work_code: "  rj09999999 ".to_owned(),
                    }),
                    custom_title: Some("  My library title  ".to_owned()),
                    preferred_action: None,
                    content_items: Vec::new(),
                },
                "2026-08-07T01:00:00Z".to_owned(),
            )
            .expect("save review");

        assert_eq!(
            saved.overrides.catalog_identity,
            Some(ManualCatalogIdentity::CatalogWork {
                work_code: "RJ09999999".to_owned()
            })
        );
        assert_eq!(
            saved.overrides.custom_title.as_deref(),
            Some("My library title")
        );
        assert_eq!(
            saved.overrides.reviewed_at.as_deref(),
            Some("2026-08-07T01:00:00Z")
        );
        assert_eq!(saved.updated_at, "2026-08-07T01:00:00Z");
    }

    #[test]
    fn review_rejects_a_manual_catalog_identity_that_does_not_exist() {
        let service = service();
        let result = service.save(
            InstallationReviewRequest {
                installation_id: InstallationId("installation-review".to_owned()),
                catalog_identity: Some(ManualCatalogIdentity::CatalogWork {
                    work_code: "RJ00000001".to_owned(),
                }),
                custom_title: None,
                preferred_action: None,
                content_items: Vec::new(),
            },
            "2026-08-07T01:00:00Z".to_owned(),
        );

        assert!(matches!(
            result,
            Err(InstallationReviewError::CatalogWorkNotFound(code)) if code == "RJ00000001"
        ));
    }

    fn start(value: &str) -> ManualLaunchSelection {
        ManualLaunchSelection {
            action: LaunchActionKind::LaunchExecutable,
            target: LaunchTarget::RelativePath(path(value)),
            chosen_by: StartChooser::Launcher,
        }
    }

    fn choosing(selection: Option<ManualLaunchSelection>) -> InstallationReviewRequest {
        InstallationReviewRequest {
            preferred_action: selection,
            ..edit_details(Some(ManualCatalogIdentity::Unidentified))
        }
    }

    #[test]
    fn a_folders_start_is_the_players_unless_it_is_the_launchers_own_pick() {
        let (service, _) = service_for(unmatched(
            &["Game.exe", "Tool.exe"],
            2,
            InstallationStatus::NeedsReview,
            false,
            InstallationOverrides::default(),
        ));
        let mut claimed = start("Game.exe");
        claimed.chosen_by = StartChooser::Player;

        let picked = service
            .save(choosing(Some(claimed)), "2026-12-11T00:01:00Z".to_owned())
            .expect("save the launcher's pick");
        assert_eq!(
            picked
                .overrides
                .preferred_action
                .map(|start| start.chosen_by),
            Some(StartChooser::Launcher)
        );

        let chosen = service
            .save(
                choosing(Some(start("Tool.exe"))),
                "2026-12-11T00:02:00Z".to_owned(),
            )
            .expect("save the player's choice");
        assert_eq!(
            chosen
                .overrides
                .preferred_action
                .map(|start| start.chosen_by),
            Some(StartChooser::Player)
        );

        let kept = service
            .save(
                choosing(Some(start("Tool.exe"))),
                "2026-12-11T00:03:00Z".to_owned(),
            )
            .expect("save it again");
        assert_eq!(
            kept.overrides.preferred_action.map(|start| start.chosen_by),
            Some(StartChooser::Player)
        );
    }

    #[test]
    fn an_unpacked_archive_takes_one_of_its_programs_as_the_players_choice() {
        let (service, _) = service_for(unmatched(
            &["sample-work.zip"],
            1,
            InstallationStatus::Ready,
            true,
            reviewed_as(ManualCatalogIdentity::Unidentified),
        ));

        let chosen = service
            .save(
                choosing(Some(start("Game/Other.exe"))),
                "2026-12-11T00:01:00Z".to_owned(),
            )
            .expect("save the player's choice");
        assert_eq!(chosen.status, InstallationStatus::Ready);
        assert_eq!(
            chosen.overrides.preferred_action,
            Some(ManualLaunchSelection {
                chosen_by: StartChooser::Player,
                ..start("Game/Other.exe")
            })
        );

        let cleared = service
            .save(choosing(None), "2026-12-11T00:02:00Z".to_owned())
            .expect("leave the start to Play");
        assert_eq!(cleared.overrides.preferred_action, None);

        for refused in [
            start("Manual.pdf"),
            ManualLaunchSelection {
                action: LaunchActionKind::OpenArchive,
                ..start("Game/Other.exe")
            },
            ManualLaunchSelection {
                target: LaunchTarget::InstallationRoot,
                ..start("Game/Other.exe")
            },
        ] {
            assert!(matches!(
                service.save(choosing(Some(refused)), "2026-12-11T00:03:00Z".to_owned()),
                Err(InstallationReviewError::InvalidStartProgram)
            ));
        }
    }
}
