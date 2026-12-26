//! Puts the CEF distribution beside the Chromium build's program (build.rs).
//!
//! The `cef` crate's build script copies it to the third folder above its
//! `OUT_DIR`, which is the program's folder only in Cargo's older layout. In
//! the layout of Cargo 1.100 that is `build/`, and a program that runs from
//! the target folder keeps the CEF an earlier build left beside it: once
//! Spotify's, which decodes no H.264 or AAC (ADR 0055).

use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// The folder under `cef_path` the `cef` crate builds against, or `None`
/// while it has not been downloaded.
pub fn distribution(cef_path: &Path, lock_file: &str, architecture: &str) -> Option<PathBuf> {
    let package = lock_file
        .split("[[package]]")
        .find(|package| package.lines().any(|line| line == "name = \"cef-dll-sys\""))?;
    let version = package
        .lines()
        .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))?;
    let (_, cef_version) = version.split_once('+')?;
    let folder = cef_path
        .join(cef_version)
        .join(format!("cef_linux_{architecture}"));
    folder.join("libcef.so").is_file().then_some(folder)
}

/// The folder the program is linked into, which holds Cargo's `build` folder
/// in both layouts.
pub fn program_folder(out_dir: &Path) -> Option<&Path> {
    out_dir
        .ancestors()
        .find(|folder| folder.file_name().is_some_and(|name| name == "build"))?
        .parent()
}

/// Copies the files that differ and returns how many did. A copy keeps its
/// source's time, by which the next build knows it.
pub fn place(distribution: &Path, program: &Path) -> io::Result<usize> {
    Ok(place_files(distribution, program)?
        + place_files(&distribution.join("locales"), &program.join("locales"))?)
}

fn place_files(from: &Path, to: &Path) -> io::Result<usize> {
    fs::create_dir_all(to)?;
    let mut copied = 0;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let source = entry.path();
        let wanted = fs::metadata(&source)?;
        if !wanted.is_file() {
            continue;
        }
        let target = to.join(entry.file_name());
        if let Ok(present) = fs::metadata(&target) {
            if present.len() == wanted.len() && present.modified()? == wanted.modified()? {
                continue;
            }
            // Removed first: a launcher that still runs keeps the file it opened.
            fs::remove_file(&target)?;
        }
        fs::copy(&source, &target)?;
        fs::File::options()
            .write(true)
            .open(&target)?
            .set_modified(wanted.modified()?)?;
        copied += 1;
    }
    Ok(copied)
}
