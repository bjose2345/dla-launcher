//! The start program corrections as files: the published file the launcher
//! is built with, the launcher's copy of the one it last fetched, the place
//! they are published, and the program a correction names in a game on
//! disk.

use std::{
    collections::HashSet,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use dla_application::{
    start_corrections::{
        StartCorrectionCache, StartCorrectionError, StartCorrectionMiss, StartCorrectionShelf,
        StartCorrectionSource, corrected_program,
    },
    start_program::StartFiles,
};
use dla_domain::{
    fix::{InstalledEntry, InstalledEntryKind},
    installation::RelativePath,
    start_correction::StartCorrection,
};

/// The published file as it was when the launcher was built.
pub const BUILT_IN_START_CORRECTIONS: &str =
    include_str!("../../../../shared/start-programs/starts.json");

/// The published file in the launcher's public repository.
pub const PUBLISHED_START_CORRECTIONS: &str = "https://raw.githubusercontent.com/bjose2345/dla-launcher/main/shared/start-programs/starts.json";

const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
// A correction is about a hundred bytes; this holds tens of thousands.
const MOST_BYTES: u64 = 4 << 20;

pub struct StartCorrectionFile(PathBuf);

impl StartCorrectionFile {
    pub fn new(path: PathBuf) -> Self {
        Self(path)
    }
}

impl StartCorrectionCache for StartCorrectionFile {
    fn read(&self) -> Result<Option<String>, StartCorrectionError> {
        match fs::read_to_string(&self.0) {
            Ok(published) => Ok(Some(published)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(StartCorrectionError::persistence(error)),
        }
    }

    fn write(&self, published: &str) -> Result<(), StartCorrectionError> {
        if fs::read(&self.0).is_ok_and(|kept| kept == published.as_bytes()) {
            return Ok(());
        }
        if let Some(folder) = self.0.parent() {
            fs::create_dir_all(folder).map_err(StartCorrectionError::persistence)?;
        }
        let mut fresh = self.0.as_os_str().to_owned();
        fresh.push(".dla-new");
        let fresh = PathBuf::from(fresh);
        let written = fs::write(&fresh, published).and_then(|()| fs::rename(&fresh, &self.0));
        if written.is_err() {
            let _ = fs::remove_file(&fresh);
        }
        written.map_err(StartCorrectionError::persistence)
    }
}

pub struct PublishedStartCorrections {
    url: String,
    agent: ureq::Agent,
}

impl PublishedStartCorrections {
    pub fn at(url: &str) -> Self {
        Self {
            url: url.to_owned(),
            agent: ureq::Agent::config_builder()
                .timeout_global(Some(FETCH_TIMEOUT))
                .build()
                .into(),
        }
    }
}

impl StartCorrectionSource for PublishedStartCorrections {
    fn fetch(&self) -> Result<String, StartCorrectionError> {
        let published =
            |error: &dyn std::fmt::Display| StartCorrectionError::Published(error.to_string());
        let mut response = self
            .agent
            .get(&self.url)
            .call()
            .map_err(|error| published(&error))?;
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(MOST_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| published(&error))?;
        if bytes.len() as u64 > MOST_BYTES {
            return Err(published(&"the file is larger than expected"));
        }
        String::from_utf8(bytes).map_err(|error| published(&error))
    }
}

/// An installed game's files as Play reads them (ADR 0095). A file is found
/// as a launch target is: inside the installation's folder, a regular file,
/// with no link on the way.
pub struct DesktopStartFiles {
    shelf: Arc<StartCorrectionShelf>,
    /// The corrections found not to fit a game, logged once each.
    missed: Mutex<HashSet<(String, String, u32)>>,
}

impl DesktopStartFiles {
    pub fn new(shelf: Arc<StartCorrectionShelf>) -> Self {
        Self {
            shelf,
            missed: Mutex::new(HashSet::new()),
        }
    }
}

impl StartFiles for DesktopStartFiles {
    fn corrected(&self, work: &str, root: &str) -> Option<RelativePath> {
        let correction = self.shelf.correction(work)?;
        let miss = match installed_program(Path::new(root), &correction) {
            Ok(program) => return Some(program),
            Err(miss) => miss,
        };
        let first = self
            .missed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((work.to_owned(), root.to_owned(), correction.revision));
        if first {
            log::warn!(
                target: "dla::launch",
                "event=start_correction_ignored work={work} revision={} reason={miss}",
                correction.revision
            );
        }
        None
    }

    fn is_file(&self, root: &str, path: &RelativePath) -> bool {
        crate::resolve_launch_target(root, path, None).is_ok()
    }

    fn marked(&self, root: &str, path: &RelativePath) -> bool {
        crate::resolve_launch_target(root, path, None)
            .is_ok_and(|file| crate::activation_layer::carries(&file).unwrap_or(false))
    }
}

/// The program `correction` names in the game installed at `root`, found
/// as [`corrected_program`] finds it. Links are not followed.
pub fn installed_program(
    root: &Path,
    correction: &StartCorrection,
) -> Result<RelativePath, StartCorrectionMiss> {
    let unreadable = |error: io::Error| StartCorrectionMiss::Unreadable(error.to_string());
    let segments = correction.program.as_str().split('/').collect::<Vec<_>>();
    let mut installed = along(root, "", &segments).map_err(unreadable)?;
    for top in fs::read_dir(root).map_err(unreadable)? {
        let top = top.map_err(unreadable)?;
        let Some(name) = top.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if top.file_type().map_err(unreadable)?.is_dir() {
            installed.extend(along(&top.path(), &name, &segments).map_err(unreadable)?);
        }
    }
    corrected_program(correction, &installed, |path| {
        crate::sha256_file(&root.join(path.as_str())).map_err(|error| error.to_string())
    })
}

/// The entries below `folder`, which is `prefix` in the installation, whose
/// names are `segments` one after the other, compared without regard to
/// ASCII case.
fn along(folder: &Path, prefix: &str, segments: &[&str]) -> io::Result<Vec<InstalledEntry>> {
    let Some((first, rest)) = segments.split_first() else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !name.eq_ignore_ascii_case(first) {
            continue;
        }
        let path = match prefix {
            "" => name,
            prefix => format!("{prefix}/{name}"),
        };
        let file_type = entry.file_type()?;
        if !rest.is_empty() {
            if file_type.is_dir() {
                found.extend(along(&entry.path(), &path, rest)?);
            }
            continue;
        }
        let Ok(path) = RelativePath::parse(path) else {
            continue;
        };
        let kind = if file_type.is_file() {
            InstalledEntryKind::File
        } else if file_type.is_dir() {
            InstalledEntryKind::Folder
        } else {
            InstalledEntryKind::Other
        };
        found.push(InstalledEntry { path, kind });
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        sync::Arc,
        thread,
    };

    use dla_application::start_corrections::{StartCorrectionShelf, publish, read_exact};
    use sha2::{Digest, Sha256};
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn the_file_the_launcher_is_built_with_is_read_exactly() {
        assert!(read_exact(BUILT_IN_START_CORRECTIONS).is_ok());
    }

    /// Answers each request with the next of `answers`: a status line and a
    /// body.
    fn site(answers: Vec<(&'static str, String)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            for (status, body) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                // A client that read enough goes away before the end.
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        format!("http://{address}/shared/start-programs/starts.json")
    }

    #[test]
    fn fetches_the_published_corrections_and_keeps_them_for_the_next_start() {
        let published = publish(&[StartCorrection {
            work: "RJ000001".to_owned(),
            revision: 1,
            program: RelativePath::parse("Game/start.exe").unwrap(),
            sha256: Vec::new(),
        }])
        .unwrap();
        let folder = tempdir().unwrap();
        let kept = folder.path().join("launch/starts.json");
        let url = site(vec![
            ("404 Not Found", "404: Not Found".to_owned()),
            ("200 OK", published.clone()),
        ]);
        let shelf = |url: &str| {
            StartCorrectionShelf::new(
                BUILT_IN_START_CORRECTIONS,
                Arc::new(StartCorrectionFile::new(kept.clone())),
                Arc::new(PublishedStartCorrections::at(url)),
            )
            .unwrap()
        };
        let program = |shelf: &StartCorrectionShelf| {
            shelf
                .correction("RJ000001")
                .map(|start| start.program.to_string())
        };
        let first = shelf(&url);

        assert!(matches!(
            first.update(),
            Err(StartCorrectionError::Published(_))
        ));
        assert_eq!(program(&first), None);
        assert!(!kept.exists());

        assert_eq!(first.update().unwrap().changed, ["RJ000001"]);
        assert_eq!(program(&first).as_deref(), Some("Game/start.exe"));
        assert_eq!(fs::read_to_string(&kept).unwrap(), published);

        // Nothing answers at this address any more.
        let offline = shelf(&url);
        assert!(offline.update().is_err());
        assert_eq!(program(&offline).as_deref(), Some("Game/start.exe"));
    }

    #[test]
    fn a_published_file_larger_than_any_list_of_corrections_is_refused() {
        let url = site(vec![("200 OK", " ".repeat((MOST_BYTES + 1) as usize))]);
        assert!(matches!(
            PublishedStartCorrections::at(&url).fetch(),
            Err(StartCorrectionError::Published(message)) if message.contains("larger")
        ));
    }

    fn correction(program: &str, sha256: &[String]) -> StartCorrection {
        StartCorrection {
            work: "RJ000001".to_owned(),
            revision: 1,
            program: RelativePath::parse(program).unwrap(),
            sha256: sha256.to_vec(),
        }
    }

    fn game(files: &[&str]) -> tempfile::TempDir {
        let root = tempdir().unwrap();
        for file in files {
            let path = root.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, file.as_bytes()).unwrap();
        }
        root
    }

    fn found(root: &Path, correction: &StartCorrection) -> Result<String, StartCorrectionMiss> {
        installed_program(root, correction).map(|path| path.to_string())
    }

    #[test]
    fn finds_the_program_in_a_game_on_disk() {
        let at_top = game(&["Activate.exe", "Startup.exe", "Data/Old/startup.exe"]);
        assert_eq!(
            found(at_top.path(), &correction("startup.exe", &[])),
            Ok("Startup.exe".to_owned())
        );

        let wrapped = game(&[
            "RJ000001/Activate.exe",
            "RJ000001/Game/Startup.exe",
            "readme.txt",
        ]);
        assert_eq!(
            found(wrapped.path(), &correction("GAME/startup.exe", &[])),
            Ok("RJ000001/Game/Startup.exe".to_owned())
        );
        assert_eq!(
            found(wrapped.path(), &correction("startup.exe", &[])),
            Err(StartCorrectionMiss::Missing)
        );

        let twice = game(&["start.exe", "Data/start.exe"]);
        assert_eq!(
            found(twice.path(), &correction("start.exe", &[])),
            Err(StartCorrectionMiss::Several)
        );

        let folder = game(&["start.exe/readme.txt"]);
        assert_eq!(
            found(folder.path(), &correction("start.exe", &[])),
            Err(StartCorrectionMiss::NotAFile)
        );
    }

    #[test]
    fn a_correction_with_versions_reads_the_programs_hash() {
        let root = game(&["Game/start.exe"]);
        let sha256 = hex::encode(Sha256::digest(b"Game/start.exe"));

        assert_eq!(
            found(
                root.path(),
                &correction("start.exe", &[sha256.to_uppercase()])
            ),
            Ok("Game/start.exe".to_owned())
        );
        assert_eq!(
            found(root.path(), &correction("start.exe", &["0".repeat(64)])),
            Err(StartCorrectionMiss::OtherVersion)
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        let elsewhere = game(&["Game/start.exe"]);
        let root = tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path().join("Game"), root.path().join("Game"))
            .unwrap();
        assert_eq!(
            found(root.path(), &correction("Game/start.exe", &[])),
            Err(StartCorrectionMiss::Missing)
        );

        std::os::unix::fs::symlink(
            elsewhere.path().join("Game/start.exe"),
            root.path().join("start.exe"),
        )
        .unwrap();
        assert_eq!(
            found(root.path(), &correction("start.exe", &[])),
            Err(StartCorrectionMiss::NotAFile)
        );
    }
}
