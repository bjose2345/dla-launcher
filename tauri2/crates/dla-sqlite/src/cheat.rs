use dla_application::cheats::{CheatError, CheatStore};
use dla_domain::{
    cheat::GameCheats,
    installation::{InstallationId, RelativePath},
    translation::{GameFileChange, GameFileChangeKind},
};
use rusqlite::{Connection, OptionalExtension, params, types::Type};

use crate::SqliteLibraryStore;

impl CheatStore for SqliteLibraryStore {
    fn read_game_cheats(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Option<GameCheats>, CheatError> {
        self.with_connection(|connection| {
            let Some(mut cheats) = connection
                .query_row(
                    "SELECT installation_id, engine, game_folder, enabled, plugin, cheats_on,
                            turned_on_at
                     FROM library_game_cheats WHERE installation_id = ?1",
                    [&installation_id.0],
                    cheats_from_row,
                )
                .optional()?
            else {
                return Ok(None);
            };
            cheats.changes = read_cheat_changes(connection, installation_id)?;
            Ok(Some(cheats))
        })
        .map_err(CheatError::persistence)
    }

    fn save_game_cheats(&self, cheats: &GameCheats) -> Result<(), CheatError> {
        let engine = serde_json::to_value(cheats.engine)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .ok_or_else(|| CheatError::persistence("the engine has no name"))?;
        let on = serde_json::to_string(&cheats.on).map_err(CheatError::persistence)?;
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            transaction.execute(
                "INSERT INTO library_game_cheats
                 (installation_id, engine, game_folder, enabled, plugin, cheats_on, turned_on_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(installation_id) DO UPDATE SET
                     engine = excluded.engine,
                     game_folder = excluded.game_folder,
                     enabled = excluded.enabled,
                     plugin = excluded.plugin,
                     cheats_on = excluded.cheats_on,
                     turned_on_at = excluded.turned_on_at",
                params![
                    cheats.installation_id.0,
                    engine,
                    cheats.game_folder.as_ref().map(RelativePath::as_str),
                    cheats.enabled,
                    cheats.plugin,
                    on,
                    cheats.turned_on_at,
                ],
            )?;
            transaction.execute(
                "DELETE FROM library_game_cheats_change WHERE installation_id = ?1",
                [&cheats.installation_id.0],
            )?;
            {
                let mut statement = transaction.prepare(
                    "INSERT INTO library_game_cheats_change
                     (installation_id, path, original, written_sha256, written_bytes,
                      patched_at, original_bytes)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )?;
                for change in &cheats.changes {
                    let stored = |bytes: u64| i64::try_from(bytes).unwrap_or(i64::MAX);
                    let (original, written_sha256, written_bytes, patched_at, original_bytes) =
                        match &change.kind {
                            GameFileChangeKind::Changed {
                                original,
                                written_sha256,
                                written_bytes,
                            } => (
                                Some(original.as_slice()),
                                Some(written_sha256.as_str()),
                                Some(stored(*written_bytes)),
                                None,
                                None,
                            ),
                            GameFileChangeKind::Patched {
                                at,
                                original,
                                original_bytes,
                                written_sha256,
                                written_bytes,
                            } => (
                                Some(original.as_slice()),
                                Some(written_sha256.as_str()),
                                Some(stored(*written_bytes)),
                                Some(stored(*at)),
                                Some(stored(*original_bytes)),
                            ),
                            // The cheat script adds files, changes the plugin
                            // list, or patches an archive; nothing else.
                            _ => (None, None, None, None, None),
                        };
                    statement.execute(params![
                        cheats.installation_id.0,
                        change.path.as_str(),
                        original,
                        written_sha256,
                        written_bytes,
                        patched_at,
                        original_bytes,
                    ])?;
                }
            }
            transaction.commit()
        })
        .map_err(CheatError::persistence)
    }
}

/// Everything but the changes, which come from their own table.
fn cheats_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<GameCheats> {
    let conversion = |column: usize, error: String| {
        rusqlite::Error::FromSqlConversionFailure(column, Type::Text, error.into())
    };
    Ok(GameCheats {
        installation_id: InstallationId(row.get(0)?),
        engine: serde_json::from_value(serde_json::Value::String(row.get(1)?))
            .map_err(|error| conversion(1, error.to_string()))?,
        game_folder: row
            .get::<_, Option<String>>(2)?
            .map(RelativePath::parse)
            .transpose()
            .map_err(|error| conversion(2, error.to_string()))?,
        enabled: row.get(3)?,
        plugin: row.get(4)?,
        on: serde_json::from_str(&row.get::<_, String>(5)?)
            .map_err(|error| conversion(5, error.to_string()))?,
        changes: Vec::new(),
        turned_on_at: row.get(6)?,
    })
}

pub(crate) fn read_cheat_changes(
    connection: &Connection,
    installation_id: &InstallationId,
) -> rusqlite::Result<Vec<GameFileChange>> {
    connection
        .prepare(
            "SELECT path, original, written_sha256, written_bytes, patched_at, original_bytes
             FROM library_game_cheats_change WHERE installation_id = ?1 ORDER BY path",
        )?
        .query_map([&installation_id.0], |row| {
            let path = RelativePath::parse(row.get::<_, String>(0)?).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(0, Type::Text, error.to_string().into())
            })?;
            let count = |column: usize| -> rusqlite::Result<Option<u64>> {
                Ok(row
                    .get::<_, Option<i64>>(column)?
                    .and_then(|bytes| u64::try_from(bytes).ok()))
            };
            let written_sha256 = row.get::<_, Option<String>>(2)?.unwrap_or_default();
            let written_bytes = count(3)?.unwrap_or_default();
            let kind = match (row.get::<_, Option<Vec<u8>>>(1)?, count(4)?) {
                (Some(original), Some(at)) => GameFileChangeKind::Patched {
                    at,
                    original,
                    original_bytes: count(5)?.unwrap_or_default(),
                    written_sha256,
                    written_bytes,
                },
                (Some(original), None) => GameFileChangeKind::Changed {
                    original,
                    written_sha256,
                    written_bytes,
                },
                (None, _) => GameFileChangeKind::Added,
            };
            Ok(GameFileChange { path, kind })
        })?
        .collect()
}

#[cfg(test)]
mod tests {
    use dla_application::{
        game_translation::GameTranslationStore, maintenance::LauncherFileChanges,
    };
    use dla_domain::{game_engine::GameEngine, translation::GameTranslation};
    use tempfile::tempdir;

    use super::*;

    fn store_with_installation() -> (tempfile::TempDir, SqliteLibraryStore) {
        let directory = tempdir().unwrap();
        let store = SqliteLibraryStore::open(&directory.path().join("library.sqlite")).unwrap();
        store
            .with_connection(|connection| {
                connection.execute(
                    "INSERT INTO library_work (work_code, created_at, updated_at)
                     VALUES ('RJ1', '2026-11-21T00:00:00Z', '2026-11-21T00:00:00Z')",
                    [],
                )?;
                connection.execute(
                    "INSERT INTO library_installation
                     (installation_id, work_code, root_path, platform, status,
                      identity_confidence, identity_reason_codes, suggested_status,
                      discovered_at, updated_at)
                     VALUES (?1, 'RJ1', '/library/RJ1', 'windows', 'ready', 'strong',
                             '[\"fixture_identity\"]', 'ready', ?2, ?2)",
                    params!["installation-1", "2026-11-21T00:00:00Z"],
                )
            })
            .unwrap();
        (directory, store)
    }

    fn id() -> InstallationId {
        InstallationId("installation-1".to_owned())
    }

    fn list_change(original: &str, written_bytes: u64) -> GameFileChange {
        GameFileChange {
            path: RelativePath::parse("Game/js/plugins.js").unwrap(),
            kind: GameFileChangeKind::Changed {
                original: original.as_bytes().to_vec(),
                written_sha256: "abc".to_owned(),
                written_bytes,
            },
        }
    }

    fn cheats() -> GameCheats {
        GameCheats {
            installation_id: id(),
            engine: GameEngine::RpgMakerMz,
            game_folder: Some(RelativePath::parse("Game").unwrap()),
            enabled: true,
            plugin: "script-1".to_owned(),
            on: vec!["max_money".to_owned(), "gallery".to_owned()],
            changes: vec![
                GameFileChange {
                    path: RelativePath::parse("Game/dla-cheats").unwrap(),
                    kind: GameFileChangeKind::Added,
                },
                list_change("list", 120),
            ],
            turned_on_at: "2026-11-21T12:40:00Z".to_owned(),
        }
    }

    #[test]
    fn keeps_the_cheats_of_a_game_and_forgets_them_with_the_installation() {
        let (_directory, store) = store_with_installation();
        assert_eq!(store.read_game_cheats(&id()).unwrap(), None);
        store.save_game_cheats(&cheats()).unwrap();
        assert_eq!(store.read_game_cheats(&id()).unwrap(), Some(cheats()));
        assert_eq!(
            store.launcher_file_changes(&id()).unwrap(),
            cheats().changes
        );

        let mut off = cheats();
        off.enabled = false;
        off.on.clear();
        off.changes.clear();
        store.save_game_cheats(&off).unwrap();
        assert_eq!(store.read_game_cheats(&id()).unwrap(), Some(off));
        assert!(store.launcher_file_changes(&id()).unwrap().is_empty());

        store.save_game_cheats(&cheats()).unwrap();
        store
            .with_connection(|connection| {
                connection.execute("DELETE FROM library_installation", [])
            })
            .unwrap();
        assert_eq!(store.read_game_cheats(&id()).unwrap(), None);
    }

    #[test]
    fn the_file_check_takes_the_translations_record_of_a_file_both_changed() {
        let (_directory, store) = store_with_installation();
        store.save_game_cheats(&cheats()).unwrap();
        store
            .save_game_translation(&GameTranslation {
                installation_id: id(),
                engine: GameEngine::RpgMakerMz,
                game_folder: Some(RelativePath::parse("Game").unwrap()),
                shown: true,
                plugin: "plugin-1".to_owned(),
                changes: vec![list_change("list", 300)],
                turned_on_at: "2026-11-21T12:00:00Z".to_owned(),
                paused: false,
                prepared: None,
                pack: None,
            })
            .unwrap();

        let changes = store.launcher_file_changes(&id()).unwrap();

        assert_eq!(
            changes,
            [list_change("list", 300), cheats().changes[0].clone()]
        );
    }

    #[test]
    fn keeps_how_an_archive_was_patched() {
        let (_directory, store) = store_with_installation();
        let patched = GameFileChange {
            path: RelativePath::parse("Game.rgss3a").unwrap(),
            kind: GameFileChangeKind::Patched {
                at: 16,
                original: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
                original_bytes: 1_397_518_180,
                written_sha256: "def".to_owned(),
                written_bytes: 1_397_600_000,
            },
        };
        let record = GameCheats {
            engine: GameEngine::RpgMakerVxAce,
            game_folder: None,
            changes: vec![patched.clone()],
            ..cheats()
        };

        store.save_game_cheats(&record).unwrap();

        assert_eq!(store.read_game_cheats(&id()).unwrap(), Some(record));
    }
}
