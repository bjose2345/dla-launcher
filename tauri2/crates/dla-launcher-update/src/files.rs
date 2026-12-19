use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use dla_application::launcher_update::{HandedOut, LauncherUpdateRecord, LauncherUpdateStore};
use dla_domain::launcher_update::LauncherRelease;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const UPDATES: &str = "updates";
const RECORD: &str = "state.json";
const SWITCH: &str = "preferences/launcher-updates.json";
const READ: usize = 1 << 20;
/// Names tried for a copy before giving up: `name.deb`, `name (2).deb`, …
const NAMES: u32 = 20;

/// The update state below the launcher's own data folder, never a library
/// folder: `preferences/launcher-updates.json` holds the switch,
/// `updates/state.json` the last answer, and `updates/<version>/` that
/// version's installer.
pub struct UpdateFiles {
    data: PathBuf,
    hand_out: Option<PathBuf>,
}

#[derive(Deserialize, Serialize)]
struct Switch {
    automatic: bool,
}

impl UpdateFiles {
    pub fn new(data: impl Into<PathBuf>) -> Self {
        Self {
            data: data.into(),
            hand_out: None,
        }
    }

    /// Installers are opened from a copy in `folder`, such as the player's
    /// Downloads folder, for an installer program that cannot read the
    /// launcher's own folder.
    pub fn with_hand_out(mut self, folder: Option<PathBuf>) -> Self {
        self.hand_out = folder;
        self
    }

    fn updates(&self) -> PathBuf {
        self.data.join(UPDATES)
    }
}

/// `name.deb` for the first try, `name (2).deb` for the second, and so on.
fn numbered(file_name: &str, number: u32) -> String {
    if number == 1 {
        return file_name.to_owned();
    }
    let path = Path::new(file_name);
    match (path.file_stem(), path.extension()) {
        (Some(stem), Some(extension)) => format!(
            "{} ({number}).{}",
            stem.to_string_lossy(),
            extension.to_string_lossy()
        ),
        _ => format!("{file_name} ({number})"),
    }
}

fn sha256_of(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; READ];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(hex::encode(hasher.finalize()));
        }
        hasher.update(&buffer[..count]);
    }
}

/// Whether the plain file at `path` has exactly these contents.
fn holds(path: &Path, size: u64, sha256: &str) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.len() == size)
        && sha256_of(path).is_ok_and(|found| found == sha256)
}

/// Copies `installer` to `target`, which must not exist yet, and keeps the
/// copy only with the release's contents.
fn copy_new(installer: &Path, target: &Path, release: &LauncherRelease) -> io::Result<()> {
    let mut reader = File::open(installer)?;
    let mut writer = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)?;
    let copied = copy_checked(&mut reader, &mut writer, release);
    drop(writer);
    if copied.is_err() {
        let _ = fs::remove_file(target);
    }
    copied
}

fn copy_checked(reader: &mut File, writer: &mut File, release: &LauncherRelease) -> io::Result<()> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; READ];
    let mut size: u64 = 0;
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        writer.write_all(&buffer[..count])?;
        hasher.update(&buffer[..count]);
        size += count as u64;
    }
    writer.sync_all()?;
    if size != release.size || hex::encode(hasher.finalize()) != release.sha256 {
        return Err(io::Error::other("the copy differs from the download"));
    }
    Ok(())
}

fn read_json<T: for<'a> Deserialize<'a>>(path: &Path) -> Result<Option<T>, String> {
    match fs::read(path) {
        // A file another version wrote, or a damaged one, counts as none.
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let write = || -> io::Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut temporary = path.as_os_str().to_owned();
        temporary.push(".new");
        let temporary = PathBuf::from(temporary);
        fs::write(
            &temporary,
            serde_json::to_vec_pretty(value).map_err(io::Error::other)?,
        )?;
        fs::rename(&temporary, path)
    };
    write().map_err(|error| error.to_string())
}

impl LauncherUpdateStore for UpdateFiles {
    fn read_record(&self) -> Result<Option<LauncherUpdateRecord>, String> {
        read_json(&self.updates().join(RECORD))
    }

    fn write_record(&self, record: &LauncherUpdateRecord) -> Result<(), String> {
        write_json(&self.updates().join(RECORD), record)
    }

    fn read_automatic(&self) -> Result<Option<bool>, String> {
        Ok(read_json::<Switch>(&self.data.join(SWITCH))?.map(|switch| switch.automatic))
    }

    fn write_automatic(&self, automatic: bool) -> Result<(), String> {
        write_json(&self.data.join(SWITCH), &Switch { automatic })
    }

    fn folder(&self, version: &str) -> PathBuf {
        self.updates().join(version)
    }

    fn remove_downloads(&self, keep: Option<&str>) -> Result<(), String> {
        let entries = match fs::read_dir(self.updates()) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.to_string()),
        };
        let mut failed = None;
        for entry in entries.flatten() {
            let kept = keep.is_some_and(|keep| entry.file_name() == keep);
            let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            // Windows keeps an installer that still runs; it goes next time.
            if is_folder
                && !kept
                && let Err(error) = fs::remove_dir_all(entry.path())
            {
                failed = Some(error.to_string());
            }
        }
        failed.map_or(Ok(()), Err)
    }

    fn hand_out(
        &self,
        installer: &Path,
        release: &LauncherRelease,
    ) -> Result<Option<PathBuf>, String> {
        let Some(folder) = &self.hand_out else {
            return Ok(None);
        };
        for number in 1..=NAMES {
            let target = folder.join(numbered(&release.file_name, number));
            match fs::symlink_metadata(&target) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return copy_new(installer, &target, release)
                        .map(|()| Some(target))
                        .map_err(|error| error.to_string());
                }
                Err(error) => return Err(error.to_string()),
                Ok(_) if holds(&target, release.size, &release.sha256) => {
                    return Ok(Some(target));
                }
                // Someone else's file of that name stays as it is.
                Ok(_) => {}
            }
        }
        Err(format!(
            "no free name for {} in {}",
            release.file_name,
            folder.display()
        ))
    }

    fn take_back(&self, copy: &HandedOut) {
        if holds(&copy.path, copy.size, &copy.sha256) {
            let _ = fs::remove_file(&copy.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use dla_application::launcher_update::LauncherUpdateAnswer;

    use super::*;

    #[test]
    fn keeps_the_switch_and_the_record_between_starts() {
        let data = tempfile::tempdir().unwrap();
        let files = UpdateFiles::new(data.path());
        assert_eq!(files.read_automatic(), Ok(None));
        assert_eq!(files.read_record(), Ok(None));
        files.write_automatic(false).unwrap();
        let record = LauncherUpdateRecord {
            last_checked: Some(1_800_000_000),
            answer: Some(LauncherUpdateAnswer::UpToDate),
            ..LauncherUpdateRecord::default()
        };
        files.write_record(&record).unwrap();
        let again = UpdateFiles::new(data.path());
        assert_eq!(again.read_automatic(), Ok(Some(false)));
        assert_eq!(again.read_record(), Ok(Some(record)));
        assert!(
            data.path()
                .join("preferences/launcher-updates.json")
                .is_file()
        );
        assert!(data.path().join("updates/state.json").is_file());

        fs::write(data.path().join("updates/state.json"), b"{broken").unwrap();
        assert_eq!(again.read_record(), Ok(None));
    }

    fn release(data: &[u8]) -> LauncherRelease {
        LauncherRelease {
            version: "0.1.0-alpha.10".into(),
            remote_path: "/releases/dla-launcher/0.1.0-alpha.10/launcher.deb".into(),
            file_name: "launcher_0.1.0-alpha.10_amd64.deb".into(),
            size: data.len() as u64,
            sha256: hex::encode(Sha256::digest(data)),
            signature: "c2ln".into(),
        }
    }

    #[test]
    fn hands_out_a_checked_copy_beside_other_files_and_takes_back_only_its_own() {
        let data = tempfile::tempdir().unwrap();
        let downloads = tempfile::tempdir().unwrap();
        let installer = data.path().join("installer.deb");
        fs::write(&installer, b"the installer").unwrap();
        let release = release(b"the installer");

        let kept = UpdateFiles::new(data.path());
        assert_eq!(kept.hand_out(&installer, &release), Ok(None));

        let files = UpdateFiles::new(data.path()).with_hand_out(Some(downloads.path().into()));
        let taken = downloads.path().join("launcher_0.1.0-alpha.10_amd64.deb");
        fs::write(&taken, b"the member's own file").unwrap();
        let copy = files.hand_out(&installer, &release).unwrap().unwrap();
        assert_eq!(
            copy,
            downloads
                .path()
                .join("launcher_0.1.0-alpha.10_amd64 (2).deb")
        );
        assert_eq!(fs::read(&copy).unwrap(), b"the installer");
        assert_eq!(files.hand_out(&installer, &release), Ok(Some(copy.clone())));

        let handed = HandedOut {
            path: copy.clone(),
            size: release.size,
            sha256: release.sha256.clone(),
        };
        let other = HandedOut {
            path: taken.clone(),
            ..handed.clone()
        };
        files.take_back(&other);
        assert!(taken.is_file(), "not a copy the launcher made");
        fs::write(&copy, b"the installer, changed").unwrap();
        files.take_back(&handed);
        assert!(copy.is_file(), "changed since, so no longer the copy");
        fs::write(&copy, b"the installer").unwrap();
        files.take_back(&handed);
        assert!(!copy.exists());

        let changed = LauncherRelease {
            sha256: "0".repeat(64),
            ..release.clone()
        };
        fs::remove_file(&taken).unwrap();
        assert!(files.hand_out(&installer, &changed).is_err());
        assert!(!taken.exists(), "a copy that differs is not left behind");
    }

    #[test]
    fn removes_every_downloaded_version_but_the_one_kept() {
        let data = tempfile::tempdir().unwrap();
        let files = UpdateFiles::new(data.path());
        assert_eq!(files.remove_downloads(None), Ok(()));
        for version in ["0.1.0-alpha.9", "0.1.0-alpha.10"] {
            fs::create_dir_all(files.folder(version)).unwrap();
            fs::write(files.folder(version).join("installer.deb"), b"x").unwrap();
        }
        files
            .write_record(&LauncherUpdateRecord::default())
            .unwrap();
        files.remove_downloads(Some("0.1.0-alpha.10")).unwrap();
        assert!(!files.folder("0.1.0-alpha.9").exists());
        assert!(
            files
                .folder("0.1.0-alpha.10")
                .join("installer.deb")
                .is_file()
        );
        files.remove_downloads(None).unwrap();
        assert!(!files.folder("0.1.0-alpha.10").exists());
        assert!(data.path().join("updates/state.json").is_file());
    }
}
