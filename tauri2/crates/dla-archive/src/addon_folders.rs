//! The folders of an installed add-on and of its base, read to say where
//! the add-on goes (ADR 0120).

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::UNIX_EPOCH,
};

use dla_application::addons::AddonFolders;
use dla_domain::{fix::InstalledEntry, installation::RelativePath};
use sha2::{Digest, Sha256};

use crate::switch_files::installed_entries;

const BUFFER: usize = 256 * 1024;

#[derive(Default)]
pub struct DesktopAddonFolders {
    /// Sets of pairs found equal, by the names, sizes and times of their
    /// files, so that a card shown again reads no content.
    equal: Mutex<HashSet<[u8; 32]>>,
}

impl DesktopAddonFolders {
    pub fn new() -> Self {
        Self::default()
    }
}

impl AddonFolders for DesktopAddonFolders {
    fn entries(&self, root: &str) -> Result<Vec<InstalledEntry>, String> {
        installed_entries(Path::new(root))
    }

    fn same_files(
        &self,
        from_root: &str,
        to_root: &str,
        pairs: &[(&RelativePath, &RelativePath)],
    ) -> Result<bool, String> {
        let mut seen = Sha256::new();
        let mut files = Vec::with_capacity(pairs.len());
        for (from, to) in pairs {
            let from = Path::new(from_root).join(from.as_str());
            let to = Path::new(to_root).join(to.as_str());
            let (from_size, to_size) = (stamp(&from, &mut seen)?, stamp(&to, &mut seen)?);
            if from_size != to_size {
                return Ok(false);
            }
            files.push((from, to));
        }
        let key = seen.finalize().into();
        let known = |equal: &Mutex<HashSet<[u8; 32]>>| {
            equal
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(&key)
        };
        if known(&self.equal) {
            return Ok(true);
        }
        for (from, to) in &files {
            if !same_content(from, to).map_err(|error| format!("{}: {error}", to.display()))? {
                return Ok(false);
            }
        }
        self.equal
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key);
        Ok(true)
    }

    fn sizes(&self, root: &str, files: &[&RelativePath]) -> Result<Vec<u64>, String> {
        files
            .iter()
            .map(|file| {
                let path = Path::new(root).join(file.as_str());
                fs::symlink_metadata(&path)
                    .map(|metadata| metadata.len())
                    .map_err(|error| format!("{}: {error}", path.display()))
            })
            .collect()
    }

    fn case_counts(&self) -> bool {
        !cfg!(windows)
    }
}

/// Adds what the file is known by to `seen`, and returns its size.
fn stamp(path: &PathBuf, seen: &mut Sha256) -> Result<u64, String> {
    let metadata = fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |time| time.as_nanos());
    seen.update(path.as_os_str().as_encoded_bytes());
    seen.update([0]);
    seen.update(metadata.len().to_le_bytes());
    seen.update(modified.to_le_bytes());
    Ok(metadata.len())
}

pub(crate) fn same_content(one: &Path, other: &Path) -> io::Result<bool> {
    let (mut one, mut other) = (File::open(one)?, File::open(other)?);
    let (mut left, mut right) = (vec![0; BUFFER], vec![0; BUFFER]);
    loop {
        let read = one.read(&mut left)?;
        if read == 0 {
            return Ok(other.read(&mut right[..1])? == 0);
        }
        match other.read_exact(&mut right[..read]) {
            Ok(()) if left[..read] == right[..read] => {}
            Ok(()) => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn files_are_the_same_only_with_the_same_content() {
        let (addon, game) = (tempdir().unwrap(), tempdir().unwrap());
        let root = |folder: &tempfile::TempDir| folder.path().to_string_lossy().into_owned();
        let path = RelativePath::parse("絵.png").unwrap();
        let folders = DesktopAddonFolders::new();
        let same = || folders.same_files(&root(&addon), &root(&game), &[(&path, &path)]);
        let write = |folder: &tempfile::TempDir, content: &[u8]| {
            fs::write(folder.path().join("絵.png"), content).unwrap();
        };
        let long = vec![7; BUFFER + 10];
        let mut other = long.clone();
        other[BUFFER + 5] = 8;

        write(&addon, &long);
        assert!(same().is_err());
        write(&game, &long[1..]);
        assert_eq!(same(), Ok(false));
        write(&game, &other);
        assert_eq!(same(), Ok(false));
        write(&game, &long);
        assert_eq!(same(), Ok(true));
        assert_eq!(same(), Ok(true));
        write(&game, &other[..BUFFER]);
        assert_eq!(same(), Ok(false));
    }
}
