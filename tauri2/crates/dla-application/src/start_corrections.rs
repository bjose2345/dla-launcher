//! The corrections of the program Play starts that the launcher has: the
//! ones it was built with, and the newer ones it fetched since from where
//! they are published. They are published as one file for every work, so
//! asking for it names no work a user owns.

use std::sync::Arc;

use dla_domain::{
    fix::{InstalledEntry, InstalledEntryKind},
    installation::RelativePath,
    start_correction::{START_CORRECTION_FORMAT, StartCorrection, usable_start_program},
};
use thiserror::Error;

use crate::published::{self, Newest, PublishedEntry};

#[derive(Debug, Error)]
pub enum StartCorrectionError {
    #[error("the published start programs could not be used: {0}")]
    Published(String),
    #[error("{0}")]
    Persistence(String),
}

impl StartCorrectionError {
    pub fn persistence(error: impl std::fmt::Display) -> Self {
        Self::Persistence(error.to_string())
    }
}

/// Where the corrections are published.
pub trait StartCorrectionSource: Send + Sync {
    /// The published file as it is now.
    fn fetch(&self) -> Result<String, StartCorrectionError>;
}

/// The launcher's copy of the published file it last fetched.
pub trait StartCorrectionCache: Send + Sync {
    fn read(&self) -> Result<Option<String>, StartCorrectionError>;

    fn write(&self, published: &str) -> Result<(), StartCorrectionError>;
}

impl PublishedEntry for StartCorrection {
    const FORMAT: u32 = START_CORRECTION_FORMAT;
    const LIST: &'static str = "starts";
    const TWO: &'static str = "start programs";

    fn work(&self) -> &str {
        &self.work
    }

    fn revision(&self) -> u32 {
        self.revision
    }

    fn check(&self) -> Result<(), String> {
        self.validate().map_err(|problem| problem.to_string())
    }
}

/// The published file for `starts`: one line a work, in the order of the
/// work codes, so a change to one work changes one line.
pub fn publish(starts: &[StartCorrection]) -> Result<String, String> {
    published::publish(starts)
}

/// Every correction of a published file, each read exactly. For the file
/// the launcher is built with and for the tool that writes it.
pub fn read_exact(published: &str) -> Result<Vec<StartCorrection>, String> {
    published::read_exact(published)
}

/// What a look at the published corrections brought.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StartCorrectionsUpdate {
    /// The corrections of the published file this launcher can use.
    pub starts: usize,
    /// The works whose correction is now other than before the look.
    pub changed: Vec<String>,
}

pub struct StartCorrectionShelf {
    starts: Newest<StartCorrection>,
    cache: Arc<dyn StartCorrectionCache>,
    source: Arc<dyn StartCorrectionSource>,
}

impl StartCorrectionShelf {
    /// `built_in` is the published file the launcher was built with.
    pub fn new(
        built_in: &str,
        cache: Arc<dyn StartCorrectionCache>,
        source: Arc<dyn StartCorrectionSource>,
    ) -> Result<Self, String> {
        Ok(Self {
            starts: Newest::new(built_in, cache.read().ok().flatten())?,
            cache,
            source,
        })
    }

    /// Fetches the published corrections and keeps them for the next start.
    pub fn update(&self) -> Result<StartCorrectionsUpdate, StartCorrectionError> {
        let published = self.source.fetch()?;
        let look = self
            .starts
            .take(&published, StartCorrectionError::Published, |published| {
                self.cache.write(published)
            })?;
        Ok(StartCorrectionsUpdate {
            starts: look.entries,
            changed: look.changed,
        })
    }

    /// The correction of `work`'s start program, if there is one.
    pub fn correction(&self, work: &str) -> Option<StartCorrection> {
        self.starts.entry(work)
    }
}

/// Why a correction names no program of an installation.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum StartCorrectionMiss {
    #[error("the game has no such program")]
    Missing,
    #[error("the game has more than one program by that name")]
    Several,
    #[error("the program is not a regular file")]
    NotAFile,
    #[error("the program is of a version the correction does not list")]
    OtherVersion,
    #[error("the program could not be read: {0}")]
    Unreadable(String),
}

/// The program `correction` names among an installation's `installed`
/// entries: at the installation's top, or below one folder at its top that
/// wraps the game. Paths are compared without regard to ASCII case, as
/// Windows finds files, and exactly one entry may match: a regular file,
/// out of the launcher's folders. When the correction lists versions,
/// `sha256` reads the program's hash.
///
/// `installed` needs the entries along the program's path below the top and
/// below each folder at the top, links reported as such and not followed.
pub fn corrected_program(
    correction: &StartCorrection,
    installed: &[InstalledEntry],
    sha256: impl FnOnce(&RelativePath) -> Result<String, String>,
) -> Result<RelativePath, StartCorrectionMiss> {
    let wanted = correction.program.as_str();
    let names_it = |path: &str| path.eq_ignore_ascii_case(wanted);
    let mut matches = installed.iter().filter(|entry| {
        let path = entry.path.as_str();
        (names_it(path)
            || path
                .split_once('/')
                .is_some_and(|(_, below)| names_it(below)))
            && usable_start_program(&entry.path)
    });
    let entry = matches.next().ok_or(StartCorrectionMiss::Missing)?;
    if matches.next().is_some() {
        return Err(StartCorrectionMiss::Several);
    }
    if entry.kind != InstalledEntryKind::File {
        return Err(StartCorrectionMiss::NotAFile);
    }
    if !correction.sha256.is_empty() {
        let found = sha256(&entry.path).map_err(StartCorrectionMiss::Unreadable)?;
        if !correction.fits_version(&found) {
            return Err(StartCorrectionMiss::OtherVersion);
        }
    }
    Ok(entry.path.clone())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct Kept(Mutex<Option<String>>);

    impl StartCorrectionCache for Kept {
        fn read(&self) -> Result<Option<String>, StartCorrectionError> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn write(&self, published: &str) -> Result<(), StartCorrectionError> {
            *self.0.lock().unwrap() = Some(published.to_owned());
            Ok(())
        }
    }

    struct Site(Mutex<Result<String, String>>);

    impl Site {
        fn with(published: &str) -> Arc<Self> {
            Arc::new(Self(Mutex::new(Ok(published.to_owned()))))
        }
    }

    impl StartCorrectionSource for Site {
        fn fetch(&self) -> Result<String, StartCorrectionError> {
            self.0
                .lock()
                .unwrap()
                .clone()
                .map_err(StartCorrectionError::Published)
        }
    }

    const FIRST: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const SECOND: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    fn start(work: &str, revision: u32, program: &str) -> String {
        format!(r#"{{"work":"{work}","revision":{revision},"program":"{program}"}}"#)
    }

    fn file(starts: &[String]) -> String {
        format!(r#"{{"format":1,"starts":[{}]}}"#, starts.join(","))
    }

    fn program(shelf: &StartCorrectionShelf, work: &str) -> Option<String> {
        shelf
            .correction(work)
            .map(|start| start.program.to_string())
    }

    fn shelved(built_in: &str, site: Arc<Site>) -> (StartCorrectionShelf, Arc<Kept>) {
        let cache = Arc::new(Kept::default());
        let shelf = StartCorrectionShelf::new(built_in, cache.clone(), site).unwrap();
        (shelf, cache)
    }

    #[test]
    fn writes_the_published_file_it_reads() {
        assert_eq!(publish(&[]).unwrap(), "{\"format\":1,\"starts\":[]}\n");
        assert!(
            read_exact("{\"format\":1,\"starts\":[]}\n")
                .unwrap()
                .is_empty()
        );
        let first = format!(
            r#"{{"work":"RJ000001","revision":1,"program":"start.exe","sha256":["{FIRST}"]}}"#
        );
        let second = start("RJ000002", 3, "Game/start.exe");
        let starts = read_exact(&file(&[second.clone(), first.clone()])).unwrap();

        let published = publish(&starts).unwrap();

        assert_eq!(
            published,
            format!("{{\"format\":1,\"starts\":[\n{first},\n{second}\n]}}\n")
        );
        let read = read_exact(&published).unwrap();
        assert_eq!(read[0], starts[1]);
        assert_eq!(read[1], starts[0]);
        assert!(publish(&[starts[0].clone(), starts[0].clone()]).is_err());
    }

    #[test]
    fn the_built_in_file_must_be_exact() {
        for built_in in [
            file(&[start("RJ000001", 1, "start.exe").replace('}', r#","args":"-x"}"#)]),
            file(&[
                start("RJ000001", 1, "start.exe"),
                start("RJ000001", 2, "start.exe"),
            ]),
            file(&[start("RJ000001", 0, "start.exe")]),
            file(&[start("RJ000001", 1, "setup.exe")]),
            file(&[start("RJ000001", 1, "../start.exe")]),
            file(&[start("rj000001", 1, "start.exe")]),
            file(&[start("RJ000001", 1, "start.exe").replace('}', r#","sha256":["0a"]}"#)]),
            r#"{"format":2,"starts":[]}"#.to_owned(),
            r#"{"format":1}"#.to_owned(),
            "half a fi".to_owned(),
        ] {
            assert!(
                StartCorrectionShelf::new(&built_in, Arc::new(Kept::default()), Site::with(""))
                    .is_err(),
                "{built_in}"
            );
        }
    }

    #[test]
    fn a_fetched_correction_replaces_the_built_in_one_only_with_a_later_revision() {
        let built_in = file(&[
            start("RJ000001", 2, "one.exe"),
            start("RJ000002", 1, "one.exe"),
        ]);
        let site = Site::with(&file(&[
            start("RJ000001", 2, "two.exe"),
            start("RJ000002", 2, "two.exe"),
            start("RJ000003", 1, "two.exe"),
        ]));
        let (shelf, cache) = shelved(&built_in, site.clone());
        assert_eq!(program(&shelf, "RJ000002").as_deref(), Some("one.exe"));
        assert_eq!(program(&shelf, "RJ000003"), None);

        let update = shelf.update().unwrap();

        assert_eq!(update.starts, 3);
        assert_eq!(update.changed, ["RJ000002", "RJ000003"]);
        assert_eq!(program(&shelf, "RJ000001").as_deref(), Some("one.exe"));
        assert_eq!(program(&shelf, "RJ000002").as_deref(), Some("two.exe"));
        assert_eq!(program(&shelf, "RJ000003").as_deref(), Some("two.exe"));
        assert_eq!(program(&shelf, "RJ000004"), None);
        assert_eq!(shelf.update().unwrap().changed, Vec::<String>::new());

        // The next start has them without the network.
        *site.0.lock().unwrap() = Err("offline".to_owned());
        let later = StartCorrectionShelf::new(&built_in, cache, site.clone()).unwrap();
        assert!(later.update().is_err());
        assert_eq!(program(&later, "RJ000002").as_deref(), Some("two.exe"));
        assert_eq!(program(&later, "RJ000003").as_deref(), Some("two.exe"));

        // A correction taken back is gone at the next look; a built-in one
        // stays.
        *site.0.lock().unwrap() = Ok(file(&[start("RJ000003", 1, "two.exe")]));
        assert_eq!(later.update().unwrap().changed, ["RJ000002"]);
        assert_eq!(program(&later, "RJ000002").as_deref(), Some("one.exe"));
    }

    #[test]
    fn a_newer_launchers_file_gives_what_this_one_knows() {
        let site = Site::with(&file(&[
            start("RJ000001", 1, "start.exe").replace('}', r#","args":"-x"}"#),
            start("RJ000002", 1, "start.exe").replace('}', r#","sha256":["later"]}"#),
            start("RJ000003", 1, "setup.exe"),
            start("RJ000004", 1, "start.exe"),
            start("RJ000005", 1, "one.exe"),
            start("RJ000005", 3, "three.exe"),
            start("RJ000005", 2, "two.exe"),
            r#"{"work":"RJ000006","revision":1,"program":{"path":"start.exe"}}"#.to_owned(),
            "7".to_owned(),
        ]));
        let (shelf, _) = shelved(&file(&[]), site);

        let update = shelf.update().unwrap();

        assert_eq!(update.changed, ["RJ000004", "RJ000005"]);
        assert_eq!(program(&shelf, "RJ000001"), None);
        assert_eq!(program(&shelf, "RJ000005").as_deref(), Some("three.exe"));
    }

    #[test]
    fn a_file_that_is_not_the_published_corrections_changes_nothing() {
        let site = Site::with(&file(&[start("RJ000001", 1, "start.exe")]));
        let (shelf, cache) = shelved(&file(&[]), site.clone());
        shelf.update().unwrap();
        let kept = cache.0.lock().unwrap().clone();

        for published in [
            "<html>Not found</html>",
            r#"{"format":9,"starts":[]}"#,
            r#"{"format":1,"sheets":[]}"#,
        ] {
            *site.0.lock().unwrap() = Ok(published.to_owned());
            assert!(matches!(
                shelf.update(),
                Err(StartCorrectionError::Published(_))
            ));
            assert_eq!(program(&shelf, "RJ000001").as_deref(), Some("start.exe"));
            assert_eq!(*cache.0.lock().unwrap(), kept);
        }

        *cache.0.lock().unwrap() = Some("half a fi".to_owned());
        let later = StartCorrectionShelf::new(&file(&[]), cache, site).unwrap();
        assert_eq!(program(&later, "RJ000001"), None);
    }

    fn correction(program: &str, sha256: &[&str]) -> StartCorrection {
        StartCorrection {
            work: "RJ000001".to_owned(),
            revision: 1,
            program: RelativePath::parse(program).unwrap(),
            sha256: sha256.iter().map(|value| (*value).to_owned()).collect(),
        }
    }

    fn entry(path: &str, kind: InstalledEntryKind) -> InstalledEntry {
        InstalledEntry {
            path: RelativePath::parse(path).unwrap(),
            kind,
        }
    }

    fn files(paths: &[&str]) -> Vec<InstalledEntry> {
        paths
            .iter()
            .map(|path| entry(path, InstalledEntryKind::File))
            .collect()
    }

    fn unread(_: &RelativePath) -> Result<String, String> {
        panic!("a correction without versions reads no hash")
    }

    fn found(
        correction: &StartCorrection,
        installed: &[InstalledEntry],
    ) -> Result<String, StartCorrectionMiss> {
        corrected_program(correction, installed, unread).map(|path| path.to_string())
    }

    #[test]
    fn finds_the_program_at_the_top_or_below_the_one_folder_that_wraps_the_game() {
        let at_top = files(&["Activate.exe", "Startup.exe", "Data/Old/startup.exe"]);
        assert_eq!(
            found(&correction("startup.exe", &[]), &at_top),
            Ok("Startup.exe".to_owned())
        );

        let wrapped = files(&[
            "RJ000001/Activate.exe",
            "RJ000001/Startup.exe",
            "Manual.txt",
        ]);
        assert_eq!(
            found(&correction("STARTUP.EXE", &[]), &wrapped),
            Ok("RJ000001/Startup.exe".to_owned())
        );

        let deeper = files(&["RJ000001/Game/start.exe", "RJ000001/Game/Data/start.exe"]);
        assert_eq!(
            found(&correction("Game/start.exe", &[]), &deeper),
            Ok("RJ000001/Game/start.exe".to_owned())
        );
        assert_eq!(
            found(&correction("start.exe", &[]), &deeper),
            Err(StartCorrectionMiss::Missing)
        );
        assert_eq!(
            found(&correction("start.exe", &[]), &[]),
            Err(StartCorrectionMiss::Missing)
        );
    }

    #[test]
    fn refuses_a_program_that_is_there_twice_or_not_a_file() {
        for installed in [
            files(&["start.exe", "RJ000001/start.exe"]),
            files(&["start.exe", "Data/start.exe"]),
            files(&["One/start.exe", "Two/start.exe"]),
            files(&["start.exe", "START.exe"]),
        ] {
            assert_eq!(
                found(&correction("start.exe", &[]), &installed),
                Err(StartCorrectionMiss::Several),
                "{installed:?}"
            );
        }
        for kind in [InstalledEntryKind::Folder, InstalledEntryKind::Other] {
            assert_eq!(
                found(&correction("start.exe", &[]), &[entry("start.exe", kind)]),
                Err(StartCorrectionMiss::NotAFile)
            );
        }
    }

    #[test]
    fn the_launchers_own_folders_and_hidden_ones_wrap_no_game() {
        let installed = files(&[
            "dla-translation/start.exe",
            "DLA-Cheats/start.exe",
            ".dla-setup-unpack/start.exe",
            "Game/start.exe",
        ]);
        assert_eq!(
            found(&correction("start.exe", &[]), &installed),
            Ok("Game/start.exe".to_owned())
        );
        assert_eq!(
            found(&correction("start.exe", &[]), &installed[..3]),
            Err(StartCorrectionMiss::Missing)
        );
    }

    fn reads(hash: &'static str) -> impl FnOnce(&RelativePath) -> Result<String, String> {
        move |path| {
            assert_eq!(path.as_str(), "Game/start.exe");
            Ok(hash.to_owned())
        }
    }

    #[test]
    fn a_correction_with_versions_takes_only_a_program_of_one_of_them() {
        let installed = files(&["Game/start.exe"]);
        let listed = correction("start.exe", &[FIRST, SECOND]);
        assert_eq!(
            corrected_program(&listed, &installed, reads(SECOND)),
            Ok(RelativePath::parse("Game/start.exe").unwrap())
        );
        assert_eq!(
            corrected_program(
                &correction("start.exe", &[FIRST]),
                &installed,
                reads(SECOND)
            ),
            Err(StartCorrectionMiss::OtherVersion)
        );
        assert_eq!(
            corrected_program(&listed, &installed, |_: &RelativePath| Err(
                "denied".to_owned()
            )),
            Err(StartCorrectionMiss::Unreadable("denied".to_owned()))
        );
        assert_eq!(
            found(&listed, &files(&["One/start.exe", "Two/start.exe"])),
            Err(StartCorrectionMiss::Several)
        );
    }
}
