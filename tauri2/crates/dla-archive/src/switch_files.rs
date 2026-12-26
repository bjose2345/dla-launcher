//! Files that wait beside a game's folder and are renamed into it: the disk
//! side of what a fix (ADR 0094) and an add-on (ADR 0120) share.

use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Read, Write},
    marker::PhantomData,
    path::{Path, PathBuf},
};

use dla_application::file_switch::{FixPlace, GameFileMoves};
use dla_domain::{
    fix::{FileHash, InstalledEntry, InstalledEntryKind},
    installation::{InstallationId, RelativePath},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use walkdir::WalkDir;

use crate::{installer::rename_directory_noreplace, portable_relative_path};

const ASIDE_MARKER: &str = "aside.json";

/// Whose folders aside these are. One is `<prefix><operation id>` beside the
/// game folder: outside it, so that no scan, check or start-file choice reads
/// the copies, and on its volume, so that every move is a rename.
pub trait SwitchKind: Send + Sync {
    const PREFIX: &'static str;
}

pub struct SwitchFiles<K>(PhantomData<K>);

impl<K> SwitchFiles<K> {
    pub fn new() -> Self {
        Self(PhantomData)
    }
}

impl<K> Default for SwitchFiles<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: SwitchKind> SwitchFiles<K> {
    /// Makes the empty folder aside with its marker.
    pub(crate) fn make_aside(
        &self,
        root: &str,
        installation_id: &InstallationId,
        operation_id: &str,
    ) -> Result<PathBuf, String> {
        let aside = aside_path::<K>(root, operation_id)?;
        fs::create_dir(&aside).map_err(|error| format!("{}: {error}", aside.display()))?;
        let marker = serde_json::to_vec(&AsideMarker {
            installation_id: installation_id.0.clone(),
            operation_id: operation_id.to_owned(),
        })
        .map_err(|error| error.to_string())?;
        write_new(&aside.join(ASIDE_MARKER), &marker)?;
        for folder in ["old", "new"] {
            fs::create_dir(aside.join(folder)).map_err(|error| error.to_string())?;
        }
        Ok(aside)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct AsideMarker {
    installation_id: String,
    operation_id: String,
}

impl<K: SwitchKind> GameFileMoves for SwitchFiles<K> {
    fn installed(&self, root: &str) -> Result<Vec<InstalledEntry>, String> {
        installed_entries(Path::new(root))
    }

    fn aside_root(&self, root: &str, operation_id: &str) -> Result<String, String> {
        aside_path::<K>(root, operation_id).map(|path| path.to_string_lossy().into_owned())
    }

    fn hash(
        &self,
        root: &str,
        operation_id: &str,
        place: &FixPlace,
    ) -> Result<Option<FileHash>, String> {
        let path = place_path::<K>(root, operation_id, place)?;
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => {
                let mut file = File::open(&path).map_err(|error| error.to_string())?;
                copy_hashed(&mut file, &mut io::sink())
                    .map(Some)
                    .map_err(|error| error.to_string())
            }
            Ok(_) => Err(format!("{} is not a regular file", path.display())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    fn move_file(
        &self,
        root: &str,
        operation_id: &str,
        from: &FixPlace,
        to: &FixPlace,
    ) -> Result<(), String> {
        let from = place_path::<K>(root, operation_id, from)?;
        let to = place_path::<K>(root, operation_id, to)?;
        match fs::symlink_metadata(&from) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err(format!("{} is not a regular file", from.display())),
            Err(error) => return Err(format!("{}: {error}", from.display())),
        }
        rename_directory_noreplace(&from, &to)
            .map_err(|error| format!("{} to {}: {error}", from.display(), to.display()))
    }

    fn make_folder(&self, root: &str, path: &RelativePath) -> Result<(), String> {
        let folder = inside(Path::new(root), path)?;
        fs::create_dir(&folder).map_err(|error| format!("{}: {error}", folder.display()))
    }

    fn remove_empty_folder(&self, root: &str, path: &RelativePath) -> Result<bool, String> {
        let folder = inside(Path::new(root), path)?;
        match fs::symlink_metadata(&folder) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(format!("{}: {error}", folder.display())),
        }
        let empty = fs::read_dir(&folder)
            .map_err(|error| error.to_string())?
            .next()
            .is_none();
        if !empty {
            return Ok(false);
        }
        fs::remove_dir(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
        Ok(true)
    }

    fn aside_present(
        &self,
        root: &str,
        installation_id: &InstallationId,
        operation_id: &str,
    ) -> Result<bool, String> {
        let aside = aside_path::<K>(root, operation_id)?;
        Ok(read_marker(&aside).is_some_and(|marker| {
            marker.installation_id == installation_id.0 && marker.operation_id == operation_id
        }))
    }

    fn delete_aside(&self, root: &str, operation_id: &str) -> Result<(), String> {
        remove_aside(&aside_path::<K>(root, operation_id)?)
    }

    fn carry_aside(
        &self,
        from_root: &str,
        to_root: &str,
        operation_id: &str,
    ) -> Result<(), String> {
        let from = aside_path::<K>(from_root, operation_id)?;
        let to = aside_path::<K>(to_root, operation_id)?;
        rename_directory_noreplace(&from, &to)
            .map_err(|error| format!("{} to {}: {error}", from.display(), to.display()))
    }

    fn remove_orphan_asides(
        &self,
        roots: &[String],
        keep: &BTreeSet<String>,
    ) -> Result<u64, String> {
        let parents = roots
            .iter()
            .filter_map(|root| Path::new(root).parent().map(Path::to_path_buf))
            .collect::<BTreeSet<_>>();
        let mut removed = 0;
        for parent in parents {
            let entries = match fs::read_dir(&parent) {
                Ok(entries) => entries,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(format!("{}: {error}", parent.display())),
            };
            for entry in entries {
                let entry = entry.map_err(|error| error.to_string())?;
                let name = entry.file_name().to_string_lossy().into_owned();
                let Some(operation_id) = name.strip_prefix(K::PREFIX) else {
                    continue;
                };
                if keep.contains(operation_id) || !is_operation_id(operation_id) {
                    continue;
                }
                let path = entry.path();
                let orphan = match read_marker(&path) {
                    Some(marker) => marker.operation_id == operation_id,
                    // Cut short before its marker was written.
                    None => fs::read_dir(&path).is_ok_and(|mut inside| inside.next().is_none()),
                };
                if orphan {
                    remove_aside(&path)?;
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }
}

fn is_operation_id(text: &str) -> bool {
    text.len() == 36 && Uuid::parse_str(text).is_ok()
}

fn aside_path<K: SwitchKind>(root: &str, operation_id: &str) -> Result<PathBuf, String> {
    if !is_operation_id(operation_id) {
        return Err(format!("{operation_id:?} is not an operation id"));
    }
    let parent = Path::new(root)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or("the game folder has no folder around it")?;
    Ok(parent.join(format!("{}{operation_id}", K::PREFIX)))
}

fn read_marker(aside: &Path) -> Option<AsideMarker> {
    let metadata = fs::symlink_metadata(aside).ok()?;
    if !metadata.is_dir() {
        return None;
    }
    let marker = aside.join(ASIDE_MARKER);
    if !fs::symlink_metadata(&marker).is_ok_and(|metadata| metadata.is_file()) {
        return None;
    }
    serde_json::from_slice(&fs::read(marker).ok()?).ok()
}

fn remove_aside(aside: &Path) -> Result<(), String> {
    match fs::symlink_metadata(aside) {
        Ok(metadata) if metadata.is_dir() => {
            fs::remove_dir_all(aside).map_err(|error| format!("{}: {error}", aside.display()))
        }
        Ok(_) => Err(format!("{} is not a folder", aside.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{}: {error}", aside.display())),
    }
}

/// Where a file that moves lies on disk.
pub(crate) fn place_path<K: SwitchKind>(
    root: &str,
    operation_id: &str,
    place: &FixPlace,
) -> Result<PathBuf, String> {
    let kept = |folder: &str, slot: u32| -> Result<PathBuf, String> {
        let aside = aside_path::<K>(root, operation_id)?;
        match fs::symlink_metadata(&aside) {
            Ok(metadata) if metadata.is_dir() => Ok(aside.join(folder).join(slot.to_string())),
            Ok(_) => Err(format!("{} is not a folder", aside.display())),
            Err(error) => Err(format!("{}: {error}", aside.display())),
        }
    };
    match place {
        FixPlace::Game(path) => inside(Path::new(root), path),
        FixPlace::Old(slot) => kept("old", *slot),
        FixPlace::New(slot) => kept("new", *slot),
    }
}

/// `path` under `root`, refused when `root` or a folder on the way is a link
/// or a file. A part that does not exist ends the check.
pub(crate) fn inside(root: &Path, path: &RelativePath) -> Result<PathBuf, String> {
    match fs::symlink_metadata(root) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(format!("{} is not a folder", root.display())),
        Err(error) => return Err(format!("{}: {error}", root.display())),
    }
    let parts = path.as_str().split('/').collect::<Vec<_>>();
    let mut current = root.to_path_buf();
    let mut exists = true;
    for part in &parts[..parts.len() - 1] {
        current.push(part);
        if !exists {
            continue;
        }
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err(format!("{} is a file or a link", current.display())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => exists = false,
            Err(error) => return Err(format!("{}: {error}", current.display())),
        }
    }
    current.push(parts[parts.len() - 1]);
    Ok(current)
}

/// The permission bits of the installed file at `installed`, set on the
/// file that replaces it, so that a native program stays executable. Only
/// the bits for reading, writing and running are taken. Nothing when the
/// file is gone or no longer a file: the check before the intent says so.
#[cfg(unix)]
pub(crate) fn take_permissions(
    root: &Path,
    installed: &RelativePath,
    file: &File,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let path = inside(root, installed)?;
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => file
            .set_permissions(fs::Permissions::from_mode(
                metadata.permissions().mode() & 0o777,
            ))
            .map_err(|error| format!("{}: {error}", path.display())),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// Windows has no permission bits a game needs; a file keeps what its
/// folder gives it.
#[cfg(not(unix))]
pub(crate) fn take_permissions(
    _root: &Path,
    _installed: &RelativePath,
    _file: &File,
) -> Result<(), String> {
    Ok(())
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file =
        File::create_new(path).map_err(|error| format!("{}: {error}", path.display()))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("{}: {error}", path.display()))
}

/// Copies everything `from` gives into `into`, hashing it.
pub(crate) fn copy_hashed(from: &mut dyn Read, into: &mut dyn Write) -> io::Result<FileHash> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    let mut bytes = 0_u64;
    loop {
        let read = from.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        into.write_all(&buffer[..read])?;
        bytes += read as u64;
    }
    into.flush()?;
    Ok(FileHash {
        sha256: hex::encode(hasher.finalize()),
        bytes,
    })
}

/// Every file, folder and other entry under `root`. Links are reported as
/// such and not followed; an entry whose name is not portable text is left
/// out.
pub(crate) fn installed_entries(root: &Path) -> Result<Vec<InstalledEntry>, String> {
    let metadata = fs::symlink_metadata(root).map_err(|error| error.to_string())?;
    if !metadata.is_dir() {
        return Err("the installation's folder is not a folder".to_owned());
    }
    let mut entries = Vec::new();
    for entry in WalkDir::new(root).follow_links(false).min_depth(1) {
        let entry = entry.map_err(|error| error.to_string())?;
        let Some(path) = entry
            .path()
            .strip_prefix(root)
            .ok()
            .and_then(portable_relative_path)
        else {
            continue;
        };
        let file_type = entry.file_type();
        let kind = if file_type.is_symlink() {
            InstalledEntryKind::Other
        } else if file_type.is_dir() {
            InstalledEntryKind::Folder
        } else if file_type.is_file() {
            InstalledEntryKind::File
        } else {
            InstalledEntryKind::Other
        };
        entries.push(InstalledEntry { path, kind });
    }
    Ok(entries)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn lists_an_installation_without_following_links() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("Game/data")).unwrap();
        fs::write(root.path().join("Game/Game.exe"), b"x").unwrap();
        fs::write(root.path().join("Game/data/a.pak"), b"x").unwrap();
        std::os::unix::fs::symlink(root.path().join("Game"), root.path().join("linked")).unwrap();

        let mut entries = installed_entries(root.path())
            .unwrap()
            .into_iter()
            .map(|entry| (entry.path.as_str().to_owned(), entry.kind))
            .collect::<Vec<_>>();
        entries.sort_by(|one, other| one.0.cmp(&other.0));
        assert_eq!(
            entries,
            [
                ("Game".to_owned(), InstalledEntryKind::Folder),
                ("Game/Game.exe".to_owned(), InstalledEntryKind::File),
                ("Game/data".to_owned(), InstalledEntryKind::Folder),
                ("Game/data/a.pak".to_owned(), InstalledEntryKind::File),
                ("linked".to_owned(), InstalledEntryKind::Other),
            ]
        );
        assert!(installed_entries(&root.path().join("Game/Game.exe")).is_err());
    }
}
