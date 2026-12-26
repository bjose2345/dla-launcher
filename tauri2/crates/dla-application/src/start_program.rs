//! What Play starts for an installation (ADR 0095), the one rule launch,
//! fixes, maintenance and the screens read, and the programs a work offers
//! in its place.

use std::collections::BTreeSet;

use dla_detection::{RankedPackageProgram, rank_package_programs};
use dla_domain::{
    CatalogRomContents,
    installation::{
        Installation, InstallationPlatform, LaunchActionKind, LaunchTarget, MediaType,
        RelativePath, StartChooser,
    },
    package::PreparedPackageInstallation,
    start_correction::usable_start_program,
};
use serde::Serialize;

use crate::launch::{FixAtStart, LaunchError};

/// The files of an installed game, as Play needs them.
pub trait StartFiles: Send + Sync {
    /// The program a published correction names for `work` in the game at
    /// `root`, when one fits it. A correction never blocks a start.
    fn corrected(&self, work: &str, root: &str) -> Option<RelativePath>;

    /// Whether `path` is a regular file inside `root`, with no link on the
    /// way.
    fn is_file(&self, root: &str, path: &RelativePath) -> bool;

    /// Whether `path` carries the seller's activation layer (ADR 0092). A
    /// file that cannot be read does not.
    fn marked(&self, root: &str, path: &RelativePath) -> bool;
}

/// Why Play starts the program it starts, highest first.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StartSource {
    Player,
    /// The program an applied fix wrote.
    Fix,
    /// A published correction.
    Correction,
    /// The program the package names, or the launcher's pick when the work
    /// was added.
    Installed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EffectiveStart {
    pub root: String,
    pub action: LaunchActionKind,
    pub path: RelativePath,
    pub supported_platforms: Vec<InstallationPlatform>,
    pub expected_sha256: Option<String>,
    pub source: StartSource,
}

/// What Play starts. For a work unpacked from an archive: the player's own
/// choice, else the one program an applied fix wrote, else a published
/// correction that fits, else the program the package names. For a work
/// added as a folder: the player's own choice, else a correction, else the
/// launcher's pick. A correction never moves Play from a program with the
/// seller's activation layer to one without it.
pub fn effective_start(
    installation: &Installation,
    prepared: Option<&PreparedPackageInstallation>,
    fix: &FixAtStart,
    files: Option<&dyn StartFiles>,
) -> Result<EffectiveStart, LaunchError> {
    let chosen = installation
        .overrides
        .preferred_action
        .as_ref()
        .filter(|selection| selection.chosen_by == StartChooser::Player);
    let work = installation.effective_catalog_work_code();

    if let Some(prepared) = prepared {
        let root = prepared.destination_root.as_str();
        let installed = prepared.preferred_action.as_ref();
        let written = match fix {
            FixAtStart::Changing => return Err(LaunchError::FixChanging),
            FixAtStart::AddonChanging => return Err(LaunchError::AddonChanging),
            FixAtStart::Applied { written } => written.as_slice(),
            FixAtStart::None => &[],
        };
        let is_file = |path: &RelativePath| files.is_none_or(|files| files.is_file(root, path));
        let player = chosen
            .filter(|selection| selection.action == LaunchActionKind::LaunchExecutable)
            .and_then(|selection| match &selection.target {
                LaunchTarget::RelativePath(path) => Some(path),
                LaunchTarget::InstallationRoot => None,
            })
            .filter(|path| usable_start_program(path) && is_file(path));
        let (path, source) = if let Some(path) = player {
            (path.clone(), StartSource::Player)
        } else if let Some(path) = fix_program(written) {
            (path, StartSource::Fix)
        } else if let Some(path) =
            work.and_then(|work| files?.corrected(work, root))
                .filter(|path| {
                    correction_allowed(
                        files,
                        root,
                        installed.map(|action| &action.relative_path),
                        path,
                    )
                })
        {
            (path, StartSource::Correction)
        } else {
            let action = installed.ok_or(LaunchError::MissingAction)?;
            if action.action != LaunchActionKind::LaunchExecutable {
                return Err(LaunchError::UnsupportedAction);
            }
            (action.relative_path.clone(), StartSource::Installed)
        };
        let same = |other: &RelativePath| other.as_str().eq_ignore_ascii_case(path.as_str());
        let expected_sha256 = written
            .iter()
            .find(|(written, _)| *written == path)
            .map(|(_, sha256)| sha256.clone())
            .or_else(|| {
                installed
                    .filter(|action| action.relative_path == path)
                    .and_then(|action| action.expected_sha256.clone())
            })
            .or_else(|| {
                installation
                    .detection
                    .package_inspection
                    .as_ref()?
                    .classification
                    .launch_candidates
                    .iter()
                    .find(|candidate| candidate.relative_path == path)?
                    .expected_sha256
                    .clone()
            });
        let supported_platforms = installed
            .filter(|action| same(&action.relative_path))
            .map(|action| action.supported_platforms.clone())
            .unwrap_or_else(|| vec![InstallationPlatform::Windows]);
        return Ok(EffectiveStart {
            root: root.to_owned(),
            action: LaunchActionKind::LaunchExecutable,
            path,
            supported_platforms,
            expected_sha256,
            source,
        });
    }

    let root = installation.root_path.as_str();
    let selected = installation
        .overrides
        .preferred_action
        .as_ref()
        .ok_or(LaunchError::MissingAction)?;
    let saved = match &selected.target {
        LaunchTarget::RelativePath(target) => Some(target),
        LaunchTarget::InstallationRoot => None,
    };
    if chosen.is_none()
        && let Some(path) = work
            .and_then(|work| files?.corrected(work, root))
            .filter(|path| correction_allowed(files, root, saved, path))
    {
        return Ok(EffectiveStart {
            root: root.to_owned(),
            action: LaunchActionKind::LaunchExecutable,
            path,
            supported_platforms: vec![InstallationPlatform::Windows],
            expected_sha256: None,
            source: StartSource::Correction,
        });
    }
    if selected.action != LaunchActionKind::LaunchExecutable {
        return Err(LaunchError::UnsupportedAction);
    }
    let target = saved.ok_or(LaunchError::InvalidTarget)?;
    installation
        .detection
        .content_items
        .iter()
        .find(|item| item.relative_path == *target)
        .filter(|item| item.media_type == MediaType::Executable)
        .ok_or(LaunchError::MissingContentTarget)?;
    if installation
        .overrides
        .content_items
        .iter()
        .any(|item| item.relative_path == *target && item.ignored)
    {
        return Err(LaunchError::IgnoredTarget);
    }
    let supported_platforms = installation
        .detection
        .launch_candidates
        .iter()
        .find(|candidate| {
            candidate.action == selected.action && candidate.target == selected.target
        })
        .map(|candidate| candidate.supported_platforms.clone())
        .unwrap_or_else(|| {
            if target.as_str().to_ascii_lowercase().ends_with(".exe") {
                vec![InstallationPlatform::Windows]
            } else {
                vec![installation.platform]
            }
        });
    Ok(EffectiveStart {
        root: root.to_owned(),
        action: selected.action,
        path: target.clone(),
        supported_platforms,
        expected_sha256: None,
        source: match selected.chosen_by {
            StartChooser::Player => StartSource::Player,
            StartChooser::Launcher => StartSource::Installed,
        },
    })
}

/// The program an applied fix starts while it is applied: of the files it
/// wrote, exactly one is a usable program without a tool's name.
pub(crate) fn fix_program(written: &[(RelativePath, String)]) -> Option<RelativePath> {
    let ranking = rank_package_programs(written.iter().map(|(path, _)| path), None);
    let mut programs = ranking
        .programs
        .into_iter()
        .filter(|program| usable_start_program(&program.relative_path) && !helper_like(program));
    let program = programs.next()?;
    programs.next().is_none().then_some(program.relative_path)
}

fn correction_allowed(
    files: Option<&dyn StartFiles>,
    root: &str,
    installed: Option<&RelativePath>,
    corrected: &RelativePath,
) -> bool {
    let Some(files) = files else {
        return true;
    };
    !installed.is_some_and(|installed| files.marked(root, installed))
        || files.marked(root, corrected)
}

pub(crate) fn helper_like(program: &RankedPackageProgram) -> bool {
    program
        .reason_codes
        .iter()
        .any(|code| code == "helper_like_name")
}

/// The Windows programs of an installation in the order Play would try
/// them (ADR 0016), from the lists of its files the library keeps: for a
/// work unpacked from an archive, the catalog's file records of that
/// archive with the programs its inspection and its package named; for a
/// work added as a folder, the files its scan found. The files an applied
/// fix wrote are added. The folder itself is never walked.
pub fn installation_programs(
    installation: &Installation,
    prepared: Option<&PreparedPackageInstallation>,
    fix: &FixAtStart,
    catalog: Option<&CatalogRomContents>,
) -> Vec<RankedPackageProgram> {
    let mut paths = BTreeSet::new();
    match prepared {
        Some(prepared) => {
            let inspection = installation.detection.package_inspection.as_ref();
            // An installer unpacked in its own place leaves files the
            // archive's records do not list.
            let listed = catalog.filter(|_| prepared.inner_unpack.is_none());
            paths.extend(
                listed
                    .iter()
                    .flat_map(|contents| &contents.entries)
                    .filter(|entry| !entry.is_directory)
                    .filter_map(|entry| RelativePath::parse(entry.path.replace('\\', "/")).ok()),
            );
            paths.extend(inspection.into_iter().flat_map(|inspection| {
                inspection
                    .classification
                    .launch_candidates
                    .iter()
                    .map(|candidate| candidate.relative_path.clone())
            }));
            paths.extend(
                prepared
                    .preferred_action
                    .iter()
                    .map(|action| action.relative_path.clone()),
            );
        }
        None => paths.extend(
            installation
                .detection
                .content_items
                .iter()
                .filter(|item| item.media_type == MediaType::Executable)
                .map(|item| item.relative_path.clone()),
        ),
    }
    if let FixAtStart::Applied { written } = fix {
        paths.extend(written.iter().map(|(path, _)| path.clone()));
    }
    rank_package_programs(&paths, None)
        .programs
        .into_iter()
        .filter(|program| usable_start_program(&program.relative_path))
        .collect()
}

/// How a program is named to the player: its file name, with its folder
/// only when another of `all` has the same file name.
pub fn program_label(path: &RelativePath, all: &[RelativePath]) -> String {
    let name = |path: &RelativePath| {
        path.as_str()
            .rsplit('/')
            .next()
            .unwrap_or(path.as_str())
            .to_owned()
    };
    let own = name(path);
    let clash = all
        .iter()
        .any(|other| other != path && name(other).eq_ignore_ascii_case(&own));
    if clash { path.to_string() } else { own }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeSet;

    use dla_domain::{
        installation::{
            CatalogIdentity, InferenceConfidence, InstallationDetection, InstallationId,
            InstallationOverrides, InstallationStatus, ManualLaunchSelection,
        },
        package::{
            ArchiveFormat, ArchiveRetentionPolicy, InstallPlan, PackageClassification,
            PackageContentKind, PackageInspection, PackageLaunchCandidate, PackageSafety,
            PackageSourceSet, PackageSourceSetKind, SourceArtifact, SourceArtifactKind,
        },
        scanner::{ScanEntryId, ScanMatchConfidence},
    };

    use super::*;

    pub(crate) fn path(value: &str) -> RelativePath {
        RelativePath::parse(value).expect("fixture path")
    }

    pub(crate) fn player(value: &str) -> ManualLaunchSelection {
        ManualLaunchSelection {
            action: LaunchActionKind::LaunchExecutable,
            target: LaunchTarget::RelativePath(path(value)),
            chosen_by: StartChooser::Player,
        }
    }

    fn candidate(value: &str) -> PackageLaunchCandidate {
        PackageLaunchCandidate {
            action: LaunchActionKind::LaunchExecutable,
            relative_path: path(value),
            supported_platforms: vec![InstallationPlatform::Windows],
            confidence: InferenceConfidence::High,
            reason_codes: vec!["fixture".to_owned()],
            expected_sha256: Some(format!("sha-{value}")),
        }
    }

    /// A work unpacked from an archive whose inspection offered `programs`,
    /// the package naming the first.
    pub(crate) fn archive(programs: &[&str]) -> (Installation, PreparedPackageInstallation) {
        let installation = Installation {
            id: InstallationId("installation-1".to_owned()),
            scan_root_id: None,
            root_path: "/library/source".to_owned(),
            platform: InstallationPlatform::Windows,
            status: InstallationStatus::Ready,
            detection: InstallationDetection {
                source_scan_session_id: None,
                catalog_identity: Some(CatalogIdentity {
                    work_code: "RJ00000001".to_owned(),
                    confidence: ScanMatchConfidence::Exact,
                    reason_codes: vec!["archive_sha256_match".to_owned()],
                }),
                suggested_status: InstallationStatus::Ready,
                content_items: Vec::new(),
                launch_candidates: Vec::new(),
                package_inspection: Some(PackageInspection {
                    source: SourceArtifact {
                        scan_entry_id: ScanEntryId("entry-archive".to_owned()),
                        kind: SourceArtifactKind::Archive,
                        relative_path: path("RJ00000001.zip"),
                        size_bytes: Some(40),
                        sha256: None,
                    },
                    source_set: None,
                    catalog_release: None,
                    format: ArchiveFormat::Zip,
                    safety: PackageSafety::Safe,
                    entry_count: programs.len() as u64,
                    file_count: programs.len() as u64,
                    directory_count: 0,
                    total_compressed_bytes: 40,
                    total_uncompressed_bytes: 40,
                    common_root: None,
                    issues: Vec::new(),
                    classification: PackageClassification {
                        content_kind: PackageContentKind::WindowsGame,
                        engine: None,
                        platform: InstallationPlatform::Windows,
                        confidence: InferenceConfidence::High,
                        reason_codes: vec!["fixture".to_owned()],
                        content_root: None,
                        launch_candidates: programs.iter().map(|value| candidate(value)).collect(),
                    },
                    install_plan: InstallPlan {
                        requires_extraction: true,
                        content_root: None,
                        preferred_action: None,
                        archive_retention: ArchiveRetentionPolicy::Keep,
                    },
                    inspected_at: "2026-12-11T00:00:00Z".to_owned(),
                }),
            },
            overrides: InstallationOverrides {
                reviewed_at: Some("2026-12-11T00:00:00Z".to_owned()),
                ..InstallationOverrides::default()
            },
            discovered_at: "2026-12-11T00:00:00Z".to_owned(),
            updated_at: "2026-12-11T00:00:00Z".to_owned(),
        };
        let prepared = PreparedPackageInstallation {
            installation_id: installation.id.clone(),
            destination_root: "/library/prepared".to_owned(),
            content_root: None,
            preferred_action: programs.first().map(|value| candidate(value)),
            source_set: PackageSourceSet {
                kind: PackageSourceSetKind::SingleArchive,
                volumes: Vec::new(),
            },
            archive_retention: ArchiveRetentionPolicy::Keep,
            sources_deleted: false,
            source_cleanup_error: None,
            installed_file_count: programs.len() as u64,
            installed_bytes: 40,
            prepared_at: "2026-12-11T00:00:00Z".to_owned(),
            version: None,
            inner_unpack: None,
        };
        (installation, prepared)
    }

    /// A game on disk: its files, the ones with the seller's activation
    /// layer, and the program a published correction names.
    #[derive(Default)]
    pub(crate) struct Files {
        pub present: BTreeSet<String>,
        pub marked: BTreeSet<String>,
        pub corrected: Option<RelativePath>,
    }

    impl Files {
        pub(crate) fn of(present: &[&str]) -> Self {
            Self {
                present: present.iter().map(|value| (*value).to_owned()).collect(),
                ..Self::default()
            }
        }
    }

    impl StartFiles for Files {
        fn corrected(&self, work: &str, _root: &str) -> Option<RelativePath> {
            assert_eq!(work, "RJ00000001");
            self.corrected.clone()
        }

        fn is_file(&self, _root: &str, path: &RelativePath) -> bool {
            self.present.contains(path.as_str())
        }

        fn marked(&self, _root: &str, path: &RelativePath) -> bool {
            self.marked.contains(path.as_str())
        }
    }

    fn applied(written: &[&str]) -> FixAtStart {
        FixAtStart::Applied {
            written: written
                .iter()
                .map(|value| (path(value), format!("fix-{value}")))
                .collect(),
        }
    }

    fn started(
        installation: &Installation,
        prepared: Option<&PreparedPackageInstallation>,
        fix: &FixAtStart,
        files: &Files,
    ) -> (String, StartSource) {
        let start = effective_start(installation, prepared, fix, Some(files)).expect("start");
        (start.path.to_string(), start.source)
    }

    #[test]
    fn an_archives_start_is_the_players_then_the_fixs_then_a_correction_then_the_packages() {
        let (mut installation, prepared) = archive(&["Game/Game.exe", "Game/Other.exe"]);
        let mut files = Files::of(&[
            "Game/Game.exe",
            "Game/Other.exe",
            "Game/Fixed.exe",
            "Game/Corrected.exe",
        ]);
        files.corrected = Some(path("Game/Corrected.exe"));
        let fix = applied(&["Game/Fixed.exe", "Game/data.pak"]);
        installation.overrides.preferred_action = Some(player("Game/Other.exe"));

        assert_eq!(
            started(&installation, Some(&prepared), &fix, &files),
            ("Game/Other.exe".to_owned(), StartSource::Player)
        );
        // A choice whose file is gone is passed over.
        files.present.remove("Game/Other.exe");
        assert_eq!(
            started(&installation, Some(&prepared), &fix, &files),
            ("Game/Fixed.exe".to_owned(), StartSource::Fix)
        );
        installation.overrides.preferred_action = None;
        assert_eq!(
            started(&installation, Some(&prepared), &fix, &files),
            ("Game/Fixed.exe".to_owned(), StartSource::Fix)
        );
        assert_eq!(
            started(&installation, Some(&prepared), &FixAtStart::None, &files),
            ("Game/Corrected.exe".to_owned(), StartSource::Correction)
        );
        files.corrected = None;
        assert_eq!(
            started(&installation, Some(&prepared), &FixAtStart::None, &files),
            ("Game/Game.exe".to_owned(), StartSource::Installed)
        );
    }

    #[test]
    fn a_fix_starts_its_program_only_when_it_wrote_exactly_one() {
        let (installation, prepared) = archive(&["Game/Game.exe"]);
        let files = Files::of(&["Game/Game.exe"]);
        for written in [
            &["Game/One.exe", "Game/Two.exe"][..],
            &["Game/config.exe", "Game/data.pak"][..],
            &["Game/data.pak"][..],
            &[][..],
        ] {
            assert_eq!(
                started(&installation, Some(&prepared), &applied(written), &files),
                ("Game/Game.exe".to_owned(), StartSource::Installed),
                "{written:?}"
            );
        }
        // A fix that replaced the package's own program starts it with the
        // hash the fix wrote.
        let start = effective_start(
            &installation,
            Some(&prepared),
            &applied(&["Game/Game.exe"]),
            Some(&files),
        )
        .expect("start");
        assert_eq!(start.source, StartSource::Fix);
        assert_eq!(start.expected_sha256.as_deref(), Some("fix-Game/Game.exe"));
        assert!(matches!(
            effective_start(
                &installation,
                Some(&prepared),
                &FixAtStart::Changing,
                Some(&files)
            ),
            Err(LaunchError::FixChanging)
        ));
    }

    #[test]
    fn a_correction_never_moves_play_off_a_program_with_the_activation_layer() {
        let (installation, prepared) = archive(&["Game/Game.exe"]);
        let mut files = Files::of(&["Game/Game.exe", "Game/Corrected.exe"]);
        files.corrected = Some(path("Game/Corrected.exe"));
        files.marked.insert("Game/Game.exe".to_owned());
        assert_eq!(
            started(&installation, Some(&prepared), &FixAtStart::None, &files),
            ("Game/Game.exe".to_owned(), StartSource::Installed)
        );
        files.marked.insert("Game/Corrected.exe".to_owned());
        assert_eq!(
            started(&installation, Some(&prepared), &FixAtStart::None, &files),
            ("Game/Corrected.exe".to_owned(), StartSource::Correction)
        );
    }

    #[test]
    fn a_folders_start_is_the_players_then_a_correction_then_the_launchers_pick() {
        let (mut installation, _) = archive(&[]);
        installation.detection.package_inspection = None;
        installation.detection.content_items = ["Game.exe", "Other.exe"]
            .iter()
            .map(|value| dla_domain::installation::ContentItem {
                relative_path: path(value),
                path_key: value.to_lowercase(),
                media_type: MediaType::Executable,
                size_bytes: Some(1),
                modified_at: None,
                confidence: InferenceConfidence::High,
                reason_codes: vec!["fixture".to_owned()],
            })
            .collect();
        let mut files = Files::of(&["Game.exe", "Other.exe", "Corrected.exe"]);
        files.corrected = Some(path("Corrected.exe"));
        let mut launchers = player("Game.exe");
        launchers.chosen_by = StartChooser::Launcher;

        installation.overrides.preferred_action = Some(player("Other.exe"));
        assert_eq!(
            started(&installation, None, &FixAtStart::None, &files),
            ("Other.exe".to_owned(), StartSource::Player)
        );
        installation.overrides.preferred_action = Some(launchers);
        assert_eq!(
            started(&installation, None, &FixAtStart::None, &files),
            ("Corrected.exe".to_owned(), StartSource::Correction)
        );
        files.corrected = None;
        assert_eq!(
            started(&installation, None, &FixAtStart::None, &files),
            ("Game.exe".to_owned(), StartSource::Installed)
        );
    }

    #[test]
    fn programs_are_named_by_file_name_and_by_folder_only_when_two_names_clash() {
        let all = [
            path("Game/Game.exe"),
            path("Tools/Game.exe"),
            path("Start.exe"),
        ];
        assert_eq!(program_label(&all[0], &all), "Game/Game.exe");
        assert_eq!(program_label(&all[2], &all), "Start.exe");
    }
}
