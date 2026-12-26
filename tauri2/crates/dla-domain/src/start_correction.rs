use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::{installation::RelativePath, package::is_helper_program};

pub const START_CORRECTION_FORMAT: u32 = 1;

/// The folders the launcher's translation and cheats write in a game.
pub(crate) const LAUNCHER_FOLDERS: [&str; 2] = ["dla-translation", "dla-cheats"];

/// The program Play starts for one work, published where the launcher's own
/// pick is wrong. It names a program inside the game's folder and nothing
/// else: no arguments, no other folder.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartCorrection {
    pub work: String,
    /// Counts up with each change to the work's correction. Of two for a
    /// work, the launcher uses the one with the higher count.
    pub revision: u32,
    /// From the folder that holds the game, with `/` between folders.
    pub program: RelativePath,
    /// The program's SHA-256 in the versions of the game it was looked at
    /// in. Empty: any version whose folder has the program.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sha256: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StartCorrectionProblem {
    Work(String),
    Revision,
    Program(String),
    Sha256(String),
}

impl std::fmt::Display for StartCorrectionProblem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Work(work) => write!(formatter, "{work:?} is not a work code"),
            Self::Revision => formatter.write_str("the revision starts at 1"),
            Self::Program(program) => write!(
                formatter,
                "{program:?} is not a game's Windows program, or lies in a folder of the launcher's"
            ),
            Self::Sha256(sha256) => write!(
                formatter,
                "{sha256:?} is not a SHA-256 of 64 hex digits, or is repeated"
            ),
        }
    }
}

impl StartCorrection {
    pub fn validate(&self) -> Result<(), StartCorrectionProblem> {
        let code = !self.work.is_empty()
            && self
                .work
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit());
        if !code {
            return Err(StartCorrectionProblem::Work(self.work.clone()));
        }
        if self.revision == 0 {
            return Err(StartCorrectionProblem::Revision);
        }
        if !usable_start_program(&self.program) {
            return Err(StartCorrectionProblem::Program(self.program.to_string()));
        }
        let mut seen = HashSet::new();
        for sha256 in &self.sha256 {
            let hex = sha256.len() == 64 && sha256.bytes().all(|byte| byte.is_ascii_hexdigit());
            if !hex || !seen.insert(sha256.to_ascii_lowercase()) {
                return Err(StartCorrectionProblem::Sha256(sha256.clone()));
            }
        }
        Ok(())
    }

    /// Whether `sha256` is the program of a version the correction is for.
    pub fn fits_version(&self, sha256: &str) -> bool {
        self.sha256.is_empty()
            || self
                .sha256
                .iter()
                .any(|listed| listed.eq_ignore_ascii_case(sha256))
    }
}

/// Whether Play may start `path` of a game as a correction names it: a
/// Windows program without a helper's name, out of the launcher's folders
/// and of hidden ones. Names are compared without regard to ASCII case, as
/// Windows finds files.
pub fn usable_start_program(path: &RelativePath) -> bool {
    let path = path.as_str();
    let lower = path.to_ascii_lowercase();
    let file_name = lower.rsplit('/').next().unwrap_or(&lower);
    file_name.len() > ".exe".len()
        && file_name.ends_with(".exe")
        && !is_helper_program(file_name)
        // `:` names an NTFS stream of another file.
        && !path
            .chars()
            .any(|character| character.is_control() || character == ':')
        && !lower.split('/').any(|segment| {
            segment.starts_with('.') || LAUNCHER_FOLDERS.contains(&segment)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f9";

    fn correction(json: &str) -> Result<StartCorrection, serde_json::Error> {
        serde_json::from_str(json)
    }

    fn with(program: &str, sha256: &[&str]) -> StartCorrection {
        StartCorrection {
            work: "RJ000001".to_owned(),
            revision: 1,
            program: RelativePath::parse(program).unwrap(),
            sha256: sha256.iter().map(|value| (*value).to_owned()).collect(),
        }
    }

    #[test]
    fn a_correction_names_a_work_a_revision_a_program_and_maybe_its_hashes() {
        let read = correction(&format!(
            r#"{{"work":"RJ000001","revision":2,"program":"Game/Start.EXE","sha256":["{HASH}"]}}"#
        ))
        .unwrap();
        assert_eq!(read.validate(), Ok(()));
        assert_eq!(read.program.as_str(), "Game/Start.EXE");

        let any_version =
            correction(r#"{"work":"VJ000002","revision":1,"program":"start.exe"}"#).unwrap();
        assert_eq!(any_version.validate(), Ok(()));
        assert_eq!(
            serde_json::to_string(&any_version).unwrap(),
            r#"{"work":"VJ000002","revision":1,"program":"start.exe"}"#
        );
    }

    #[test]
    fn a_field_it_does_not_know_or_a_path_out_of_the_folder_is_no_correction() {
        for json in [
            r#"{"work":"RJ000001","revision":1,"program":"start.exe","args":"-x"}"#,
            r#"{"work":"RJ000001","revision":1,"program":"../start.exe"}"#,
            r#"{"work":"RJ000001","revision":1,"program":"Game/../../start.exe"}"#,
            r#"{"work":"RJ000001","revision":1,"program":"/start.exe"}"#,
            r#"{"work":"RJ000001","revision":1,"program":"C:/start.exe"}"#,
            r#"{"work":"RJ000001","revision":1,"program":"Game\\start.exe"}"#,
            r#"{"work":"RJ000001","revision":1,"program":"Game//start.exe"}"#,
            r#"{"work":"RJ000001","revision":1,"program":"./start.exe"}"#,
            r#"{"work":"RJ000001","revision":1,"program":""}"#,
            r#"{"work":"RJ000001","revision":1}"#,
            r#"{"work":"RJ000001","program":"start.exe"}"#,
            r#"{"work":"RJ000001","revision":-1,"program":"start.exe"}"#,
            r#"{"work":"RJ000001","revision":1,"program":"start.exe","sha256":"0a"}"#,
        ] {
            assert!(correction(json).is_err(), "{json}");
        }
    }

    #[test]
    fn refuses_what_is_not_a_work_code() {
        for work in ["", "rj000001", "RJ-000001", "RJ 000001", "RJ000001/"] {
            let mut read = with("start.exe", &[]);
            read.work = work.to_owned();
            assert_eq!(
                read.validate(),
                Err(StartCorrectionProblem::Work(work.to_owned()))
            );
        }
    }

    #[test]
    fn refuses_revision_zero() {
        let mut read = with("start.exe", &[]);
        read.revision = 0;
        assert_eq!(read.validate(), Err(StartCorrectionProblem::Revision));
    }

    #[test]
    fn refuses_what_is_not_a_games_windows_program() {
        for program in [
            "start.bat",
            "start.exe.txt",
            "start",
            ".exe",
            "Game/.exe",
            ".hidden/start.exe",
            "Game/.start.exe",
            ".dla-setup-unpack/start.exe",
            "dla-translation/start.exe",
            "www/DLA-Cheats/start.exe",
            "start.exe:stream.exe",
            "Game/st\u{7}art.exe",
            "Game/start\n.exe",
            "unins000.exe",
            "Game/Setup.exe",
            "GameUpdater.exe",
            "Config.EXE",
            "notification_helper.exe",
            "UnityCrashHandler/crashpad_handler.exe",
        ] {
            assert_eq!(
                with(program, &[]).validate(),
                Err(StartCorrectionProblem::Program(program.to_owned())),
                "{program}"
            );
        }
        for program in ["START.EXE", "Game/Game.exe", "dla/start.exe", "a.exe"] {
            assert_eq!(with(program, &[]).validate(), Ok(()), "{program}");
        }
    }

    #[test]
    fn refuses_a_hash_that_is_not_64_hex_digits_or_comes_twice() {
        let upper = HASH.to_ascii_uppercase();
        let other = "f".repeat(64);
        assert_eq!(with("start.exe", &[HASH, &other]).validate(), Ok(()));
        assert_eq!(with("start.exe", &[&upper]).validate(), Ok(()));
        for wrong in [
            &HASH[1..],
            &format!("{HASH}0"),
            &format!("g{}", &HASH[1..]),
            "",
        ] {
            assert_eq!(
                with("start.exe", &[wrong]).validate(),
                Err(StartCorrectionProblem::Sha256(wrong.to_owned()))
            );
        }
        assert_eq!(
            with("start.exe", &[HASH, &upper]).validate(),
            Err(StartCorrectionProblem::Sha256(upper.clone()))
        );
    }

    #[test]
    fn a_correction_without_hashes_fits_every_version() {
        assert!(with("start.exe", &[]).fits_version(HASH));
        let listed = with("start.exe", &[HASH]);
        assert!(listed.fits_version(&HASH.to_ascii_uppercase()));
        assert!(!listed.fits_version(&"f".repeat(64)));
    }
}
