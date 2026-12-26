//! The add-ons in a game, as Verify, Relocate, Repair and Uninstall meet
//! them.

use super::*;
use crate::maintenance::InstallationFixes;

pub struct LayerAsides {
    store: Arc<dyn AddonLayerStore>,
    files: Arc<dyn AddonFiles>,
}

impl LayerAsides {
    pub fn new(store: Arc<dyn AddonLayerStore>, files: Arc<dyn AddonFiles>) -> Self {
        Self { store, files }
    }
}

impl InstallationFixes for LayerAsides {
    fn relocated(
        &self,
        installation_id: &InstallationId,
        from_root: &str,
        to_root: &str,
    ) -> Result<(), String> {
        let mut moved = Ok(());
        for layer in self.store.layer_heads_in(installation_id)? {
            if layer.state == AddonLayerState::Dropped {
                continue;
            }
            let here = |root: &str| {
                self.files
                    .aside_present(root, installation_id, &layer.operation_id)
            };
            let carried = here(to_root).and_then(|there| {
                if there || !here(from_root)? {
                    return Ok(());
                }
                self.files
                    .carry_aside(from_root, to_root, &layer.operation_id)
            });
            moved = moved.and(carried);
        }
        moved
    }

    fn written(
        &self,
        prepared: &PreparedPackageInstallation,
    ) -> Result<Vec<AppliedFixFile>, String> {
        Ok(self
            .store
            .layers_in(&prepared.installation_id)?
            .iter()
            .filter(|layer| layer.state == AddonLayerState::Applied && layer.of_package(prepared))
            .flat_map(AddonLayer::moved)
            .collect())
    }

    fn repaired(&self, installation_id: &InstallationId, root: &str) -> Result<(), String> {
        for layer in self.store.layer_heads_in(installation_id)? {
            if layer.state != AddonLayerState::Dropped {
                self.store.drop_layer(&layer.operation_id, &[])?;
                let _ = self.files.delete_aside(root, &layer.operation_id);
            }
        }
        Ok(())
    }

    fn uninstalled(&self, installation_id: &InstallationId, root: &str) {
        for layer in self
            .store
            .layer_heads_in(installation_id)
            .unwrap_or_default()
        {
            let _ = self.files.delete_aside(root, &layer.operation_id);
        }
    }
}
