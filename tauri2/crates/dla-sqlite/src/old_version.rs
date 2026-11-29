use dla_application::game_update::{GameUpdateError, OldVersionStore};
use dla_domain::{
    installation::InstallationId,
    package::{GameVersion, OldVersion},
};
use rusqlite::params;

use crate::SqliteLibraryStore;

impl OldVersionStore for SqliteLibraryStore {
    fn list_old_versions(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<OldVersion>, GameUpdateError> {
        self.with_connection(|connection| {
            connection
                .prepare_cached(
                    "SELECT folder, version_day, version_number, bytes, kept_at
                     FROM library_old_version
                     WHERE installation_id = ?1
                     ORDER BY kept_at DESC, folder",
                )?
                .query_map([&installation_id.0], |row| {
                    Ok(OldVersion {
                        installation_id: installation_id.clone(),
                        folder: row.get(0)?,
                        version: row.get::<_, Option<String>>(1)?.map(|day| GameVersion {
                            day,
                            version: row.get(2).ok().flatten(),
                        }),
                        bytes: u64::try_from(row.get::<_, i64>(3)?).unwrap_or_default(),
                        kept_at: row.get(4)?,
                    })
                })?
                .collect()
        })
        .map_err(GameUpdateError::persistence)
    }

    fn save_old_version(&self, version: &OldVersion) -> Result<(), GameUpdateError> {
        self.with_connection(|connection| {
            connection.execute(
                "INSERT INTO library_old_version
                 (installation_id, folder, version_day, version_number, bytes, kept_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(installation_id, folder) DO UPDATE SET
                     version_day = excluded.version_day,
                     version_number = excluded.version_number,
                     bytes = excluded.bytes,
                     kept_at = excluded.kept_at",
                params![
                    version.installation_id.0,
                    version.folder,
                    version.version.as_ref().map(|version| version.day.as_str()),
                    version
                        .version
                        .as_ref()
                        .and_then(|version| version.version.as_deref()),
                    i64::try_from(version.bytes).unwrap_or(i64::MAX),
                    version.kept_at,
                ],
            )
        })
        .map(|_| ())
        .map_err(GameUpdateError::persistence)
    }

    fn delete_old_version(
        &self,
        installation_id: &InstallationId,
        folder: &str,
    ) -> Result<(), GameUpdateError> {
        self.with_connection(|connection| {
            connection.execute(
                "DELETE FROM library_old_version WHERE installation_id = ?1 AND folder = ?2",
                params![installation_id.0, folder],
            )
        })
        .map(|_| ())
        .map_err(GameUpdateError::persistence)
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn keeps_the_folders_of_versions_before_until_they_are_deleted() {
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
                     VALUES ('installation-1', 'RJ1', '/library/RJ1', 'windows', 'ready', 'strong',
                             '[\"fixture_identity\"]', 'ready', '2026-11-21T00:00:00Z',
                             '2026-11-21T00:00:00Z')",
                    [],
                )
            })
            .unwrap();
        let id = InstallationId("installation-1".to_owned());
        let older = OldVersion {
            installation_id: id.clone(),
            folder: "/games/RJ1".to_owned(),
            version: Some(GameVersion {
                day: "2026-11-12".to_owned(),
                version: Some("1.11".to_owned()),
            }),
            bytes: 2_040_109_465,
            kept_at: "2026-12-01T10:00:00Z".to_owned(),
        };
        let undated = OldVersion {
            folder: "/games/RJ1 (1.12)".to_owned(),
            version: None,
            kept_at: "2026-12-20T10:00:00Z".to_owned(),
            ..older.clone()
        };

        store.save_old_version(&older).unwrap();
        store.save_old_version(&undated).unwrap();
        assert_eq!(
            store.list_old_versions(&id).unwrap(),
            [undated.clone(), older.clone()]
        );

        store.delete_old_version(&id, "/games/RJ1").unwrap();
        assert_eq!(store.list_old_versions(&id).unwrap(), [undated]);
    }
}
