//! Add-ons that go back into their games by themselves: after an update or
//! a repair of the game, and after an update of the add-on (ADR 0120).

use super::{
    switch::{Fits, Leaves, Met, Sorted},
    *,
};

/// One add-on of the version before, and whether it is in the new one.
#[derive(Debug)]
pub struct PutBack {
    pub work: String,
    /// The operation that put it in, or why it stays out.
    pub result: Result<String, AddonLayerError>,
}

/// What became of an add-on in a game after it was unpacked again.
#[derive(Debug)]
pub enum Renewed {
    /// Its files are the ones the game has.
    Unchanged,
    /// The new files are in for the old ones, by this operation.
    Back(String),
    /// The old files are out, and the new ones cannot go in by themselves.
    Out(AddonLayerError),
}

/// An add-on in a game with the files of before it was unpacked again.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OlderInGame {
    pub operation_id: String,
    pub game: InstallationId,
    pub addon: InstallationId,
}

impl AddonLayerService {
    /// The add-ons in the game's present folder with every file, by the
    /// order they went in. Read before an update or a repair changes the
    /// folder: dropped layers keep no files to compare with.
    pub fn remember(&self, base: &InstallationId) -> Result<Vec<AddonLayer>, AddonLayerError> {
        let Some(prepared) = self.prepared(base)? else {
            return Ok(Vec::new());
        };
        Ok(self
            .store
            .layers_in(base)
            .map_err(AddonLayerError::Failed)?
            .into_iter()
            .filter(|layer| {
                layer.state == AddonLayerState::Applied
                    && layer.of_package(&prepared)
                    && layer.addon_installation_id.is_some()
            })
            .collect())
    }

    /// Puts each of the [remembered](Self::remember) add-ons into the
    /// folder the game is played from now, in their order and each judged
    /// alone. One goes in only when it meets there exactly what it met
    /// before; the others stay dropped. The folder is a fresh one, so there
    /// are no saves in it to back up.
    pub fn put_back(
        &self,
        base: &InstallationId,
        remembered: &[AddonLayer],
        now: &str,
        new_operation: &dyn Fn() -> String,
    ) -> LayerEnd<Vec<PutBack>> {
        let mut taken = None;
        if remembered.is_empty() {
            return self.ended(Ok(Vec::new()), taken, now);
        }
        let result = self
            .refuse_in_play(base)
            .and_then(|()| self.take_out(base, now, &mut taken))
            .map(|()| {
                remembered
                    .iter()
                    .map(|layer| PutBack {
                        work: layer.addon_work.clone(),
                        result: self.put_one_back(layer, new_operation(), now),
                    })
                    .collect()
            });
        self.ended(result, taken, now)
    }

    fn put_one_back(
        &self,
        layer: &AddonLayer,
        operation_id: String,
        now: &str,
    ) -> Result<String, AddonLayerError> {
        let addon = layer
            .addon_installation_id
            .as_ref()
            .ok_or_else(|| AddonLayerError::NotFound(layer.addon_work.clone()))?;
        let (found, met) = self.meet(layer, addon)?;
        if self.addons.already_in(&found)? && !self.launcher_wrote_one_of(&found)? {
            // The new version comes with it: there is nothing to offer.
            self.store
                .remove_layer(&layer.operation_id, &[])
                .map_err(AddonLayerError::Failed)?;
            return Err(AddonLayerError::AlreadyIn);
        }
        if !self.meets_the_same(&found, layer)? {
            return Err(AddonLayerError::OtherVersion);
        }
        self.refuse_without_space(&found)?;
        let sorted = self.sorted(&found, &met, &layer.addon_work, Fits::Known(layer.accepted))?;
        // Its own files may have changed since too.
        if !self.replaces_anew(&found, &sorted, layer)?.is_empty() {
            return Err(AddonLayerError::OtherVersion);
        }
        self.switch_in(
            addon,
            layer.addon_work.clone(),
            &found,
            &met,
            sorted,
            &operation_id,
            now,
            &|_, _, _| {},
        )?;
        Ok(operation_id)
    }

    /// The add-on's place in the game of `layer`, which has none of it and
    /// no change of the launcher's.
    fn meet(
        &self,
        layer: &AddonLayer,
        addon: &InstallationId,
    ) -> Result<(Found, Met), AddonLayerError> {
        let found = self.placed(addon)?;
        if found.game != layer.base_installation_id || !found.changes.is_empty() {
            return Err(AddonLayerError::Failed(
                "the game is another one or has other changes of the launcher".to_owned(),
            ));
        }
        let met = self.met(&found)?;
        if met
            .layers
            .iter()
            .any(|other| other.addon_work.eq_ignore_ascii_case(&layer.addon_work))
        {
            return Err(AddonLayerError::AlreadyIn);
        }
        Ok((found, met))
    }

    /// Whether the add-on goes to the same places as before, and each of
    /// them is as it was: no file where it added one, and the very same
    /// file where it met one.
    fn meets_the_same(&self, found: &Found, layer: &AddonLayer) -> Result<bool, AddonLayerError> {
        if !same_places(found, layer) {
            return Ok(false);
        }
        for file in &found.placement.files {
            let now = match file.replaces {
                true => self.own_hash(found, &file.to)?,
                false => None,
            };
            if layer.found_at(&file.to) != Some(now.as_ref()) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether the add-on's entry was unpacked again since `layer` went in.
    pub(super) fn older(
        &self,
        layer: &AddonLayer,
        addon: &InstallationId,
    ) -> Result<bool, AddonLayerError> {
        Ok(self
            .prepared(addon)?
            .is_some_and(|addon| layer.older_than(&addon)))
    }

    /// The games that have files of the add-on from before it was unpacked
    /// again.
    pub fn games_with_older(
        &self,
        addon: &InstallationId,
    ) -> Result<Vec<OlderInGame>, AddonLayerError> {
        self.only_older(self.store.layer_heads_of(addon, None))
    }

    /// The add-ons in the game that were unpacked again since they went in,
    /// by the order they went in.
    pub fn older_in(&self, game: &InstallationId) -> Result<Vec<OlderInGame>, AddonLayerError> {
        self.only_older(self.store.layer_heads_in(game))
    }

    /// The same for every game.
    pub fn all_older(&self) -> Result<Vec<OlderInGame>, AddonLayerError> {
        self.only_older(self.store.list_layer_heads())
    }

    fn only_older(
        &self,
        heads: Result<Vec<AddonLayer>, String>,
    ) -> Result<Vec<OlderInGame>, AddonLayerError> {
        let mut found = Vec::new();
        for layer in heads.map_err(AddonLayerError::Failed)? {
            let Some(addon) = &layer.addon_installation_id else {
                continue;
            };
            if self.older(&layer, addon)?
                && self
                    .prepared(&layer.base_installation_id)?
                    .is_some_and(|game| layer.of_package(&game))
            {
                found.push(OlderInGame {
                    addon: addon.clone(),
                    operation_id: layer.operation_id,
                    game: layer.base_installation_id,
                });
            }
        }
        Ok(found)
    }

    /// Whether the game is starting or running, or one of its media is open.
    pub fn in_play(&self, game: &InstallationId) -> Result<bool, AddonLayerError> {
        self.store
            .game_in_play(game)
            .map_err(AddonLayerError::Failed)
    }

    /// Changes an add-on's files in a game for those of its present folder.
    /// The old ones go out first, all of them; the new ones go in only when
    /// that is proven safe. An error leaves the old ones in, all of them.
    pub fn renew(
        &self,
        operation_id: &str,
        now: &str,
        new_operation: &dyn Fn() -> String,
    ) -> LayerEnd<Renewed> {
        let mut taken = None;
        let result = self.renew_taken_out(operation_id, now, new_operation, &mut taken);
        self.ended(result, taken, now)
    }

    fn renew_taken_out(
        &self,
        operation_id: &str,
        now: &str,
        new_operation: &dyn Fn() -> String,
        taken: &mut Option<(InstallationId, TakenOut)>,
    ) -> Result<Renewed, AddonLayerError> {
        let not_found = || AddonLayerError::NotFound(operation_id.to_owned());
        let layer = self
            .store
            .read_layer(operation_id)
            .map_err(AddonLayerError::Failed)?
            .filter(|layer| layer.state == AddonLayerState::Applied)
            .ok_or_else(not_found)?;
        let addon = layer.addon_installation_id.clone().ok_or_else(not_found)?;
        if self.has_present_files(&layer, &addon)? {
            self.store
                .record_layer_applied(operation_id, now)
                .map_err(AddonLayerError::Failed)?;
            return Ok(Renewed::Unchanged);
        }
        let _ = self.remove_taken_out(operation_id, Leaves::Dropped, now, &|_, _, _| {}, taken)?;
        let new_id = new_operation();
        Ok(match self.put_new_in(&layer, &addon, &new_id, now) {
            Ok(()) => Renewed::Back(new_id),
            Err(error) => Renewed::Out(error),
        })
    }

    /// Whether the game has the files the add-on's folder has now, also
    /// where another place, or none, is published since (ADR 0121).
    fn has_present_files(
        &self,
        layer: &AddonLayer,
        addon: &InstallationId,
    ) -> Result<bool, AddonLayerError> {
        self.addons.look_again(addon);
        let addon_root = match self.addons.found(addon, true)? {
            Ok(found) => {
                let before = layer
                    .files
                    .iter()
                    .filter_map(|file| file.from.as_ref())
                    .collect::<HashSet<_>>();
                let now = found
                    .placement
                    .files
                    .iter()
                    .map(|file| &file.from)
                    .collect::<HashSet<_>>();
                if before != now {
                    return Ok(false);
                }
                found.addon_root
            }
            Err(
                AddonPlaceReason::TakenBack
                | AddonPlaceReason::Unclear
                | AddonPlaceReason::SaveFile,
            ) => match self.prepared(addon)? {
                Some(package) => package.destination_root,
                None => return Ok(false),
            },
            Err(_) => return Ok(false),
        };
        for file in &layer.files {
            let (Some(from), Some(written)) = (&file.from, file.written()) else {
                continue;
            };
            let present = self
                .files
                .hash(
                    &addon_root,
                    "",
                    &crate::file_switch::FixPlace::Game(from.clone()),
                )
                .map_err(AddonLayerError::Failed)?;
            if present.as_ref() != Some(written) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The game's version is the one the add-on before was accepted for, so
    /// that holds for each file it replaced too. A game file only the new
    /// one replaces must be proven as for a first install. Where a published
    /// place answered, the one that gives the new files their place does.
    fn put_new_in(
        &self,
        layer: &AddonLayer,
        addon: &InstallationId,
        operation_id: &str,
        now: &str,
    ) -> Result<(), AddonLayerError> {
        let (found, met) = self.meet(layer, addon)?;
        self.refuse_without_space(&found)?;
        let mut sorted =
            self.sorted(&found, &met, &layer.addon_work, Fits::Known(layer.accepted))?;
        let unknown = self.replaces_anew(&found, &sorted, layer)?;
        if !unknown.is_empty() {
            sorted.accepted = self
                .fit(&found, &layer.addon_work, &unknown)?
                .ok_or(AddonLayerError::OtherVersion)?;
        }
        if let LayerFit::Published(before) = layer.accepted {
            sorted.accepted = LayerFit::Published(found.published.unwrap_or(before));
        }
        self.switch_in(
            addon,
            layer.addon_work.clone(),
            &found,
            &met,
            sorted,
            operation_id,
            now,
            &|_, _, _| {},
        )
    }

    /// The game's files that would be replaced and that `layer` did not
    /// replace, or not with this content.
    fn replaces_anew<'a>(
        &self,
        found: &Found,
        sorted: &'a Sorted,
        layer: &AddonLayer,
    ) -> Result<Vec<&'a RelativePath>, AddonLayerError> {
        let mut anew = Vec::new();
        for file in sorted.written.iter().filter(|file| file.replaces) {
            let now = self.own_hash(found, &file.to)?;
            if now.is_none() || layer.replaced(&file.to) != now.as_ref() {
                anew.push(&file.to);
            }
        }
        Ok(anew)
    }

    /// What a removal cut short leaves: one that made room for the add-on's
    /// new files keeps that the game had it.
    pub(super) fn leaves_after_cut(&self, layer: &AddonLayer) -> Result<Leaves, AddonLayerError> {
        let Some(addon) = &layer.addon_installation_id else {
            return Ok(Leaves::Nothing);
        };
        let layer = AddonLayer {
            state: AddonLayerState::Applied,
            files: Vec::new(),
            ..layer.clone()
        };
        Ok(match self.older(&layer, addon)? {
            true => Leaves::Dropped,
            false => Leaves::Nothing,
        })
    }
}

/// Whether the add-on's files are the ones of `layer`, each for the same
/// path of the game.
fn same_places(found: &Found, layer: &AddonLayer) -> bool {
    let before = layer
        .files
        .iter()
        .filter_map(|file| Some((file.from.as_ref()?, &file.path)))
        .collect::<HashSet<_>>();
    before.len() == found.placement.files.len()
        && found
            .placement
            .files
            .iter()
            .all(|file| before.contains(&(&file.from, &file.to)))
}
