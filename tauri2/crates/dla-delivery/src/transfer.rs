use std::{
    collections::HashSet,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use dla_application::delivery::{DeliveryControl, DeliveryError, DeliveryTransfer, STAGING_FOLDER};
use dla_domain::delivery::{DeliveryArchive, DeliveryPhase, DeliveryProblem};
use fs2::available_space;
use sha2::{Digest, Sha256};

use crate::{DeliveryClient, local_name};

/// Appended to the archive's SHA-256 while it is incomplete.
pub const PART_SUFFIX: &str = ".dla-part";
const RANGE_BYTES: u64 = 32 << 20;
const BUFFER_BYTES: usize = 1 << 20;
const REPORT_EVERY: u64 = 8 << 20;
// Room left on the volume for the extraction that follows.
const SPACE_MARGIN: u64 = 64 << 20;

/// Downloads archives in ranges into the staging folder, hashing as it
/// writes, so an interrupted file continues from its last byte and a
/// finished file is kept only if its SHA-256 matches.
pub struct FileTransfer {
    client: Arc<DeliveryClient>,
    range_bytes: u64,
}

impl FileTransfer {
    pub fn new(client: Arc<DeliveryClient>) -> Self {
        Self {
            client,
            range_bytes: RANGE_BYTES,
        }
    }

    /// Asks for `range_bytes` at a time: whoever stops the transfer waits
    /// at most for one range to arrive.
    pub fn with_range_bytes(client: Arc<DeliveryClient>, range_bytes: u64) -> Self {
        Self {
            client,
            range_bytes,
        }
    }
}

fn disk(error: io::Error) -> DeliveryError {
    if error.kind() == io::ErrorKind::StorageFull {
        DeliveryError::problem(DeliveryProblem::DiskSpace, error.to_string())
    } else {
        DeliveryError::problem(DeliveryProblem::InstallFolder, error.to_string())
    }
}

/// Feeds an existing file to the hash, reporting the bytes read.
fn hash_file(
    path: &Path,
    hasher: &mut Sha256,
    control: &dyn DeliveryControl,
    progress: &mut dyn FnMut(DeliveryPhase, u64),
) -> Result<u64, DeliveryError> {
    let mut file = File::open(path).map_err(disk)?;
    let mut buffer = vec![0; BUFFER_BYTES];
    let mut read: u64 = 0;
    let mut reported: u64 = 0;
    loop {
        let count = file.read(&mut buffer).map_err(disk)?;
        if count == 0 {
            return Ok(read);
        }
        hasher.update(&buffer[..count]);
        read += count as u64;
        if read - reported >= REPORT_EVERY {
            control.check()?;
            progress(DeliveryPhase::Checking, read);
            reported = read;
        }
    }
}

fn matches(hasher: Sha256, expected: &str) -> bool {
    hex::encode(hasher.finalize()) == expected
}

impl DeliveryTransfer for FileTransfer {
    fn fetch(
        &self,
        archive: &DeliveryArchive,
        folder: &str,
        control: &dyn DeliveryControl,
        progress: &mut dyn FnMut(DeliveryPhase, u64),
    ) -> Result<(), DeliveryError> {
        let remote = archive.remote_path.as_deref().ok_or_else(|| {
            DeliveryError::problem(
                DeliveryProblem::NotInArchive,
                "the archive has not been located",
            )
        })?;
        let name = local_name(&archive.file_name);
        if name != archive.file_name {
            return Err(DeliveryError::problem(
                DeliveryProblem::NotInArchive,
                format!(
                    "{} is not a safe file name on this computer",
                    archive.file_name
                ),
            ));
        }
        fs::create_dir_all(folder).map_err(disk)?;
        let folder = Path::new(folder);
        let target = folder.join(&name);
        let part = folder.join(format!("{}{PART_SUFFIX}", archive.sha256));

        // Finished before the job could record it, for example in a crash.
        if fs::metadata(&target).is_ok_and(|meta| meta.len() == archive.size) {
            let mut hasher = Sha256::new();
            hash_file(&target, &mut hasher, control, progress)?;
            if matches(hasher, &archive.sha256) {
                progress(DeliveryPhase::Verifying, archive.size);
                return Ok(());
            }
            fs::remove_file(&target).map_err(disk)?;
        }

        let mut hasher = Sha256::new();
        let mut held = match fs::metadata(&part) {
            Ok(meta) if meta.len() <= archive.size => meta.len(),
            Ok(_) => {
                fs::remove_file(&part).map_err(disk)?;
                0
            }
            Err(_) => 0,
        };
        if held > 0 {
            held = hash_file(&part, &mut hasher, control, progress)?;
        }
        let needed = archive.size - held + SPACE_MARGIN;
        if available_space(folder).is_ok_and(|free| free < needed) {
            return Err(DeliveryError::problem(
                DeliveryProblem::DiskSpace,
                format!("{} more bytes are needed in the install folder", needed),
            ));
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&part)
            .map_err(disk)?;
        let mut last_modified: Option<String> = None;
        let mut buffer = vec![0; BUFFER_BYTES];
        progress(DeliveryPhase::Receiving, held);
        while held < archive.size {
            control.check()?;
            let length = self.range_bytes.min(archive.size - held);
            let reply = self
                .client
                .range(remote, held, length, last_modified.as_deref())?;
            if reply.total != archive.size {
                fs::remove_file(&part).ok();
                return Err(DeliveryError::problem(
                    DeliveryProblem::Corrupt,
                    format!("the server's copy of {name} has a different size"),
                ));
            }
            last_modified = last_modified.or(reply.last_modified);
            let mut reader = reply.body.into_reader();
            let mut received: u64 = 0;
            while received < length {
                let count = match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => count,
                    Err(error) => {
                        // Keep what arrived; the next attempt continues here.
                        file.flush().map_err(disk)?;
                        return Err(DeliveryError::problem(
                            DeliveryProblem::Unreachable,
                            error.to_string(),
                        ));
                    }
                };
                let count = count.min((length - received) as usize);
                file.write_all(&buffer[..count]).map_err(disk)?;
                hasher.update(&buffer[..count]);
                received += count as u64;
                held += count as u64;
                progress(DeliveryPhase::Receiving, held);
            }
            if received < length {
                file.flush().map_err(disk)?;
                return Err(DeliveryError::problem(
                    DeliveryProblem::Unreachable,
                    "the connection closed during the download",
                ));
            }
        }
        file.sync_all().map_err(disk)?;
        drop(file);
        progress(DeliveryPhase::Verifying, held);
        if !matches(hasher, &archive.sha256) {
            fs::remove_file(&part).map_err(disk)?;
            return Err(DeliveryError::problem(
                DeliveryProblem::Corrupt,
                format!("{name} did not match its SHA-256 and was deleted"),
            ));
        }
        fs::rename(&part, &target).map_err(disk)?;
        Ok(())
    }

    fn clear(
        &self,
        folder: &str,
        keep: &[DeliveryArchive],
        in_use: &[String],
    ) -> Result<bool, DeliveryError> {
        let folder = work_folder(folder)?;
        let kind = match fs::symlink_metadata(&folder) {
            Ok(meta) => meta.file_type(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(disk(error)),
        };
        let used = used_paths(in_use)?;
        let forms = spared_forms(&folder)?;
        if forms
            .iter()
            .any(|form| used.iter().any(|used| form.starts_with(used)))
        {
            return Ok(true);
        }
        // A link in the folder's place goes as a link; what it points to is
        // never emptied.
        if !kind.is_dir() {
            match fs::remove_file(&folder).or_else(|_| fs::remove_dir(&folder)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(disk(error)),
            }
            return Ok(false);
        }
        let Some(itself) = forms.into_iter().next() else {
            return Ok(false);
        };
        let own = own_names(keep);
        let left_in_use = clear_entries(&itself, Some(&own), &used)?;
        // Leave no empty folder behind.
        fs::remove_dir(&folder).ok();
        if let Some(staging) = folder.parent() {
            fs::remove_dir(staging).ok();
        }
        Ok(left_in_use)
    }

    fn move_into(
        &self,
        from: &str,
        to: &str,
        archives: &[DeliveryArchive],
        in_use: &[String],
    ) -> Result<(), DeliveryError> {
        let (from, to) = (work_folder(from)?, work_folder(to)?);
        let used = used_paths(in_use)?;
        for name in own_names(archives) {
            let source = from.join(&name);
            if !fs::symlink_metadata(&source).is_ok_and(|meta| meta.is_file()) {
                continue;
            }
            let canonical = source.canonicalize().map_err(disk)?;
            if used.iter().any(|path| canonical.starts_with(path)) {
                continue;
            }
            fs::create_dir_all(&to).map_err(disk)?;
            fs::rename(&source, to.join(&name)).map_err(disk)?;
        }
        Ok(())
    }

    fn staged_folders(&self, install_folder: &str) -> Vec<String> {
        let Ok(entries) = fs::read_dir(Path::new(install_folder).join(STAGING_FOLDER)) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path().to_string_lossy().into_owned())
            .collect()
    }

    fn free_space(&self, folder: &str) -> Option<u64> {
        // Windows answers for the drive of a folder that is gone.
        Path::new(folder)
            .is_dir()
            .then(|| available_space(folder).ok())
            .flatten()
    }
}

/// A work's folder directly inside the staging folder; nothing else is ever
/// emptied.
fn work_folder(folder: &str) -> Result<PathBuf, DeliveryError> {
    let folder = PathBuf::from(folder);
    let inside_staging = folder
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == STAGING_FOLDER);
    if !inside_staging {
        return Err(DeliveryError::problem(
            DeliveryProblem::InstallFolder,
            "refusing to delete a folder outside the downloads staging folder",
        ));
    }
    Ok(folder)
}

/// The paths the Library uses, as the disk names them; one that is gone
/// needs no sparing.
fn used_paths(in_use: &[String]) -> Result<Vec<PathBuf>, DeliveryError> {
    let mut used = Vec::with_capacity(in_use.len() * 2);
    for path in in_use {
        used.extend(spared_forms(Path::new(path))?);
    }
    Ok(used)
}

/// A path as itself, with only its folder resolved, then with any link
/// resolved too, so that a link and what it points to are both found. A
/// path that is gone has neither.
fn spared_forms(path: &Path) -> Result<Vec<PathBuf>, DeliveryError> {
    let resolved = |path: &Path| match path.canonicalize() {
        Ok(path) => Ok(Some(path)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(disk(error)),
    };
    let itself = match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => resolved(parent)?.map(|parent| parent.join(name)),
        _ => None,
    };
    Ok(itself.into_iter().chain(resolved(path)?).collect())
}

/// The names of the archives and of their parts.
fn own_names(archives: &[DeliveryArchive]) -> HashSet<OsString> {
    archives
        .iter()
        .filter(|archive| local_name(&archive.file_name) == archive.file_name)
        .flat_map(|archive| {
            [
                OsString::from(&archive.file_name),
                OsString::from(format!("{}{PART_SUFFIX}", archive.sha256)),
            ]
        })
        .collect()
}

/// Deletes the entries of `folder` but the files `own` names at its top and
/// what `used` holds, and returns whether something used is still there.
fn clear_entries(
    folder: &Path,
    own: Option<&HashSet<OsString>>,
    used: &[PathBuf],
) -> Result<bool, DeliveryError> {
    let mut left_in_use = false;
    for entry in fs::read_dir(folder).map_err(disk)? {
        let entry = entry.map_err(disk)?;
        let path = entry.path();
        let kind = entry.file_type().map_err(disk)?;
        if used.iter().any(|used| path.starts_with(used)) {
            left_in_use = true;
            continue;
        }
        if kind.is_dir() && used.iter().any(|used| used.starts_with(&path)) {
            left_in_use |= clear_entries(&path, None, used)?;
            continue;
        }
        if kind.is_file() && own.is_some_and(|own| own.contains(&entry.file_name())) {
            continue;
        }
        let removed = match kind.is_dir() {
            true => fs::remove_dir_all(&path),
            false => fs::remove_file(&path).or_else(|_| fs::remove_dir(&path)),
        };
        match removed {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(disk(error)),
        }
    }
    Ok(left_in_use)
}
