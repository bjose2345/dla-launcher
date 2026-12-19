//! The RPG Maker runtimes (RTP) a Windows game may need inside Wine. An XP,
//! VX or VX Ace game names the runtime in the ini beside its program and
//! stops at a message box when Wine does not have it. The launcher finds
//! that out before the player does, and can fetch the runtime from its
//! maker's site and install it without a window.

use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use dla_application::launch::LaunchError;
use dla_domain::launch::{GameRuntime, MissingRuntime};
use sha2::{Digest, Sha256};

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(1800);
// Inno Setup: no wizard, no questions, no restart, no "this will install".
const SETUP_FLAGS: [&str; 4] = ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"];

pub(crate) struct Rtp {
    pub(crate) runtime: GameRuntime,
    /// What a game's ini calls it.
    name: &'static str,
    /// Its part of the registry: `Software\Enterbrain\<this>\RTP`.
    registry: &'static str,
    archive: &'static str,
    bytes: u64,
    sha256: &'static str,
}

const RTPS: [Rtp; 3] = [
    Rtp {
        runtime: GameRuntime::RpgMakerXp,
        name: "Standard",
        registry: "RGSS",
        archive: "xp_rtp103.zip",
        bytes: 21_525_955,
        sha256: "96f00a114c541f527171b4f581cba1b3aa321468e3417e68e6cd6edecb95736f",
    },
    Rtp {
        runtime: GameRuntime::RpgMakerVx,
        name: "RPGVX",
        registry: "RGSS2",
        archive: "vx_rtp202.zip",
        bytes: 36_819_395,
        sha256: "ac668cd1ea09abd6fcd66fc67f8203a2ae8a0c4e696389241549973dcdde42d0",
    },
    Rtp {
        runtime: GameRuntime::RpgMakerVxAce,
        name: "RPGVXAce",
        registry: "RGSS3",
        archive: "vxace_rtp100.zip",
        bytes: 194_718_847,
        sha256: "b3dad56dc143ed3ccd911f73a706a5707484e70c89dca67a55a70c3fabe00730",
    },
];

impl Rtp {
    fn url(&self) -> String {
        format!("https://cdn.tkool.jp/updata/rtp/{}", self.archive)
    }

    pub(crate) fn missing(&self) -> MissingRuntime {
        MissingRuntime {
            runtime: self.runtime,
            download_bytes: self.bytes,
        }
    }
}

pub(crate) fn of(runtime: GameRuntime) -> &'static Rtp {
    RTPS.iter()
        .find(|rtp| rtp.runtime == runtime)
        .expect("every runtime has its download")
}

/// The runtimes the ini beside `program` names: `RTP=` for VX and VX Ace,
/// `RTP1=` to `RTP3=` for XP. A name the launcher has no download for is
/// left out. A program without an ini of its name, such as a seller's
/// starter Play starts in the game's place, reads the engine's own
/// `Game.ini` beside it.
fn named(program: &Path) -> Vec<&'static Rtp> {
    let ini = ini_beside(program).or_else(|| ini_beside(&program.with_file_name("Game.exe")));
    let Some(ini) = ini.and_then(|ini| fs::read(ini).ok()) else {
        return Vec::new();
    };
    // The ini is in the game's own code page; the keys and the names of
    // the makers' runtimes are plain letters in any of them.
    String::from_utf8_lossy(&ini)
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| {
            let key = key.trim().to_ascii_uppercase();
            matches!(key.as_str(), "RTP" | "RTP1" | "RTP2" | "RTP3")
        })
        .filter_map(|(_, value)| {
            RTPS.iter()
                .find(|rtp| rtp.name.eq_ignore_ascii_case(value.trim()))
        })
        .collect()
}

fn ini_beside(program: &Path) -> Option<PathBuf> {
    let wanted = format!("{}.ini", program.file_stem()?.to_str()?).to_lowercase();
    fs::read_dir(program.parent()?)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.to_lowercase() == wanted)
        })
}

/// Whether the registry text of a Wine prefix lists the runtime, in either
/// place a 32-bit program's keys can be.
fn registered(system_reg: &str, rtp: &Rtp) -> bool {
    let sections = [
        format!("[software\\\\enterbrain\\\\{}\\\\rtp]", rtp.registry),
        format!(
            "[software\\\\wow6432node\\\\enterbrain\\\\{}\\\\rtp]",
            rtp.registry
        ),
    ]
    .map(|section| section.to_lowercase());
    let value = format!("\"{}\"=", rtp.name.to_lowercase());
    let mut inside = false;
    for line in system_reg.lines() {
        let line = line.trim().to_lowercase();
        if line.starts_with('[') {
            inside = sections.iter().any(|section| line.starts_with(section));
        } else if inside && line.starts_with(&value) {
            return true;
        }
    }
    false
}

/// Wine writes its registry to disk a while after a change, so right after
/// an install the runtime's own folder is what shows it.
fn unpacked(prefix: &Path, rtp: &Rtp) -> bool {
    ["Program Files", "Program Files (x86)"]
        .iter()
        .any(|programs| {
            prefix
                .join("drive_c")
                .join(programs)
                .join("Common Files/Enterbrain")
                .join(rtp.registry)
                .join(rtp.name)
                .is_dir()
        })
}

fn installed(prefix: &Path, rtp: &Rtp) -> bool {
    fs::read(prefix.join("system.reg"))
        .is_ok_and(|registry| registered(&String::from_utf8_lossy(&registry), rtp))
        || unpacked(prefix, rtp)
}

/// The first runtime `program` names that the Wine `wine` runs in lacks.
pub(crate) fn missing(program: &Path, wine: &str) -> Option<&'static Rtp> {
    let prefix = crate::wine_prefix(wine)?;
    named(program)
        .into_iter()
        .find(|rtp| !installed(&prefix, rtp))
}

/// Fetches the runtime's installer from its maker, checks it is the file
/// the launcher was tried with, and runs it in the Wine `wine` runs in.
pub(crate) fn install(rtp: &Rtp, wine: &str, downloads: &Path) -> Result<(), LaunchError> {
    let failed = |what: &str, error: &dyn std::fmt::Display| {
        LaunchError::adapter(format!("the runtime {what}: {error}"))
    };
    fs::create_dir_all(downloads).map_err(|error| failed("could not be kept", &error))?;
    let archive = downloads.join(rtp.archive);
    if !is_the_download(&archive, rtp) {
        download(rtp, &archive).map_err(|error| failed("could not be downloaded", &error))?;
    }
    let setup_folder = downloads.join(format!("{}.setup", rtp.archive));
    let setup =
        unpack(&archive, &setup_folder).map_err(|error| failed("could not be unpacked", &error))?;
    let status = Command::new(wine)
        .arg(&setup)
        .args(SETUP_FLAGS)
        .current_dir(&setup_folder)
        // Without a display the installer shows nothing and still installs.
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("WINEDLLOVERRIDES", "mscoree,mshtml=")
        .env("WINEDEBUG", "-all")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = fs::remove_dir_all(&setup_folder);
    let status = status.map_err(|error| failed("could not be installed", &error))?;
    let done = crate::wine_prefix(wine).is_some_and(|prefix| installed(&prefix, rtp));
    if status.success() && done {
        Ok(())
    } else {
        Err(failed(
            "was not installed",
            &format!("its installer ended with {status}"),
        ))
    }
}

fn is_the_download(archive: &Path, rtp: &Rtp) -> bool {
    let Ok(mut file) = fs::File::open(archive) else {
        return false;
    };
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => digest.update(&buffer[..read]),
            Err(_) => return false,
        }
    }
    hex::encode(digest.finalize()) == rtp.sha256
}

fn download(rtp: &Rtp, archive: &Path) -> io::Result<()> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(DOWNLOAD_TIMEOUT))
        .build()
        .into();
    let mut response = agent.get(rtp.url()).call().map_err(io::Error::other)?;
    let part = archive.with_extension("part");
    let mut file = fs::File::create(&part)?;
    let mut digest = Sha256::new();
    let mut reader = response.body_mut().as_reader().take(rtp.bytes + 1);
    let mut buffer = vec![0; 1 << 16];
    let mut received = 0u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read])?;
        digest.update(&buffer[..read]);
        received += read as u64;
    }
    file.sync_all()?;
    drop(file);
    if received != rtp.bytes || hex::encode(digest.finalize()) != rtp.sha256 {
        let _ = fs::remove_file(&part);
        return Err(io::Error::other(
            "the file is not the one the launcher was tried with",
        ));
    }
    fs::rename(&part, archive)
}

/// Unpacks the installer's own files (its program and the data files beside
/// it) flat into `folder` and returns the program.
fn unpack(archive: &Path, folder: &Path) -> io::Result<PathBuf> {
    if folder.exists() {
        fs::remove_dir_all(folder)?;
    }
    fs::create_dir_all(folder)?;
    let mut zip = zip::ZipArchive::new(fs::File::open(archive)?).map_err(io::Error::other)?;
    let mut setup = None;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(io::Error::other)?;
        // The licence beside them has a Japanese name; these two kinds do
        // not, in any of the three archives.
        let Some(name) = Path::new(&*entry.name().map_err(io::Error::other)?)
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
        else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if entry.is_dir() || !(lower.ends_with(".exe") || lower.ends_with(".bin")) {
            continue;
        }
        let path = folder.join(&name);
        io::copy(&mut entry, &mut fs::File::create(&path)?)?;
        if lower == "setup.exe" {
            setup = Some(path);
        }
    }
    setup.ok_or_else(|| io::Error::other("the archive has no setup program"))
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    const REGISTRY: &str = "WINE REGISTRY Version 2\n\n[Software\\\\Enterbrain\\\\RGSS\\\\RTP] 1794609831\n#time=1dd73c0742e0e50\n\"Standard\"=\"C:\\\\Program Files\\\\Common Files\\\\Enterbrain\\\\RGSS\\\\Standard\"\n\n[Software\\\\Wow6432Node\\\\Enterbrain\\\\RGSS3\\\\RTP] 1795199924\n\"RPGVXAce\"=\"C:\\\\x\"\n\n[Software\\\\Other] 1\n\"RPGVX\"=\"C:\\\\y\"\n";

    fn game(ini: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let folder = tempdir().unwrap();
        let program = folder.path().join("Game.exe");
        fs::write(&program, "MZ").unwrap();
        fs::write(folder.path().join("game.INI"), ini).unwrap();
        (folder, program)
    }

    fn names(program: &Path) -> Vec<GameRuntime> {
        named(program).into_iter().map(|rtp| rtp.runtime).collect()
    }

    #[test]
    fn reads_the_runtimes_a_games_ini_names() {
        let (_ace, program) = game(b"[Game]\r\nRTP=RPGVXAce\r\nLibrary=System\\RGSS301.dll\r\n");
        assert_eq!(names(&program), [GameRuntime::RpgMakerVxAce]);

        let (_xp, program) = game(
            b"[Game]\r\nLibrary=RGSS104J.dll\r\nTitle=\x83Q\x81[\x83\x80\r\nRTP1=Standard\r\nRTP2=\r\nRTP3=\r\n",
        );
        assert_eq!(names(&program), [GameRuntime::RpgMakerXp]);

        let (_vx, program) = game(b"[Game]\r\nrtp = rpgvx\r\n");
        assert_eq!(names(&program), [GameRuntime::RpgMakerVx]);

        // A game that brings its own files names none, or one of its own.
        let (_own, program) = game(b"[Game]\r\nRTP=\r\n");
        assert!(names(&program).is_empty());
        let (_other, program) = game(b"[Game]\r\nRTP=MyOwnPack\r\n");
        assert!(names(&program).is_empty());
        assert!(names(Path::new("/nowhere/Game.exe")).is_empty());
    }

    #[test]
    fn a_starter_beside_the_engines_program_reads_the_engines_ini() {
        let (folder, _) = game(b"[Game]\r\nRTP=RPGVXAce\r\n");
        let starter = folder.path().join("Start.exe");
        fs::write(&starter, "MZ").unwrap();
        assert_eq!(names(&starter), [GameRuntime::RpgMakerVxAce]);

        fs::write(folder.path().join("Start.ini"), b"[Start]\r\nRTP=\r\n").unwrap();
        assert!(names(&starter).is_empty());
    }

    #[test]
    fn finds_a_runtime_in_wines_registry_or_by_its_folder() {
        assert!(registered(REGISTRY, of(GameRuntime::RpgMakerXp)));
        assert!(registered(REGISTRY, of(GameRuntime::RpgMakerVxAce)));
        // Named under another key only.
        assert!(!registered(REGISTRY, of(GameRuntime::RpgMakerVx)));

        let prefix = tempdir().unwrap();
        let vx = of(GameRuntime::RpgMakerVx);
        assert!(!installed(prefix.path(), vx));
        fs::write(prefix.path().join("system.reg"), REGISTRY).unwrap();
        assert!(installed(prefix.path(), of(GameRuntime::RpgMakerXp)));
        assert!(!installed(prefix.path(), vx));
        fs::create_dir_all(
            prefix
                .path()
                .join("drive_c/Program Files (x86)/Common Files/Enterbrain/RGSS2/RPGVX"),
        )
        .unwrap();
        assert!(installed(prefix.path(), vx));
    }

    #[test]
    fn unpacks_only_the_installers_files_and_knows_the_download() {
        let folder = tempdir().unwrap();
        let archive = folder.path().join("rtp.zip");
        {
            let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
            let options = zip::write::SimpleFileOptions::default();
            for (name, content) in [
                ("RPGVXAce_RTP100/Setup.exe", "program"),
                ("RPGVXAce_RTP100/Setup-1.bin", "data"),
                ("RPGVXAce_RTP100/readme.txt", "terms"),
            ] {
                zip.start_file(name, options).unwrap();
                zip.write_all(content.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }

        let setup = unpack(&archive, &folder.path().join("setup")).unwrap();

        assert_eq!(setup, folder.path().join("setup/Setup.exe"));
        let mut unpacked = fs::read_dir(folder.path().join("setup"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        unpacked.sort();
        assert_eq!(unpacked, ["Setup-1.bin", "Setup.exe"]);
        assert!(!is_the_download(&archive, of(GameRuntime::RpgMakerVxAce)));
        assert!(!is_the_download(
            &folder.path().join("none.zip"),
            of(GameRuntime::RpgMakerXp)
        ));
    }

    #[test]
    fn every_runtime_has_a_download_from_the_makers_site() {
        for rtp in &RTPS {
            assert!(rtp.url().starts_with("https://cdn.tkool.jp/updata/rtp/"));
            assert_eq!(rtp.sha256.len(), 64);
            assert_eq!(of(rtp.runtime).archive, rtp.archive);
            assert_eq!(rtp.missing().download_bytes, rtp.bytes);
        }
    }
}
