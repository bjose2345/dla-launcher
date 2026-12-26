//! A fix's zip, checked entry by entry by the rules of the index command
//! (ADR 0093), and unpacked beside the game (ADR 0094).

use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{self, BufWriter, Cursor, Read, Write},
    path::Path,
};

use dla_application::fixes::FixFiles;
use dla_domain::{
    fix::{FileHash, FixFile, PlacedFile},
    installation::{InstallationId, RelativePath},
};
use zip::{CompressionMethod, ZipArchive};

use crate::{
    shift_jis_name,
    switch_files::{SwitchFiles, SwitchKind, copy_hashed, take_permissions},
};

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

/// A fix's files; its folder aside is `.dla-fix-<operation id>`.
pub struct Fix;

impl SwitchKind for Fix {
    const PREFIX: &'static str = ".dla-fix-";
}

pub type DesktopFixFiles = SwitchFiles<Fix>;

impl FixFiles for DesktopFixFiles {
    fn read_zip(&self, zip: &[u8]) -> Result<Vec<FixFile>, String> {
        read_fix_zip(zip)
    }

    fn stage(
        &self,
        root: &str,
        installation_id: &InstallationId,
        operation_id: &str,
        zip: &[u8],
        files: &[PlacedFile],
    ) -> Result<Vec<FileHash>, String> {
        let aside = self.make_aside(root, installation_id, operation_id)?;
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
}
