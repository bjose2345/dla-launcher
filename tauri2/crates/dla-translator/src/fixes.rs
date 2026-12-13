//! Fixes fetched by exact paths from the read-only overlay service
//! (ADR 0093): `<WORK>/fixes/<day>/<LETTER>/manifest.json` and the zip it
//! names, listed under the index's `fixes` key.

use dla_application::fixes::{FixError, PublishedFixes, PublishedLetter, read_fix_manifest};
use dla_domain::fix::FixLetter;

use crate::pack::{
    ArchivePacks, FileError, MANIFEST_FILE, MAX_SMALL_BYTES, OVERLAYS, Unlisted, is_day, safe_work,
};

impl PublishedFixes for ArchivePacks {
    fn latest(&self, work: &str, day: &str) -> Result<PublishedLetter, FixError> {
        if !safe_work(work) || !is_day(day) {
            return Ok(PublishedLetter::None);
        }
        match self.listed(false) {
            Ok(listed) => Ok(listed
                .latest_fix(work, day)
                .map_or(PublishedLetter::None, PublishedLetter::Letter)),
            Err(Unlisted::File(FileError::NotFound)) => Ok(PublishedLetter::None),
            Err(Unlisted::File(FileError::SignedOut)) => Ok(PublishedLetter::SignedOut),
            Err(Unlisted::File(FileError::Forbidden)) => Ok(PublishedLetter::Refused),
            Err(unlisted) => Err(index_failure(unlisted)),
        }
    }

    fn download(&self, work: &str, day: &str, letter: FixLetter) -> Result<Vec<u8>, FixError> {
        if !safe_work(work) || !is_day(day) {
            return Err(FixError::NotListed);
        }
        let listed = self.listed(true).map_err(index_failure)?;
        if listed.latest_fix(work, day) != Some(letter) {
            return Err(FixError::NotListed);
        }
        let folder = format!("{OVERLAYS}/{work}/fixes/{day}/{letter}");
        let manifest = self
            .files
            .read(&format!("{folder}/{MANIFEST_FILE}"), MAX_SMALL_BYTES)
            .map_err(file_failure)?;
        let manifest = read_fix_manifest(&manifest).map_err(FixError::Unavailable)?;
        let zip = self
            .files
            .read(&format!("{folder}/{}", manifest.name), manifest.size)
            .map_err(file_failure)?;
        if !manifest.matches(&zip) {
            return Err(FixError::Unavailable(format!(
                "{} does not match {MANIFEST_FILE}; it may still be uploading",
                manifest.name
            )));
        }
        Ok(zip)
    }
}

fn index_failure(unlisted: Unlisted) -> FixError {
    match unlisted {
        Unlisted::File(error) => file_failure(error),
        Unlisted::Invalid(error) => FixError::Unavailable(error.to_string()),
    }
}

fn file_failure(error: FileError) -> FixError {
    match error {
        FileError::NotFound => FixError::Unavailable("not in the archive".to_owned()),
        FileError::Forbidden => FixError::Refused,
        FileError::SignedOut => FixError::SignedOut,
        FileError::Other(message) => FixError::Unavailable(message),
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path, sync::Arc};

    use dla_application::translation::TranslationPacks;
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};

    use super::*;
    use crate::FolderFiles;

    fn letter(text: &str) -> FixLetter {
        FixLetter::parse(text).unwrap()
    }

    fn write_index(root: &Path, fixes: Value) {
        let index = json!({
            "format": 1,
            "works": {"RJ1": {"en": "2026-11-07T12:00:00Z"}},
            "versions": {"RJ1": {"en": ["2020-01-02"]}},
            "fixes": fixes
        });
        fs::write(root.join("index.json"), index.to_string()).unwrap();
    }

    /// A letter folder as the owner uploads it; `listed` is what its
    /// manifest says of the zip.
    fn upload(root: &Path, letter: &str, zip: &[u8], listed: &[u8]) {
        let folder = root.join("RJ9/fixes/2024-05-01").join(letter);
        fs::create_dir_all(&folder).unwrap();
        let name = format!("RJ9-0badc0de-{letter}.zip");
        fs::write(folder.join(&name), zip).unwrap();
        let manifest = json!({"archive": {
            "name": name,
            "size": listed.len(),
            "sha256": hex::encode_upper(Sha256::digest(listed))
        }, "tool": "another"});
        fs::write(folder.join("manifest.json"), manifest.to_string()).unwrap();
    }

    fn download(packs: &ArchivePacks, letter: FixLetter) -> Result<Vec<u8>, FixError> {
        PublishedFixes::download(packs, "RJ9", "2024-05-01", letter)
    }

    fn packs(root: &Path) -> ArchivePacks {
        ArchivePacks::new(Arc::new(FolderFiles::new(root.to_owned())))
    }

    #[test]
    fn offers_the_highest_letter_of_the_exact_day() {
        let root = tempfile::tempdir().unwrap();
        write_index(
            root.path(),
            json!({"RJ9": {"2024-05-01": ["C", "D"], "2023-01-01": ["E"]}}),
        );
        let packs = packs(root.path());
        assert_eq!(
            packs.latest("RJ9", "2024-05-01").unwrap(),
            PublishedLetter::Letter(letter("D"))
        );
        for (work, day) in [
            ("RJ9", "2024-05-02"),
            ("RJ1", "2020-01-02"),
            ("RJ9", "2024-5-01"),
            ("../RJ9", "2024-05-01"),
        ] {
            assert_eq!(packs.latest(work, day).unwrap(), PublishedLetter::None);
        }
    }

    #[test]
    fn a_wrong_fixes_entry_is_left_out_and_costs_no_translation() {
        for (fixes, expected) in [
            (json!(5), None),
            (json!(["RJ9"]), None),
            (json!({"RJ9": ["2024-05-01"]}), None),
            (json!({"RJ9": {"2024-05-01": "D"}}), None),
            (json!({"RJ9": {"2024-05-01": []}}), None),
            (
                json!({"RJ9": {"2024-05-01": ["d", "CD", 3, null, ""]}}),
                None,
            ),
            (
                json!({"RJ9": {"2024-05-01": ["d", "B", 3, "CD", "C"], "May 1": ["Z"]}, "../x": {"2024-05-01": ["Z"]}}),
                Some(letter("C")),
            ),
        ] {
            let root = tempfile::tempdir().unwrap();
            write_index(root.path(), fixes.clone());
            let packs = packs(root.path());
            let latest = match packs.latest("RJ9", "2024-05-01").unwrap() {
                PublishedLetter::Letter(letter) => Some(letter),
                PublishedLetter::None => None,
                other => panic!("{other:?} for {fixes}"),
            };
            assert_eq!(latest, expected, "{fixes}");
            assert_eq!(packs.translated_works().unwrap().len(), 1, "{fixes}");
            assert!(matches!(
                packs.find("RJ1", Some("2020-01-02")).unwrap(),
                dla_application::translation::PackLookup::None
            ));
        }
    }

    #[test]
    fn a_signed_out_or_refused_account_is_told_so() {
        struct Refusing(FileError);
        impl crate::ArchiveFiles for Refusing {
            fn read(&self, _path: &str, _limit: u64) -> Result<Vec<u8>, FileError> {
                Err(self.0.clone())
            }
        }
        let latest = |error: FileError| {
            ArchivePacks::new(Arc::new(Refusing(error))).latest("RJ9", "2024-05-01")
        };
        assert_eq!(
            latest(FileError::SignedOut).unwrap(),
            PublishedLetter::SignedOut
        );
        assert_eq!(
            latest(FileError::Forbidden).unwrap(),
            PublishedLetter::Refused
        );
        assert_eq!(latest(FileError::NotFound).unwrap(), PublishedLetter::None);
        assert!(matches!(
            latest(FileError::Other("down".to_owned())),
            Err(FixError::Unavailable(_))
        ));
    }

    #[test]
    fn downloads_the_listed_zip_after_reading_the_index_afresh() {
        let root = tempfile::tempdir().unwrap();
        write_index(root.path(), json!({"RJ9": {"2024-05-01": ["C", "D"]}}));
        upload(root.path(), "D", b"fix zip D", b"fix zip D");
        upload(root.path(), "E", b"fix zip E", b"fix zip E");
        let packs = packs(root.path());
        assert_eq!(
            packs.latest("RJ9", "2024-05-01").unwrap(),
            PublishedLetter::Letter(letter("D"))
        );
        assert_eq!(download(&packs, letter("D")).unwrap(), b"fix zip D");
        assert!(matches!(
            download(&packs, letter("C")),
            Err(FixError::NotListed)
        ));

        write_index(root.path(), json!({"RJ9": {"2024-05-01": ["C", "D", "E"]}}));
        assert!(matches!(
            download(&packs, letter("D")),
            Err(FixError::NotListed)
        ));
        assert_eq!(
            packs.latest("RJ9", "2024-05-01").unwrap(),
            PublishedLetter::Letter(letter("E"))
        );
        assert_eq!(download(&packs, letter("E")).unwrap(), b"fix zip E");
    }

    #[test]
    fn a_zip_that_differs_from_its_manifest_or_is_missing_is_unavailable() {
        let root = tempfile::tempdir().unwrap();
        write_index(root.path(), json!({"RJ9": {"2024-05-01": ["D"]}}));
        let packs = packs(root.path());
        assert!(matches!(
            download(&packs, letter("D")),
            Err(FixError::Unavailable(_))
        ));
        upload(root.path(), "D", b"fix zip D", b"fix zip d");
        assert!(matches!(
            download(&packs, letter("D")),
            Err(FixError::Unavailable(_))
        ));
        upload(root.path(), "D", b"fix zip D!", b"fix zip D");
        assert!(matches!(
            download(&packs, letter("D")),
            Err(FixError::Unavailable(_))
        ));
    }
}
