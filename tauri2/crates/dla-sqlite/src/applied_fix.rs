//! The fixes applied to installations (ADR 0094), with the user-owned
//! library state.

use dla_application::{
    fixes::{AppliedFixStore, FixError},
    launch::{FixAtStart, LaunchError, StartFixes},
    media::{ChangingFixes, MediaError},
};
use dla_domain::{
    fix::{
        AppliedFix, AppliedFixFile, AppliedFixState, FileHash, FixFileChange, FixLetter,
        fix_of_installed_package,
    },
    installation::{InstallationId, RelativePath},
    package::GameVersion,
};
use rusqlite::{Connection, OptionalExtension, Row, params, types::Type};

use crate::{SqliteLibraryStore, installation::drop_players_start};

/// The game starting or running, or one of its media open.
pub(crate) const IN_PLAY: &str = "EXISTS(
        SELECT 1 FROM library_launch_activity
        WHERE installation_id = ?1 AND status IN ('starting', 'running', 'stopping')
    ) OR EXISTS(
        SELECT 1 FROM library_media_session
        WHERE installation_id = ?1 AND status IN ('active', 'paused')
    )";

/// An add-on going into or out of the game (ADR 0120).
const ADDON_CHANGING: &str = "EXISTS(
        SELECT 1 FROM library_addon_layer
        WHERE base_installation_id = ?1 AND state IN ('applying', 'undoing')
    )";

/// A fix being applied or undone, or an add-on (ADR 0120) going into or out
/// of the game: of the two works, neither may be changed meanwhile.
pub(crate) const FIX_CHANGING: &str = "EXISTS(
        SELECT 1 FROM library_applied_fix
        WHERE installation_id = ?1 AND state IN ('applying', 'undoing')
    ) OR EXISTS(
        SELECT 1 FROM library_addon_layer
        WHERE (base_installation_id = ?1 OR addon_installation_id = ?1)
          AND state IN ('applying', 'undoing')
    )";

const SELECT_FIX: &str = "SELECT installation_id, operation_id, work_code, version_day, letter,
        zip_sha256, base, state, started_at, applied_at, package_prepared_at
     FROM library_applied_fix";

impl AppliedFixStore for SqliteLibraryStore {
    fn read_applied_fix(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Option<AppliedFix>, FixError> {
        self.with_connection(|connection| {
            let fix = connection
                .prepare_cached(&format!("{SELECT_FIX} WHERE installation_id = ?1"))?
                .query_row([&installation_id.0], fix_from_row)
                .optional()?;
            fix.map(|fix| with_files(connection, fix)).transpose()
        })
        .map_err(FixError::store)
    }

    fn list_applied_fixes(&self) -> Result<Vec<AppliedFix>, FixError> {
        self.with_connection(|connection| {
            let fixes = connection
                .prepare_cached(&format!("{SELECT_FIX} ORDER BY installation_id"))?
                .query_map([], fix_from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            fixes
                .into_iter()
                .map(|fix| with_files(connection, fix))
                .collect()
        })
        .map_err(FixError::store)
    }

    fn begin_applied_fix(&self, fix: &AppliedFix) -> Result<(), FixError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            transaction.execute(
                "INSERT INTO library_applied_fix
                 (installation_id, operation_id, work_code, version_day, letter, zip_sha256,
                  base, state, started_at, applied_at, package_prepared_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    fix.installation_id.0,
                    fix.operation_id,
                    fix.work,
                    fix.day,
                    fix.letter.to_string(),
                    fix.zip_sha256,
                    fix.base.as_ref().map(RelativePath::as_str),
                    state_text(fix.state),
                    fix.started_at,
                    fix.applied_at,
                    fix.package_prepared_at,
                ],
            )?;
            for (position, file) in fix.files.iter().enumerate() {
                let (change, slot, written, original) = match &file.change {
                    FixFileChange::Folder => ("folder", None, None, None),
                    FixFileChange::Added { slot, written } => {
                        ("added", Some(*slot), Some(written), None)
                    }
                    FixFileChange::Replaced {
                        slot,
                        written,
                        original,
                    } => ("replaced", Some(*slot), Some(written), Some(original)),
                };
                transaction.execute(
                    "INSERT INTO library_applied_fix_file
                     (installation_id, position, relative_path, change, slot, written_sha256,
                      written_bytes, original_sha256, original_bytes)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        fix.installation_id.0,
                        position as i64,
                        file.path.as_str(),
                        change,
                        slot,
                        written.map(|hash| hash.sha256.as_str()),
                        written.map(|hash| hash.bytes as i64),
                        original.map(|hash| hash.sha256.as_str()),
                        original.map(|hash| hash.bytes as i64),
                    ],
                )?;
            }
            transaction.commit()
        })
        .map_err(FixError::store)
    }

    fn set_applied_fix_state(
        &self,
        installation_id: &InstallationId,
        operation_id: &str,
        state: AppliedFixState,
        applied_at: Option<&str>,
    ) -> Result<(), FixError> {
        self.with_connection(|connection| {
            let changed = connection.execute(
                "UPDATE library_applied_fix SET state = ?3, applied_at = ?4
                 WHERE installation_id = ?1 AND operation_id = ?2",
                params![
                    installation_id.0,
                    operation_id,
                    state_text(state),
                    applied_at
                ],
            )?;
            if changed == 1 {
                Ok(())
            } else {
                Err(rusqlite::Error::QueryReturnedNoRows)
            }
        })
        .map_err(FixError::store)
    }

    fn record_fix_applied(
        &self,
        installation_id: &InstallationId,
        operation_id: &str,
        applied_at: &str,
        drops_players_start: bool,
    ) -> Result<(), FixError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            let changed = transaction.execute(
                "UPDATE library_applied_fix SET state = 'applied', applied_at = ?3
                 WHERE installation_id = ?1 AND operation_id = ?2",
                params![installation_id.0, operation_id, applied_at],
            )?;
            if changed != 1 {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            if drops_players_start {
                drop_players_start(&transaction, installation_id, applied_at)?;
            }
            transaction.commit()
        })
        .map_err(FixError::store)
    }

    fn remove_applied_fix(
        &self,
        installation_id: &InstallationId,
        operation_id: &str,
    ) -> Result<(), FixError> {
        self.with_connection(|connection| {
            connection.execute(
                "DELETE FROM library_applied_fix WHERE installation_id = ?1 AND operation_id = ?2",
                params![installation_id.0, operation_id],
            )
        })
        .map(|_| ())
        .map_err(FixError::store)
    }

    fn installation_in_play(&self, installation_id: &InstallationId) -> Result<bool, FixError> {
        self.with_connection(|connection| {
            connection.query_row(&format!("SELECT {IN_PLAY}"), [&installation_id.0], |row| {
                row.get(0)
            })
        })
        .map_err(FixError::store)
    }
}

impl ChangingFixes for SqliteLibraryStore {
    fn fix_changing(&self, installation_id: &InstallationId) -> Result<bool, MediaError> {
        let (addon, fix) = self
            .with_connection(|connection| {
                connection.query_row(
                    &format!("SELECT {ADDON_CHANGING}, {FIX_CHANGING}"),
                    [&installation_id.0],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
            })
            .map_err(|error| MediaError::Persistence(error.to_string()))?;
        if addon {
            return Err(MediaError::AddonChanging);
        }
        Ok(fix)
    }
}

impl StartFixes for SqliteLibraryStore {
    fn fix_at_start(&self, installation_id: &InstallationId) -> Result<FixAtStart, LaunchError> {
        self.with_connection(|connection| {
            let changing = connection
                .prepare_cached(&format!("SELECT {ADDON_CHANGING}"))?
                .query_row([&installation_id.0], |row| row.get(0))?;
            if changing {
                return Ok(FixAtStart::AddonChanging);
            }
            let state = connection
                .prepare_cached(
                    "SELECT fix.state, fix.version_day, fix.package_prepared_at,
                            package.prepared_at, package.version_day, package.version_number
                     FROM library_applied_fix AS fix
                     LEFT JOIN library_prepared_package AS package
                       ON package.installation_id = fix.installation_id
                     WHERE fix.installation_id = ?1",
                )?
                .query_row([&installation_id.0], |row| {
                    let stated = row
                        .get::<_, Option<String>>(4)?
                        .map(|day| -> rusqlite::Result<GameVersion> {
                            Ok(GameVersion {
                                day,
                                version: row.get(5)?,
                            })
                        })
                        .transpose()?;
                    let applied_to = row.get::<_, Option<String>>(2)?;
                    let fix_day = row.get::<_, String>(1)?;
                    // A fix applied to the release an update replaced: the
                    // installation's files are not its.
                    let other_release =
                        !row.get::<_, Option<String>>(3)?.is_none_or(|prepared_at| {
                            fix_of_installed_package(
                                applied_to.as_deref(),
                                &fix_day,
                                &prepared_at,
                                stated.as_ref(),
                            )
                        });
                    Ok((row.get::<_, String>(0)?, other_release))
                })
                .optional()?;
            match state
                .as_ref()
                .map(|(state, other_release)| (state.as_str(), *other_release))
            {
                None | Some(("applied", true)) => Ok(FixAtStart::None),
                Some(("applied", false)) => {
                    let written = connection
                        .prepare_cached(
                            "SELECT relative_path, written_sha256 FROM library_applied_fix_file
                             WHERE installation_id = ?1 AND change IN ('added', 'replaced')
                             ORDER BY position",
                        )?
                        .query_map([&installation_id.0], |row| {
                            let path = row.get::<_, String>(0)?;
                            let path = RelativePath::parse(&path).map_err(|error| {
                                rusqlite::Error::FromSqlConversionFailure(
                                    0,
                                    Type::Text,
                                    Box::new(error),
                                )
                            })?;
                            Ok((path, row.get::<_, String>(1)?))
                        })?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    Ok(FixAtStart::Applied { written })
                }
                Some(_) => Ok(FixAtStart::Changing),
            }
        })
        .map_err(LaunchError::persistence)
    }
}

fn with_files(connection: &Connection, mut fix: AppliedFix) -> rusqlite::Result<AppliedFix> {
    fix.files = connection
        .prepare_cached(
            "SELECT relative_path, change, slot, written_sha256, written_bytes, original_sha256,
                    original_bytes
             FROM library_applied_fix_file
             WHERE installation_id = ?1
             ORDER BY position",
        )?
        .query_map([&fix.installation_id.0], file_from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(fix)
}

fn fix_from_row(row: &Row<'_>) -> rusqlite::Result<AppliedFix> {
    let letter = row.get::<_, String>(4)?;
    let state = row.get::<_, String>(7)?;
    Ok(AppliedFix {
        installation_id: InstallationId(row.get(0)?),
        operation_id: row.get(1)?,
        work: row.get(2)?,
        day: row.get(3)?,
        letter: FixLetter::parse(&letter).ok_or_else(|| invalid(4, "letter"))?,
        zip_sha256: row.get(5)?,
        base: row
            .get::<_, Option<String>>(6)?
            .map(|base| RelativePath::parse(base).map_err(|_| invalid(6, "base")))
            .transpose()?,
        state: match state.as_str() {
            "applying" => AppliedFixState::Applying,
            "applied" => AppliedFixState::Applied,
            "undoing" => AppliedFixState::Undoing,
            _ => return Err(invalid(7, "state")),
        },
        started_at: row.get(8)?,
        applied_at: row.get(9)?,
        package_prepared_at: row.get(10)?,
        files: Vec::new(),
    })
}

fn file_from_row(row: &Row<'_>) -> rusqlite::Result<AppliedFixFile> {
    let hash = |sha256: usize, bytes: usize| -> rusqlite::Result<Option<FileHash>> {
        match (
            row.get::<_, Option<String>>(sha256)?,
            row.get::<_, Option<i64>>(bytes)?,
        ) {
            (Some(sha256), Some(bytes)) => Ok(Some(FileHash {
                sha256,
                bytes: u64::try_from(bytes).map_err(|_| invalid(4, "bytes"))?,
            })),
            _ => Ok(None),
        }
    };
    let slot = row
        .get::<_, Option<i64>>(2)?
        .map(|slot| u32::try_from(slot).map_err(|_| invalid(2, "slot")))
        .transpose()?;
    let change = match (
        row.get::<_, String>(1)?.as_str(),
        slot,
        hash(3, 4)?,
        hash(5, 6)?,
    ) {
        ("folder", None, None, None) => FixFileChange::Folder,
        ("added", Some(slot), Some(written), None) => FixFileChange::Added { slot, written },
        ("replaced", Some(slot), Some(written), Some(original)) => FixFileChange::Replaced {
            slot,
            written,
            original,
        },
        _ => return Err(invalid(1, "change")),
    };
    Ok(AppliedFixFile {
        path: RelativePath::parse(row.get::<_, String>(0)?).map_err(|_| invalid(0, "path"))?,
        change,
    })
}

fn state_text(state: AppliedFixState) -> &'static str {
    match state {
        AppliedFixState::Applying => "applying",
        AppliedFixState::Applied => "applied",
        AppliedFixState::Undoing => "undoing",
    }
}

fn invalid(column: usize, what: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        column,
        Type::Text,
        format!("invalid applied fix {what}").into(),
    )
}

#[cfg(test)]
mod tests {
    use dla_application::{
        launch::LaunchActivityStore, maintenance::LibraryMaintenanceStore,
        package_preparation::PackagePreparationStore,
    };
    use dla_domain::{
        installation::{InferenceConfidence, InstallationPlatform, LaunchActionKind},
        launch::{LaunchActivity, LaunchActivityId, LaunchActivityStatus},
        package::{
            ArchiveRetentionPolicy, PackageLaunchCandidate, PackageSourceSet, PackageSourceSetKind,
            PreparedPackageInstallation,
        },
    };
    use rusqlite_migration::Migrations;
    use tempfile::tempdir;

    use super::*;
    use crate::{database, library::LIBRARY_MIGRATION_LIST};

    const WORK: &str = "INSERT INTO library_work (work_code, created_at, updated_at)
         VALUES ('RJ1', '2026-12-10T00:00:00Z', '2026-12-10T00:00:00Z')";
    const INSTALLATION: &str = "INSERT INTO library_installation
         (installation_id, work_code, root_path, platform, status,
          identity_confidence, identity_reason_codes, suggested_status,
          discovered_at, updated_at)
         VALUES ('installation-1', 'RJ1', '/library/RJ1', 'windows', 'ready', 'strong',
                 '[\"fixture_identity\"]', 'ready', '2026-12-10T00:00:00Z', '2026-12-10T00:00:00Z')";

    /// When the package the fixes of these tests are applied to was prepared.
    const PREPARED_AT: &str = "2026-12-10T00:00:00.123456789Z";

    fn id() -> InstallationId {
        InstallationId("installation-1".to_owned())
    }

    fn path(value: &str) -> RelativePath {
        RelativePath::parse(value).unwrap()
    }

    fn hash(digit: &str, bytes: u64) -> FileHash {
        FileHash {
            sha256: digit.repeat(64),
            bytes,
        }
    }

    fn fix(state: AppliedFixState) -> AppliedFix {
        AppliedFix {
            installation_id: id(),
            operation_id: "00000000-0000-4000-8000-000000000001".to_owned(),
            work: "RJ1".to_owned(),
            day: "2024-05-01".to_owned(),
            letter: FixLetter::parse("D").unwrap(),
            zip_sha256: "a".repeat(64),
            base: Some(path("Game")),
            state,
            started_at: "2026-12-10T00:00:00Z".to_owned(),
            applied_at: None,
            package_prepared_at: Some(PREPARED_AT.to_owned()),
            files: vec![
                AppliedFixFile {
                    path: path("Game/data/new"),
                    change: FixFileChange::Folder,
                },
                AppliedFixFile {
                    path: path("Game/Game.exe"),
                    change: FixFileChange::Replaced {
                        slot: 0,
                        written: hash("b", 12),
                        original: hash("c", 10),
                    },
                },
                AppliedFixFile {
                    path: path("Game/data/new/added.pak"),
                    change: FixFileChange::Added {
                        slot: 1,
                        written: hash("d", 3),
                    },
                },
            ],
        }
    }

    /// What Play sees of [`fix`] once it is applied: the files it wrote,
    /// without its folder.
    fn written() -> FixAtStart {
        FixAtStart::Applied {
            written: vec![
                (path("Game/Game.exe"), "b".repeat(64)),
                (path("Game/data/new/added.pak"), "d".repeat(64)),
            ],
        }
    }

    fn library(path: &std::path::Path) -> SqliteLibraryStore {
        let store = SqliteLibraryStore::open(path).unwrap();
        store
            .with_connection(|connection| {
                connection.execute(WORK, [])?;
                connection.execute(INSTALLATION, [])
            })
            .unwrap();
        store
    }

    #[test]
    fn a_library_of_the_version_before_keeps_its_works_and_gains_applied_fixes() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("library.sqlite");
        {
            let before = Migrations::from_slice(&LIBRARY_MIGRATION_LIST[..22]);
            let connection = database::open(&path, &before).unwrap();
            connection.execute(WORK, []).unwrap();
            connection.execute(INSTALLATION, []).unwrap();
        }

        let store = SqliteLibraryStore::open(&path).unwrap();
        assert_eq!(store.read_applied_fix(&id()).unwrap(), None);
        store
            .begin_applied_fix(&fix(AppliedFixState::Applying))
            .unwrap();
        assert_eq!(
            store.read_applied_fix(&id()).unwrap(),
            Some(fix(AppliedFixState::Applying))
        );
        assert!(
            store
                .begin_applied_fix(&fix(AppliedFixState::Applying))
                .is_err()
        );

        store
            .set_applied_fix_state(
                &id(),
                "00000000-0000-4000-8000-000000000001",
                AppliedFixState::Applied,
                Some("2026-12-10T00:00:05Z"),
            )
            .unwrap();
        let mut applied = fix(AppliedFixState::Applied);
        applied.applied_at = Some("2026-12-10T00:00:05Z".to_owned());
        assert_eq!(store.list_applied_fixes().unwrap(), [applied]);
        assert!(
            store
                .set_applied_fix_state(&id(), "another operation", AppliedFixState::Undoing, None)
                .is_err()
        );

        store.remove_installation(&id()).unwrap();
        assert_eq!(store.list_applied_fixes().unwrap(), []);
        let files = store
            .with_connection(|connection| {
                connection.query_row("SELECT COUNT(*) FROM library_applied_fix_file", [], |row| {
                    row.get::<_, i64>(0)
                })
            })
            .unwrap();
        assert_eq!(files, 0);
    }

    #[test]
    fn a_fix_being_applied_or_undone_is_in_use_and_stops_the_start() {
        let directory = tempdir().unwrap();
        let store = library(&directory.path().join("library.sqlite"));
        let operation = "00000000-0000-4000-8000-000000000001";
        assert_eq!(store.fix_at_start(&id()).unwrap(), FixAtStart::None);

        store
            .begin_applied_fix(&fix(AppliedFixState::Applying))
            .unwrap();
        for state in [AppliedFixState::Applying, AppliedFixState::Undoing] {
            store
                .set_applied_fix_state(&id(), operation, state, None)
                .unwrap();
            assert!(store.installation_is_active(&id()).unwrap());
            assert!(store.installation_fix_changing(&id()).unwrap());
            assert!(!store.installation_in_play(&id()).unwrap());
            assert_eq!(store.fix_at_start(&id()).unwrap(), FixAtStart::Changing);
        }

        store
            .set_applied_fix_state(&id(), operation, AppliedFixState::Applied, Some("now"))
            .unwrap();
        assert!(!store.installation_is_active(&id()).unwrap());
        assert!(!store.installation_fix_changing(&id()).unwrap());
        assert_eq!(store.fix_at_start(&id()).unwrap(), written());

        store
            .begin_launch_activity(&LaunchActivity {
                id: LaunchActivityId("launch-1".to_owned()),
                installation_id: id(),
                action: Some(dla_domain::installation::LaunchActionKind::LaunchExecutable),
                target_path: Some("/library/RJ1/Game/Game.exe".to_owned()),
                adapter: None,
                status: LaunchActivityStatus::Starting,
                process_id: None,
                error: None,
                attempted_at: "2026-12-10T00:01:00Z".to_owned(),
                started_at: None,
                ended_at: None,
                duration_ms: None,
                exit_code: None,
                stop_requested_at: None,
            })
            .unwrap();
        assert!(store.installation_in_play(&id()).unwrap());
        assert!(store.installation_is_active(&id()).unwrap());
    }

    fn prepared(prepared_at: &str, day: Option<&str>) -> PreparedPackageInstallation {
        PreparedPackageInstallation {
            installation_id: id(),
            destination_root: "/library/RJ1".to_owned(),
            content_root: None,
            preferred_action: Some(PackageLaunchCandidate {
                action: LaunchActionKind::LaunchExecutable,
                relative_path: path("Game/Game.exe"),
                supported_platforms: vec![InstallationPlatform::Windows],
                confidence: InferenceConfidence::High,
                reason_codes: vec!["conventional_game_executable".to_owned()],
                expected_sha256: Some("c".repeat(64)),
            }),
            source_set: PackageSourceSet {
                kind: PackageSourceSetKind::SingleArchive,
                volumes: Vec::new(),
            },
            archive_retention: ArchiveRetentionPolicy::Keep,
            sources_deleted: false,
            source_cleanup_error: None,
            installed_file_count: 1,
            installed_bytes: 1,
            prepared_at: prepared_at.to_owned(),
            version: day.map(|day| GameVersion {
                day: day.to_owned(),
                version: None,
            }),
            inner_unpack: None,
        }
    }

    #[test]
    fn play_checks_the_fixs_program_while_its_package_is_the_one_installed() {
        let directory = tempdir().unwrap();
        let store = library(&directory.path().join("library.sqlite"));
        let mut applied = fix(AppliedFixState::Applied);
        applied.day = "2024-07-17".to_owned();
        store.begin_applied_fix(&applied).unwrap();
        let fixed = written();

        // The fix of the work's release day on a release never updated, and
        // on the same release repacked into an archive with a later day.
        for day in [None, Some("2024-07-17"), Some("2025-10-31")] {
            store
                .save_prepared_package(&prepared(PREPARED_AT, day))
                .unwrap();
            assert_eq!(store.fix_at_start(&id()).unwrap(), fixed, "{day:?}");
        }
        // An update or a Repair prepared the package again, whatever its day.
        for day in [None, Some("2024-07-17"), Some("2025-11-01")] {
            store
                .save_prepared_package(&prepared("2026-12-11T09:00:00Z", day))
                .unwrap();
            assert_eq!(
                store.fix_at_start(&id()).unwrap(),
                FixAtStart::None,
                "{day:?}"
            );
        }
    }

    #[test]
    fn a_library_with_fixes_applied_before_they_kept_their_package_reads_them_by_their_day() {
        let directory = tempdir().unwrap();
        let path_of_library = directory.path().join("library.sqlite");
        {
            let before = Migrations::from_slice(&LIBRARY_MIGRATION_LIST[..23]);
            let connection = database::open(&path_of_library, &before).unwrap();
            connection.execute(WORK, []).unwrap();
            connection.execute(INSTALLATION, []).unwrap();
            connection
                .execute(
                    "INSERT INTO library_prepared_package
                     (installation_id, destination_root, preferred_action, source_set,
                      archive_retention, sources_deleted, installed_file_count, installed_bytes,
                      prepared_at, version_day)
                     VALUES ('installation-1', '/library/RJ1', NULL,
                             '{\"kind\":\"single_archive\",\"volumes\":[]}',
                             'keep', 0, 1, 1, '2026-12-10T00:00:00Z', NULL)",
                    [],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO library_applied_fix
                     (installation_id, operation_id, work_code, version_day, letter, zip_sha256,
                      base, state, started_at, applied_at)
                     VALUES ('installation-1', '00000000-0000-4000-8000-000000000001', 'RJ1',
                             '2024-07-17', 'D', ?1, 'Game', 'applied', '2026-12-10T00:00:00Z',
                             '2026-12-10T00:00:05Z')",
                    ["a".repeat(64)],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO library_applied_fix_file
                     (installation_id, position, relative_path, change, slot, written_sha256,
                      written_bytes, original_sha256, original_bytes)
                     VALUES ('installation-1', 0, 'Game/Game.exe', 'replaced', 0, ?1, 12, ?2, 10)",
                    ["b".repeat(64), "c".repeat(64)],
                )
                .unwrap();
        }

        let store = SqliteLibraryStore::open(&path_of_library).unwrap();
        let old = store.read_applied_fix(&id()).unwrap().unwrap();
        assert_eq!(old.package_prepared_at, None);
        assert_eq!(old.day, "2024-07-17");
        let fixed = FixAtStart::Applied {
            written: vec![(path("Game/Game.exe"), "b".repeat(64))],
        };
        assert_eq!(store.fix_at_start(&id()).unwrap(), fixed);
        let package = store.read_prepared_package(&id()).unwrap().unwrap();
        assert!(old.of_package(&package));

        // By the day rule it was applied under, whenever the package was
        // prepared: only a stated day of another release makes it an
        // update's.
        for (prepared_at, day, its) in [
            ("2026-12-10T00:00:00Z", Some("2024-07-17"), true),
            ("2026-12-11T09:00:00Z", None, true),
            ("2026-12-11T09:00:00Z", Some("2025-10-31"), false),
        ] {
            let package = prepared(prepared_at, day);
            store.save_prepared_package(&package).unwrap();
            assert_eq!(old.of_package(&package), its, "{day:?}");
            assert_eq!(
                store.fix_at_start(&id()).unwrap(),
                if its { fixed.clone() } else { FixAtStart::None },
                "{day:?}"
            );
        }
    }

    #[test]
    fn a_fix_with_its_own_program_drops_the_players_start_with_its_record_or_not_at_all() {
        use dla_application::installation::InstallationStore;
        use dla_domain::installation::{
            InstallationStatus, LaunchTarget, ManualLaunchSelection, StartChooser,
        };

        let directory = tempdir().unwrap();
        let store = library(&directory.path().join("library.sqlite"));
        let operation = "00000000-0000-4000-8000-000000000001";
        let selection = |chosen_by| ManualLaunchSelection {
            action: LaunchActionKind::LaunchExecutable,
            target: LaunchTarget::RelativePath(path("Game/startup.exe")),
            chosen_by,
        };
        let choose = |chosen_by| {
            let mut installation = store.read(&id()).unwrap().unwrap();
            let mut overrides = installation.overrides.clone();
            overrides.preferred_action = Some(selection(chosen_by));
            installation
                .replace_overrides(overrides, "2026-12-11T00:00:01Z".to_owned())
                .unwrap();
            store
                .replace_overrides(
                    &id(),
                    &installation.overrides,
                    installation.status,
                    &installation.updated_at,
                )
                .unwrap();
        };
        let start = || {
            store
                .read(&id())
                .unwrap()
                .unwrap()
                .overrides
                .preferred_action
        };
        let state = || store.read_applied_fix(&id()).unwrap().unwrap().state;
        let applying = || {
            store
                .set_applied_fix_state(&id(), operation, AppliedFixState::Applying, None)
                .unwrap()
        };

        choose(StartChooser::Player);
        store
            .begin_applied_fix(&fix(AppliedFixState::Applying))
            .unwrap();
        assert!(
            store
                .record_fix_applied(&id(), "another operation", "now", true)
                .is_err()
        );
        assert_eq!(start(), Some(selection(StartChooser::Player)));

        store
            .record_fix_applied(&id(), operation, "2026-12-11T00:00:05Z", false)
            .unwrap();
        assert_eq!(state(), AppliedFixState::Applied);
        assert_eq!(start(), Some(selection(StartChooser::Player)));

        applying();
        store
            .record_fix_applied(&id(), operation, "2026-12-11T00:00:06Z", true)
            .unwrap();
        assert_eq!(state(), AppliedFixState::Applied);
        let installation = store.read(&id()).unwrap().unwrap();
        assert_eq!(installation.overrides.preferred_action, None);
        assert_eq!(installation.status, InstallationStatus::Ready);

        applying();
        choose(StartChooser::Launcher);
        store
            .record_fix_applied(&id(), operation, "2026-12-11T00:00:07Z", true)
            .unwrap();
        assert_eq!(start(), Some(selection(StartChooser::Launcher)));

        // The start cannot be dropped: the record stays as it was.
        applying();
        choose(StartChooser::Player);
        store
            .with_connection(|connection| {
                connection.execute(
                    "UPDATE library_installation SET status = 'ready' WHERE installation_id = ?1",
                    [&id().0],
                )
            })
            .unwrap();
        assert!(
            store
                .record_fix_applied(&id(), operation, "2026-12-11T00:00:08Z", true)
                .is_err()
        );
        assert_eq!(state(), AppliedFixState::Applying);
    }
}
