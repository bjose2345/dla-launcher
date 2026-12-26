//! The player's word list of a work (ADR 0119).

use dla_application::{
    media::MediaError,
    subtitle_words::{SubtitleWord, SubtitleWordStore},
};
use dla_domain::installation::InstallationId;
use rusqlite::params;

use crate::SqliteLibraryStore;

impl SubtitleWordStore for SqliteLibraryStore {
    fn read_subtitle_words(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<SubtitleWord>, MediaError> {
        self.with_connection(|connection| {
            connection
                .prepare_cached(
                    "SELECT japanese, english
                     FROM library_subtitle_word
                     WHERE installation_id = ?1
                     ORDER BY position",
                )?
                .query_map([installation_id.0.as_str()], |row| {
                    Ok(SubtitleWord {
                        japanese: row.get(0)?,
                        english: row.get(1)?,
                    })
                })?
                .collect()
        })
        .map_err(MediaError::persistence)
    }

    fn save_subtitle_words(
        &self,
        installation_id: &InstallationId,
        words: &[SubtitleWord],
    ) -> Result<(), MediaError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            transaction
                .prepare_cached("DELETE FROM library_subtitle_word WHERE installation_id = ?1")?
                .execute([installation_id.0.as_str()])?;
            for (position, word) in words.iter().enumerate() {
                transaction
                    .prepare_cached(
                        "INSERT INTO library_subtitle_word (
                             installation_id, position, japanese, english
                         ) VALUES (?1, ?2, ?3, ?4)",
                    )?
                    .execute(params![
                        installation_id.0.as_str(),
                        position as i64,
                        word.japanese,
                        word.english,
                    ])?;
            }
            transaction.commit()
        })
        .map_err(MediaError::persistence)
    }
}

#[cfg(test)]
mod tests {
    use dla_application::{installation::InstallationStore, maintenance::InstalledPathStore};
    use tempfile::tempdir;

    use super::*;
    use crate::subtitle_corrections::tests::voice_work;

    #[test]
    fn keeps_a_works_words_in_order_until_the_work_leaves_the_library() {
        let directory = tempdir().expect("temporary directory");
        let store = SqliteLibraryStore::open(&directory.path().join("library.sqlite"))
            .expect("library store");
        let work = InstallationId("work-1".to_owned());
        store.create(&voice_work(&work)).expect("work");
        let read = || store.read_subtitle_words(&work).expect("words");
        assert!(read().is_empty());

        let word = |japanese: &str, english: &str| SubtitleWord {
            japanese: japanese.to_owned(),
            english: english.to_owned(),
        };
        let words = [word("星見亭", "Hoshimi Inn"), word("鈴", "Suzu")];
        store.save_subtitle_words(&work, &words).expect("save");
        assert_eq!(read(), words);
        store
            .save_subtitle_words(&work, &[words[0].clone(), words[0].clone()])
            .expect_err("a word twice");
        assert_eq!(read(), words);

        let turned = [words[1].clone(), words[0].clone()];
        store.save_subtitle_words(&work, &turned).expect("save");
        store
            .rename_paths(&work, &|path| Some(format!("fixed/{path}")))
            .expect("rename");
        assert_eq!(read(), turned);

        store
            .with_connection(|connection| {
                connection.execute("DELETE FROM library_installation", [])
            })
            .expect("remove the work");
        assert!(read().is_empty());
    }
}
