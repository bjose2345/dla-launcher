//! A game that handed over to another of its programs (ADR 0095).
//!
//! Some games start through a program that starts the real one and ends at
//! once. Under Wine the real one is not in the family of the process Play
//! watched: it belongs to the first process of the session. Its `exe` is
//! the Wine loader and its name and command line are not reliable, but the
//! files it maps lie in the game's folder, or it works in that folder.
//! Wine's own helpers never do. Such a program may appear a little after
//! the first one ended.

use std::{
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const LOOK_FOR: Duration = Duration::from_secs(2);
const LOOK_EVERY: Duration = Duration::from_millis(200);

/// Whether a program from the game's folder at `root` runs now or starts
/// within a short while.
pub(crate) fn game_runs_on(root: &Path) -> bool {
    let roots = [Some(root.to_path_buf()), std::fs::canonicalize(root).ok()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let started = Instant::now();
    loop {
        if runs_from(&roots) {
            return true;
        }
        if started.elapsed() >= LOOK_FOR {
            return false;
        }
        thread::sleep(LOOK_EVERY);
    }
}

#[cfg(target_os = "linux")]
fn runs_from(roots: &[PathBuf]) -> bool {
    use std::{fs, os::unix::fs::MetadataExt};

    let Ok(own) = fs::metadata("/proc/self").map(|metadata| metadata.uid()) else {
        return false;
    };
    let Ok(processes) = fs::read_dir("/proc") else {
        return false;
    };
    processes
        .filter_map(Result::ok)
        .filter(|process| {
            process
                .file_name()
                .to_str()
                .is_some_and(|name| name.bytes().all(|byte| byte.is_ascii_digit()))
        })
        .filter(|process| {
            process
                .metadata()
                .is_ok_and(|metadata| metadata.uid() == own)
        })
        .any(|process| {
            let folder = process.path();
            fs::read(folder.join("maps")).is_ok_and(|maps| {
                wine_program_in(
                    &maps,
                    fs::read_link(folder.join("cwd")).ok().as_deref(),
                    roots,
                )
            })
        })
}

/// Whether the process with this memory map and working folder is a
/// Windows program run by Wine from one of `roots`.
#[cfg(target_os = "linux")]
fn wine_program_in(maps: &[u8], cwd: Option<&Path>, roots: &[PathBuf]) -> bool {
    let mapped = mapped_files(maps);
    let wine = mapped.iter().any(|file| {
        file.file_name().is_some_and(|name| name == "ntdll.so")
            && file
                .parent()
                .and_then(Path::file_name)
                .and_then(|folder| folder.to_str())
                .is_some_and(|folder| folder.ends_with("-unix"))
    });
    let inside = |path: &Path| roots.iter().any(|root| path.starts_with(root));
    wine && (mapped.iter().any(|file| inside(file)) || cwd.is_some_and(inside))
}

/// The files of a `/proc/<pid>/maps`: the path starts at the first slash
/// of a line and may hold spaces.
#[cfg(target_os = "linux")]
fn mapped_files(maps: &[u8]) -> Vec<PathBuf> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    maps.split(|byte| *byte == b'\n')
        .filter_map(|line| {
            let at = line.iter().position(|byte| *byte == b'/')?;
            let path = &line[at..];
            let path = path.strip_suffix(b" (deleted)").unwrap_or(path);
            Some(PathBuf::from(OsStr::from_bytes(path)))
        })
        .collect()
}

/// Not yet tried on Windows: any process whose program lies in the game's
/// folder counts.
#[cfg(target_os = "windows")]
fn runs_from(roots: &[PathBuf]) -> bool {
    use crate::windows_process::{program_of, running_processes};

    let folders = roots
        .iter()
        .map(|root| {
            let root = root.to_string_lossy();
            let root = root.strip_prefix(r"\\?\").unwrap_or(&root);
            format!("{}\\", root.replace('/', "\\").trim_end_matches('\\')).to_lowercase()
        })
        .collect::<Vec<_>>();
    let own = std::process::id();
    running_processes()
        .iter()
        .filter(|process| process.id != own)
        .filter_map(|process| program_of(process.id))
        .any(|program| {
            let program = program.to_lowercase();
            folders.iter().any(|folder| program.starts_with(folder))
        })
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn runs_from(_roots: &[PathBuf]) -> bool {
    false
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    const WINE: &str =
        "7f0000000000-7f0000001000 r--p 00000000 08:02 4242 /usr/lib/wine/x86_64-unix/ntdll.so\n";

    fn roots() -> Vec<PathBuf> {
        vec![PathBuf::from("/games/RJ000001 サンプル")]
    }

    #[test]
    fn a_wine_program_counts_by_a_file_it_maps_or_its_folder_in_the_game() {
        let mapped = format!(
            "{WINE}00400000-00401000 r--p 00000000 08:02 77 /games/RJ000001 サンプル/Game/Main.exe\n"
        );
        assert!(wine_program_in(mapped.as_bytes(), None, &roots()));

        let in_folder = Path::new("/games/RJ000001 サンプル/Game");
        assert!(wine_program_in(WINE.as_bytes(), Some(in_folder), &roots()));
    }

    #[test]
    fn wines_helpers_and_other_programs_do_not_count() {
        let helper = Path::new("/home/player/.wine/drive_c/windows/system32");
        assert!(!wine_program_in(WINE.as_bytes(), Some(helper), &roots()));

        let elsewhere = format!(
            "{WINE}00400000-00401000 r--p 00000000 08:02 77 /games/RJ000001 サンプル 2/Main.exe\n"
        );
        assert!(!wine_program_in(elsewhere.as_bytes(), None, &roots()));

        let native =
            "00400000-00401000 r--p 00000000 08:02 77 /games/RJ000001 サンプル/Game/readme.txt\n";
        let in_folder = Path::new("/games/RJ000001 サンプル");
        assert!(!wine_program_in(
            native.as_bytes(),
            Some(in_folder),
            &roots()
        ));

        let lookalike =
            "7f0000000000-7f0000001000 r--p 00000000 08:02 4242 /opt/x86_64-unix/ntdll.so.bak\n";
        assert!(!wine_program_in(
            lookalike.as_bytes(),
            Some(in_folder),
            &roots()
        ));
    }

    #[test]
    fn a_deleted_file_still_names_its_folder() {
        let mapped = format!(
            "{WINE}00400000-00401000 r--p 00000000 08:02 77 /games/RJ000001 サンプル/Main.exe (deleted)\n"
        );
        assert_eq!(
            mapped_files(mapped.as_bytes()).last(),
            Some(&PathBuf::from("/games/RJ000001 サンプル/Main.exe"))
        );
        assert!(wine_program_in(mapped.as_bytes(), None, &roots()));
    }
}
