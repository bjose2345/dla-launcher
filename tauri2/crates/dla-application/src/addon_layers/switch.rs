//! Putting an add-on into its game and taking it out, and finishing either
//! after a crash (ADR 0120), by the moves a fix is made with (ADR 0094).

use super::*;
use crate::file_switch::{FileSwitch, FixPlace, NewFolders, Undone};

/// What a start-up found cut short and finished.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LayerRecovery {
    pub rolled_back: u32,
    pub completed: u32,
    /// Add-ons of a folder the game no longer is played from.
    pub dropped: u32,
    pub unfinished: Vec<(InstallationId, String)>,
    pub orphan_asides: u64,
}

/// The game as the add-on meets it: its package, the add-ons and the fix in
/// its folder.
pub(super) struct Met {
    pub prepared: PreparedPackageInstallation,
    pub layers: Vec<AddonLayer>,
    pub fix: Option<AppliedFix>,
}

/// The add-on's files, by whether the game has the same one already.
pub(super) struct Sorted {
    pub written: Vec<PlacedFile>,
    pub same: Vec<PlacedFile>,
    pub accepted: LayerFit,
}

/// What stands for the add-on being for the installed version.
#[derive(Clone, Copy)]
pub(super) enum Fits {
    /// Only the files, the catalog and a published place.
    Proven,
    /// The player, when those do not tell.
    OrAnyway,
    /// Told already.
    Known(LayerFit),
}

/// What is left of a layer whose files went out.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Leaves {
    Nothing,
    /// That the game had it, for its card to offer it again.
    Dropped,
}

pub(super) type Stage<'a> = &'a dyn Fn(AddonGameStage, u64, u64);

impl AddonLayerService {
    /// Puts the installed add-on into its game. When nothing tells that the
    /// add-on is for the installed version, nothing is changed unless
    /// `anyway`. The launcher's translation and cheats are taken out first
    /// and put back after.
    pub fn install(
        &self,
        installation_id: &InstallationId,
        anyway: bool,
        operation_id: &str,
        now: &str,
        stage: Stage<'_>,
    ) -> LayerEnd<()> {
        let mut taken = None;
        let result = self.install_taken_out(
            installation_id,
            anyway,
            operation_id,
            now,
            stage,
            &mut taken,
        );
        self.ended(result, taken, now)
    }

    fn install_taken_out(
        &self,
        installation_id: &InstallationId,
        anyway: bool,
        operation_id: &str,
        now: &str,
        stage: Stage<'_>,
        taken: &mut Option<(InstallationId, TakenOut)>,
    ) -> Result<(), AddonLayerError> {
        stage(AddonGameStage::Checking, 0, 0);
        let fits = if anyway { Fits::OrAnyway } else { Fits::Proven };
        let work = self
            .installations
            .read(installation_id)
            .map_err(AddonLayerError::failed)?
            .and_then(|addon| addon.effective_catalog_work_code().map(str::to_owned))
            .ok_or_else(|| AddonLayerError::NotFound(installation_id.0.clone()))?;
        let found = self.placed(installation_id)?;
        let game = found.game.clone();
        let met = self.met(&found)?;
        if met
            .layers
            .iter()
            .any(|layer| layer.addon_work.eq_ignore_ascii_case(&work))
        {
            return Err(AddonLayerError::AlreadyIn);
        }
        self.refuse_in_play(&game)?;
        if self.addons.already_in(&found)? && !self.launcher_wrote_one_of(&found)? {
            return Err(AddonLayerError::AlreadyIn);
        }
        self.refuse_without_space(&found)?;
        self.sorted(&found, &met, &work, fits)?;

        self.take_out(&game, now, taken)?;
        let found = self.placed(installation_id)?;
        if found.game != game || !found.changes.is_empty() {
            return Err(AddonLayerError::Failed(
                "the game has other changes of the launcher".to_owned(),
            ));
        }
        let met = self.met(&found)?;
        let sorted = self.sorted(&found, &met, &work, fits)?;
        self.back_up_saves(&game, now)?;
        self.switch_in(
            installation_id,
            work,
            &found,
            &met,
            sorted,
            operation_id,
            now,
            stage,
        )
    }

    pub(super) fn refuse_without_space(&self, found: &Found) -> Result<(), AddonLayerError> {
        let total = found
            .placement
            .files
            .iter()
            .map(|file| self.files.size(&found.addon_root, &file.from))
            .sum::<Result<u64, _>>()
            .map_err(AddonLayerError::Failed)?;
        match self.files.free_space(&found.game_root) {
            Some(free) if free < total => Err(AddonLayerError::NoSpace),
            _ => Ok(()),
        }
    }

    pub(super) fn placed(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Found, AddonLayerError> {
        self.addons.look_again(installation_id);
        let found = self
            .addons
            .found(installation_id, true)?
            .map_err(|reason| AddonLayerError::NoPlace(format!("{reason:?}")))?;
        match self.refusal(&found, true)? {
            Some(reason) => Err(AddonLayerError::NoPlace(reason)),
            None => Ok(found),
        }
    }

    /// What is in the game's folder already, none of it half done. Records
    /// of a folder the game is no longer played from are dropped first.
    pub(super) fn met(&self, found: &Found) -> Result<Met, AddonLayerError> {
        let prepared = found
            .game_package
            .clone()
            .ok_or_else(|| AddonLayerError::NotForThis("the game has no package".to_owned()))?;
        let mut layers = Vec::new();
        for layer in self
            .store
            .layers_in(&found.game)
            .map_err(AddonLayerError::failed)?
        {
            if layer.unfinished() {
                return Err(AddonLayerError::Unfinished(layer.addon_work));
            }
            if layer.of_package(&prepared) {
                layers.push(layer);
            } else if layer.state != AddonLayerState::Dropped {
                self.forget(&prepared.destination_root, &layer)?;
            }
        }
        let fix = self.fix_in(&prepared)?;
        if fix
            .as_ref()
            .is_some_and(|fix| fix.state != AppliedFixState::Applied)
        {
            return Err(AddonLayerError::Unfinished("a fix".to_owned()));
        }
        Ok(Met {
            prepared,
            layers,
            fix,
        })
    }

    /// Checks every file against what is in the game. One of the game's own
    /// may be replaced; a fix's never; another add-on's only stays when the
    /// two are the same.
    pub(super) fn sorted(
        &self,
        found: &Found,
        met: &Met,
        work: &str,
        fits: Fits,
    ) -> Result<Sorted, AddonLayerError> {
        let fixed = met
            .fix
            .as_ref()
            .map(|fix| written_paths(&fix.files))
            .unwrap_or_default();
        let mut written = Vec::new();
        let mut same = Vec::new();
        for file in &found.placement.files {
            if fixed.contains(&file.to.as_str().to_lowercase()) {
                return Err(AddonLayerError::FixFirst);
            }
            let equal = file.replaces && self.same(found, file)?;
            let other = met
                .layers
                .iter()
                .find(|layer| layer.wrote(&file.to).is_some() || layer.shares(&file.to));
            // Translated or cheated files are compared once that is out.
            let changed = found.changes.iter().any(|change| {
                change.path == file.to && !matches!(change.kind, GameFileChangeKind::Moved { .. })
            });
            if let Some(other) = other
                && !equal
                && !changed
            {
                return Err(AddonLayerError::Clash(other.addon_work.clone()));
            }
            if equal {
                same.push(file.clone());
            } else {
                if file.replaces && self.marked(&found.game_root, &found.now_at(&file.to)) {
                    return Err(AddonLayerError::NotForThis(format!(
                        "{} carries the seller's mark",
                        file.to
                    )));
                }
                written.push(file.clone());
            }
        }
        let own = written
            .iter()
            .filter(|file| {
                file.replaces
                    && !met
                        .layers
                        .iter()
                        .any(|layer| layer.wrote(&file.to).is_some())
            })
            .map(|file| &file.to)
            .collect::<Vec<_>>();
        let told = match fits {
            Fits::Known(fit) => Some(fit),
            Fits::Proven | Fits::OrAnyway => self.fit(found, work, &own)?,
        };
        let accepted = match told {
            Some(fit) => fit,
            None if matches!(fits, Fits::OrAnyway) => LayerFit::Player,
            // Its content of before shows once the translation is out.
            None if found
                .changes
                .iter()
                .any(|change| matches!(change.kind, GameFileChangeKind::Patched { .. })) =>
            {
                LayerFit::Player
            }
            None => return Err(AddonLayerError::OtherVersion),
        };
        Ok(Sorted {
            written,
            same,
            accepted,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn switch_in(
        &self,
        installation_id: &InstallationId,
        addon_work: String,
        found: &Found,
        met: &Met,
        sorted: Sorted,
        operation_id: &str,
        now: &str,
        stage: Stage<'_>,
    ) -> Result<(), AddonLayerError> {
        let root = found.game_root.as_str();
        let total = sorted
            .written
            .iter()
            .map(|file| self.files.size(&found.addon_root, &file.from))
            .sum::<Result<u64, _>>()
            .map_err(AddonLayerError::Failed)?;
        stage(AddonGameStage::Copying, 0, total);
        let switch = self.switch(root, operation_id);
        let staged = self.files.stage(
            root,
            &found.game,
            operation_id,
            &found.addon_root,
            &sorted.written,
            &|copied| stage(AddonGameStage::Copying, copied, total),
        );
        let made = staged
            .map_err(|error| match error {
                StageError::NoSpace => AddonLayerError::NoSpace,
                StageError::Failed(error) => AddonLayerError::Failed(error),
            })
            .and_then(|hashes| {
                if hashes.len() != sorted.written.len() {
                    return Err(AddonLayerError::Failed(
                        "not every file was copied".to_owned(),
                    ));
                }
                self.rows(&switch, met, &sorted, hashes)
            });
        let (files, shared) = match made {
            Ok(made) => made,
            Err(error) => {
                switch.drop_aside();
                return Err(error);
            }
        };
        let layer = AddonLayer {
            operation_id: operation_id.to_owned(),
            base_installation_id: found.game.clone(),
            addon_installation_id: Some(installation_id.clone()),
            addon_work,
            position: met
                .layers
                .iter()
                .map(|layer| layer.position + 1)
                .max()
                .unwrap_or(0),
            state: AddonLayerState::Applying,
            accepted: sorted.accepted,
            started_at: now.to_owned(),
            applied_at: None,
            package_prepared_at: met.prepared.prepared_at.clone(),
            files,
        };
        if let Err(error) = self.store.begin_layer(&layer) {
            switch.drop_aside();
            return Err(AddonLayerError::Failed(error));
        }
        // A start records itself before it reads the add-ons again, and this
        // reads the starts after writing the intent: one of the two sees the
        // other.
        let moved = self
            .refuse_in_play(&found.game)
            .and_then(|()| {
                switch
                    .switch_in(&layer.moved(), &shared)
                    .map_err(AddonLayerError::Failed)
            })
            .and_then(|()| {
                self.store
                    .record_layer_applied(operation_id, now)
                    .map_err(AddonLayerError::Failed)
            });
        moved.map_err(|error| match self.finish_applying(root, &layer) {
            Ok(()) => error,
            Err(rollback) => AddonLayerError::Unfinished(format!("{error}; {rollback}")),
        })
    }

    /// The record's files, and which of its folders are there already.
    fn rows(
        &self,
        switch: &FileSwitch<'_, dyn AddonFiles>,
        met: &Met,
        sorted: &Sorted,
        hashes: Vec<FileHash>,
    ) -> Result<(Vec<AddonLayerFile>, Vec<RelativePath>), AddonLayerError> {
        let mut made = met
            .layers
            .iter()
            .flat_map(AddonLayer::folders)
            .cloned()
            .collect::<Vec<_>>();
        made.extend(
            met.fix
                .iter()
                .flat_map(|fix| &fix.files)
                .filter(|file| matches!(file.change, FixFileChange::Folder))
                .map(|file| file.path.clone()),
        );
        let installed = self
            .files
            .installed(switch.root)
            .map_err(AddonLayerError::Failed)?;
        let folders = NewFolders::of(
            sorted
                .written
                .iter()
                .chain(&sorted.same)
                .map(|file| &file.to),
            &installed,
            &made,
        );
        let row = |from: Option<RelativePath>, moved: AppliedFixFile| AddonLayerFile {
            path: moved.path,
            from,
            change: LayerFileChange::Moved(moved.change),
        };
        let mut files = switch
            .folder_rows(&folders)
            .map_err(AddonLayerError::Failed)?
            .into_iter()
            .map(|moved| row(None, moved))
            .collect::<Vec<_>>();
        files.extend(
            switch
                .file_rows(&sorted.written, hashes)
                .map_err(AddonLayerError::Failed)?
                .into_iter()
                .zip(&sorted.written)
                .map(|(moved, file)| row(Some(file.from.clone()), moved)),
        );
        for (slot, file) in (sorted.written.len() as u32..).zip(&sorted.same) {
            let written = self
                .files
                .hash(
                    switch.root,
                    switch.operation_id,
                    &FixPlace::Game(file.to.clone()),
                )
                .map_err(AddonLayerError::Failed)?
                .ok_or_else(|| AddonLayerError::Failed(format!("{} is gone", file.to)))?;
            // The player changed the other add-on's file to this one's.
            if let Some(other) = met
                .layers
                .iter()
                .find(|layer| layer.wrote(&file.to).is_some_and(|hash| *hash != written))
            {
                return Err(AddonLayerError::Clash(other.addon_work.clone()));
            }
            files.push(AddonLayerFile {
                path: file.to.clone(),
                from: Some(file.from.clone()),
                change: LayerFileChange::Same { slot, written },
            });
        }
        Ok((files, folders.shared))
    }

    /// Takes the add-on out and gives the game its originals back. One cut
    /// short going in is rolled back, one cut short going out is completed.
    pub fn remove(&self, operation_id: &str, now: &str, stage: Stage<'_>) -> LayerEnd<Undone> {
        let mut taken = None;
        let result = self.remove_taken_out(operation_id, Leaves::Nothing, now, stage, &mut taken);
        self.ended(result, taken, now)
    }

    pub(super) fn remove_taken_out(
        &self,
        operation_id: &str,
        leaves: Leaves,
        now: &str,
        stage: Stage<'_>,
        taken: &mut Option<(InstallationId, TakenOut)>,
    ) -> Result<Undone, AddonLayerError> {
        stage(AddonGameStage::Checking, 0, 0);
        let layer = self
            .store
            .read_layer(operation_id)
            .map_err(AddonLayerError::Failed)?
            .ok_or_else(|| AddonLayerError::NotFound(operation_id.to_owned()))?;
        let game = &layer.base_installation_id;
        let prepared = self
            .prepared(game)?
            .ok_or_else(|| AddonLayerError::NotFound(game.0.clone()))?;
        let root = prepared.destination_root.as_str();
        if !layer.unfinished() && !layer.of_package(&prepared) {
            // Its files are in a folder the game is no longer played from.
            self.store
                .remove_layer(operation_id, &[])
                .map_err(AddonLayerError::Failed)?;
            self.switch(root, operation_id).drop_aside();
            return Ok(Undone::default());
        }
        self.refuse_in_play(game)?;
        if layer.state == AddonLayerState::Applied {
            self.nothing_newer(&layer, &prepared)?;
            if !self
                .switch(root, operation_id)
                .originals_kept(game, &layer.moved())
            {
                return Err(AddonLayerError::OriginalsMissing);
            }
        }
        self.take_out(game, now, taken)?;
        match layer.state {
            AddonLayerState::Applying => {
                stage(AddonGameStage::Removing, 0, 0);
                self.finish_applying(root, &layer)?;
                Ok(Undone::default())
            }
            AddonLayerState::Undoing => {
                stage(AddonGameStage::Removing, 0, 0);
                self.finish_removing(root, &layer, leaves)
            }
            AddonLayerState::Applied | AddonLayerState::Dropped => {
                self.back_up_saves(game, now)?;
                stage(AddonGameStage::Removing, 0, 0);
                self.store
                    .set_layer_state(operation_id, AddonLayerState::Undoing)
                    .map_err(AddonLayerError::Failed)?;
                if let Err(error) = self.refuse_in_play(game) {
                    self.store
                        .set_layer_state(operation_id, AddonLayerState::Applied)
                        .map_err(AddonLayerError::Unfinished)?;
                    return Err(error);
                }
                self.finish_removing(root, &layer, leaves)
            }
        }
    }

    /// An add-on comes out only while it was the last to write each of its
    /// files.
    fn nothing_newer(
        &self,
        layer: &AddonLayer,
        prepared: &PreparedPackageInstallation,
    ) -> Result<(), AddonLayerError> {
        let mine = written_paths(&layer.moved());
        let shared = |files: &[AppliedFixFile]| !written_paths(files).is_disjoint(&mine);
        if let Some(fix) = self.fix_in(prepared)? {
            if fix.state != AppliedFixState::Applied {
                return Err(AddonLayerError::Unfinished("a fix".to_owned()));
            }
            // An add-on never goes over a fix, so the fix came later.
            if shared(&fix.files) {
                return Err(AddonLayerError::FixFirst);
            }
        }
        let layers = self
            .store
            .layers_in(&layer.base_installation_id)
            .map_err(AddonLayerError::Failed)?;
        for other in layers {
            if other.operation_id == layer.operation_id || !other.of_package(prepared) {
                continue;
            }
            if other.unfinished() {
                return Err(AddonLayerError::Unfinished(other.addon_work));
            }
            if other.position > layer.position && shared(&other.moved()) {
                return Err(AddonLayerError::AddonFirst(other.addon_work));
            }
        }
        Ok(())
    }

    /// Rolls an add-on back from what is where, the record and the folder
    /// aside last.
    fn finish_applying(&self, root: &str, layer: &AddonLayer) -> Result<(), AddonLayerError> {
        let switch = self.switch(root, &layer.operation_id);
        switch
            .roll_back(&layer.moved())
            .map_err(AddonLayerError::Unfinished)?;
        self.store
            .remove_layer(&layer.operation_id, &[])
            .map_err(AddonLayerError::Unfinished)?;
        switch.drop_aside();
        Ok(())
    }

    /// Completes taking an add-on out from what is where. A file another
    /// add-on has too stays and becomes that one's, with the original.
    fn finish_removing(
        &self,
        root: &str,
        layer: &AddonLayer,
        leaves: Leaves,
    ) -> Result<Undone, AddonLayerError> {
        let switch = self.switch(root, &layer.operation_id);
        let others = self
            .store
            .layers_in(&layer.base_installation_id)
            .map_err(AddonLayerError::Unfinished)?;
        let mut out = Vec::new();
        let mut passed = Vec::new();
        for row in layer.moved() {
            let heir = match &row.change {
                FixFileChange::Folder => None,
                FixFileChange::Added { written, .. } | FixFileChange::Replaced { written, .. } => {
                    heir(&others, layer, &row.path, written)
                }
            };
            let Some((to, to_slot)) = heir else {
                out.push(row);
                continue;
            };
            if let FixFileChange::Replaced { slot, .. } = row.change {
                self.files
                    .pass_original(root, (&layer.operation_id, slot), (to, to_slot))
                    .map_err(AddonLayerError::Unfinished)?;
            }
            passed.push(PassedFile {
                to_operation: to.to_owned(),
                path: row.path,
                change: row.change,
            });
        }
        let undone = switch
            .roll_forward(&out)
            .map_err(AddonLayerError::Unfinished)?;
        match leaves {
            Leaves::Nothing => self.store.remove_layer(&layer.operation_id, &passed),
            Leaves::Dropped => self.store.drop_layer(&layer.operation_id, &passed),
        }
        .map_err(AddonLayerError::Unfinished)?;
        switch.drop_aside();
        Ok(undone)
    }

    /// Finishes everything a crash cut short, drops the add-ons of folders
    /// the games are no longer played from, and deletes the folders aside
    /// no record names. Runs at start-up, before anything can be started
    /// and after the fixes' own.
    pub fn recover(&self) -> Result<LayerRecovery, AddonLayerError> {
        let mut recovery = LayerRecovery::default();
        for head in self
            .store
            .list_layer_heads()
            .map_err(AddonLayerError::Failed)?
        {
            let game = head.base_installation_id.clone();
            match self.recover_one(&head) {
                Ok(None) => {}
                Ok(Some(AddonLayerState::Applying)) => recovery.rolled_back += 1,
                Ok(Some(AddonLayerState::Undoing)) => recovery.completed += 1,
                Ok(Some(_)) => recovery.dropped += 1,
                Err(error) => recovery.unfinished.push((game, error.to_string())),
            }
        }
        let keep = self
            .store
            .list_layer_heads()
            .map_err(AddonLayerError::Failed)?
            .into_iter()
            .filter(|layer| layer.state != AddonLayerState::Dropped)
            .map(|layer| layer.operation_id)
            .collect();
        let ids = self
            .installations
            .list()
            .map_err(AddonLayerError::failed)?
            .into_iter()
            .map(|installation| installation.id)
            .collect::<Vec<_>>();
        let roots = self
            .preparations
            .read_prepared_packages(&ids)
            .map_err(AddonLayerError::failed)?
            .into_iter()
            .map(|prepared| prepared.destination_root)
            .collect::<Vec<_>>();
        recovery.orphan_asides = self
            .files
            .remove_orphan_asides(&roots, &keep)
            .map_err(AddonLayerError::Failed)?;
        Ok(recovery)
    }

    /// The state it was found in, when anything was done.
    fn recover_one(&self, head: &AddonLayer) -> Result<Option<AddonLayerState>, AddonLayerError> {
        let Some(prepared) = self.prepared(&head.base_installation_id)? else {
            return Ok(None);
        };
        let root = prepared.destination_root.as_str();
        match head.state {
            AddonLayerState::Applied if head.of_package(&prepared) => return Ok(None),
            AddonLayerState::Applied => self.forget(root, head)?,
            AddonLayerState::Dropped if head.addon_installation_id.is_some() => return Ok(None),
            AddonLayerState::Dropped => {
                self.store
                    .remove_layer(&head.operation_id, &[])
                    .map_err(AddonLayerError::Failed)?;
                return Ok(None);
            }
            AddonLayerState::Applying | AddonLayerState::Undoing => {
                self.finish(root, &head.operation_id)?;
            }
        }
        Ok(Some(head.state))
    }

    fn finish(&self, root: &str, operation_id: &str) -> Result<(), AddonLayerError> {
        let layer = self
            .store
            .read_layer(operation_id)
            .map_err(AddonLayerError::Unfinished)?
            .ok_or_else(|| AddonLayerError::NotFound(operation_id.to_owned()))?;
        match layer.state {
            AddonLayerState::Applying => self.finish_applying(root, &layer),
            AddonLayerState::Undoing => self
                .finish_removing(root, &layer, self.leaves_after_cut(&layer)?)
                .map(|_| ()),
            AddonLayerState::Applied | AddonLayerState::Dropped => Ok(()),
        }
    }

    /// After an update switched the game to a new folder: each add-on stays
    /// in the folder of the version before, and only that the game had it
    /// is kept. One cut short is first finished as at start-up.
    pub fn replaced(&self, base: &InstallationId, old_root: &str) -> Result<(), AddonLayerError> {
        for head in self
            .store
            .layer_heads_in(base)
            .map_err(AddonLayerError::Failed)?
        {
            let gone = head.unfinished() && self.finish(old_root, &head.operation_id).is_ok();
            if !gone && head.state != AddonLayerState::Dropped {
                self.forget(old_root, &head)?;
            }
        }
        Ok(())
    }

    /// Keeps only that the game had the add-on, its folder aside gone.
    fn forget(&self, root: &str, layer: &AddonLayer) -> Result<(), AddonLayerError> {
        self.store
            .drop_layer(&layer.operation_id, &[])
            .map_err(AddonLayerError::Failed)?;
        self.switch(root, &layer.operation_id).drop_aside();
        Ok(())
    }

    fn switch<'a>(
        &'a self,
        root: &'a str,
        operation_id: &'a str,
    ) -> FileSwitch<'a, dyn AddonFiles> {
        FileSwitch {
            files: self.files.as_ref(),
            root,
            operation_id,
        }
    }

    pub(super) fn refuse_in_play(&self, game: &InstallationId) -> Result<(), AddonLayerError> {
        match self.store.game_in_play(game) {
            Ok(false) => Ok(()),
            Ok(true) => Err(AddonLayerError::InUse),
            Err(error) => Err(AddonLayerError::Failed(error)),
        }
    }

    fn back_up_saves(&self, game: &InstallationId, now: &str) -> Result<(), AddonLayerError> {
        match &self.saves {
            Some(saves) => saves.back_up(game, now).map_err(|error| {
                AddonLayerError::Failed(format!("the saves could not be backed up: {error}"))
            }),
            None => Ok(()),
        }
    }

    pub(super) fn take_out(
        &self,
        game: &InstallationId,
        now: &str,
        taken: &mut Option<(InstallationId, TakenOut)>,
    ) -> Result<(), AddonLayerError> {
        if let Some(around) = &self.around {
            let out = around
                .take_out(game, now)
                .map_err(AddonLayerError::failed)?;
            *taken = Some((game.clone(), out));
        }
        Ok(())
    }

    /// Puts back what [`Self::take_out`] took, whatever happened.
    pub(super) fn ended<T>(
        &self,
        result: Result<T, AddonLayerError>,
        taken: Option<(InstallationId, TakenOut)>,
        now: &str,
    ) -> LayerEnd<T> {
        let turned_off = match (taken, &self.around) {
            (Some((game, taken)), Some(around)) => around.put_back(&game, &taken, now),
            _ => Vec::new(),
        };
        LayerEnd { result, turned_off }
    }
}

/// The first of the other add-ons that has the very file at `path`, with
/// the slot its original goes to.
fn heir<'a>(
    others: &'a [AddonLayer],
    gone: &AddonLayer,
    path: &RelativePath,
    content: &FileHash,
) -> Option<(&'a str, u32)> {
    others
        .iter()
        .filter(|other| {
            other.operation_id != gone.operation_id
                && other.state == AddonLayerState::Applied
                && other.package_prepared_at == gone.package_prepared_at
        })
        .find_map(|other| {
            other.files.iter().find_map(|file| match &file.change {
                LayerFileChange::Same { slot, written }
                    if file.path == *path && written == content =>
                {
                    Some((other.operation_id.as_str(), *slot))
                }
                _ => None,
            })
        })
}
