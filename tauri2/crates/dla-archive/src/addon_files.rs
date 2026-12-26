//! The files of an add-on, copied beside its game to be renamed into it
//! (ADR 0120).

use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
};

use dla_application::{
    addon_layers::{AddonFiles, StageError},
    file_switch::FixPlace,
};
use dla_domain::{
    fix::{FileHash, PlacedFile},
    installation::{InstallationId, RelativePath},
};
use fs2::available_space;

use crate::{
    addon_folders::same_content,
    installer::rename_directory_noreplace,
    switch_files::{SwitchFiles, SwitchKind, copy_hashed, inside, place_path, take_permissions},
};

/// An add-on's files; its folder aside is `.dla-addon-<operation id>`.
pub struct Addon;

impl SwitchKind for Addon {
    const PREFIX: &'static str = ".dla-addon-";
}

pub type DesktopAddonFiles = SwitchFiles<Addon>;

impl AddonFiles for DesktopAddonFiles {
    fn free_space(&self, root: &str) -> Option<u64> {
        available_space(Path::new(root).parent()?).ok()
    }

    fn size(&self, root: &str, path: &RelativePath) -> Result<u64, String> {
        let file = inside(Path::new(root), path)?;
        match fs::symlink_metadata(&file) {
            Ok(metadata) if metadata.is_file() => Ok(metadata.len()),
            Ok(_) => Err(format!("{} is not a regular file", file.display())),
            Err(error) => Err(format!("{}: {error}", file.display())),
        }
    }

    fn same_content(
        &self,
        root: &str,
        path: &RelativePath,
        other_root: &str,
        other: &RelativePath,
    ) -> Result<bool, String> {
        if self.size(root, path)? != self.size(other_root, other)? {
            return Ok(false);
        }
        let one = inside(Path::new(root), path)?;
        same_content(&one, &inside(Path::new(other_root), other)?)
            .map_err(|error| format!("{}: {error}", one.display()))
    }

    fn machine_code(&self, root: &str, path: &RelativePath) -> Result<bool, String> {
        let file = inside(Path::new(root), path)?;
        machine_code(&file).map_err(|error| format!("{}: {error}", file.display()))
    }

    fn stage(
        &self,
        root: &str,
        installation_id: &InstallationId,
        operation_id: &str,
        addon_root: &str,
        files: &[PlacedFile],
        copied: &dyn Fn(u64),
    ) -> Result<Vec<FileHash>, StageError> {
        let aside = self
            .make_aside(root, installation_id, operation_id)
            .map_err(StageError::Failed)?;
        let mut total = 0;
        let mut written = Vec::with_capacity(files.len());
        for (slot, placed) in files.iter().enumerate() {
            let source = inside(Path::new(addon_root), &placed.from).map_err(StageError::Failed)?;
            let failed = |error: io::Error| match error.kind() {
                io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => StageError::NoSpace,
                _ => StageError::Failed(format!("{}: {error}", source.display())),
            };
            let size = self
                .size(addon_root, &placed.from)
                .map_err(StageError::Failed)?;
            let mut from = File::open(&source).map_err(failed)?;
            let target = aside.join("new").join(slot.to_string());
            let mut into = Counted {
                into: BufWriter::new(File::create_new(&target).map_err(failed)?),
                total: &mut total,
                copied,
            };
            let hash = copy_hashed(&mut from, &mut into).map_err(failed)?;
            let file = into
                .into
                .into_inner()
                .map_err(|error| failed(error.into_error()))?;
            if hash.bytes != size {
                return Err(StageError::Failed(format!(
                    "{} changed while it was copied",
                    source.display()
                )));
            }
            if placed.replaces {
                take_permissions(Path::new(root), &placed.to, &file).map_err(StageError::Failed)?;
            }
            // The intent is written next: its files must be on disk first.
            file.sync_all().map_err(failed)?;
            written.push(hash);
        }
        Ok(written)
    }

    fn pass_original(
        &self,
        root: &str,
        (from, from_slot): (&str, u32),
        (to, to_slot): (&str, u32),
    ) -> Result<(), String> {
        let from = place_path::<Addon>(root, from, &FixPlace::Old(from_slot))?;
        let to = place_path::<Addon>(root, to, &FixPlace::Old(to_slot))?;
        let there = |path: &Path| fs::symlink_metadata(path).is_ok_and(|found| found.is_file());
        if !there(&from) && there(&to) {
            return Ok(());
        }
        rename_directory_noreplace(&from, &to)
            .map_err(|error| format!("{} to {}: {error}", from.display(), to.display()))
    }
}

/// Counts what goes through it.
struct Counted<'a, W> {
    into: W,
    total: &'a mut u64,
    copied: &'a dyn Fn(u64),
}

impl<W: Write> Write for Counted<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.into.write(bytes)?;
        *self.total += written as u64;
        (self.copied)(*self.total);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.into.flush()
    }
}

/// Whether the file is a program or a library of Windows, Linux or macOS,
/// whatever its name says. Two letters alone mark no Windows program: data
/// can begin with them too.
fn machine_code(path: &Path) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut head = Vec::with_capacity(64);
    (&mut file).take(64).read_to_end(&mut head)?;
    const OTHERS: [[u8; 4]; 6] = [
        *b"\x7fELF",
        [0xfe, 0xed, 0xfa, 0xce],
        [0xfe, 0xed, 0xfa, 0xcf],
        [0xce, 0xfa, 0xed, 0xfe],
        [0xcf, 0xfa, 0xed, 0xfe],
        [0xca, 0xfe, 0xba, 0xbe],
    ];
    if OTHERS.iter().any(|mark| head.starts_with(mark)) {
        return Ok(true);
    }
    if head.len() < 64 || !head.starts_with(b"MZ") {
        return Ok(false);
    }
    let at = u32::from_le_bytes([head[60], head[61], head[62], head[63]]);
    file.seek(SeekFrom::Start(at.into()))?;
    let mut mark = Vec::with_capacity(4);
    file.take(4).read_to_end(&mut mark)?;
    Ok(mark.starts_with(b"PE\0\0"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_known_by_its_content() {
        let folder = tempfile::tempdir().unwrap();
        let code = |bytes: &[u8]| {
            let file = folder.path().join("file");
            fs::write(&file, bytes).unwrap();
            machine_code(&file).unwrap()
        };
        let mut windows = vec![0; 80];
        windows[..2].copy_from_slice(b"MZ");
        windows[60] = 72;
        assert!(!code(&windows));
        windows[72..76].copy_from_slice(b"PE\0\0");
        assert!(code(&windows));
        assert!(!code(&windows[..70]));
        assert!(code(b"\x7fELF\x02"));
        assert!(!code(b"MZ data that only begins like a program"));
        assert!(!code(b""));
    }
}
