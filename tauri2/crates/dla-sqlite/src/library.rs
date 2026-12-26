use std::{panic::Location, path::Path, sync::Mutex};

use rusqlite::Connection;
use rusqlite_migration::{M, Migrations};

use crate::{
    database,
    lock_watch::{LockWatch, SlowLibraryLock},
};

// Public builds ship the schema as of 2026-08-27 as version 1; every later
// migration follows in order, so alpha.2 libraries upgrade in place.
pub(crate) const LIBRARY_MIGRATION_LIST: &[M<'static>] = &[
    M::up(include_str!("../schema/library.sql")),
    M::up(include_str!(
        "../migrations/library/0019_add_delivery_jobs.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0020_add_scan_purpose_and_ignored_findings.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0021_add_own_work_details.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0022_add_game_translations.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0023_add_launch_options.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0024_add_launch_option_video_player.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0025_add_launch_option_audio_player.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0026_add_game_translation_patches.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0027_add_launch_option_window_scale.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0028_add_launch_option_refresh_rate.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0029_add_game_translation_moves.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0030_add_launch_option_picture_filter.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0031_add_launch_option_overlay_and_cursor.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0032_add_game_translation_unpacked.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0033_add_game_cheats.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0034_add_save_backups.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0035_add_game_cheats_patch.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0036_add_save_backup_version.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0037_add_old_versions.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0038_add_launch_option_hover_bar.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0039_add_prepared_package_inner_unpack.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0040_add_applied_fixes.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0041_add_applied_fix_package.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0042_add_start_chooser.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0043_forget_cancelled_downloads.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0044_add_audio_choice.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0045_add_audio_places.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0046_add_audio_list.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0047_add_subtitle_corrections_and_words.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0048_add_addon_layers.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0049_add_addon_layer_published_revision.sql"
    )),
    M::up(include_str!(
        "../migrations/library/0050_add_installation_sizes.sql"
    )),
];
const LIBRARY_MIGRATIONS: Migrations<'static> = Migrations::from_slice(LIBRARY_MIGRATION_LIST);
const STATEMENT_CACHE_CAPACITY: usize = 64;

pub struct SqliteLibraryStore {
    connection: Mutex<Connection>,
    pub(crate) watch: LockWatch,
}

impl SqliteLibraryStore {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let connection = database::open(path, &LIBRARY_MIGRATIONS)?;
        connection.set_prepared_statement_cache_capacity(STATEMENT_CACHE_CAPACITY);
        Ok(Self {
            connection: Mutex::new(connection),
            watch: LockWatch::default(),
        })
    }

    /// Hands `report` every use of the connection that was slow, not more
    /// often than a log should carry.
    #[must_use]
    pub fn reporting_slow_locks(
        mut self,
        report: impl Fn(&SlowLibraryLock) + Send + Sync + 'static,
    ) -> Self {
        self.watch = LockWatch::reporting(report);
        self
    }

    pub fn health_check(&self) -> rusqlite::Result<()> {
        self.with_connection(|connection| connection.query_row("SELECT 1", [], |_| Ok(())))
    }

    #[track_caller]
    pub(crate) fn with_connection<T>(
        &self,
        operation: impl FnOnce(&mut Connection) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        self.watch
            .run(&self.connection, Location::caller(), operation)
            .map_err(rusqlite::Error::InvalidParameterName)?
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::params;
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn creates_and_reopens_current_empty_library_schema() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("library.sqlite");
        let now = database::now_rfc3339();
        {
            let store = SqliteLibraryStore::open(&path).expect("library store");
            let connection = store.connection.lock().expect("library lock");
            connection
                .execute(
                    "INSERT INTO library_work
                     (work_code, marker, note, progress_kind, progress_value, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                    params!["DLA-SYNTH-LOCAL", "playing", "private note", "track", 4.0, now],
                )
                .expect("insert library work");
            connection
                .execute(
                    "INSERT INTO library_installation
                     (installation_id, work_code, root_path, platform, status,
                      identity_confidence, identity_reason_codes, suggested_status,
                      discovered_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 'ready', 'strong',
                             '[\"fixture_identity\"]', 'ready', ?5, ?5)",
                    params![
                        "installation-1",
                        "DLA-SYNTH-LOCAL",
                        "/synthetic/library/work",
                        "linux",
                        now,
                    ],
                )
                .expect("insert installation");
        }

        let reopened = SqliteLibraryStore::open(&path).expect("reopened library store");
        let connection = reopened.connection.lock().expect("library lock");
        let (note, root): (String, String) = connection
            .query_row(
                "SELECT work.note, installation.root_path
                 FROM library_work work
                 JOIN library_installation installation USING (work_code)
                 WHERE work.work_code = ?1",
                ["DLA-SYNTH-LOCAL"],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("read library state");
        assert_eq!(note, "private note");
        assert_eq!(root, "/synthetic/library/work");
    }

    #[test]
    fn an_add_on_put_in_before_published_places_answered_keeps_its_reason() {
        use dla_application::addon_layers::AddonLayerStore;
        use dla_domain::{addon_layer::LayerFit, installation::InstallationId};

        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("library.sqlite");
        let before = Migrations::from_slice(&LIBRARY_MIGRATION_LIST[..31]);
        let row = "INSERT INTO library_addon_layer
             (operation_id, base_installation_id, addon_work_code, position, state, accepted,
              started_at, applied_at, package_prepared_at)
             VALUES (printf('00000000-0000-4000-8000-%012d', ?1), 'game', ?1, ?1, ?2, ?3,
                     '2026-12-23T00:00:00Z', '2026-12-23T00:00:01Z', '2026-12-22T00:00:00Z')";
        {
            let connection = database::open(&path, &before).expect("library before 0049");
            connection
                .execute(
                    "INSERT INTO library_installation
                     (installation_id, root_path, platform, status, work_code,
                      identity_confidence, identity_reason_codes, suggested_status,
                      discovered_at, updated_at)
                     VALUES ('game', '/synthetic/0048', 'linux', 'ready',
                             'RJ000001', 'strong', '[\"fixture_identity\"]', 'ready',
                             '2026-12-22T00:00:00Z', '2026-12-22T00:00:00Z')",
                    [],
                )
                .expect("game");
            for (at, state, accepted) in [
                (1, "applied", "same_day"),
                (2, "applied", "player"),
                (3, "dropped", "same_in_every_version"),
            ] {
                connection
                    .execute(row, params![at, state, accepted])
                    .expect("add-on");
            }
            connection
                .execute(
                    "INSERT INTO library_addon_layer_file
                     (operation_id, position, relative_path, addon_path, change, slot,
                      written_sha256, written_bytes)
                     VALUES ('00000000-0000-4000-8000-000000000001', 0, 'img/b.png',
                             'Extra/img/b.png', 'added', 0, ?1, 9)",
                    ["0a".repeat(32)],
                )
                .expect("file");
        }

        let store = SqliteLibraryStore::open(&path).expect("upgraded library");
        let layers = store.layers_in(&InstallationId("game".to_owned())).unwrap();
        assert_eq!(
            layers
                .iter()
                .map(|layer| (layer.accepted, layer.files.len()))
                .collect::<Vec<_>>(),
            [
                (LayerFit::SameDay, 1),
                (LayerFit::Player, 0),
                (LayerFit::SameInEveryVersion, 0)
            ]
        );
        store
            .with_connection(|connection| {
                let told: i64 = connection.query_row(
                    "SELECT COUNT(published_revision) FROM library_addon_layer",
                    [],
                    |row| row.get(0),
                )?;
                assert_eq!(told, 0);
                let mut set = connection.prepare(
                    "UPDATE library_addon_layer SET published_revision = ?1 WHERE position = 2",
                )?;
                assert!(set.execute([0]).is_err());
                assert!(set.execute([-1]).is_err());
                assert!(set.execute(["later"]).is_err());
                assert!(set.execute([1.5]).is_err());
                assert_eq!(set.execute([3])?, 1);
                Ok(())
            })
            .unwrap();
        let answered = store.layers_in(&InstallationId("game".to_owned())).unwrap();
        assert_eq!(answered[1].accepted, LayerFit::Published(3));
    }

    #[test]
    fn a_library_from_before_sizes_opens_with_none_and_keeps_only_whole_ones() {
        use dla_application::work_sizes::WorkSizeStore;

        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("library.sqlite");
        let before = Migrations::from_slice(&LIBRARY_MIGRATION_LIST[..32]);
        {
            let connection = database::open(&path, &before).expect("library before 0050");
            connection
                .execute(
                    "INSERT INTO library_installation
                     (installation_id, root_path, platform, status, work_code,
                      identity_confidence, identity_reason_codes, suggested_status,
                      discovered_at, updated_at)
                     VALUES ('game', '/synthetic/0049', 'linux', 'ready',
                             'RJ000001', 'strong', '[\"fixture_identity\"]', 'ready',
                             '2026-12-24T00:00:00Z', '2026-12-24T00:00:00Z')",
                    [],
                )
                .expect("game");
        }

        let store = SqliteLibraryStore::open(&path).expect("upgraded library");
        assert_eq!(store.list_sizes().expect("sizes"), []);
        store
            .with_connection(|connection| {
                let mut insert = connection.prepare(
                    "INSERT INTO library_installation_size
                     (installation_id, folder, package_prepared_at, bytes, files, measured_at)
                     VALUES (?1, ?2, NULL, ?3, ?4, '2026-12-24T00:00:01Z')",
                )?;
                assert!(insert.execute(params!["game", "", 5, 1]).is_err());
                assert!(insert.execute(params!["game", "/a", -1, 1]).is_err());
                assert!(insert.execute(params!["game", "/a", 5, -1]).is_err());
                assert!(insert.execute(params!["game", "/a", 1.5, 1]).is_err());
                assert!(insert.execute(params!["nobody", "/a", 5, 1]).is_err());
                assert_eq!(insert.execute(params!["game", "/a", 5, 1])?, 1);
                Ok(())
            })
            .unwrap();
        let kept = store.list_sizes().expect("sizes");
        assert_eq!((kept[0].size.bytes, kept[0].changed), (5, false));
        store
            .with_connection(|connection| {
                connection.execute("DELETE FROM library_installation", [])
            })
            .unwrap();
        assert_eq!(store.list_sizes().expect("sizes"), []);
    }

    #[test]
    fn a_start_saved_before_the_chooser_was_kept_counts_as_the_launchers_pick() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("library.sqlite");
        let before = Migrations::from_slice(&LIBRARY_MIGRATION_LIST[..24]);
        let now = database::now_rfc3339();
        {
            let connection = database::open(&path, &before).expect("library before 0042");
            connection
                .execute(
                    "INSERT INTO library_installation
                     (installation_id, root_path, platform, status, work_code,
                      identity_confidence, identity_reason_codes, suggested_status,
                      discovered_at, updated_at)
                     VALUES ('installation-0041', '/synthetic/0041', 'windows', 'ready',
                             'RJ000001', 'strong', '[\"fixture_identity\"]', 'ready', ?1, ?1)",
                    [&now],
                )
                .expect("installation before 0042");
            connection
                .execute(
                    "INSERT INTO library_installation_override
                     (installation_id, preferred_action_kind, preferred_target_kind,
                      preferred_target_path, updated_at)
                     VALUES ('installation-0041', 'launch_executable', 'relative_path',
                             'Game/Start.exe', ?1)",
                    [&now],
                )
                .expect("override before 0042");
        }

        let upgraded = SqliteLibraryStore::open(&path).expect("upgraded library");
        upgraded
            .with_connection(|connection| {
                let chooser: String = connection.query_row(
                    "SELECT preferred_chosen_by FROM library_installation_override
                     WHERE installation_id = 'installation-0041'",
                    [],
                    |row| row.get(0),
                )?;
                assert_eq!(chooser, "launcher");
                let refused = connection.execute(
                    "UPDATE library_installation_override SET preferred_chosen_by = 'catalog'",
                    [],
                );
                assert!(refused.is_err());
                connection.execute(
                    "UPDATE library_installation_override SET preferred_chosen_by = 'player'",
                    [],
                )?;
                Ok(())
            })
            .expect("read the upgraded chooser");
    }

    #[test]
    fn a_new_library_keeps_who_chose_the_start() {
        let directory = tempdir().expect("temporary directory");
        let store = SqliteLibraryStore::open(&directory.path().join("library.sqlite"))
            .expect("library store");
        store
            .with_connection(|connection| {
                let column: String = connection.query_row(
                    "SELECT dflt_value FROM pragma_table_info('library_installation_override')
                     WHERE name = 'preferred_chosen_by'",
                    [],
                    |row| row.get(0),
                )?;
                assert_eq!(column, "'launcher'");
                Ok(())
            })
            .expect("read the new column");
    }
}
