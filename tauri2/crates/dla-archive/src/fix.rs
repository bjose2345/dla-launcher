//! A fix's zip, checked entry by entry by the rules of the index command
//! (ADR 0093), and an installation's entries as a fix's placement reads them
//! (ADR 0094).

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs::{self, File},
    io::{self, BufWriter, Cursor, Read, Write},
    path::{Path, PathBuf},
};

use dla_application::fixes::{FixFiles, FixPlace};
use dla_domain::{
    fix::{FileHash, FixFile, InstalledEntry, InstalledEntryKind, PlacedFile},
    installation::{InstallationId, RelativePath},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use walkdir::WalkDir;
use zip::{CompressionMethod, ZipArchive};

use crate::{installer::rename_directory_noreplace, portable_relative_path, shift_jis_name};

const MAX_ENTRIES: usize = 4096;
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const FILE_TYPE: u32 = 0o170_000;
const REGULAR_FILE: u32 = 0o100_000;
const FOLDER: u32 = 0o040_000;
const WINDOWS_FORBIDDEN: &str = "<>:\"|?*\\";
const DEVICE_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];
/// A fix's folder aside is `.dla-fix-<operation id>` beside the game
/// folder: outside it, so that no scan, check or start-file choice reads
/// the copies, and on its volume, so that every move is a rename.
const ASIDE_PREFIX: &str = ".dla-fix-";
const ASIDE_MARKER: &str = "aside.json";

#[derive(Default)]
pub struct DesktopFixFiles;

impl DesktopFixFiles {
    pub fn new() -> Self {
        Self
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct AsideMarker {
    installation_id: String,
    operation_id: String,
}

impl FixFiles for DesktopFixFiles {
    fn read_zip(&self, zip: &[u8]) -> Result<Vec<FixFile>, String> {
        read_fix_zip(zip)
    }

    fn installed(&self, root: &str) -> Result<Vec<InstalledEntry>, String> {
        installed_entries(Path::new(root))
    }

    fn aside_root(&self, root: &str, operation_id: &str) -> Result<String, String> {
        aside_path(root, operation_id).map(|path| path.to_string_lossy().into_owned())
    }

    fn stage(
        &self,
        root: &str,
        installation_id: &InstallationId,
        operation_id: &str,
        zip: &[u8],
        files: &[PlacedFile],
    ) -> Result<Vec<FileHash>, String> {
        let aside = aside_path(root, operation_id)?;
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
        let mut archive = open_zip(zip)?;
        let entries = checked_entries(&mut archive)?
            .into_iter()
            .map(|(index, path, bytes)| (path, (index, bytes)))
            .collect::<HashMap<_, _>>();
        let mut written = Vec::with_capacity(files.len());
        for (slot, placed) in files.iter().enumerate() {
            let (index, bytes) = *entries
                .get(&placed.from)
                .ok_or_else(|| format!("the zip holds no {}", placed.from))?;
            let target = aside.join("new").join(slot.to_string());
            let file = File::create_new(&target).map_err(|error| error.to_string())?;
            let mut out = BufWriter::new(file);
            let hash = copy_entry(&mut archive, index, placed.from.as_str(), bytes, &mut out)?;
            let file = out.into_inner().map_err(|error| error.to_string())?;
            if placed.replaces {
                take_permissions(Path::new(root), &placed.to, &file)?;
            }
            // The intent is written next: its files must be on disk first.
            file.sync_all().map_err(|error| error.to_string())?;
            written.push(hash);
        }
        Ok(written)
    }

    fn hash(
        &self,
        root: &str,
        operation_id: &str,
        place: &FixPlace,
    ) -> Result<Option<FileHash>, String> {
        let path = place_path(root, operation_id, place)?;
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
        let from = place_path(root, operation_id, from)?;
        let to = place_path(root, operation_id, to)?;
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
        let aside = aside_path(root, operation_id)?;
        Ok(read_marker(&aside).is_some_and(|marker| {
            marker.installation_id == installation_id.0 && marker.operation_id == operation_id
        }))
    }

    fn delete_aside(&self, root: &str, operation_id: &str) -> Result<(), String> {
        remove_aside(&aside_path(root, operation_id)?)
    }

    fn carry_aside(
        &self,
        from_root: &str,
        to_root: &str,
        operation_id: &str,
    ) -> Result<(), String> {
        let from = aside_path(from_root, operation_id)?;
        let to = aside_path(to_root, operation_id)?;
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
                let Some(operation_id) = name.strip_prefix(ASIDE_PREFIX) else {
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

fn aside_path(root: &str, operation_id: &str) -> Result<PathBuf, String> {
    if !is_operation_id(operation_id) {
        return Err(format!("{operation_id:?} is not an operation id"));
    }
    let parent = Path::new(root)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or("the game folder has no folder around it")?;
    Ok(parent.join(format!("{ASIDE_PREFIX}{operation_id}")))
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

/// Where a file a fix moves lies on disk.
fn place_path(root: &str, operation_id: &str, place: &FixPlace) -> Result<PathBuf, String> {
    let kept = |folder: &str, slot: u32| -> Result<PathBuf, String> {
        let aside = aside_path(root, operation_id)?;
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
fn inside(root: &Path, path: &RelativePath) -> Result<PathBuf, String> {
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
fn take_permissions(root: &Path, installed: &RelativePath, file: &File) -> Result<(), String> {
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
fn take_permissions(_root: &Path, _installed: &RelativePath, _file: &File) -> Result<(), String> {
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
fn copy_hashed(from: &mut dyn Read, into: &mut dyn Write) -> io::Result<FileHash> {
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

fn open_zip(zip: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>, String> {
    ZipArchive::new(Cursor::new(zip)).map_err(|error| format!("no zip that can be read ({error})"))
}

/// Every file of a fix's zip, each entry read whole. The error says what the
/// zip holds that the launcher must never write.
fn read_fix_zip(zip: &[u8]) -> Result<Vec<FixFile>, String> {
    let mut archive = open_zip(zip)?;
    let mut checked = Vec::new();
    for (index, path, bytes) in checked_entries(&mut archive)? {
        copy_entry(&mut archive, index, path.as_str(), bytes, &mut io::sink())?;
        checked.push(FixFile { path, bytes });
    }
    Ok(checked)
}

/// The zip's file entries, each with its index and stated size, after every
/// check that needs no unpacking.
fn checked_entries(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
) -> Result<Vec<(usize, RelativePath, u64)>, String> {
    if archive.len() > MAX_ENTRIES {
        return Err(format!(
            "{} entries, more than the {MAX_ENTRIES} a fix may have",
            archive.len()
        ));
    }
    let mut files = Vec::new();
    let mut folders = Vec::new();
    let mut total = 0_u64;
    for index in 0..archive.len() {
        let entry = archive
            .by_index_raw(index)
            .map_err(|error| format!("an entry that cannot be read ({error})"))?;
        let name = match shift_jis_name(entry.name_raw()) {
            Some(name) => name,
            None => entry
                .name()
                .map_err(|error| format!("an entry that cannot be read ({error})"))?
                .into_owned(),
        };
        let (path, folder) = match name.strip_suffix('/') {
            Some(path) => (path.to_owned(), true),
            None => (name.clone(), false),
        };
        if let Some(problem) = name_problem(&path) {
            return Err(format!("the entry {name:?}, with {problem}"));
        }
        if entry.encrypted() {
            return Err(format!("the encrypted entry {name:?}"));
        }
        let kind = entry.unix_mode().map_or(0, |mode| mode & FILE_TYPE);
        if kind != 0 && kind != if folder { FOLDER } else { REGULAR_FILE } {
            return Err(format!(
                "the entry {name:?}, a link or another special entry"
            ));
        }
        if folder {
            if entry.size() != 0 {
                return Err(format!("the entry {name:?}, a folder with bytes in it"));
            }
            folders.push(path);
            continue;
        }
        if !matches!(
            entry.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        ) {
            return Err(format!(
                "the entry {name:?}, with a compression other than stored and deflate"
            ));
        }
        if entry.size() > MAX_FILE_BYTES {
            return Err(format!(
                "the entry {name:?}, larger than the {} MiB a fix file may be",
                MAX_FILE_BYTES >> 20
            ));
        }
        total += entry.size();
        if total > MAX_TOTAL_BYTES {
            return Err(format!(
                "more than the {} MiB a fix may write",
                MAX_TOTAL_BYTES >> 20
            ));
        }
        files.push((index, path, entry.size()));
    }
    if files.is_empty() {
        return Err("no file".to_owned());
    }
    let paths = files
        .iter()
        .map(|(_, path, _)| path.as_str())
        .collect::<Vec<_>>();
    if let Some(problem) = layout_problem(&paths, &folders) {
        return Err(problem);
    }
    files
        .into_iter()
        .map(|(index, path, bytes)| {
            RelativePath::parse(path.clone())
                .map(|path| (index, path, bytes))
                .map_err(|error| format!("the entry {path:?}, with {error}"))
        })
        .collect()
}

/// Unpacks one checked entry whole into `into`: its checksum checked and its
/// length exactly the size it states.
fn copy_entry(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    index: usize,
    path: &str,
    bytes: u64,
    into: &mut dyn Write,
) -> Result<FileHash, String> {
    let entry = archive
        .by_index(index)
        .map_err(|error| format!("the entry {path:?}, which cannot be unpacked ({error})"))?;
    // Read one byte past the stated size: the checksum is checked at the
    // end of the entry, and an entry longer than stated shows.
    let hash = copy_hashed(&mut entry.take(bytes + 1), into)
        .map_err(|error| format!("the entry {path:?}, which cannot be unpacked ({error})"))?;
    if hash.bytes != bytes {
        return Err(format!(
            "the entry {path:?}, which is not the size its header says"
        ));
    }
    Ok(hash)
}

/// Why a fix may not write the file or folder `path`, from the top of its
/// zip.
fn name_problem(path: &str) -> Option<String> {
    for part in path.split('/') {
        if part.is_empty() {
            return Some("an empty folder name or a path from the root".to_owned());
        }
        if part.starts_with('.') {
            return Some(format!("a name that starts with a dot ({part})"));
        }
        if part.ends_with(['.', ' ']) {
            return Some(format!("a name that ends with a dot or a space ({part:?})"));
        }
        if part
            .chars()
            .any(|character| WINDOWS_FORBIDDEN.contains(character) || character.is_ascii_control())
        {
            return Some(format!(
                "a character Windows does not allow in a name ({part:?})"
            ));
        }
        let stem = part.split('.').next().unwrap_or(part).trim_end();
        if DEVICE_NAMES.contains(&stem.to_uppercase().as_str()) {
            return Some(format!("a name Windows reserves for a device ({part})"));
        }
    }
    None
}

/// Why files at `files` and folder entries `folders` cannot lie side by side
/// on Windows and Linux alike.
fn layout_problem(files: &[&str], folders: &[String]) -> Option<String> {
    let all = files
        .iter()
        .copied()
        .chain(folders.iter().map(String::as_str))
        .collect::<Vec<_>>();
    let mut seen = HashMap::new();
    for path in &all {
        if seen.insert(path.to_lowercase(), *path).is_some() {
            return Some(format!(
                "one name twice, or two names that differ only in case ({path})"
            ));
        }
    }
    let file_keys = files
        .iter()
        .map(|path| path.to_lowercase())
        .collect::<HashSet<_>>();
    let mut implied = HashMap::new();
    for path in &all {
        let parts = path.split('/').collect::<Vec<_>>();
        for end in 1..parts.len() {
            let folder = parts[..end].join("/");
            let key = folder.to_lowercase();
            if file_keys.contains(&key) {
                return Some(format!("a file where a folder is needed ({folder})"));
            }
            let spelled = seen
                .get(&key)
                .map_or(folder.clone(), |seen| (*seen).to_owned());
            if *implied.entry(key).or_insert(spelled) != folder {
                return Some(format!(
                    "two folder names that differ only in case ({folder})"
                ));
            }
        }
    }
    None
}

/// Every file, folder and other entry under `root`. Links are reported as
/// such and not followed; an entry whose name is not portable text is left
/// out.
fn installed_entries(root: &Path) -> Result<Vec<InstalledEntry>, String> {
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

#[cfg(test)]
mod tests {
    use std::io::Write;

    use zip::{ZipWriter, write::SimpleFileOptions};

    use super::*;

    fn stored() -> SimpleFileOptions {
        SimpleFileOptions::default().compression_method(CompressionMethod::Stored)
    }

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            if let Some(folder) = name.strip_suffix('/') {
                writer.add_directory(folder, stored()).unwrap();
            } else {
                writer
                    .start_file(*name, SimpleFileOptions::default())
                    .unwrap();
                writer.write_all(data).unwrap();
            }
        }
        writer.finish().unwrap().into_inner()
    }

    /// Replaces every `from` in the zip's bytes (a name in the local header
    /// and the central directory, or the data of a stored entry).
    fn patched(mut bytes: Vec<u8>, from: &[u8], to: &[u8]) -> Vec<u8> {
        assert_eq!(from.len(), to.len());
        let mut at = 0;
        let mut found = 0;
        while let Some(start) = bytes[at..]
            .windows(from.len())
            .position(|window| window == from)
        {
            let start = at + start;
            bytes[start..start + from.len()].copy_from_slice(to);
            at = start + from.len();
            found += 1;
        }
        assert!(found > 0);
        bytes
    }

    /// Changes two bytes at `offset` of every central directory header.
    fn central(mut bytes: Vec<u8>, offset: usize, change: impl Fn(u16) -> u16) -> Vec<u8> {
        let mut at = 0;
        while let Some(start) = bytes[at..]
            .windows(4)
            .position(|window| window == b"PK\x01\x02")
        {
            let field = at + start + offset;
            let value = u16::from_le_bytes([bytes[field], bytes[field + 1]]);
            bytes[field..field + 2].copy_from_slice(&change(value).to_le_bytes());
            at = at + start + 4;
        }
        bytes
    }

    fn refused(zip: &[u8]) -> String {
        read_fix_zip(zip).expect_err("refused")
    }

    #[test]
    fn reads_every_file_of_a_zip_the_index_command_lists() {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file("Game.exe", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"fixed program").unwrap();
        writer.start_file("data/xx.txt", stored()).unwrap();
        writer.write_all(b"stored").unwrap();
        writer.add_directory("data", stored()).unwrap();
        writer.add_directory("empty", stored()).unwrap();
        let zip = writer.finish().unwrap().into_inner();
        // ソ in Shift-JIS ends in the byte of `\`.
        let zip = patched(zip, b"xx.txt", &[0x83, 0x5c, b'.', b't', b'x', b't']);

        let files = read_fix_zip(&zip).unwrap();
        assert_eq!(
            files
                .iter()
                .map(|file| (file.path.as_str(), file.bytes))
                .collect::<Vec<_>>(),
            [("Game.exe", 13), ("data/ソ.txt", 6)]
        );
    }

    #[test]
    fn refuses_entries_the_launcher_must_never_write() {
        const DOT: &str = "starts with a dot";
        const WINDOWS: &str = "Windows does not allow";
        const DEVICE: &str = "reserves for a device";
        let beside = |name: &str| zip_of(&[(name, b"x"), ("Game.exe", b"x")]);
        let mut cases = vec![
            (beside("../Game2.exe"), DOT),
            (beside("/Game2.exe"), "empty folder name"),
            (beside("C:/Game2.exe"), WINDOWS),
            (beside("data\\Game2.exe"), WINDOWS),
            (patched(beside("aXb.txt"), b"aXb.txt", b"a\0b.txt"), WINDOWS),
            (
                patched(beside("aXb.txt"), b"aXb.txt", b"a\x07b.txt"),
                WINDOWS,
            ),
            (beside("data//x.png"), "empty folder name"),
            (beside(".hidden"), DOT),
            (beside(".dla-installation.json"), DOT),
            (beside("data/./x.png"), DOT),
            (beside("CON"), DEVICE),
            (beside("lpt1.dat"), DEVICE),
            (beside("aux .txt"), DEVICE),
            (beside("readme."), "ends with a dot"),
            (beside("readme "), "ends with a dot or a space"),
            (beside("Game.exe:Zone.Identifier"), WINDOWS),
            (beside("a*b.txt"), WINDOWS),
            (beside("game.exe"), "differ only in case"),
            (
                zip_of(&[("Game.exe", b"x"), ("Game.exe/x", b"y")]),
                "a file where a folder is needed",
            ),
            (
                zip_of(&[
                    ("Game.exe", b"x"),
                    ("Data/a.txt", b"y"),
                    ("data/b.txt", b"z"),
                ]),
                "two folder names",
            ),
            (
                zip_of(&[("Game.exe", b"x"), ("Data/", b""), ("data/b.txt", b"z")]),
                "two folder names",
            ),
            (zip_of(&[("data/", b"")]), "no file"),
            (b"not a zip at all".to_vec(), "no zip"),
            (
                central(zip_of(&[("Game.exe", b"x")]), 8, |flags| flags | 1),
                "encrypted",
            ),
            (
                central(zip_of(&[("Game.exe", b"x")]), 10, |_| 12),
                "compression other than",
            ),
        ];
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer.start_file("Game.exe", stored()).unwrap();
        writer.write_all(b"x").unwrap();
        writer
            .add_symlink("link.exe", "Game.exe", SimpleFileOptions::default())
            .unwrap();
        cases.push((writer.finish().unwrap().into_inner(), "a link"));
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer.start_file("Game.exe", stored()).unwrap();
        writer.write_all(b"fixed program").unwrap();
        let whole = writer.finish().unwrap().into_inner();
        cases.push((
            patched(whole.clone(), b"fixed program", b"fixed PROGRAM"),
            "cannot be unpacked",
        ));
        // The zip crate refuses an entry longer than its header says while
        // it is read; the copy finds one that is shorter.
        cases.push((
            central(whole.clone(), 24, |size| size - 1),
            "larger than its declared uncompressed size",
        ));
        cases.push((central(whole, 24, |size| size + 1), "not the size"));

        for (zip, expected) in cases {
            let refusal = refused(&zip);
            assert!(
                refusal.contains(expected),
                "{refusal} (expected {expected})"
            );
        }
    }

    #[test]
    fn caps_entries_and_the_sizes_a_fix_unpacks_to() {
        let names = (0..=MAX_ENTRIES)
            .map(|index| format!("f{index}.txt"))
            .collect::<Vec<_>>();
        let many = zip_of(
            &names
                .iter()
                .map(|name| (name.as_str(), &b""[..]))
                .collect::<Vec<_>>(),
        );
        assert!(refused(&many).contains("4096"));

        let stated = |sizes: &[u32]| {
            let names = (0..sizes.len())
                .map(|index| format!("f{index}.pak"))
                .collect::<Vec<_>>();
            let mut zip = zip_of(
                &names
                    .iter()
                    .map(|name| (name.as_str(), &b"x"[..]))
                    .collect::<Vec<_>>(),
            );
            let mut at = 0;
            for size in sizes {
                let start = at
                    + zip[at..]
                        .windows(4)
                        .position(|window| window == b"PK\x01\x02")
                        .unwrap();
                zip[start + 24..start + 28].copy_from_slice(&size.to_le_bytes());
                at = start + 4;
            }
            zip
        };
        assert!(refused(&stated(&[(MAX_FILE_BYTES + 1) as u32])).contains("256 MiB"));
        let large = (200 << 20) as u32;
        assert!(refused(&stated(&[large, large, large])).contains("512 MiB"));
    }

    #[cfg(unix)]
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
