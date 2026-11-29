//! Where a game keeps its saves, for the engines that keep them in the
//! game's own folder, and the launcher's folder of backups of them.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use dla_application::{
    game_translation::GameFolder,
    save_backups::{SaveBackupError, SaveFiles},
};
use dla_domain::{game_engine::GameEngine, installation::InstallationId, save_backup::SavesState};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::{DesktopGameFolder, GameFiles, delete, portable, sha256};

/// Where an engine's games write their saves, inside the game's folder.
enum Place {
    /// Every file of this folder; its name in any letter case.
    Folder(&'static str),
    /// The files named `Save…` with this ending beside the game's program,
    /// and the files with this ending in a folder beside it whose name
    /// starts with `save`: many games' scripts move their saves into one.
    Files(&'static str),
}

fn place(engine: GameEngine) -> Option<Place> {
    match engine {
        GameEngine::RpgMakerMz | GameEngine::RpgMakerMv => Some(Place::Folder("save")),
        GameEngine::RpgMakerVxAce => Some(Place::Files(".rvdata2")),
        GameEngine::RpgMakerVx => Some(Place::Files(".rvdata")),
        GameEngine::RpgMakerXp => Some(Place::Files(".rxdata")),
        GameEngine::WolfRpg => Some(Place::Folder("save")),
        _ => None,
    }
}

pub struct DesktopSaveFiles {
    backups: PathBuf,
}

impl DesktopSaveFiles {
    /// `backups` is the launcher's own folder for the backups of every game.
    pub fn new(backups: PathBuf) -> Self {
        Self { backups }
    }

    fn backup(
        &self,
        installation_id: &InstallationId,
        backup_id: &str,
    ) -> Result<PathBuf, SaveBackupError> {
        // The id names a folder: nothing in it may lead elsewhere.
        if backup_id.is_empty() || !backup_id.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return Err(SaveBackupError::files(format!(
                "{backup_id:?} does not name a backup"
            )));
        }
        Ok(self
            .backups
            .join(&sha256(installation_id.0.as_bytes())[..32])
            .join(backup_id))
    }
}

/// The game's folder and its save files, as paths inside that folder with
/// `/` between their parts, in the order of their names.
fn saves(root: &str) -> Result<Option<(PathBuf, Vec<String>)>, SaveBackupError> {
    let Some(detection) = DesktopGameFolder::new()
        .detect_engine(root)
        .map_err(SaveBackupError::files)?
    else {
        return Ok(None);
    };
    let Some(place) = place(detection.engine) else {
        return Ok(None);
    };
    let game = GameFiles::new(root, detection.root.as_ref()).absolute("");
    let mut files = Vec::new();
    let entries = match fs::read_dir(&game) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Some((game, files))),
        Err(error) => return Err(SaveBackupError::files(error)),
    };
    for entry in entries {
        let entry = entry.map_err(SaveBackupError::files)?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let lower = name.to_lowercase();
        let kind = entry.file_type().map_err(SaveBackupError::files)?;
        match place {
            Place::Folder(folder) if kind.is_dir() && lower == folder => {
                for file in WalkDir::new(entry.path()).follow_links(false) {
                    let file = file.map_err(SaveBackupError::files)?;
                    if file.file_type().is_file() {
                        files.push(portable(&game, file.path()).ok_or_else(|| {
                            SaveBackupError::files("a save's name is not readable")
                        })?);
                    }
                }
            }
            Place::Files(ending)
                if kind.is_file() && lower.starts_with("save") && lower.ends_with(ending) =>
            {
                files.push(name);
            }
            Place::Files(ending) if kind.is_dir() && lower.starts_with("save") => {
                for file in WalkDir::new(entry.path()).follow_links(false) {
                    let file = file.map_err(SaveBackupError::files)?;
                    let saved = file
                        .file_name()
                        .to_str()
                        .is_some_and(|name| name.to_lowercase().ends_with(ending));
                    if file.file_type().is_file() && saved {
                        files.push(portable(&game, file.path()).ok_or_else(|| {
                            SaveBackupError::files("a save's name is not readable")
                        })?);
                    }
                }
            }
            _ => {}
        }
    }
    files.sort();
    Ok(Some((game, files)))
}

/// Counts and fingerprints `files` of `folder`, handing each one's content
/// to `each`.
fn read(
    folder: &Path,
    files: &[String],
    mut each: impl FnMut(&str, &[u8]) -> Result<(), SaveBackupError>,
) -> Result<SavesState, SaveBackupError> {
    let mut fingerprint = Sha256::new();
    let mut bytes = 0;
    for file in files {
        let content = fs::read(folder.join(file))
            .map_err(|error| SaveBackupError::files(format!("{file}: {error}")))?;
        fingerprint.update(file.as_bytes());
        fingerprint.update([0]);
        fingerprint.update((content.len() as u64).to_le_bytes());
        fingerprint.update(&content);
        bytes += content.len() as u64;
        each(file, &content)?;
    }
    Ok(SavesState {
        files: files.len() as u64,
        bytes,
        fingerprint: hex::encode(fingerprint.finalize()),
    })
}

fn write(folder: &Path, file: &str, content: &[u8]) -> Result<(), SaveBackupError> {
    let target = folder.join(file);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(SaveBackupError::files)?;
    }
    fs::write(&target, content).map_err(|error| SaveBackupError::files(format!("{file}: {error}")))
}

impl SaveFiles for DesktopSaveFiles {
    fn state(&self, root: &str) -> Result<Option<SavesState>, SaveBackupError> {
        saves(root)?
            .map(|(game, files)| read(&game, &files, |_, _| Ok(())))
            .transpose()
    }

    fn copy(
        &self,
        root: &str,
        installation_id: &InstallationId,
        backup_id: &str,
    ) -> Result<SavesState, SaveBackupError> {
        let (game, files) = saves(root)?.ok_or(SaveBackupError::Unknown)?;
        let backup = self.backup(installation_id, backup_id)?;
        // Whole or not there: the folder takes its name once every file
        // is in it.
        let fresh = backup.with_extension("new");
        delete(&fresh).map_err(SaveBackupError::files)?;
        let state = read(&game, &files, |file, content| write(&fresh, file, content))?;
        delete(&backup).map_err(SaveBackupError::files)?;
        fs::rename(&fresh, &backup).map_err(SaveBackupError::files)?;
        Ok(state)
    }

    fn restore(
        &self,
        root: &str,
        installation_id: &InstallationId,
        backup_id: &str,
    ) -> Result<(), SaveBackupError> {
        let (game, files) = saves(root)?.ok_or(SaveBackupError::Unknown)?;
        let backup = self.backup(installation_id, backup_id)?;
        if !backup.is_dir() {
            return Err(SaveBackupError::files(
                "the backup's files are not in the launcher's folder any more",
            ));
        }
        let mut kept = Vec::new();
        for file in WalkDir::new(&backup).follow_links(false) {
            let file = file.map_err(SaveBackupError::files)?;
            if file.file_type().is_file() {
                kept.push(
                    portable(&backup, file.path())
                        .ok_or_else(|| SaveBackupError::files("a save's name is not readable"))?,
                );
            }
        }
        for file in &files {
            fs::remove_file(game.join(file)).map_err(SaveBackupError::files)?;
        }
        read(&backup, &kept, |file, content| write(&game, file, content))?;
        Ok(())
    }

    fn remove(
        &self,
        installation_id: &InstallationId,
        backup_id: &str,
    ) -> Result<(), SaveBackupError> {
        delete(&self.backup(installation_id, backup_id)?).map_err(SaveBackupError::files)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use tempfile::{TempDir, tempdir};

    use super::*;

    fn mz_game() -> TempDir {
        let directory = tempdir().unwrap();
        let game = directory.path().join("Game");
        fs::create_dir_all(game.join("js/plugins")).unwrap();
        fs::create_dir_all(game.join("save")).unwrap();
        fs::write(game.join("js/rmmz_core.js"), "core").unwrap();
        fs::write(game.join("js/plugins.js"), "var $plugins =\n[\n];\n").unwrap();
        fs::write(game.join("save/file1.rmmzsave"), "one").unwrap();
        fs::write(game.join("save/global.rmmzsave"), "global").unwrap();
        directory
    }

    fn vx_ace_game() -> TempDir {
        let directory = tempdir().unwrap();
        fs::write(directory.path().join("Game.rgss3a"), "archive").unwrap();
        fs::write(directory.path().join("Game.exe"), "exe").unwrap();
        fs::write(directory.path().join("Game.ini"), "[Game]").unwrap();
        fs::write(directory.path().join("Save01.rvdata2"), "first").unwrap();
        fs::write(directory.path().join("save02.rvdata2"), "second").unwrap();
        fs::write(directory.path().join("Saves.txt"), "notes").unwrap();
        directory
    }

    #[test]
    fn finds_the_saves_a_games_scripts_moved_into_a_folder() {
        let directory = vx_ace_game();
        fs::remove_file(directory.path().join("Save01.rvdata2")).unwrap();
        fs::remove_file(directory.path().join("save02.rvdata2")).unwrap();
        fs::create_dir_all(directory.path().join("Save")).unwrap();
        fs::write(directory.path().join("Save/Save001.rvdata2"), "first").unwrap();
        fs::write(directory.path().join("Save/notes.txt"), "not a save").unwrap();
        let launcher = tempdir().unwrap();
        let files = DesktopSaveFiles::new(launcher.path().to_owned());

        let state = files.copy(root(&directory), &id(), "D4").unwrap();
        assert_eq!((state.files, state.bytes), (1, 5));

        fs::write(directory.path().join("Save/Save001.rvdata2"), "played on").unwrap();
        fs::write(directory.path().join("Save/Save002.rvdata2"), "second").unwrap();
        files.restore(root(&directory), &id(), "D4").unwrap();

        assert_eq!(
            fs::read(directory.path().join("Save/Save001.rvdata2")).unwrap(),
            b"first"
        );
        assert!(!directory.path().join("Save/Save002.rvdata2").exists());
        assert!(directory.path().join("Save/notes.txt").exists());
    }

    fn root(directory: &TempDir) -> &str {
        directory.path().to_str().unwrap()
    }

    fn snapshot(directory: &Path) -> BTreeMap<String, Vec<u8>> {
        WalkDir::new(directory)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
            .map(|entry| {
                (
                    portable(directory, entry.path()).unwrap(),
                    fs::read(entry.path()).unwrap(),
                )
            })
            .collect()
    }

    fn id() -> InstallationId {
        InstallationId("installation-1".to_owned())
    }

    #[test]
    fn copies_a_save_folder_and_puts_it_back_as_it_was() {
        let directory = mz_game();
        let launcher = tempdir().unwrap();
        let files = DesktopSaveFiles::new(launcher.path().join("save-backups"));
        let saves = directory.path().join("Game/save");
        let before = snapshot(&saves);
        let state = files.state(root(&directory)).unwrap().unwrap();
        assert_eq!((state.files, state.bytes), (2, 9));

        let copied = files.copy(root(&directory), &id(), "A1").unwrap();

        assert_eq!(copied, state);
        let folders = snapshot(launcher.path());
        assert_eq!(folders.len(), 2);
        assert!(folders.keys().all(|path| path.ends_with(".rmmzsave")
            && path.contains("/A1/save/")
            && !path.contains("installation-1")));

        fs::write(saves.join("file1.rmmzsave"), "played on").unwrap();
        fs::write(saves.join("file2.rmmzsave"), "later").unwrap();
        let later = files.state(root(&directory)).unwrap().unwrap();
        assert_eq!(later.files, 3);
        assert_ne!(later.fingerprint, state.fingerprint);

        files.restore(root(&directory), &id(), "A1").unwrap();

        assert_eq!(snapshot(&saves), before);
        assert_eq!(files.state(root(&directory)).unwrap().unwrap(), state);
        assert_eq!(snapshot(&directory.path().join("Game/js")).len(), 2);

        files.remove(&id(), "A1").unwrap();
        assert!(snapshot(launcher.path()).is_empty());
        assert!(files.restore(root(&directory), &id(), "A1").is_err());
        assert_eq!(snapshot(&saves), before);
    }

    #[test]
    fn takes_only_the_save_files_of_a_game_that_keeps_them_beside_its_program() {
        let directory = vx_ace_game();
        let launcher = tempdir().unwrap();
        let files = DesktopSaveFiles::new(launcher.path().to_owned());

        let state = files.copy(root(&directory), &id(), "B2").unwrap();
        assert_eq!((state.files, state.bytes), (2, 11));

        fs::remove_file(directory.path().join("Save01.rvdata2")).unwrap();
        fs::write(directory.path().join("Save03.rvdata2"), "third").unwrap();
        files.restore(root(&directory), &id(), "B2").unwrap();

        let game = snapshot(directory.path());
        assert_eq!(
            game.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "Game.exe",
                "Game.ini",
                "Game.rgss3a",
                "Save01.rvdata2",
                "Saves.txt",
                "save02.rvdata2"
            ]
        );
        assert_eq!(game["Save01.rvdata2"], b"first");
    }

    #[test]
    fn knows_a_game_without_saves_from_one_whose_saves_it_cannot_find() {
        let unplayed = mz_game();
        fs::remove_dir_all(unplayed.path().join("Game/save")).unwrap();
        let launcher = tempdir().unwrap();
        let files = DesktopSaveFiles::new(launcher.path().to_owned());
        assert_eq!(
            files
                .state(root(&unplayed))
                .unwrap()
                .map(|state| state.files),
            Some(0)
        );

        let other = tempdir().unwrap();
        fs::write(other.path().join("notes.txt"), "not a game").unwrap();
        assert_eq!(files.state(root(&other)).unwrap(), None);
        assert!(matches!(
            files.copy(root(&other), &id(), "C3"),
            Err(SaveBackupError::Unknown)
        ));
    }

    #[test]
    fn a_backup_is_named_by_letters_and_digits_only() {
        let directory = mz_game();
        let launcher = tempdir().unwrap();
        let files = DesktopSaveFiles::new(launcher.path().join("save-backups"));

        for id_ in ["", "../outside", "a/b", "a.b"] {
            assert!(files.copy(root(&directory), &id(), id_).is_err());
            assert!(files.remove(&id(), id_).is_err());
        }
        assert!(snapshot(launcher.path()).is_empty());
    }
}
