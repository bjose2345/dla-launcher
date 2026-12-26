//! What the works take on the disk (ADR 0124), beside what the launcher read
//! of their health.

use dla_application::work_sizes::{KeptSize, WorkSizeError, WorkSizeStore};
use dla_domain::{installation::InstallationId, library::WorkSize};
use rusqlite::params;

use crate::SqliteLibraryStore;

impl WorkSizeStore for SqliteLibraryStore {
    fn list_sizes(&self) -> Result<Vec<KeptSize>, WorkSizeError> {
        self.with_connection(|connection| {
            connection
                .prepare_cached(
                    "SELECT installation_id, folder, package_prepared_at, bytes, files,
                            measured_at, changed
                     FROM library_installation_size",
                )?
                .query_map([], |row| {
                    Ok(KeptSize {
                        size: WorkSize {
                            installation_id: InstallationId(row.get(0)?),
                            bytes: row.get::<_, i64>(3)?.unsigned_abs(),
                            files: row.get::<_, i64>(4)?.unsigned_abs(),
                            measured_at: row.get(5)?,
                        },
                        folder: row.get(1)?,
                        package_prepared_at: row.get(2)?,
                        changed: row.get(6)?,
                    })
                })?
                .collect()
        })
        .map_err(persistence)
    }

    fn save_size(&self, kept: &KeptSize) -> Result<bool, WorkSizeError> {
        self.with_connection(|connection| {
            connection
                .prepare_cached(
                    "INSERT INTO library_installation_size (
                         installation_id, folder, package_prepared_at, bytes, files,
                         measured_at, changed
                     )
                     SELECT installation_id, ?2, ?3, ?4, ?5, ?6, ?7
                     FROM library_installation WHERE installation_id = ?1
                     ON CONFLICT (installation_id) DO UPDATE SET
                         folder = excluded.folder,
                         package_prepared_at = excluded.package_prepared_at,
                         bytes = excluded.bytes,
                         files = excluded.files,
                         measured_at = excluded.measured_at,
                         changed = excluded.changed",
                )?
                .execute(params![
                    kept.size.installation_id.0,
                    kept.folder,
                    kept.package_prepared_at,
                    i64::try_from(kept.size.bytes).unwrap_or(i64::MAX),
                    i64::try_from(kept.size.files).unwrap_or(i64::MAX),
                    kept.size.measured_at,
                    kept.changed,
                ])
                .map(|saved| saved > 0)
        })
        .map_err(persistence)
    }

    fn mark_size_changed(&self, installation_id: &InstallationId) -> Result<(), WorkSizeError> {
        self.with_connection(|connection| {
            connection
                .prepare_cached(
                    "UPDATE library_installation_size SET changed = 1
                     WHERE installation_id = ?1",
                )?
                .execute([&installation_id.0])
        })
        .map(|_| ())
        .map_err(persistence)
    }
}

fn persistence(error: impl std::fmt::Display) -> WorkSizeError {
    WorkSizeError::Persistence(error.to_string())
}
