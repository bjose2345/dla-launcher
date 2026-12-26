//! The player's corrections of subtitle lines (ADR 0118).

use dla_application::{
    media::MediaError,
    subtitle_corrections::{SubtitleCorrection, SubtitleCorrectionStore},
};
use dla_domain::installation::InstallationId;
use rusqlite::params;

use crate::{
    SqliteLibraryStore,
    media::{numeric_conversion, parse_relative_path, required_u64},
};

impl SubtitleCorrectionStore for SqliteLibraryStore {
    fn read_subtitle_corrections(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<SubtitleCorrection>, MediaError> {
        self.with_connection(|connection| {
            connection
                .prepare_cached(
                    "SELECT relative_path, language, start_ms, end_ms, original, added, text,
                            unsettled
                     FROM library_subtitle_correction
                     WHERE installation_id = ?1
                     ORDER BY relative_path, start_ms, language",
                )?
                .query_map([installation_id.0.as_str()], |row| {
                    Ok(SubtitleCorrection {
                        relative_path: parse_relative_path(0, row.get(0)?)?,
                        language: row.get(1)?,
                        start_ms: numeric_conversion(2, row.get(2)?, u64::try_from)?,
                        end_ms: numeric_conversion(3, row.get(3)?, u64::try_from)?,
                        original: row.get(4)?,
                        added: row.get(5)?,
                        text: row.get(6)?,
                        unsettled: row.get(7)?,
                    })
                })?
                .collect()
        })
        .map_err(MediaError::persistence)
    }

    fn save_subtitle_corrections(
        &self,
        installation_id: &InstallationId,
        corrections: &[SubtitleCorrection],
    ) -> Result<(), MediaError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            transaction
                .prepare_cached(
                    "DELETE FROM library_subtitle_correction WHERE installation_id = ?1",
                )?
                .execute([installation_id.0.as_str()])?;
            for correction in corrections {
                transaction
                    .prepare_cached(
                        "INSERT INTO library_subtitle_correction (
                             installation_id, relative_path, language, start_ms, end_ms,
                             original, added, text, unsettled
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    )?
                    .execute(params![
                        installation_id.0.as_str(),
                        correction.relative_path.as_str(),
                        correction.language,
                        required_u64(correction.start_ms)?,
                        required_u64(correction.end_ms)?,
                        correction.original,
                        correction.added,
                        correction.text,
                        correction.unsettled,
                    ])?;
            }
            transaction.commit()
        })
        .map_err(MediaError::persistence)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use dla_application::{installation::InstallationStore, maintenance::InstalledPathStore};
    use dla_domain::installation::{
        Installation, InstallationDetection, InstallationOverrides, InstallationPlatform,
        InstallationStatus, RelativePath,
    };
    use tempfile::tempdir;

    use super::*;

    pub(crate) fn voice_work(id: &InstallationId) -> Installation {
        Installation {
            id: id.clone(),
            scan_root_id: None,
            root_path: "/works/one".to_owned(),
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
            overrides: InstallationOverrides::default(),
            discovered_at: "2026-12-22T00:00:00Z".to_owned(),
            updated_at: "2026-12-22T00:00:00Z".to_owned(),
        }
    }

    fn correction(path: &str, language: &str, start_ms: u64) -> SubtitleCorrection {
        SubtitleCorrection {
            relative_path: RelativePath::parse(path).expect("path"),
            language: language.to_owned(),
            start_ms,
            end_ms: start_ms + 1_500,
            original: "original".to_owned(),
            added: language == "en",
            text: "corrected".to_owned(),
            unsettled: language == "ja",
        }
    }

    #[test]
    fn keeps_a_works_corrections_until_the_work_leaves_the_library() {
        let directory = tempdir().expect("temporary directory");
        let store = SqliteLibraryStore::open(&directory.path().join("library.sqlite"))
            .expect("library store");
        let work = InstallationId("work-1".to_owned());
        store.create(&voice_work(&work)).expect("work");
        let read = || store.read_subtitle_corrections(&work).expect("corrections");
        assert!(read().is_empty());

        let made = [
            correction("mp3/01.mp3", "en", 1_000),
            correction("mp3/01.mp3", "ja", 1_000),
            correction("wav/02.wav", "ja", 0),
        ];
        store
            .save_subtitle_corrections(&work, &made)
            .expect("save corrections");
        assert_eq!(read(), made);
        let twice = [made[1].clone(), made[1].clone()];
        store
            .save_subtitle_corrections(&work, &twice)
            .expect_err("a line twice");
        assert_eq!(read(), made);

        store
            .rename_paths(&work, &|path| {
                path.starts_with("wav/")
                    .then(|| path.replace("wav/", "WAV/"))
            })
            .expect("rename");
        assert_eq!(
            read()
                .iter()
                .map(|made| made.relative_path.as_str())
                .collect::<Vec<_>>(),
            ["WAV/02.wav", "mp3/01.mp3", "mp3/01.mp3"]
        );

        store
            .with_connection(|connection| {
                connection.execute("DELETE FROM library_installation", [])
            })
            .expect("remove the work");
        assert!(read().is_empty());
    }
}
