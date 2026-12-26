//! The add-ons copied into games (ADR 0120), with the user-owned library
//! state.

use dla_application::addon_layers::{AddonLayerStore, PassedFile};
use dla_domain::{
    addon_layer::{AddonLayer, AddonLayerFile, AddonLayerState, LayerFileChange, LayerFit},
    fix::{FileHash, FixFileChange},
    installation::{InstallationId, RelativePath},
};
use rusqlite::{Connection, Params, Row, params, types::Type};

use crate::{SqliteLibraryStore, applied_fix::IN_PLAY};

const SELECT_LAYER: &str = "SELECT operation_id, base_installation_id, addon_installation_id,
        addon_work_code, position, state, accepted, started_at, applied_at, package_prepared_at,
        published_revision
     FROM library_addon_layer";

impl AddonLayerStore for SqliteLibraryStore {
    fn layers_in(&self, base: &InstallationId) -> Result<Vec<AddonLayer>, String> {
        self.with_connection(|connection| {
            layers(
                connection,
                "WHERE base_installation_id = ?1 ORDER BY position, started_at",
                [&base.0],
            )?
            .into_iter()
            .map(|layer| with_files(connection, layer))
            .collect()
        })
        .map_err(|error| error.to_string())
    }

    fn layer_heads_in(&self, base: &InstallationId) -> Result<Vec<AddonLayer>, String> {
        self.with_connection(|connection| {
            layers(
                connection,
                "WHERE base_installation_id = ?1 ORDER BY position, started_at",
                [&base.0],
            )
        })
        .map_err(|error| error.to_string())
    }

    fn layer_heads_of(
        &self,
        addon: &InstallationId,
        work: Option<&str>,
    ) -> Result<Vec<AddonLayer>, String> {
        self.with_connection(|connection| {
            layers(
                connection,
                "WHERE addon_installation_id = ?1
                    OR (addon_installation_id IS NULL AND addon_work_code = ?2 COLLATE NOCASE)
                 ORDER BY started_at",
                params![addon.0, work],
            )
        })
        .map_err(|error| error.to_string())
    }

    fn list_layer_heads(&self) -> Result<Vec<AddonLayer>, String> {
        self.with_connection(|connection| {
            layers(
                connection,
                "ORDER BY base_installation_id, position, started_at",
                [],
            )
        })
        .map_err(|error| error.to_string())
    }

    fn read_layer(&self, operation_id: &str) -> Result<Option<AddonLayer>, String> {
        self.with_connection(|connection| {
            layers(connection, "WHERE operation_id = ?1", [operation_id])?
                .pop()
                .map(|layer| with_files(connection, layer))
                .transpose()
        })
        .map_err(|error| error.to_string())
    }

    fn begin_layer(&self, layer: &AddonLayer) -> Result<(), String> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            transaction.execute(
                "INSERT INTO library_addon_layer
                 (operation_id, base_installation_id, addon_installation_id, addon_work_code,
                  position, state, accepted, started_at, applied_at, package_prepared_at,
                  published_revision)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    layer.operation_id,
                    layer.base_installation_id.0,
                    layer.addon_installation_id.as_ref().map(|id| &id.0),
                    layer.addon_work,
                    layer.position,
                    state_text(layer.state),
                    fit_text(layer.accepted),
                    layer.started_at,
                    layer.applied_at,
                    layer.package_prepared_at,
                    match layer.accepted {
                        LayerFit::Published(revision) => Some(revision),
                        _ => None,
                    },
                ],
            )?;
            {
                let mut insert = transaction.prepare_cached(
                    "INSERT INTO library_addon_layer_file
                     (operation_id, position, relative_path, addon_path, change, slot,
                      written_sha256, written_bytes, original_sha256, original_bytes)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                )?;
                for (position, file) in layer.files.iter().enumerate() {
                    let row = ChangeRow::of(&file.change);
                    insert.execute(params![
                        layer.operation_id,
                        position as i64,
                        file.path.as_str(),
                        file.from.as_ref().map(RelativePath::as_str),
                        row.change,
                        row.slot,
                        row.written.map(|hash| hash.sha256.as_str()),
                        row.written.map(|hash| hash.bytes as i64),
                        row.original.map(|hash| hash.sha256.as_str()),
                        row.original.map(|hash| hash.bytes as i64),
                    ])?;
                }
            }
            transaction.commit()
        })
        .map_err(|error| error.to_string())
    }

    fn set_layer_state(&self, operation_id: &str, state: AddonLayerState) -> Result<(), String> {
        self.with_connection(|connection| {
            one(connection.execute(
                "UPDATE library_addon_layer SET state = ?2 WHERE operation_id = ?1",
                params![operation_id, state_text(state)],
            )?)
        })
        .map_err(|error| error.to_string())
    }

    fn record_layer_applied(&self, operation_id: &str, applied_at: &str) -> Result<(), String> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            one(transaction.execute(
                "UPDATE library_addon_layer SET state = 'applied', applied_at = ?2
                 WHERE operation_id = ?1",
                params![operation_id, applied_at],
            )?)?;
            transaction.execute(
                "DELETE FROM library_addon_layer
                 WHERE state = 'dropped' AND (base_installation_id, addon_work_code) =
                     (SELECT base_installation_id, addon_work_code
                      FROM library_addon_layer WHERE operation_id = ?1)",
                [operation_id],
            )?;
            transaction.commit()
        })
        .map_err(|error| error.to_string())
    }

    fn drop_layer(&self, operation_id: &str, passed: &[PassedFile]) -> Result<(), String> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            pass_files(&transaction, passed)?;
            transaction.execute(
                "DELETE FROM library_addon_layer_file WHERE operation_id = ?1",
                [operation_id],
            )?;
            one(transaction.execute(
                "UPDATE library_addon_layer SET state = 'dropped' WHERE operation_id = ?1",
                [operation_id],
            )?)?;
            transaction.commit()
        })
        .map_err(|error| error.to_string())
    }

    fn remove_layer(&self, operation_id: &str, passed: &[PassedFile]) -> Result<(), String> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            pass_files(&transaction, passed)?;
            transaction.execute(
                "DELETE FROM library_addon_layer WHERE operation_id = ?1",
                [operation_id],
            )?;
            transaction.commit()
        })
        .map_err(|error| error.to_string())
    }

    fn game_in_play(&self, base: &InstallationId) -> Result<bool, String> {
        self.with_connection(|connection| {
            connection.query_row(&format!("SELECT {IN_PLAY}"), [&base.0], |row| row.get(0))
        })
        .map_err(|error| error.to_string())
    }
}

fn pass_files(connection: &Connection, passed: &[PassedFile]) -> rusqlite::Result<()> {
    for file in passed {
        let row = ChangeRow::moved(&file.change);
        one(connection.execute(
            "UPDATE library_addon_layer_file
             SET change = ?3, original_sha256 = ?4, original_bytes = ?5
             WHERE operation_id = ?1 AND relative_path = ?2 AND change = 'same'",
            params![
                file.to_operation,
                file.path.as_str(),
                row.change,
                row.original.map(|hash| hash.sha256.as_str()),
                row.original.map(|hash| hash.bytes as i64),
            ],
        )?)?;
    }
    Ok(())
}

fn one(changed: usize) -> rusqlite::Result<()> {
    if changed == 1 {
        Ok(())
    } else {
        Err(rusqlite::Error::QueryReturnedNoRows)
    }
}

fn layers(
    connection: &Connection,
    of: &str,
    params: impl Params,
) -> rusqlite::Result<Vec<AddonLayer>> {
    connection
        .prepare_cached(&format!("{SELECT_LAYER} {of}"))?
        .query_map(params, layer_from_row)?
        .collect()
}

fn with_files(connection: &Connection, mut layer: AddonLayer) -> rusqlite::Result<AddonLayer> {
    layer.files = connection
        .prepare_cached(
            "SELECT relative_path, addon_path, change, slot, written_sha256, written_bytes,
                    original_sha256, original_bytes
             FROM library_addon_layer_file
             WHERE operation_id = ?1
             ORDER BY position",
        )?
        .query_map([&layer.operation_id], file_from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(layer)
}

fn layer_from_row(row: &Row<'_>) -> rusqlite::Result<AddonLayer> {
    Ok(AddonLayer {
        operation_id: row.get(0)?,
        base_installation_id: InstallationId(row.get(1)?),
        addon_installation_id: row.get::<_, Option<String>>(2)?.map(InstallationId),
        addon_work: row.get(3)?,
        position: row.get(4)?,
        state: match row.get::<_, String>(5)?.as_str() {
            "applying" => AddonLayerState::Applying,
            "applied" => AddonLayerState::Applied,
            "undoing" => AddonLayerState::Undoing,
            "dropped" => AddonLayerState::Dropped,
            _ => return Err(invalid(5, "state")),
        },
        accepted: match (
            row.get::<_, Option<u32>>(10)?,
            row.get::<_, String>(6)?.as_str(),
        ) {
            (Some(revision), _) => LayerFit::Published(revision),
            (None, "replaces_nothing") => LayerFit::ReplacesNothing,
            (None, "same_in_every_version") => LayerFit::SameInEveryVersion,
            (None, "same_day") => LayerFit::SameDay,
            (None, "player") => LayerFit::Player,
            _ => return Err(invalid(6, "accepted")),
        },
        started_at: row.get(7)?,
        applied_at: row.get(8)?,
        package_prepared_at: row.get(9)?,
        files: Vec::new(),
    })
}

fn file_from_row(row: &Row<'_>) -> rusqlite::Result<AddonLayerFile> {
    let hash = |at: usize| -> rusqlite::Result<Option<FileHash>> {
        Ok(
            match (
                row.get::<_, Option<String>>(at)?,
                row.get::<_, Option<i64>>(at + 1)?,
            ) {
                (Some(sha256), Some(bytes)) => Some(FileHash {
                    sha256,
                    bytes: u64::try_from(bytes).map_err(|_| invalid(at + 1, "bytes"))?,
                }),
                _ => None,
            },
        )
    };
    let path = |at: usize, text: String| RelativePath::parse(text).map_err(|_| invalid(at, "path"));
    let change = match (
        row.get::<_, String>(2)?.as_str(),
        row.get::<_, Option<u32>>(3)?,
        hash(4)?,
        hash(6)?,
    ) {
        ("folder", None, None, None) => LayerFileChange::Moved(FixFileChange::Folder),
        ("added", Some(slot), Some(written), None) => {
            LayerFileChange::Moved(FixFileChange::Added { slot, written })
        }
        ("replaced", Some(slot), Some(written), Some(original)) => {
            LayerFileChange::Moved(FixFileChange::Replaced {
                slot,
                written,
                original,
            })
        }
        ("same", Some(slot), Some(written), None) => LayerFileChange::Same { slot, written },
        _ => return Err(invalid(2, "change")),
    };
    Ok(AddonLayerFile {
        path: path(0, row.get(0)?)?,
        from: row
            .get::<_, Option<String>>(1)?
            .map(|from| path(1, from))
            .transpose()?,
        change,
    })
}

/// A change as its columns hold it.
struct ChangeRow<'a> {
    change: &'static str,
    slot: Option<u32>,
    written: Option<&'a FileHash>,
    original: Option<&'a FileHash>,
}

impl<'a> ChangeRow<'a> {
    fn of(change: &'a LayerFileChange) -> Self {
        match change {
            LayerFileChange::Moved(change) => Self::moved(change),
            LayerFileChange::Same { slot, written } => Self {
                change: "same",
                slot: Some(*slot),
                written: Some(written),
                original: None,
            },
        }
    }

    fn moved(change: &'a FixFileChange) -> Self {
        match change {
            FixFileChange::Folder => Self {
                change: "folder",
                slot: None,
                written: None,
                original: None,
            },
            FixFileChange::Added { slot, written } => Self {
                change: "added",
                slot: Some(*slot),
                written: Some(written),
                original: None,
            },
            FixFileChange::Replaced {
                slot,
                written,
                original,
            } => Self {
                change: "replaced",
                slot: Some(*slot),
                written: Some(written),
                original: Some(original),
            },
        }
    }
}

fn state_text(state: AddonLayerState) -> &'static str {
    match state {
        AddonLayerState::Applying => "applying",
        AddonLayerState::Applied => "applied",
        AddonLayerState::Undoing => "undoing",
        AddonLayerState::Dropped => "dropped",
    }
}

fn fit_text(fit: LayerFit) -> &'static str {
    match fit {
        LayerFit::ReplacesNothing => "replaces_nothing",
        LayerFit::SameInEveryVersion => "same_in_every_version",
        LayerFit::SameDay => "same_day",
        // The revision, in a column of its own, tells the two apart.
        LayerFit::Player | LayerFit::Published(_) => "player",
    }
}

fn invalid(column: usize, what: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        column,
        Type::Text,
        format!("invalid add-on {what}").into(),
    )
}
