use std::{io, path::Path};

use dla_application::work_sizes::{FolderSize, WorkFolders};
use walkdir::WalkDir;

const ENTRIES_BETWEEN_ASKS: usize = 64;

/// The folders of works on this system's disks.
#[derive(Default)]
pub struct DesktopWorkFolders;

impl WorkFolders for DesktopWorkFolders {
    fn exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }

    fn measure(
        &self,
        path: &str,
        keep_on: &dyn Fn() -> bool,
    ) -> Result<Option<FolderSize>, String> {
        let mut size = FolderSize { bytes: 0, files: 0 };
        // The work's folder may be a link itself; below it none is followed.
        let walk = WalkDir::new(path)
            .follow_root_links(true)
            .follow_links(false);
        for (at, entry) in walk.into_iter().enumerate() {
            if at % ENTRIES_BETWEEN_ASKS == 0 && !keep_on() {
                return Ok(None);
            }
            let read = entry.and_then(|entry| {
                if entry.file_type().is_file() {
                    entry.metadata().map(|metadata| Some(metadata.len()))
                } else {
                    Ok(None)
                }
            });
            match read {
                Ok(Some(bytes)) => {
                    size.bytes = size.bytes.saturating_add(bytes);
                    size.files += 1;
                }
                Ok(None) => {}
                Err(error) if error.io_error().is_some_and(passed_over) => {}
                Err(error) => return Err(error.to_string()),
            }
        }
        // A disk taken out in the middle leaves files that only look deleted.
        Ok(self.exists(path).then_some(size))
    }
}

/// A file deleted while its folder is read, or one this user may not read,
/// leaves the rest to be counted.
fn passed_over(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
    )
}
