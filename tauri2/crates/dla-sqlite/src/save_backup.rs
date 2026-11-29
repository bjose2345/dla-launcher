use dla_application::save_backups::{SaveBackupError, SaveBackupStore};
use dla_domain::{
    installation::InstallationId,
    package::GameVersion,
    save_backup::{SaveBackup, SaveBackupReason},
};
use rusqlite::{params, types::Type};

use crate::SqliteLibraryStore;

fn count(value: i64) -> u64 {
    u64::try_from(value).unwrap_or_default()
}

fn stored(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

impl SaveBackupStore for SqliteLibraryStore {
    fn list_save_backups(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<SaveBackup>, SaveBackupError> {
        self.with_connection(|connection| {
            connection
                .prepare_cached(
                    "SELECT backup_id, made_at, reason, label, kept, files, bytes, fingerprint,
                            version_day, version_number
                     FROM library_save_backup
                     WHERE installation_id = ?1
                     ORDER BY made_at DESC, backup_id DESC",
                )?
                .query_map([&installation_id.0], |row| {
                    let reason = row.get::<_, String>(2)?;
                    Ok(SaveBackup {
                        id: row.get(0)?,
                        installation_id: installation_id.clone(),
                        made_at: row.get(1)?,
                        reason: SaveBackupReason::from_name(&reason).ok_or_else(|| {
                            rusqlite::Error::FromSqlConversionFailure(
                                2,
                                Type::Text,
                                format!("{reason} is not a reason for a backup").into(),
                            )
                        })?,
                        label: row.get(3)?,
                        kept: row.get(4)?,
                        files: count(row.get(5)?),
                        bytes: count(row.get(6)?),
                        fingerprint: row.get(7)?,
                        version: row.get::<_, Option<String>>(8)?.map(|day| GameVersion {
                            day,
                            version: row.get(9).ok().flatten(),
                        }),
                    })
                })?
                .collect()
        })
        .map_err(SaveBackupError::persistence)
    }

    fn save_save_backup(&self, backup: &SaveBackup) -> Result<(), SaveBackupError> {
        self.with_connection(|connection| {
            connection.execute(
                "INSERT INTO library_save_backup
                 (installation_id, backup_id, made_at, reason, label, kept, files, bytes,
                  fingerprint, version_day, version_number)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(installation_id, backup_id) DO UPDATE SET
                     label = excluded.label,
                     kept = excluded.kept",
                params![
                    backup.installation_id.0,
                    backup.id,
                    backup.made_at,
                    backup.reason.name(),
                    backup.label,
                    backup.kept,
                    stored(backup.files),
                    stored(backup.bytes),
                    backup.fingerprint,
                    backup.version.as_ref().map(|version| version.day.as_str()),
                    backup
                        .version
                        .as_ref()
                        .and_then(|version| version.version.as_deref()),
                ],
            )
        })
        .map(|_| ())
        .map_err(SaveBackupError::persistence)
    }

    fn delete_save_backup(
        &self,
        installation_id: &InstallationId,
        backup_id: &str,
    ) -> Result<(), SaveBackupError> {
        self.with_connection(|connection| {
            connection.execute(
                "DELETE FROM library_save_backup WHERE installation_id = ?1 AND backup_id = ?2",
                params![installation_id.0, backup_id],
            )
        })
        .map(|_| ())
        .map_err(SaveBackupError::persistence)
    }

    fn backs_up_after_playing(
        &self,
        installation_id: &InstallationId,
    ) -> Result<bool, SaveBackupError> {
        self.with_connection(|connection| {
            connection.query_row(
                "SELECT NOT EXISTS
                 (SELECT 1 FROM library_save_backup_off WHERE installation_id = ?1)",
                [&installation_id.0],
                |row| row.get(0),
            )
        })
        .map_err(SaveBackupError::persistence)
    }

    fn set_backs_up_after_playing(
        &self,
        installation_id: &InstallationId,
        on: bool,
    ) -> Result<(), SaveBackupError> {
        let statement = match on {
            true => "DELETE FROM library_save_backup_off WHERE installation_id = ?1",
            false => "INSERT OR IGNORE INTO library_save_backup_off (installation_id) VALUES (?1)",
        };
        self.with_connection(|connection| connection.execute(statement, [&installation_id.0]))
            .map(|_| ())
            .map_err(SaveBackupError::persistence)
    }
}

#[cfg(test)]
mod tests {
    use rusqlite_migration::Migrations;
    use tempfile::tempdir;

    use super::*;
    use crate::{database, library::LIBRARY_MIGRATION_LIST};

    const INSTALLATION: &str = "INSERT INTO library_installation
         (installation_id, work_code, root_path, platform, status,
          identity_confidence, identity_reason_codes, suggested_status,
          discovered_at, updated_at)
         VALUES ('installation-1', 'RJ1', '/library/RJ1', 'windows', 'ready', 'strong',
                 '[\"fixture_identity\"]', 'ready', '2026-11-21T00:00:00Z', '2026-11-21T00:00:00Z')";
    const WORK: &str = "INSERT INTO library_work (work_code, created_at, updated_at)
         VALUES ('RJ1', '2026-11-21T00:00:00Z', '2026-11-21T00:00:00Z')";

    fn id() -> InstallationId {
        InstallationId("installation-1".to_owned())
    }

    fn backup(backup_id: &str, made_at: &str, reason: SaveBackupReason) -> SaveBackup {
        SaveBackup {
            id: backup_id.to_owned(),
            installation_id: id(),
            made_at: made_at.to_owned(),
            reason,
            label: String::new(),
            kept: reason == SaveBackupReason::Manual,
            files: 22,
            bytes: 380_928,
            fingerprint: format!("print {backup_id}"),
            version: (reason == SaveBackupReason::AfterPlaying).then(|| GameVersion {
                day: "2026-11-12".to_owned(),
                version: Some("1.11".to_owned()),
            }),
        }
    }

    #[test]
    fn keeps_backups_newest_first_and_the_players_choice_per_game() {
        let directory = tempdir().unwrap();
        let store = SqliteLibraryStore::open(&directory.path().join("library.sqlite")).unwrap();
        store
            .with_connection(|connection| {
                connection.execute(WORK, [])?;
                connection.execute(INSTALLATION, [])
            })
            .unwrap();
        assert!(store.list_save_backups(&id()).unwrap().is_empty());
        assert!(store.backs_up_after_playing(&id()).unwrap());

        let early = backup("A", "2026-11-20T10:00:00Z", SaveBackupReason::Manual);
        let late = backup("B", "2026-11-21T10:00:00Z", SaveBackupReason::AfterPlaying);
        store.save_save_backup(&early).unwrap();
        store.save_save_backup(&late).unwrap();
        assert_eq!(
            store.list_save_backups(&id()).unwrap(),
            [late.clone(), early.clone()]
        );

        let named = SaveBackup {
            label: "Before the boss".to_owned(),
            kept: true,
            ..late.clone()
        };
        store.save_save_backup(&named).unwrap();
        assert_eq!(store.list_save_backups(&id()).unwrap()[0], named);

        store.delete_save_backup(&id(), "B").unwrap();
        assert_eq!(store.list_save_backups(&id()).unwrap(), [early]);

        store.set_backs_up_after_playing(&id(), false).unwrap();
        store.set_backs_up_after_playing(&id(), false).unwrap();
        assert!(!store.backs_up_after_playing(&id()).unwrap());
        store.set_backs_up_after_playing(&id(), true).unwrap();
        assert!(store.backs_up_after_playing(&id()).unwrap());
    }

    #[test]
    fn the_copy_made_for_cheats_becomes_a_backup() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("library.sqlite");
        {
            let before = Migrations::from_slice(&LIBRARY_MIGRATION_LIST[..16]);
            let connection = database::open(&path, &before).unwrap();
            connection.execute(WORK, []).unwrap();
            connection.execute(INSTALLATION, []).unwrap();
            connection
                .execute(
                    "INSERT INTO library_game_cheats
                     (installation_id, engine, game_folder, enabled, plugin, cheats_on,
                      turned_on_at, saves_copied_at, saves_copied_files)
                     VALUES ('installation-1', 'rpg_maker_mz', NULL, 1, 'script', '[]',
                             '2026-11-21T12:40:00Z', '2026-11-21T12:40:00Z', 15)",
                    [],
                )
                .unwrap();
        }

        let store = SqliteLibraryStore::open(&path).unwrap();

        let backups = store.list_save_backups(&id()).unwrap();
        assert_eq!(backups.len(), 1);
        assert_eq!(backups[0].id, "BEFORECHEATS");
        assert_eq!(backups[0].reason, SaveBackupReason::BeforeCheats);
        assert_eq!(
            (
                backups[0].made_at.as_str(),
                backups[0].files,
                backups[0].kept
            ),
            ("2026-11-21T12:40:00Z", 15, false)
        );
        use dla_application::cheats::CheatStore;
        assert!(store.read_game_cheats(&id()).unwrap().unwrap().enabled);
    }
}
