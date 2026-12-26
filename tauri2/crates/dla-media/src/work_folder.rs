use std::path::Path;

use dla_application::media::{FolderFiles, MediaError, WorkFolderReader};
use dla_domain::installation::RelativePath;
use walkdir::{DirEntry, WalkDir};

/// Files and folders the system keeps beside the work's own.
const SYSTEM_NAMES: [&str; 6] = [
    "__macosx",
    "$recycle.bin",
    "system volume information",
    "thumbs.db",
    "ehthumbs.db",
    "desktop.ini",
];

pub struct DesktopWorkFolder;

impl WorkFolderReader for DesktopWorkFolder {
    fn read_folder(
        &self,
        root_path: &str,
        within: &str,
        limit: usize,
    ) -> Result<FolderFiles, MediaError> {
        let root = Path::new(root_path);
        let start = if within.is_empty() {
            root.to_owned()
        } else {
            root.join(
                RelativePath::parse(within)
                    .map_err(MediaError::inventory)?
                    .as_str(),
            )
        };
        let own_folder = start.symlink_metadata().map_err(MediaError::inventory)?;
        if !start.is_dir() || !within.is_empty() && own_folder.is_symlink() {
            return Err(MediaError::inventory("the work's folder is gone"));
        }
        let mut found = FolderFiles {
            files: Vec::new(),
            complete: true,
        };
        let entries = WalkDir::new(&start)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| entry.depth() == 0 || !is_hidden(entry));
        for entry in entries {
            let Ok(entry) = entry else {
                found.complete = false;
                continue;
            };
            if !entry.file_type().is_file() {
                continue;
            }
            if found.files.len() == limit {
                found.complete = false;
                break;
            }
            match crate::inventory_item(root, entry.path()) {
                Ok(item) => found
                    .files
                    .push((item.relative_path, item.size_bytes.unwrap_or_default())),
                Err(_) => found.complete = false,
            }
        }
        Ok(found)
    }

    fn has_file(&self, root_path: &str, path: &RelativePath) -> bool {
        Path::new(root_path).join(path.as_str()).is_file()
    }
}

fn is_hidden(entry: &DirEntry) -> bool {
    let name = entry.file_name().to_string_lossy().to_lowercase();
    name.starts_with('.') || SYSTEM_NAMES.contains(&name.as_str()) || has_hidden_attribute(entry)
}

#[cfg(windows)]
fn has_hidden_attribute(entry: &DirEntry) -> bool {
    use walkdir::os::windows::MetadataExt;

    const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
    entry
        .metadata()
        .is_ok_and(|metadata| metadata.file_attributes() & HIDDEN_OR_SYSTEM != 0)
}

#[cfg(not(windows))]
fn has_hidden_attribute(_entry: &DirEntry) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::{TempDir, tempdir};

    use super::*;

    fn work(files: &[&str]) -> TempDir {
        let root = tempdir().expect("temporary directory");
        for file in files {
            let path = root.path().join(file);
            fs::create_dir_all(path.parent().expect("folder")).expect("folder");
            fs::write(path, b"12345").expect("file");
        }
        root
    }

    fn read(root: &TempDir, within: &str, limit: usize) -> Result<FolderFiles, MediaError> {
        DesktopWorkFolder.read_folder(root.path().to_str().expect("path"), within, limit)
    }

    fn names(found: &FolderFiles) -> Vec<&str> {
        let mut names = found
            .files
            .iter()
            .map(|(path, _)| path.as_str())
            .collect::<Vec<_>>();
        names.sort_unstable();
        names
    }

    #[test]
    fn every_file_of_the_works_folder_is_found_but_hidden_and_system_ones() {
        let deep = "作品/a/b/c/d/e/f/g/h/i/j/k/l/01 深い.mp3";
        let root = work(&[
            deep,
            "作品/おまけ/あとがき.txt",
            "作品/mp3/01.mp3",
            "作品/mp3/._01.mp3",
            "作品/.cache/x.mp3",
            "作品/__MACOSX/01.mp3",
            "作品/mp3/Thumbs.db",
            "作品/Desktop.ini",
            "another work/01.mp3",
        ]);

        let found = read(&root, "作品", 100).expect("files");

        assert!(found.complete);
        assert_eq!(
            names(&found),
            [deep, "作品/mp3/01.mp3", "作品/おまけ/あとがき.txt"]
        );
        assert!(found.files.iter().all(|(_, size)| *size == 5));
        assert_eq!(read(&root, "", 100).expect("files").files.len(), 4);
        let path = root.path().to_str().expect("path");
        let there = |file: &str| {
            DesktopWorkFolder.has_file(path, &RelativePath::parse(file).expect("path"))
        };
        assert!(there(deep));
        assert!(!there("作品/mp3") && !there("作品/mp3/02.mp3"));
    }

    #[test]
    fn reading_stops_at_the_limit_and_says_so() {
        let root = work(&["1.mp3", "2.mp3", "3.mp3"]);

        let all = read(&root, "", 3).expect("files");
        assert_eq!((all.files.len(), all.complete), (3, true));
        let some = read(&root, "", 2).expect("files");
        assert_eq!((some.files.len(), some.complete), (2, false));
    }

    #[test]
    fn a_folder_outside_the_root_or_gone_is_refused() {
        let root = work(&["作品/01.mp3"]);

        for within in ["..", "作品/../..", "/etc", "gone", "作品/01.mp3"] {
            assert!(read(&root, within, 10).is_err(), "{within}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        use std::os::unix::fs::symlink;

        let root = work(&["作品/01.mp3"]);
        let outside = work(&["private.mp3"]);
        symlink(outside.path(), root.path().join("作品/escape")).expect("link");
        symlink(
            outside.path().join("private.mp3"),
            root.path().join("作品/02.mp3"),
        )
        .expect("link");
        symlink(outside.path(), root.path().join("linked")).expect("link");

        assert_eq!(
            names(&read(&root, "作品", 10).expect("files")),
            ["作品/01.mp3"]
        );
        assert!(read(&root, "linked", 10).is_err());
    }

    #[test]
    #[ignore = "measures a made-up work of 3,000 files"]
    fn times_a_large_work() {
        let names = (0..3_000)
            .map(|number| {
                format!(
                    "{}/file {number}.mp3",
                    ["part"; 12].join("/") + &format!(" {}", number % 40)
                )
            })
            .collect::<Vec<_>>();
        let root = work(&names.iter().map(String::as_str).collect::<Vec<_>>());
        let start = std::time::Instant::now();
        let found = read(&root, "", 20_000).expect("files");
        println!("{} files in {:?}", found.files.len(), start.elapsed());
    }
}
