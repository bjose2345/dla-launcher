use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use dla_application::{
    delivery::{DeliveryControl, DeliveryError, DeliveryTransfer},
    launcher_update::{LauncherReleaseFeed, MANIFEST_LIMIT, RELEASES},
};
use dla_domain::delivery::{DeliveryArchive, DeliveryPhase, DeliveryProblem};
use sha2::{Digest, Sha256};

const READ: usize = 1 << 20;

/// A folder on this computer laid out like the releases folder, standing in
/// for it in a development build before the server folder exists. Its
/// installers are verified like downloaded ones.
pub struct LocalReleaseFolder {
    root: PathBuf,
    bytes_per_second: Option<u64>,
}

impl LocalReleaseFolder {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            bytes_per_second: None,
        }
    }

    /// Copies no faster than a download would arrive, so its progress can
    /// be watched.
    pub fn at_most(mut self, bytes_per_second: u64) -> Self {
        self.bytes_per_second = Some(bytes_per_second.max(1));
        self
    }

    fn file(&self, remote: &str) -> Option<PathBuf> {
        let relative = remote.strip_prefix(RELEASES)?.strip_prefix('/')?;
        let parts: Vec<&str> = relative.split('/').collect();
        let plain = parts
            .iter()
            .all(|part| !part.is_empty() && *part != "." && *part != "..");
        plain.then(|| {
            parts
                .iter()
                .fold(self.root.clone(), |path, part| path.join(part))
        })
    }
}

fn failed(error: io::Error) -> DeliveryError {
    let problem = if error.kind() == io::ErrorKind::StorageFull {
        DeliveryProblem::DiskSpace
    } else {
        DeliveryProblem::Unreachable
    };
    DeliveryError::problem(problem, error.to_string())
}

impl LauncherReleaseFeed for LocalReleaseFolder {
    fn ready(&self) -> bool {
        true
    }

    fn latest(&self) -> Result<Option<Vec<u8>>, DeliveryError> {
        let mut list = Vec::new();
        match File::open(self.root.join("latest.json")) {
            Ok(file) => file
                .take(MANIFEST_LIMIT)
                .read_to_end(&mut list)
                .map_err(failed)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failed(error)),
        };
        Ok(Some(list))
    }
}

impl DeliveryTransfer for LocalReleaseFolder {
    fn fetch(
        &self,
        archive: &DeliveryArchive,
        folder: &str,
        control: &dyn DeliveryControl,
        progress: &mut dyn FnMut(DeliveryPhase, u64),
    ) -> Result<(), DeliveryError> {
        let source = archive
            .remote_path
            .as_deref()
            .and_then(|remote| self.file(remote))
            .filter(|source| source.is_file())
            .ok_or_else(|| {
                DeliveryError::problem(DeliveryProblem::NotInArchive, "not in the local folder")
            })?;
        fs::create_dir_all(folder).map_err(failed)?;
        let target = Path::new(folder).join(&archive.file_name);
        let mut partial = target.as_os_str().to_owned();
        partial.push(".part");
        let partial = PathBuf::from(partial);
        let mut reader = File::open(&source).map_err(failed)?;
        let mut writer = File::create(&partial).map_err(failed)?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0; READ];
        let mut copied: u64 = 0;
        loop {
            control.check()?;
            let count = reader.read(&mut buffer).map_err(failed)?;
            if count == 0 {
                break;
            }
            writer.write_all(&buffer[..count]).map_err(failed)?;
            hasher.update(&buffer[..count]);
            copied += count as u64;
            progress(DeliveryPhase::Receiving, copied);
            if let Some(rate) = self.bytes_per_second {
                thread::sleep(Duration::from_secs_f64(count as f64 / rate as f64));
            }
        }
        writer.sync_all().map_err(failed)?;
        drop(writer);
        if copied != archive.size || hex::encode(hasher.finalize()) != archive.sha256 {
            fs::remove_file(&partial).ok();
            return Err(DeliveryError::problem(
                DeliveryProblem::Corrupt,
                format!("{} does not match the release list", archive.file_name),
            ));
        }
        fs::rename(&partial, &target).map_err(failed)
    }

    fn clear(&self, _: &str, _: &[DeliveryArchive], _: &[String]) -> Result<bool, DeliveryError> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Go;

    impl DeliveryControl for Go {
        fn check(&self) -> Result<(), DeliveryError> {
            Ok(())
        }
    }

    fn archive(remote: &str, data: &[u8]) -> DeliveryArchive {
        DeliveryArchive {
            file_name: "installer.deb".into(),
            size: data.len() as u64,
            sha256: hex::encode(Sha256::digest(data)),
            remote_path: Some(remote.into()),
            complete: false,
        }
    }

    #[test]
    fn reads_the_list_and_copies_a_matching_installer() {
        let releases = tempfile::tempdir().unwrap();
        let downloads = tempfile::tempdir().unwrap();
        let local = LocalReleaseFolder::new(releases.path());
        assert!(local.ready());
        assert_eq!(local.latest().unwrap(), None);
        fs::write(releases.path().join("latest.json"), b"{}").unwrap();
        assert_eq!(local.latest().unwrap(), Some(b"{}".to_vec()));

        let data = b"the installer".to_vec();
        fs::create_dir_all(releases.path().join("0.1.0-alpha.10")).unwrap();
        fs::write(releases.path().join("0.1.0-alpha.10/installer.deb"), &data).unwrap();
        let folder = downloads.path().join("0.1.0-alpha.10");
        let wanted = archive("/releases/dla-launcher/0.1.0-alpha.10/installer.deb", &data);
        let mut seen = 0;
        local
            .fetch(&wanted, &folder.to_string_lossy(), &Go, &mut |_, bytes| {
                seen = bytes
            })
            .unwrap();
        assert_eq!(seen, data.len() as u64);
        assert_eq!(fs::read(folder.join("installer.deb")).unwrap(), data);

        let changed = DeliveryArchive {
            sha256: "0".repeat(64),
            ..wanted.clone()
        };
        let result = local.fetch(&changed, &folder.to_string_lossy(), &Go, &mut |_, _| {});
        assert!(matches!(
            result,
            Err(DeliveryError::Problem {
                problem: DeliveryProblem::Corrupt,
                ..
            })
        ));
        for outside in [
            "/releases/dla-launcher/../secret",
            "/elsewhere/installer.deb",
        ] {
            let result = local.fetch(
                &archive(outside, &data),
                &folder.to_string_lossy(),
                &Go,
                &mut |_, _| {},
            );
            assert!(matches!(
                result,
                Err(DeliveryError::Problem {
                    problem: DeliveryProblem::NotInArchive,
                    ..
                })
            ));
        }
    }
}
