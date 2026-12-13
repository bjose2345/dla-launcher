//! Applying a fix and undoing it, and finishing either after a crash
//! (ADR 0094). The intent is written before the first file moves, and every
//! later state can be told from what is where: a start-up rolls an apply
//! back and completes an undo.

use std::collections::HashSet;

use super::*;

/// What a start-up found cut short and finished.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FixRecovery {
    /// Applies rolled back: the games have their own files again.
    pub rolled_back: u32,
    /// Undos completed.
    pub completed: u32,
    /// Records that could not be finished, with why: Play stays refused and
    /// Undo, which tries again, is offered.
    pub unfinished: Vec<(InstallationId, String)>,
    /// Folders aside that no record names, deleted.
    pub orphan_asides: u64,
}

/// What an undo met.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Undone {
    /// Originals put back over files that had changed since the fix.
    pub set_back: u32,
    /// Files the fix added that changed since, left in the game.
    pub left: u32,
}

impl GameFixService {
    /// Applies the letter to the installation, after the same checks an
    /// offer passes, read afresh. A newer letter is checked in full before
    /// the letter applied now is undone. The game ends with all of the
    /// fix's files or none of them. The launcher's translation and cheats
    /// are taken out once the letter is downloaded, and put back after.
    pub fn apply(
        &self,
        installation_id: &InstallationId,
        letter: FixLetter,
        operation_id: &str,
        now: &str,
        stage: &dyn Fn(FixStage),
    ) -> FixEnd<()> {
        let mut taken = None;
        let result = self.apply_taken_out(
            installation_id,
            letter,
            operation_id,
            now,
            stage,
            &mut taken,
        );
        self.ended(installation_id, result, taken, now)
    }

    fn apply_taken_out(
        &self,
        installation_id: &InstallationId,
        letter: FixLetter,
        operation_id: &str,
        now: &str,
        stage: &dyn Fn(FixStage),
        taken: &mut Option<TakenOut>,
    ) -> Result<(), FixError> {
        let Some((prepared, Some(target))) = self.installed(installation_id)? else {
            return Err(FixError::NotOffered);
        };
        let before = match self.store.read_applied_fix(installation_id)? {
            None => None,
            Some(applied) if applied.state != AppliedFixState::Applied => {
                return Err(FixError::Unfinished("Undo finishes it".to_owned()));
            }
            Some(applied)
                if !applied.of_package(&prepared)
                    || applied.day != target.day
                    || applied.letter >= letter =>
            {
                return Err(FixError::NotOffered);
            }
            Some(applied) => Some(applied),
        };
        self.refuse_in_play(installation_id)?;
        stage(FixStage::Downloading);
        let downloaded = self.download(installation_id, &target, letter, before.as_ref())?;
        stage(FixStage::Checking);
        self.take_out(installation_id, now, taken)?;
        let placement = self.place_letter(
            installation_id,
            &target,
            letter,
            &downloaded.files,
            before.as_ref(),
        )?;
        let placement = match before {
            None => placement,
            Some(before) => {
                stage(FixStage::Undoing);
                self.undo_applied(installation_id, &target.root, before)?;
                stage(FixStage::Checking);
                self.place_letter(installation_id, &target, letter, &downloaded.files, None)?
            }
        };
        stage(FixStage::Applying);
        self.switch_in(
            installation_id,
            &target,
            letter,
            &downloaded.zip,
            &placement,
            operation_id,
            now,
        )
    }

    /// Takes the fix away and gives the game its originals back, even over
    /// files that changed since. An apply cut short is rolled back and an
    /// undo cut short is completed. The launcher's translation and cheats
    /// are taken out first and put back after.
    pub fn undo(
        &self,
        installation_id: &InstallationId,
        now: &str,
        stage: &dyn Fn(FixStage),
    ) -> FixEnd<Undone> {
        let mut taken = None;
        let result = self.undo_taken_out(installation_id, now, stage, &mut taken);
        self.ended(installation_id, result, taken, now)
    }

    fn undo_taken_out(
        &self,
        installation_id: &InstallationId,
        now: &str,
        stage: &dyn Fn(FixStage),
        taken: &mut Option<TakenOut>,
    ) -> Result<Undone, FixError> {
        let applied = self
            .store
            .read_applied_fix(installation_id)?
            .ok_or(FixError::NotApplied)?;
        let prepared = self
            .preparations
            .read_prepared_package(installation_id)?
            .ok_or_else(|| FixError::NotFound(installation_id.0.clone()))?;
        if applied.state == AppliedFixState::Applied && !applied.of_package(&prepared) {
            // Applied to the release an update replaced, whose folder keeps
            // the fixed files: the record and its originals go, no file of
            // the installation is touched.
            self.forget(installation_id, &prepared.destination_root, &applied)?;
            return Ok(Undone::default());
        }
        let root = prepared.destination_root;
        self.refuse_in_play(installation_id)?;
        self.take_out(installation_id, now, taken)?;
        match applied.state {
            AppliedFixState::Applying => {
                stage(FixStage::Undoing);
                self.finish_applying(installation_id, &root, &applied)?;
                Ok(Undone::default())
            }
            AppliedFixState::Undoing => {
                stage(FixStage::Undoing);
                self.finish_undoing(installation_id, &root, &applied)
            }
            AppliedFixState::Applied => {
                stage(FixStage::Checking);
                let undone = self.undo_applied(installation_id, &root, applied)?;
                Ok(undone)
            }
        }
    }

    /// After an update switched the installation to the new release's
    /// folder: the fix stays in the folder of the release before, with no
    /// way back, and its record and folder aside go. A fix cut short there
    /// is first finished as at start-up; one that cannot be is left as it
    /// is in that folder.
    pub fn replaced(
        &self,
        installation_id: &InstallationId,
        old_root: &str,
    ) -> Result<(), FixError> {
        let Some(applied) = self.store.read_applied_fix(installation_id)? else {
            return Ok(());
        };
        let finished = match applied.state {
            AppliedFixState::Applied => false,
            AppliedFixState::Applying => self
                .finish_applying(installation_id, old_root, &applied)
                .is_ok(),
            AppliedFixState::Undoing => self
                .finish_undoing(installation_id, old_root, &applied)
                .is_ok(),
        };
        if finished {
            return Ok(());
        }
        self.forget(installation_id, old_root, &applied)
    }

    /// Removes the record, then the folder aside beside `root`.
    fn forget(
        &self,
        installation_id: &InstallationId,
        root: &str,
        applied: &AppliedFix,
    ) -> Result<(), FixError> {
        self.store
            .remove_applied_fix(installation_id, &applied.operation_id)?;
        self.drop_aside(root, &applied.operation_id);
        Ok(())
    }

    /// Finishes every apply and undo a crash cut short, then deletes the
    /// folders aside no record names, beside the Library's game folders.
    /// Runs at start-up, before anything can be started.
    pub fn recover(&self) -> Result<FixRecovery, FixError> {
        let mut recovery = FixRecovery::default();
        for fix in self.store.list_applied_fixes()? {
            let id = &fix.installation_id;
            let finished = match fix.state {
                AppliedFixState::Applied => continue,
                AppliedFixState::Applying => self
                    .root(id)
                    .and_then(|root| self.finish_applying(id, &root, &fix))
                    .map(|()| &mut recovery.rolled_back),
                AppliedFixState::Undoing => self
                    .root(id)
                    .and_then(|root| self.finish_undoing(id, &root, &fix))
                    .map(|_| &mut recovery.completed),
            };
            match finished {
                Ok(count) => *count += 1,
                Err(error) => recovery.unfinished.push((id.clone(), error.to_string())),
            }
        }
        let keep = self
            .store
            .list_applied_fixes()?
            .into_iter()
            .map(|fix| fix.operation_id)
            .collect::<BTreeSet<_>>();
        let ids = self
            .installations
            .list()?
            .into_iter()
            .map(|installation| installation.id)
            .collect::<Vec<_>>();
        let roots = self
            .preparations
            .read_prepared_packages(&ids)?
            .into_iter()
            .map(|prepared| prepared.destination_root)
            .collect::<Vec<_>>();
        recovery.orphan_asides = self
            .files
            .remove_orphan_asides(&roots, &keep)
            .map_err(FixError::Switch)?;
        Ok(recovery)
    }

    #[allow(clippy::too_many_arguments)]
    fn switch_in(
        &self,
        installation_id: &InstallationId,
        target: &Target,
        letter: FixLetter,
        zip: &[u8],
        placement: &FixPlacement,
        operation_id: &str,
        now: &str,
    ) -> Result<(), FixError> {
        let root = target.root.as_str();
        let installed = self.files.installed(root).map_err(FixError::Folder)?;
        let written =
            match self
                .files
                .stage(root, installation_id, operation_id, zip, &placement.files)
            {
                Ok(written) if written.len() == placement.files.len() => written,
                Ok(_) => {
                    self.drop_aside(root, operation_id);
                    return Err(FixError::Switch("not every file was unpacked".to_owned()));
                }
                Err(error) => {
                    self.drop_aside(root, operation_id);
                    return Err(FixError::Switch(error));
                }
            };
        let files = match self.file_rows(root, operation_id, placement, &installed, written) {
            Ok(files) => files,
            Err(error) => {
                self.drop_aside(root, operation_id);
                return Err(error);
            }
        };
        let fix = AppliedFix {
            installation_id: installation_id.clone(),
            operation_id: operation_id.to_owned(),
            work: target.work.clone(),
            day: target.day.clone(),
            letter,
            zip_sha256: hex::encode(Sha256::digest(zip)),
            base: placement.base.clone(),
            state: AppliedFixState::Applying,
            started_at: now.to_owned(),
            applied_at: None,
            package_prepared_at: Some(target.prepared_at.clone()),
            files,
        };
        if let Err(error) = self.store.begin_applied_fix(&fix) {
            self.drop_aside(root, operation_id);
            return Err(error);
        }
        // A start records itself before it reads the fix again, and this
        // reads the starts after writing the intent: one of the two sees the
        // other.
        match self.store.installation_in_play(installation_id) {
            Ok(false) => {}
            Ok(true) => return Err(self.abandon(&fix, root, FixError::InUse)),
            Err(error) => return Err(self.abandon(&fix, root, error)),
        }
        for file in &fix.files {
            if let Err(error) = self.switch_file(root, operation_id, file) {
                return Err(self.roll_back_after(&fix, root, FixError::Switch(error)));
            }
        }
        // A fix that brings its own program is a later act than the start the
        // player chose before it, so Play goes to the fix's program.
        let written = fix
            .files
            .iter()
            .filter_map(|file| match &file.change {
                FixFileChange::Added { written, .. } | FixFileChange::Replaced { written, .. } => {
                    Some((file.path.clone(), written.sha256.clone()))
                }
                FixFileChange::Folder => None,
            })
            .collect::<Vec<_>>();
        let brings_program = crate::start_program::fix_program(&written).is_some();
        if let Err(error) =
            self.store
                .record_fix_applied(installation_id, operation_id, now, brings_program)
        {
            return Err(self.roll_back_after(&fix, root, error));
        }
        Ok(())
    }

    /// The record's files: the folders to make first, parents before their
    /// children, then every file with the hashes it is written and found
    /// with. Each file to replace must still be a file, and nothing may be
    /// where a file or folder is added.
    fn file_rows(
        &self,
        root: &str,
        operation_id: &str,
        placement: &FixPlacement,
        installed: &[InstalledEntry],
        written: Vec<FileHash>,
    ) -> Result<Vec<AppliedFixFile>, FixError> {
        let found = |path: &RelativePath| {
            self.files
                .hash(root, operation_id, &FixPlace::Game(path.clone()))
                .map_err(|error| FixError::Changed(format!("{path}: {error}")))
        };
        let mut rows = Vec::new();
        for path in new_folders(placement, installed) {
            if found(&path)?.is_some() {
                return Err(FixError::Changed(format!("{path} appeared")));
            }
            rows.push(AppliedFixFile {
                path,
                change: FixFileChange::Folder,
            });
        }
        for ((slot, file), written) in placement.files.iter().enumerate().zip(written) {
            let slot = slot as u32;
            let change = match (file.replaces, found(&file.to)?) {
                (true, Some(original)) => FixFileChange::Replaced {
                    slot,
                    written,
                    original,
                },
                (false, None) => FixFileChange::Added { slot, written },
                (true, None) => return Err(FixError::Changed(format!("{} is gone", file.to))),
                (false, Some(_)) => {
                    return Err(FixError::Changed(format!("{} appeared", file.to)));
                }
            };
            rows.push(AppliedFixFile {
                path: file.to.clone(),
                change,
            });
        }
        Ok(rows)
    }

    fn switch_file(
        &self,
        root: &str,
        operation_id: &str,
        file: &AppliedFixFile,
    ) -> Result<(), String> {
        let game = FixPlace::Game(file.path.clone());
        match file.change {
            FixFileChange::Folder => self.files.make_folder(root, &file.path),
            FixFileChange::Added { slot, .. } => {
                self.files
                    .move_file(root, operation_id, &FixPlace::New(slot), &game)
            }
            FixFileChange::Replaced { slot, .. } => {
                self.files
                    .move_file(root, operation_id, &game, &FixPlace::Old(slot))?;
                self.files
                    .move_file(root, operation_id, &FixPlace::New(slot), &game)
            }
        }
    }

    /// Drops an intent whose files never moved.
    fn abandon(&self, fix: &AppliedFix, root: &str, error: FixError) -> FixError {
        match self
            .store
            .remove_applied_fix(&fix.installation_id, &fix.operation_id)
        {
            Ok(()) => {
                self.drop_aside(root, &fix.operation_id);
                error
            }
            Err(removal) => FixError::Unfinished(format!("{error}; {removal}")),
        }
    }

    fn roll_back_after(&self, fix: &AppliedFix, root: &str, error: FixError) -> FixError {
        match self.finish_applying(&fix.installation_id, root, fix) {
            Ok(()) => error,
            Err(rollback) => FixError::Unfinished(format!("{error}; {rollback}")),
        }
    }

    /// Rolls an apply back from what is where, the record and the folder
    /// aside last.
    fn finish_applying(
        &self,
        installation_id: &InstallationId,
        root: &str,
        fix: &AppliedFix,
    ) -> Result<(), FixError> {
        self.roll_back(root, fix).map_err(FixError::Unfinished)?;
        self.store
            .remove_applied_fix(installation_id, &fix.operation_id)
            .map_err(|error| FixError::Unfinished(error.to_string()))?;
        self.drop_aside(root, &fix.operation_id);
        Ok(())
    }

    fn roll_back(&self, root: &str, fix: &AppliedFix) -> Result<(), String> {
        let operation_id = fix.operation_id.as_str();
        for file in fix.files.iter().rev() {
            let game = FixPlace::Game(file.path.clone());
            match &file.change {
                FixFileChange::Folder => {
                    self.files.remove_empty_folder(root, &file.path)?;
                }
                FixFileChange::Added { slot, written } => {
                    if self.files.hash(root, operation_id, &game)?.as_ref() == Some(written) {
                        self.files
                            .move_file(root, operation_id, &game, &FixPlace::New(*slot))?;
                    }
                }
                FixFileChange::Replaced { slot, .. } => {
                    let old = FixPlace::Old(*slot);
                    if self.files.hash(root, operation_id, &old)?.is_none() {
                        continue;
                    }
                    if self.files.hash(root, operation_id, &game)?.is_some() {
                        self.files
                            .move_file(root, operation_id, &game, &FixPlace::New(*slot))?;
                    }
                    self.files.move_file(root, operation_id, &old, &game)?;
                }
            }
        }
        Ok(())
    }

    /// Undoes an applied fix once every original it keeps is checked.
    fn undo_applied(
        &self,
        installation_id: &InstallationId,
        root: &str,
        applied: AppliedFix,
    ) -> Result<Undone, FixError> {
        let operation_id = applied.operation_id.clone();
        let operation_id = operation_id.as_str();
        if !self
            .files
            .aside_present(root, installation_id, operation_id)
            .unwrap_or(false)
        {
            return Err(FixError::OriginalsMissing);
        }
        for file in &applied.files {
            if let FixFileChange::Replaced { slot, original, .. } = &file.change {
                let kept = self
                    .files
                    .hash(root, operation_id, &FixPlace::Old(*slot))
                    .unwrap_or(None);
                if kept.as_ref() != Some(original) {
                    return Err(FixError::OriginalsMissing);
                }
            }
        }
        self.store.set_applied_fix_state(
            installation_id,
            operation_id,
            AppliedFixState::Undoing,
            None,
        )?;
        let undoing = AppliedFix {
            state: AppliedFixState::Undoing,
            ..applied
        };
        match self.store.installation_in_play(installation_id) {
            Ok(false) => self.finish_undoing(installation_id, root, &undoing),
            in_play => {
                let error = in_play.err().unwrap_or(FixError::InUse);
                self.store.set_applied_fix_state(
                    installation_id,
                    operation_id,
                    AppliedFixState::Applied,
                    undoing.applied_at.as_deref(),
                )?;
                Err(error)
            }
        }
    }

    /// Completes an undo from what is where, the record and the folder
    /// aside last.
    fn finish_undoing(
        &self,
        installation_id: &InstallationId,
        root: &str,
        fix: &AppliedFix,
    ) -> Result<Undone, FixError> {
        let undone = self.roll_forward(root, fix).map_err(FixError::Unfinished)?;
        self.store
            .remove_applied_fix(installation_id, &fix.operation_id)
            .map_err(|error| FixError::Unfinished(error.to_string()))?;
        self.drop_aside(root, &fix.operation_id);
        Ok(undone)
    }

    fn roll_forward(&self, root: &str, fix: &AppliedFix) -> Result<Undone, String> {
        let operation_id = fix.operation_id.as_str();
        let mut undone = Undone::default();
        for file in fix.files.iter().rev() {
            let game = FixPlace::Game(file.path.clone());
            match &file.change {
                FixFileChange::Folder => {
                    self.files.remove_empty_folder(root, &file.path)?;
                }
                FixFileChange::Added { slot, written } => {
                    match self.files.hash(root, operation_id, &game)? {
                        Some(found) if found == *written => self.files.move_file(
                            root,
                            operation_id,
                            &game,
                            &FixPlace::New(*slot),
                        )?,
                        None => {}
                        // Not the fix's any more: the player's, and kept.
                        Some(_) => undone.left += 1,
                    }
                }
                FixFileChange::Replaced { slot, written, .. } => {
                    let old = FixPlace::Old(*slot);
                    if self.files.hash(root, operation_id, &old)?.is_none() {
                        continue;
                    }
                    if let Some(found) = self.files.hash(root, operation_id, &game)? {
                        if found != *written {
                            undone.set_back += 1;
                        }
                        self.files
                            .move_file(root, operation_id, &game, &FixPlace::New(*slot))?;
                    }
                    self.files.move_file(root, operation_id, &old, &game)?;
                }
            }
        }
        Ok(undone)
    }

    /// A folder aside left behind is deleted at the next start, from the
    /// parents of the Library's game folders.
    fn drop_aside(&self, root: &str, operation_id: &str) {
        let _ = self.files.delete_aside(root, operation_id);
    }
}

/// The folders the fix's added files need that the game lacks, each parent
/// before its children.
fn new_folders(placement: &FixPlacement, installed: &[InstalledEntry]) -> Vec<RelativePath> {
    let existing = installed
        .iter()
        .filter(|entry| entry.kind == InstalledEntryKind::Folder)
        .map(|entry| entry.path.as_str())
        .collect::<HashSet<_>>();
    let mut folders = Vec::<RelativePath>::new();
    for file in placement.files.iter().filter(|file| !file.replaces) {
        let parts = file.to.as_str().split('/').collect::<Vec<_>>();
        for end in 1..parts.len() {
            let folder = parts[..end].join("/");
            if existing.contains(folder.as_str())
                || folders.iter().any(|known| known.as_str() == folder)
            {
                continue;
            }
            if let Ok(folder) = RelativePath::parse(folder) {
                folders.push(folder);
            }
        }
    }
    folders
}
