use std::{fs, path::Path, sync::OnceLock};

use dla_sqlite::SqliteLibraryStore;
use tempfile::tempdir;

/// Opens a new library at `path`. Running every migration takes far longer
/// than a step of these tests, so a test program does it once and each
/// library starts as a copy of that empty one.
pub fn open_new(path: &Path) -> SqliteLibraryStore {
    static EMPTY: OnceLock<Vec<u8>> = OnceLock::new();
    let empty = EMPTY.get_or_init(|| {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("library.sqlite");
        drop(SqliteLibraryStore::open(&path).expect("library"));
        // Pages still in the write-ahead log would be missing from the copy.
        assert!(!directory.path().join("library.sqlite-wal").exists());
        fs::read(path).expect("migrated library")
    });
    fs::write(path, empty).expect("library copy");
    SqliteLibraryStore::open(path).expect("library")
}
