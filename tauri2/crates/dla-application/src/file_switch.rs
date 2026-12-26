//! Files put into a game by rename and taken out again exactly: what a fix
//! (ADR 0094) and an add-on (ADR 0120) share. The new files wait in a folder
//! aside beside the game, the originals are kept there, and every state in
//! between can be told from what is where.

use std::collections::{BTreeSet, HashSet};

use dla_domain::{
    fix::{
        AppliedFixFile, FileHash, FixFileChange, InstalledEntry, InstalledEntryKind, PlacedFile,
    },
    installation::{InstallationId, RelativePath},
};

/// A file that moves: in the game, from the installation's root, or kept in
/// the folder aside, `old/<slot>` for an original and `new/<slot>` for a new
/// file that is not in the game.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FixPlace {
    Game(RelativePath),
    Old(u32),
    New(u32),
}

/// The installation's folder and the folder aside of one operation on disk.
/// Every path is checked to stay inside its folder with no link on the way.
pub trait GameFileMoves: Send + Sync {
    /// Every file, folder and other entry under `root`, links not followed.
    fn installed(&self, root: &str) -> Result<Vec<InstalledEntry>, String>;

    /// The folder aside of the operation for the installation played from
    /// `root`, as a root its kept files can be read from.
    fn aside_root(&self, root: &str, operation_id: &str) -> Result<String, String>;

    /// The file at `place`, none when nothing is there. An error for a
    /// folder, a link or a file that cannot be read.
    fn hash(
        &self,
        root: &str,
        operation_id: &str,
        place: &FixPlace,
    ) -> Result<Option<FileHash>, String>;

    /// Moves a file by rename, never over anything.
    fn move_file(
        &self,
        root: &str,
        operation_id: &str,
        from: &FixPlace,
        to: &FixPlace,
    ) -> Result<(), String>;

    /// Makes a folder in the game where nothing is.
    fn make_folder(&self, root: &str, path: &RelativePath) -> Result<(), String>;

    /// Removes a folder of the game when it is empty. False when it holds
    /// anything or is not there.
    fn remove_empty_folder(&self, root: &str, path: &RelativePath) -> Result<bool, String>;

    /// Whether the folder aside is there with a marker naming this
    /// installation and operation.
    fn aside_present(
        &self,
        root: &str,
        installation_id: &InstallationId,
        operation_id: &str,
    ) -> Result<bool, String>;

    /// Deletes the folder aside and everything in it; nothing when it is
    /// not there.
    fn delete_aside(&self, root: &str, operation_id: &str) -> Result<(), String>;

    /// Moves the folder aside from beside `from_root` to beside `to_root`,
    /// by rename.
    fn carry_aside(&self, from_root: &str, to_root: &str, operation_id: &str)
    -> Result<(), String>;

    /// Deletes every folder aside beside the game folders `roots` whose
    /// marker names an operation not in `keep`, and every empty one. One
    /// with an unreadable marker and files in it is kept. How many it
    /// deleted.
    fn remove_orphan_asides(
        &self,
        roots: &[String],
        keep: &BTreeSet<String>,
    ) -> Result<u64, String>;
}

/// What taking files out met.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Undone {
    /// Originals put back over files that had changed since.
    pub set_back: u32,
    /// Added files that changed since, left in the game.
    pub left: u32,
}

/// One operation's moves in the game's folder.
pub(crate) struct FileSwitch<'a, Files: GameFileMoves + ?Sized> {
    pub files: &'a Files,
    pub root: &'a str,
    pub operation_id: &'a str,
}

impl<Files: GameFileMoves + ?Sized> FileSwitch<'_, Files> {
    fn hash(&self, place: &FixPlace) -> Result<Option<FileHash>, String> {
        self.files.hash(self.root, self.operation_id, place)
    }

    fn move_file(&self, from: &FixPlace, to: &FixPlace) -> Result<(), String> {
        self.files.move_file(self.root, self.operation_id, from, to)
    }

    /// The rows of the staged files, each with the hashes it is written and
    /// found with; the slot is its place in `staged`. Each file to replace
    /// must still be a file, and nothing may be where a file is added. The
    /// error says what changed.
    pub fn file_rows(
        &self,
        staged: &[PlacedFile],
        written: Vec<FileHash>,
    ) -> Result<Vec<AppliedFixFile>, String> {
        let mut rows = Vec::with_capacity(staged.len());
        for ((slot, file), written) in staged.iter().enumerate().zip(written) {
            let slot = slot as u32;
            let found = self
                .hash(&FixPlace::Game(file.to.clone()))
                .map_err(|error| format!("{}: {error}", file.to))?;
            let change = match (file.replaces, found) {
                (true, Some(original)) => FixFileChange::Replaced {
                    slot,
                    written,
                    original,
                },
                (false, None) => FixFileChange::Added { slot, written },
                (true, None) => return Err(format!("{} is gone", file.to)),
                (false, Some(_)) => return Err(format!("{} appeared", file.to)),
            };
            rows.push(AppliedFixFile {
                path: file.to.clone(),
                change,
            });
        }
        Ok(rows)
    }

    /// The rows of the folders to make, where nothing may be yet, and of the
    /// shared ones, each parent before its children.
    pub fn folder_rows(&self, folders: &NewFolders) -> Result<Vec<AppliedFixFile>, String> {
        for path in &folders.absent {
            let found = self
                .hash(&FixPlace::Game(path.clone()))
                .map_err(|error| format!("{path}: {error}"))?;
            if found.is_some() {
                return Err(format!("{path} appeared"));
            }
        }
        let mut rows = folders
            .absent
            .iter()
            .chain(&folders.shared)
            .map(|path| AppliedFixFile {
                path: path.clone(),
                change: FixFileChange::Folder,
            })
            .collect::<Vec<_>>();
        // They are removed in the reverse order: an inner one first.
        rows.sort_by(|one, other| one.path.as_str().cmp(other.path.as_str()));
        Ok(rows)
    }

    /// Moves every row's file in. `shared` folders are there already.
    pub fn switch_in(
        &self,
        rows: &[AppliedFixFile],
        shared: &[RelativePath],
    ) -> Result<(), String> {
        for row in rows {
            let game = FixPlace::Game(row.path.clone());
            match row.change {
                FixFileChange::Folder if shared.contains(&row.path) => {}
                FixFileChange::Folder => self.files.make_folder(self.root, &row.path)?,
                FixFileChange::Added { slot, .. } => {
                    self.move_file(&FixPlace::New(slot), &game)?;
                }
                FixFileChange::Replaced { slot, .. } => {
                    self.move_file(&game, &FixPlace::Old(slot))?;
                    self.move_file(&FixPlace::New(slot), &game)?;
                }
            }
        }
        Ok(())
    }

    /// Gives the game its own files again from any point of [`Self::switch_in`].
    pub fn roll_back(&self, rows: &[AppliedFixFile]) -> Result<(), String> {
        for row in rows.iter().rev() {
            let game = FixPlace::Game(row.path.clone());
            match &row.change {
                FixFileChange::Folder => {
                    self.files.remove_empty_folder(self.root, &row.path)?;
                }
                FixFileChange::Added { slot, written } => {
                    if self.hash(&game)?.as_ref() == Some(written) {
                        self.move_file(&game, &FixPlace::New(*slot))?;
                    }
                }
                FixFileChange::Replaced { slot, .. } => {
                    let old = FixPlace::Old(*slot);
                    if self.hash(&old)?.is_none() {
                        continue;
                    }
                    if self.hash(&game)?.is_some() {
                        self.move_file(&game, &FixPlace::New(*slot))?;
                    }
                    self.move_file(&old, &game)?;
                }
            }
        }
        Ok(())
    }

    /// Whether the folder aside is there and holds every original as it was.
    pub fn originals_kept(
        &self,
        installation_id: &InstallationId,
        rows: &[AppliedFixFile],
    ) -> bool {
        self.files
            .aside_present(self.root, installation_id, self.operation_id)
            .unwrap_or(false)
            && rows.iter().all(|row| match &row.change {
                FixFileChange::Replaced { slot, original, .. } => {
                    self.hash(&FixPlace::Old(*slot)).unwrap_or(None).as_ref() == Some(original)
                }
                FixFileChange::Folder | FixFileChange::Added { .. } => true,
            })
    }

    /// Takes the files out and puts the originals back, from any point it
    /// was cut short at.
    pub fn roll_forward(&self, rows: &[AppliedFixFile]) -> Result<Undone, String> {
        let mut undone = Undone::default();
        for row in rows.iter().rev() {
            let game = FixPlace::Game(row.path.clone());
            match &row.change {
                FixFileChange::Folder => {
                    self.files.remove_empty_folder(self.root, &row.path)?;
                }
                FixFileChange::Added { slot, written } => match self.hash(&game)? {
                    Some(found) if found == *written => {
                        self.move_file(&game, &FixPlace::New(*slot))?;
                    }
                    None => {}
                    // Not the launcher's any more: the player's, and kept.
                    Some(_) => undone.left += 1,
                },
                FixFileChange::Replaced { slot, written, .. } => {
                    let old = FixPlace::Old(*slot);
                    if self.hash(&old)?.is_none() {
                        continue;
                    }
                    if let Some(found) = self.hash(&game)? {
                        if found != *written {
                            undone.set_back += 1;
                        }
                        self.move_file(&game, &FixPlace::New(*slot))?;
                    }
                    self.move_file(&old, &game)?;
                }
            }
        }
        Ok(undone)
    }

    /// A folder aside left behind is deleted at the next start, from the
    /// parents of the Library's game folders.
    pub fn drop_aside(&self) {
        let _ = self.files.delete_aside(self.root, self.operation_id);
    }
}

/// The folders some files need: those the game lacks, and those that are
/// there only because the launcher made them for something else.
#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct NewFolders {
    pub absent: Vec<RelativePath>,
    pub shared: Vec<RelativePath>,
}

impl NewFolders {
    /// `made` are the folders the launcher made in this game: every change
    /// with files in one records it, so the last to go takes it along.
    pub fn of<'a>(
        paths: impl Iterator<Item = &'a RelativePath>,
        installed: &[InstalledEntry],
        made: &[RelativePath],
    ) -> Self {
        let existing = installed
            .iter()
            .filter(|entry| entry.kind == InstalledEntryKind::Folder)
            .map(|entry| entry.path.as_str())
            .collect::<HashSet<_>>();
        let mut seen = HashSet::new();
        let mut folders = Self::default();
        for path in paths {
            for (end, _) in path.as_str().match_indices('/') {
                let folder = &path.as_str()[..end];
                if !seen.insert(folder.to_owned()) {
                    continue;
                }
                let Ok(folder) = RelativePath::parse(folder) else {
                    continue;
                };
                if !existing.contains(folder.as_str()) {
                    folders.absent.push(folder);
                } else if made.contains(&folder) {
                    folders.shared.push(folder);
                }
            }
        }
        folders
    }
}
