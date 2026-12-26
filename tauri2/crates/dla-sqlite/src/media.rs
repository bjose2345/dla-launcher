use std::io;

use dla_application::media::{AudioSourceChange, MediaError, MediaSessionStore};
use dla_domain::{
    installation::{InstallationId, LaunchActionKind, RelativePath},
    media::{
        AudioPlace, AudioSource, AudioVersion, MediaProgress, MediaQueueState, MediaRepeatMode,
        MediaResume, MediaSession, MediaSessionId, MediaSessionItem, MediaSessionKind,
        MediaSessionStatus,
    },
};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params, types::Type};

use crate::{
    SqliteLibraryStore,
    installation::{media_type, parse_media_type},
    launch::{action_kind, parse_action},
};

const SESSION_COLUMNS: &str = "session_id, session_kind, installation_id, action_kind, status, \
     repeat_mode, shuffle_enabled, current_item_ordinal, position_ms, duration_ms, completed, \
     opened_at, updated_at, ended_at, error";

impl MediaSessionStore for SqliteLibraryStore {
    fn create_media_session(&self, session: &MediaSession) -> Result<(), MediaError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            create_session(&transaction, session)?;
            transaction.commit()
        })
        .map_err(MediaError::persistence)
    }

    fn save_media_session(&self, session: &MediaSession) -> Result<(), MediaError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            update_session(&transaction, session)?;
            transaction.commit()
        })
        .map_err(MediaError::persistence)
    }

    fn read_media_session(
        &self,
        session_id: &MediaSessionId,
    ) -> Result<Option<MediaSession>, MediaError> {
        self.with_connection(|connection| read_session(connection, session_id.0.as_str()))
            .map_err(MediaError::persistence)
    }

    fn read_open_media_session(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Option<MediaSession>, MediaError> {
        self.with_connection(|connection| {
            let session_id = connection
                .prepare_cached(
                    "SELECT session_id
                     FROM library_media_session
                     WHERE session_kind = 'work'
                       AND installation_id = ?1
                       AND status IN ('active', 'paused')
                     LIMIT 1",
                )?
                .query_row([installation_id.0.as_str()], |row| row.get::<_, String>(0))
                .optional()?;
            session_id
                .map(|session_id| read_session(connection, &session_id))
                .transpose()
                .map(Option::flatten)
        })
        .map_err(MediaError::persistence)
    }

    fn read_open_personalized_media_session(&self) -> Result<Option<MediaSession>, MediaError> {
        self.with_connection(|connection| {
            let session_id = connection
                .prepare_cached(
                    "SELECT session_id
                     FROM library_media_session
                     WHERE session_kind = 'personalized_voice'
                       AND status IN ('active', 'paused')
                     LIMIT 1",
                )?
                .query_row([], |row| row.get::<_, String>(0))
                .optional()?;
            session_id
                .map(|session_id| read_session(connection, &session_id))
                .transpose()
                .map(Option::flatten)
        })
        .map_err(MediaError::persistence)
    }

    fn read_media_queue_state(
        &self,
        kind: MediaSessionKind,
        installation_id: Option<&InstallationId>,
    ) -> Result<Option<MediaQueueState>, MediaError> {
        let scope_key = queue_scope_key(kind, installation_id)?;
        self.with_connection(|connection| {
            connection
                .prepare_cached(
                    "SELECT session_kind, installation_id, current_installation_id,
                            current_relative_path, position_ms, duration_ms, completed,
                            repeat_mode, shuffle_enabled, updated_at
                     FROM library_media_queue_state
                     WHERE scope_key = ?1",
                )?
                .query_row([scope_key], queue_state_from_row)
                .optional()
        })
        .map_err(MediaError::persistence)
    }

    fn read_media_resume(
        &self,
        installation_id: &InstallationId,
        action: LaunchActionKind,
    ) -> Result<Option<MediaResume>, MediaError> {
        self.with_connection(|connection| {
            connection
                .prepare_cached(
                    "SELECT installation_id, action_kind, relative_path, position_ms,
                            duration_ms, completed, updated_at
                     FROM library_media_resume
                     WHERE installation_id = ?1 AND action_kind = ?2",
                )?
                .query_row(
                    params![installation_id.0.as_str(), action_kind(action)],
                    resume_from_row,
                )
                .optional()
        })
        .map_err(MediaError::persistence)
    }

    fn read_audio_source(
        &self,
        installation_id: &InstallationId,
    ) -> Result<AudioSource, MediaError> {
        self.with_connection(|connection| {
            let source = connection
                .prepare_cached(
                    "SELECT source, folder, version FROM library_audio_choice
                     WHERE installation_id = ?1",
                )?
                .query_row([installation_id.0.as_str()], |row| {
                    let (folder, version) = (row.get::<_, String>(1)?, row.get::<_, String>(2)?);
                    Ok(match row.get::<_, String>(0)?.as_str() {
                        "version" => {
                            AudioSource::Version(parse_version((1, folder), (2, &version))?)
                        }
                        "list" => AudioSource::List,
                        _ if folder.is_empty() => AudioSource::TopFolder,
                        _ => AudioSource::Folder(parse_relative_path(1, folder)?),
                    })
                })
                .optional()?;
            Ok(source.unwrap_or_default())
        })
        .map_err(MediaError::persistence)
    }

    fn save_audio_source(
        &self,
        installation_id: &InstallationId,
        source: &AudioSource,
        chosen_at: &str,
    ) -> Result<(), MediaError> {
        self.with_connection(|connection| {
            write_audio_source(connection, installation_id, source, chosen_at)
        })
        .map_err(MediaError::persistence)
    }

    fn read_audio_place(
        &self,
        installation_id: &InstallationId,
        source: &AudioSource,
    ) -> Result<Option<AudioPlace>, MediaError> {
        let (kind, folder, version) = source_columns(source);
        self.with_connection(|connection| {
            connection
                .prepare_cached(
                    "SELECT relative_path, position_ms, duration_ms, completed, updated_at
                     FROM library_audio_place
                     WHERE installation_id = ?1 AND source = ?2 AND folder = ?3 AND version = ?4",
                )?
                .query_row(
                    params![installation_id.0.as_str(), kind, folder, version],
                    |row| {
                        Ok(AudioPlace {
                            relative_path: parse_relative_path(0, row.get(0)?)?,
                            position_ms: numeric_conversion(1, row.get(1)?, u64::try_from)?,
                            duration_ms: row
                                .get::<_, Option<i64>>(2)?
                                .map(|value| numeric_conversion(2, value, u64::try_from))
                                .transpose()?,
                            completed: row.get(3)?,
                            updated_at: row.get(4)?,
                        })
                    },
                )
                .optional()
        })
        .map_err(MediaError::persistence)
    }

    fn read_audio_list(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<RelativePath>, MediaError> {
        self.with_connection(|connection| {
            connection
                .prepare_cached(
                    "SELECT relative_path FROM library_audio_list
                     WHERE installation_id = ?1
                     ORDER BY position",
                )?
                .query_map([installation_id.0.as_str()], |row| {
                    parse_relative_path(0, row.get(0)?)
                })?
                .collect()
        })
        .map_err(MediaError::persistence)
    }

    fn save_audio_list(
        &self,
        installation_id: &InstallationId,
        paths: &[RelativePath],
    ) -> Result<(), MediaError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            transaction
                .prepare_cached("DELETE FROM library_audio_list WHERE installation_id = ?1")?
                .execute([installation_id.0.as_str()])?;
            for (position, path) in (0_i64..).zip(paths) {
                transaction
                    .prepare_cached(
                        "INSERT INTO library_audio_list (installation_id, position, relative_path)
                         VALUES (?1, ?2, ?3)",
                    )?
                    .execute(params![installation_id.0.as_str(), position, path.as_str()])?;
            }
            transaction.commit()
        })
        .map_err(MediaError::persistence)
    }

    fn replace_media_session_items(&self, session: &MediaSession) -> Result<(), MediaError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            transaction
                .prepare_cached("DELETE FROM library_media_session_item WHERE session_id = ?1")?
                .execute([session.id.0.as_str()])?;
            insert_items(&transaction, session)?;
            transaction.commit()
        })
        .map_err(MediaError::persistence)
    }

    fn switch_audio_source(&self, change: &AudioSourceChange) -> Result<(), MediaError> {
        let AudioSourceChange {
            ended,
            left,
            opened,
            source,
        } = change;
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            if let Some(ended) = ended {
                update_session(&transaction, ended)?;
            }
            if let Some((source, place)) = left {
                write_audio_place(&transaction, &opened.installation_id, source, place)?;
            }
            if let Some(source) = source {
                write_audio_source(
                    &transaction,
                    &opened.installation_id,
                    source,
                    &opened.opened_at,
                )?;
            }
            create_session(&transaction, opened)?;
            transaction.commit()
        })
        .map_err(MediaError::persistence)
    }

    fn interrupt_open_media_sessions(
        &self,
        interrupted_at: &str,
        reason: &str,
    ) -> Result<u64, MediaError> {
        self.with_connection(|connection| {
            connection
                .prepare_cached(
                    "UPDATE library_media_session
                     SET status = 'interrupted', updated_at = ?1, ended_at = ?1, error = ?2
                     WHERE status IN ('active', 'paused')",
                )?
                .execute(params![interrupted_at, reason])
                .map(|count| count as u64)
        })
        .map_err(MediaError::persistence)
    }
}

fn create_session(transaction: &Transaction<'_>, session: &MediaSession) -> rusqlite::Result<()> {
    insert_session(transaction, session)?;
    insert_items(transaction, session)?;
    upsert_resume(transaction, session)?;
    upsert_queue_state(transaction, session)
}

fn insert_items(transaction: &Transaction<'_>, session: &MediaSession) -> rusqlite::Result<()> {
    for (position, item) in (0_i64..).zip(&session.items) {
        transaction
            .prepare_cached(
                "INSERT INTO library_media_session_item
                 (session_id, ordinal, installation_id, work_code, relative_path, media_type,
                  size_bytes, disc_number, track_number, bonus, position)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )?
            .execute(params![
                session.id.0.as_str(),
                i64::from(item.ordinal),
                item.installation_id.0.as_str(),
                item.work_code.as_deref(),
                item.relative_path.as_str(),
                media_type(item.media_type),
                optional_u64(item.size_bytes)?,
                item.disc_number.map(i64::from),
                item.track_number.map(i64::from),
                item.bonus,
                position,
            ])?;
    }
    Ok(())
}

fn update_session(transaction: &Transaction<'_>, session: &MediaSession) -> rusqlite::Result<()> {
    let changed = transaction
        .prepare_cached(
            "UPDATE library_media_session
             SET status = ?2,
                 repeat_mode = ?3,
                 shuffle_enabled = ?4,
                 current_item_ordinal = ?5,
                 position_ms = ?6,
                 duration_ms = ?7,
                 completed = ?8,
                 updated_at = ?9,
                 ended_at = ?10,
                 error = ?11
             WHERE session_id = ?1",
        )?
        .execute(params![
            session.id.0.as_str(),
            session_status(session.status),
            repeat_mode(session.repeat_mode),
            session.shuffle,
            i64::from(session.progress.item_ordinal),
            required_u64(session.progress.position_ms)?,
            optional_u64(session.progress.duration_ms)?,
            session.progress.completed,
            session.updated_at.as_str(),
            session.ended_at.as_deref(),
            session.error.as_deref(),
        ])?;
    if changed == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    upsert_resume(transaction, session)?;
    upsert_queue_state(transaction, session)
}

fn write_audio_source(
    connection: &Connection,
    installation_id: &InstallationId,
    source: &AudioSource,
    chosen_at: &str,
) -> rusqlite::Result<()> {
    if *source == AudioSource::Automatic {
        connection
            .prepare_cached("DELETE FROM library_audio_choice WHERE installation_id = ?1")?
            .execute([installation_id.0.as_str()])?;
        return Ok(());
    }
    let (kind, folder, version) = source_columns(source);
    connection
        .prepare_cached(
            "INSERT INTO library_audio_choice (installation_id, source, folder, version, chosen_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(installation_id) DO UPDATE SET
                 source = excluded.source,
                 folder = excluded.folder,
                 version = excluded.version,
                 chosen_at = excluded.chosen_at",
        )?
        .execute(params![
            installation_id.0.as_str(),
            kind,
            folder,
            version,
            chosen_at
        ])?;
    Ok(())
}

fn write_audio_place(
    connection: &Connection,
    installation_id: &InstallationId,
    source: &AudioSource,
    place: &AudioPlace,
) -> rusqlite::Result<()> {
    let (kind, folder, version) = source_columns(source);
    connection
        .prepare_cached(
            "INSERT OR REPLACE INTO library_audio_place
             (installation_id, source, folder, version, relative_path, position_ms,
              duration_ms, completed, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )?
        .execute(params![
            installation_id.0.as_str(),
            kind,
            folder,
            version,
            place.relative_path.as_str(),
            required_u64(place.position_ms)?,
            optional_u64(place.duration_ms)?,
            place.completed,
            place.updated_at.as_str(),
        ])?;
    Ok(())
}

/// A choice's kind, folder and version; an empty folder is the work's top
/// folder.
fn source_columns(source: &AudioSource) -> (&'static str, &str, String) {
    match source {
        // Tracks played once are never written.
        AudioSource::Automatic | AudioSource::Picked(_) => ("automatic", "", String::new()),
        AudioSource::List => ("list", "", String::new()),
        AudioSource::Version(version) => {
            let folder = version.folder.as_ref().map_or("", RelativePath::as_str);
            let kind = match (version.plain, version.trial) {
                (false, false) => "",
                (true, false) => "plain",
                (false, true) => "trial",
                (true, true) => "plain trial",
            };
            let version = format!("{}/{kind}/{}", version.format, version.quality);
            ("version", folder, version)
        }
        AudioSource::TopFolder => ("folder", "", String::new()),
        AudioSource::Folder(folder) => ("folder", folder.as_str(), String::new()),
    }
}

fn parse_version(
    (folder_column, folder): (usize, String),
    (column, value): (usize, &str),
) -> rusqlite::Result<AudioVersion> {
    let folder = (!folder.is_empty())
        .then(|| parse_relative_path(folder_column, folder))
        .transpose()?;
    let mut parts = value.splitn(3, '/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(format), Some(kind @ ("" | "plain" | "trial" | "plain trial")), Some(quality)) => {
            Ok(AudioVersion {
                folder,
                format: format.to_owned(),
                plain: kind.starts_with("plain"),
                quality: quality.to_owned(),
                trial: kind.ends_with("trial"),
            })
        }
        _ => Err(rusqlite::Error::FromSqlConversionFailure(
            column,
            Type::Text,
            format!("not a version of a work's audio: {value}").into(),
        )),
    }
}

fn insert_session(transaction: &Transaction<'_>, session: &MediaSession) -> rusqlite::Result<()> {
    transaction.execute(
        &format!(
            "INSERT INTO library_media_session ({SESSION_COLUMNS})
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)"
        ),
        params![
            session.id.0.as_str(),
            session_kind(session.kind),
            session.installation_id.0.as_str(),
            action_kind(session.action),
            session_status(session.status),
            repeat_mode(session.repeat_mode),
            session.shuffle,
            i64::from(session.progress.item_ordinal),
            required_u64(session.progress.position_ms)?,
            optional_u64(session.progress.duration_ms)?,
            session.progress.completed,
            session.opened_at.as_str(),
            session.updated_at.as_str(),
            session.ended_at.as_deref(),
            session.error.as_deref(),
        ],
    )?;
    Ok(())
}

fn upsert_resume(transaction: &Transaction<'_>, session: &MediaSession) -> rusqlite::Result<()> {
    let item = session
        .items
        .iter()
        .find(|item| item.ordinal == session.progress.item_ordinal)
        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    transaction.prepare_cached("INSERT INTO library_media_resume
         (installation_id, action_kind, relative_path, position_ms, duration_ms, completed, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(installation_id, action_kind) DO UPDATE SET
             relative_path = excluded.relative_path,
             position_ms = excluded.position_ms,
             duration_ms = excluded.duration_ms,
             completed = excluded.completed,
             updated_at = excluded.updated_at")?.execute(
        params![
            item.installation_id.0.as_str(),
            action_kind(session.action),
            item.relative_path.as_str(),
            required_u64(session.progress.position_ms)?,
            optional_u64(session.progress.duration_ms)?,
            session.progress.completed,
            session.progress.updated_at.as_str(),
        ],
    )?;
    Ok(())
}

fn upsert_queue_state(
    transaction: &Transaction<'_>,
    session: &MediaSession,
) -> rusqlite::Result<()> {
    let item = session
        .items
        .iter()
        .find(|item| item.ordinal == session.progress.item_ordinal)
        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    let installation_id =
        (session.kind == MediaSessionKind::Work).then_some(session.installation_id.0.as_str());
    let scope_key = queue_scope_key(session.kind, Some(&session.installation_id))
        .map_err(|error| rusqlite::Error::InvalidParameterName(error.to_string()))?;
    transaction
        .prepare_cached(
            "INSERT INTO library_media_queue_state
         (scope_key, session_kind, installation_id, current_installation_id,
          current_relative_path, position_ms, duration_ms, completed, repeat_mode,
          shuffle_enabled, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(scope_key) DO UPDATE SET
             current_installation_id = excluded.current_installation_id,
             current_relative_path = excluded.current_relative_path,
             position_ms = excluded.position_ms,
             duration_ms = excluded.duration_ms,
             completed = excluded.completed,
             repeat_mode = excluded.repeat_mode,
             shuffle_enabled = excluded.shuffle_enabled,
             updated_at = excluded.updated_at",
        )?
        .execute(params![
            scope_key,
            session_kind(session.kind),
            installation_id,
            item.installation_id.0.as_str(),
            item.relative_path.as_str(),
            required_u64(session.progress.position_ms)?,
            optional_u64(session.progress.duration_ms)?,
            session.progress.completed,
            repeat_mode(session.repeat_mode),
            session.shuffle,
            session.progress.updated_at.as_str(),
        ])?;
    Ok(())
}

fn read_session(
    connection: &Connection,
    session_id: &str,
) -> rusqlite::Result<Option<MediaSession>> {
    let stored = connection
        .prepare_cached(&format!(
            "SELECT {SESSION_COLUMNS}
                 FROM library_media_session
                 WHERE session_id = ?1"
        ))?
        .query_row([session_id], stored_session_from_row)
        .optional()?;
    let Some(stored) = stored else {
        return Ok(None);
    };
    let mut statement = connection.prepare_cached(
        "SELECT ordinal, installation_id, work_code, relative_path, media_type, size_bytes,
                disc_number, track_number, bonus
         FROM library_media_session_item
         WHERE session_id = ?1
         ORDER BY position, ordinal",
    )?;
    let items = statement
        .query_map([session_id], session_item_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Some(MediaSession {
        id: stored.id,
        kind: stored.kind,
        installation_id: stored.installation_id,
        action: stored.action,
        status: stored.status,
        repeat_mode: stored.repeat_mode,
        shuffle: stored.shuffle,
        items,
        progress: stored.progress,
        opened_at: stored.opened_at,
        updated_at: stored.updated_at,
        ended_at: stored.ended_at,
        error: stored.error,
    }))
}

struct StoredSession {
    id: MediaSessionId,
    kind: MediaSessionKind,
    installation_id: InstallationId,
    action: LaunchActionKind,
    status: MediaSessionStatus,
    repeat_mode: MediaRepeatMode,
    shuffle: bool,
    progress: MediaProgress,
    opened_at: String,
    updated_at: String,
    ended_at: Option<String>,
    error: Option<String>,
}

fn stored_session_from_row(row: &Row<'_>) -> rusqlite::Result<StoredSession> {
    let updated_at = row.get::<_, String>(12)?;
    Ok(StoredSession {
        id: MediaSessionId(row.get(0)?),
        kind: parse_session_kind(1, &row.get::<_, String>(1)?)?,
        installation_id: InstallationId(row.get(2)?),
        action: parse_action(3, &row.get::<_, String>(3)?)?,
        status: parse_session_status(4, &row.get::<_, String>(4)?)?,
        repeat_mode: parse_repeat_mode(5, &row.get::<_, String>(5)?)?,
        shuffle: row.get(6)?,
        progress: MediaProgress {
            item_ordinal: numeric_conversion(7, row.get(7)?, u32::try_from)?,
            position_ms: numeric_conversion(8, row.get(8)?, u64::try_from)?,
            duration_ms: row
                .get::<_, Option<i64>>(9)?
                .map(|value| numeric_conversion(9, value, u64::try_from))
                .transpose()?,
            completed: row.get(10)?,
            updated_at: updated_at.clone(),
        },
        opened_at: row.get(11)?,
        updated_at,
        ended_at: row.get(13)?,
        error: row.get(14)?,
    })
}

fn session_item_from_row(row: &Row<'_>) -> rusqlite::Result<MediaSessionItem> {
    Ok(MediaSessionItem {
        ordinal: numeric_conversion(0, row.get(0)?, u32::try_from)?,
        installation_id: InstallationId(row.get(1)?),
        work_code: row.get(2)?,
        relative_path: parse_relative_path(3, row.get(3)?)?,
        media_type: parse_media_type(4, &row.get::<_, String>(4)?)?,
        size_bytes: row
            .get::<_, Option<i64>>(5)?
            .map(|value| numeric_conversion(5, value, u64::try_from))
            .transpose()?,
        disc_number: row
            .get::<_, Option<i64>>(6)?
            .map(|value| numeric_conversion(6, value, u32::try_from))
            .transpose()?,
        track_number: row
            .get::<_, Option<i64>>(7)?
            .map(|value| numeric_conversion(7, value, u32::try_from))
            .transpose()?,
        bonus: row.get(8)?,
    })
}

fn queue_state_from_row(row: &Row<'_>) -> rusqlite::Result<MediaQueueState> {
    Ok(MediaQueueState {
        kind: parse_session_kind(0, &row.get::<_, String>(0)?)?,
        installation_id: row.get::<_, Option<String>>(1)?.map(InstallationId),
        current_installation_id: InstallationId(row.get(2)?),
        current_relative_path: parse_relative_path(3, row.get(3)?)?,
        position_ms: numeric_conversion(4, row.get(4)?, u64::try_from)?,
        duration_ms: row
            .get::<_, Option<i64>>(5)?
            .map(|value| numeric_conversion(5, value, u64::try_from))
            .transpose()?,
        completed: row.get(6)?,
        repeat_mode: parse_repeat_mode(7, &row.get::<_, String>(7)?)?,
        shuffle: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

pub(crate) fn resume_from_row(row: &Row<'_>) -> rusqlite::Result<MediaResume> {
    Ok(MediaResume {
        installation_id: InstallationId(row.get(0)?),
        action: parse_action(1, &row.get::<_, String>(1)?)?,
        relative_path: parse_relative_path(2, row.get(2)?)?,
        position_ms: numeric_conversion(3, row.get(3)?, u64::try_from)?,
        duration_ms: row
            .get::<_, Option<i64>>(4)?
            .map(|value| numeric_conversion(4, value, u64::try_from))
            .transpose()?,
        completed: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

pub(crate) fn parse_relative_path(column: usize, value: String) -> rusqlite::Result<RelativePath> {
    RelativePath::parse(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(error))
    })
}

pub(crate) fn required_u64(value: u64) -> rusqlite::Result<i64> {
    i64::try_from(value).map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
}

fn optional_u64(value: Option<u64>) -> rusqlite::Result<Option<i64>> {
    value.map(required_u64).transpose()
}

pub(crate) fn numeric_conversion<T>(
    column: usize,
    value: i64,
    convert: impl FnOnce(i64) -> Result<T, std::num::TryFromIntError>,
) -> rusqlite::Result<T> {
    convert(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(column, Type::Integer, Box::new(error))
    })
}

fn session_status(value: MediaSessionStatus) -> &'static str {
    match value {
        MediaSessionStatus::Active => "active",
        MediaSessionStatus::Paused => "paused",
        MediaSessionStatus::Completed => "completed",
        MediaSessionStatus::Closed => "closed",
        MediaSessionStatus::Interrupted => "interrupted",
        MediaSessionStatus::Failed => "failed",
    }
}

fn session_kind(value: MediaSessionKind) -> &'static str {
    match value {
        MediaSessionKind::Work => "work",
        MediaSessionKind::PersonalizedVoice => "personalized_voice",
    }
}

fn parse_session_kind(column: usize, value: &str) -> rusqlite::Result<MediaSessionKind> {
    match value {
        "work" => Ok(MediaSessionKind::Work),
        "personalized_voice" => Ok(MediaSessionKind::PersonalizedVoice),
        _ => invalid_text(column, format!("unknown media session kind: {value}")),
    }
}

fn repeat_mode(value: MediaRepeatMode) -> &'static str {
    match value {
        MediaRepeatMode::Off => "off",
        MediaRepeatMode::All => "all",
        MediaRepeatMode::One => "one",
    }
}

fn parse_repeat_mode(column: usize, value: &str) -> rusqlite::Result<MediaRepeatMode> {
    match value {
        "off" => Ok(MediaRepeatMode::Off),
        "all" => Ok(MediaRepeatMode::All),
        "one" => Ok(MediaRepeatMode::One),
        _ => invalid_text(column, format!("unknown media repeat mode: {value}")),
    }
}

fn queue_scope_key(
    kind: MediaSessionKind,
    installation_id: Option<&InstallationId>,
) -> Result<String, MediaError> {
    match kind {
        MediaSessionKind::Work => installation_id
            .map(|installation_id| format!("work:{}", installation_id.0))
            .ok_or(MediaError::InvalidRequest("queue installation ID")),
        MediaSessionKind::PersonalizedVoice => Ok("personalized_voice".to_owned()),
    }
}

fn parse_session_status(column: usize, value: &str) -> rusqlite::Result<MediaSessionStatus> {
    match value {
        "active" => Ok(MediaSessionStatus::Active),
        "paused" => Ok(MediaSessionStatus::Paused),
        "completed" => Ok(MediaSessionStatus::Completed),
        "closed" => Ok(MediaSessionStatus::Closed),
        "interrupted" => Ok(MediaSessionStatus::Interrupted),
        "failed" => Ok(MediaSessionStatus::Failed),
        _ => invalid_text(column, format!("unknown media session status: {value}")),
    }
}

fn invalid_text<T>(column: usize, message: String) -> rusqlite::Result<T> {
    Err(rusqlite::Error::FromSqlConversionFailure(
        column,
        Type::Text,
        Box::new(io::Error::new(io::ErrorKind::InvalidData, message)),
    ))
}

#[cfg(test)]
mod tests {
    use dla_application::{
        installation::InstallationStore, maintenance::InstalledPathStore, media::MediaSessionStore,
    };
    use dla_domain::installation::{
        Installation, InstallationDetection, InstallationOverrides, InstallationPlatform,
        InstallationStatus, MediaType,
    };
    use rusqlite_migration::Migrations;
    use tempfile::tempdir;

    use super::*;
    use crate::{database, library::LIBRARY_MIGRATION_LIST};

    fn session_fixture(store: &SqliteLibraryStore) -> MediaSession {
        let installation_id = InstallationId("installation-media".to_owned());
        store
            .create(&Installation {
                id: installation_id.clone(),
                scan_root_id: None,
                root_path: "/synthetic/audio".to_owned(),
                platform: InstallationPlatform::Linux,
                status: InstallationStatus::NeedsReview,
                detection: InstallationDetection {
                    source_scan_session_id: None,
                    catalog_identity: None,
                    suggested_status: InstallationStatus::NeedsReview,
                    content_items: vec![],
                    launch_candidates: vec![],
                    package_inspection: None,
                },
                overrides: InstallationOverrides {
                    reviewed_at: Some("2026-08-09T00:00:00Z".to_owned()),
                    ..InstallationOverrides::default()
                },
                discovered_at: "2026-08-09T00:00:00Z".to_owned(),
                updated_at: "2026-08-09T00:00:00Z".to_owned(),
            })
            .expect("installation");
        MediaSession {
            id: MediaSessionId("media-1".to_owned()),
            kind: MediaSessionKind::Work,
            installation_id,
            action: LaunchActionKind::PlayAudio,
            status: MediaSessionStatus::Active,
            repeat_mode: MediaRepeatMode::Off,
            shuffle: false,
            items: vec![MediaSessionItem {
                ordinal: 0,
                installation_id: InstallationId("installation-media".to_owned()),
                work_code: Some("RJMEDIA".to_owned()),
                relative_path: RelativePath::parse("disc/track01.flac").expect("path"),
                media_type: MediaType::Audio,
                size_bytes: Some(1024),
                disc_number: Some(1),
                track_number: Some(1),
                bonus: false,
            }],
            progress: MediaProgress {
                item_ordinal: 0,
                position_ms: 0,
                duration_ms: None,
                completed: false,
                updated_at: "2026-08-09T00:01:00Z".to_owned(),
            },
            opened_at: "2026-08-09T00:01:00Z".to_owned(),
            updated_at: "2026-08-09T00:01:00Z".to_owned(),
            ended_at: None,
            error: None,
        }
    }

    #[test]
    fn media_session_round_trips_and_updates_resume() {
        let directory = tempdir().expect("temporary directory");
        let database_path = directory.path().join("library.sqlite");
        let store = SqliteLibraryStore::open(&database_path).expect("library store");
        let mut session = session_fixture(&store);
        store
            .create_media_session(&session)
            .expect("create session");
        session.status = MediaSessionStatus::Paused;
        session.repeat_mode = MediaRepeatMode::All;
        session.shuffle = true;
        session.progress.position_ms = 42_000;
        session.progress.duration_ms = Some(180_000);
        session.progress.updated_at = "2026-08-09T00:02:00Z".to_owned();
        session.updated_at = session.progress.updated_at.clone();
        store.save_media_session(&session).expect("save session");

        assert_eq!(
            store.read_media_session(&session.id).expect("read session"),
            Some(session.clone())
        );
        let resume = store
            .read_media_resume(&session.installation_id, session.action)
            .expect("read resume")
            .expect("resume");
        assert_eq!(resume.position_ms, 42_000);
        assert_eq!(resume.duration_ms, Some(180_000));
        assert_eq!(resume.relative_path.as_str(), "disc/track01.flac");
        let queue = store
            .read_media_queue_state(MediaSessionKind::Work, Some(&session.installation_id))
            .expect("read queue")
            .expect("queue state");
        assert_eq!(queue.position_ms, 42_000);
        assert_eq!(queue.current_relative_path.as_str(), "disc/track01.flac");
        assert_eq!(queue.repeat_mode, MediaRepeatMode::All);
        assert!(queue.shuffle);

        drop(store);
        let reopened = SqliteLibraryStore::open(&database_path).expect("reopened library store");
        let restored = reopened
            .read_media_queue_state(MediaSessionKind::Work, Some(&session.installation_id))
            .expect("read restored queue")
            .expect("restored queue state");
        assert_eq!(restored.position_ms, 42_000);
        assert_eq!(restored.repeat_mode, MediaRepeatMode::All);
        assert!(restored.shuffle);
    }

    fn folder(path: &str) -> AudioSource {
        AudioSource::Folder(RelativePath::parse(path).expect("folder"))
    }

    fn replacement(open: &MediaSession) -> (MediaSession, MediaSession) {
        let at = "2026-12-21T00:00:00Z".to_owned();
        let mut ended = open.clone();
        ended.status = MediaSessionStatus::Closed;
        ended.updated_at = at.clone();
        ended.progress.updated_at = at.clone();
        ended.ended_at = Some(at.clone());
        let mut opened = open.clone();
        opened.id = MediaSessionId("media-2".to_owned());
        opened.items[0].relative_path = RelativePath::parse("wav/track01.wav").expect("path");
        opened.opened_at = at.clone();
        opened.updated_at = at.clone();
        opened.progress.updated_at = at;
        (ended, opened)
    }

    #[test]
    fn a_change_of_source_ends_the_open_session_and_keeps_the_choice_together() {
        let directory = tempdir().expect("temporary directory");
        let store = SqliteLibraryStore::open(&directory.path().join("library.sqlite"))
            .expect("library store");
        let open = session_fixture(&store);
        store.create_media_session(&open).expect("open session");
        let (ended, opened) = replacement(&open);

        store
            .switch_audio_source(&change(Some(&ended), &opened, folder("wav")))
            .expect("change of source");

        let work = &open.installation_id;
        assert_eq!(
            store.read_media_session(&open.id).expect("ended session"),
            Some(ended)
        );
        assert_eq!(
            store.read_open_media_session(work).expect("open session"),
            Some(opened.clone())
        );
        assert_eq!(
            store.read_audio_source(work).expect("choice"),
            folder("wav")
        );

        // The session that plays is not ended first: nothing is written.
        let mut third = opened.clone();
        third.id = MediaSessionId("media-3".to_owned());
        store
            .switch_audio_source(&change(None, &third, AudioSource::TopFolder))
            .expect_err("two open sessions of one work");
        assert_eq!(
            store.read_audio_source(work).expect("choice"),
            folder("wav")
        );
        assert_eq!(
            store.read_open_media_session(work).expect("open session"),
            Some(opened)
        );
    }

    fn change(
        ended: Option<&MediaSession>,
        opened: &MediaSession,
        source: AudioSource,
    ) -> AudioSourceChange {
        AudioSourceChange {
            ended: ended.cloned(),
            left: None,
            opened: opened.clone(),
            source: Some(source),
        }
    }

    fn version(format: &str, plain: bool, quality: &str) -> AudioSource {
        AudioSource::Version(AudioVersion {
            folder: None,
            format: format.to_owned(),
            plain,
            quality: quality.to_owned(),
            trial: false,
        })
    }

    fn trial_in(folder: &str) -> AudioSource {
        AudioSource::Version(AudioVersion {
            folder: Some(RelativePath::parse(folder).expect("folder")),
            format: "mp3".to_owned(),
            plain: false,
            quality: String::new(),
            trial: true,
        })
    }

    #[test]
    fn a_players_list_keeps_its_order_and_goes_with_its_work() {
        let directory = tempdir().expect("temporary directory");
        let store = SqliteLibraryStore::open(&directory.path().join("library.sqlite"))
            .expect("library store");
        let work = session_fixture(&store).installation_id;
        let list = |paths: &[&str]| {
            paths
                .iter()
                .map(|path| RelativePath::parse(*path).expect("path"))
                .collect::<Vec<_>>()
        };
        let read = || store.read_audio_list(&work).expect("list");
        assert!(read().is_empty());

        for paths in [
            list(&["wav/05.wav", "mp3/01.mp3", "mp3/02.mp3"]),
            list(&["mp3/02.mp3", "wav/05.wav"]),
        ] {
            store.save_audio_list(&work, &paths).expect("save list");
            assert_eq!(read(), paths);
        }
        store
            .save_audio_list(&work, &list(&["a.mp3", "a.mp3"]))
            .expect_err("a track twice");
        store
            .rename_paths(&work, &|path| {
                path.starts_with("wav/")
                    .then(|| path.replace("wav/", "WAV/"))
            })
            .expect("rename");
        assert_eq!(read(), list(&["mp3/02.mp3", "WAV/05.wav"]));

        store
            .with_connection(|connection| {
                connection.execute(
                    "DELETE FROM library_installation WHERE installation_id = ?1",
                    [work.0.as_str()],
                )
            })
            .expect("remove the work");
        assert!(read().is_empty());
    }

    #[test]
    fn the_tracks_of_a_session_keep_a_new_order() {
        let directory = tempdir().expect("temporary directory");
        let store = SqliteLibraryStore::open(&directory.path().join("library.sqlite"))
            .expect("library store");
        let mut session = session_fixture(&store);
        store.create_media_session(&session).expect("open session");
        let mut added = session.items[0].clone();
        added.ordinal = 7;
        added.relative_path = RelativePath::parse("wav/05.wav").expect("path");
        session.items.insert(0, added);

        store
            .replace_media_session_items(&session)
            .expect("new tracks");

        assert_eq!(
            store.read_media_session(&session.id).expect("session"),
            Some(session)
        );
    }

    #[test]
    fn a_library_from_before_0046_keeps_its_choice_and_places() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("library.sqlite");
        let work = {
            let store = SqliteLibraryStore::open(&path).expect("library store");
            let open = session_fixture(&store);
            store.create_media_session(&open).expect("open session");
            store
                .with_connection(|connection| {
                    connection.execute_batch(
                        "DROP TABLE library_installation_size;
                         DROP TABLE library_addon_layer_file;
                         DROP TABLE library_addon_layer;
                         DROP TABLE library_subtitle_word;
                         DROP TABLE library_subtitle_correction;
                         DROP TABLE library_audio_list;
                         DROP TABLE library_audio_choice;
                         DROP TABLE library_audio_place;
                         ALTER TABLE library_media_session_item DROP COLUMN position;",
                    )?;
                    connection.execute_batch(include_str!(
                        "../migrations/library/0044_add_audio_choice.sql"
                    ))?;
                    connection.execute_batch(include_str!(
                        "../migrations/library/0045_add_audio_places.sql"
                    ))?;
                    connection.execute(
                        "INSERT INTO library_audio_choice VALUES (?1, '', 'then', 'version', 'wav//')",
                        [open.installation_id.0.as_str()],
                    )?;
                    for (source, track) in [("automatic", "mp3/02.mp3"), ("bonus", "talk.mp3")] {
                        connection.execute(
                            "INSERT INTO library_audio_place
                             VALUES (?1, ?2, '', '', ?3, 4000, NULL, 0, 'then')",
                            [open.installation_id.0.as_str(), source, track],
                        )?;
                    }
                    connection.pragma_update(None, "user_version", 28)
                })
                .expect("back to version 28");
            open.installation_id
        };

        let upgraded = SqliteLibraryStore::open(&path).expect("upgraded library");

        assert_eq!(
            upgraded.read_audio_source(&work).expect("choice"),
            version("wav", false, "")
        );
        assert_eq!(
            upgraded
                .read_audio_place(&work, &AudioSource::Automatic)
                .expect("place")
                .map(|place| (place.relative_path.as_str().to_owned(), place.position_ms)),
            Some(("mp3/02.mp3".to_owned(), 4_000))
        );
        assert!(
            upgraded
                .read_open_media_session(&work)
                .expect("session")
                .is_some()
        );
        assert!(upgraded.read_audio_list(&work).expect("list").is_empty());
        upgraded
            .save_audio_source(&work, &AudioSource::List, "now")
            .expect("the list as the choice");
    }

    #[test]
    fn each_choice_of_audio_keeps_a_place_of_its_own() {
        let directory = tempdir().expect("temporary directory");
        let store = SqliteLibraryStore::open(&directory.path().join("library.sqlite"))
            .expect("library store");
        let mut session = session_fixture(&store);
        let work = session.installation_id.clone();
        let place = |path: &str, position_ms| AudioPlace {
            relative_path: RelativePath::parse(path).expect("path"),
            position_ms,
            duration_ms: Some(300_000),
            completed: position_ms == 300_000,
            updated_at: "2026-12-22T00:00:00Z".to_owned(),
        };
        let places = [
            (AudioSource::Automatic, place("mp3/02.mp3", 42_000)),
            (AudioSource::List, place("bonus/talk.mp3", 300_000)),
            (version("wav", false, ""), place("wav/01.wav", 1)),
            (version("wav", true, ""), place("wav plain/01.wav", 2)),
            (AudioSource::TopFolder, place("intro.mp3", 3)),
            (folder("wav"), place("wav/02.wav", 4)),
            (trial_in("wav"), place("wav/sample.wav", 5)),
            (AudioSource::Automatic, place("mp3/01.mp3", 7_000)),
        ];
        for (number, (source, place)) in places.iter().enumerate() {
            let ended = MediaSession {
                status: MediaSessionStatus::Closed,
                ended_at: Some("2026-12-22T00:00:00Z".to_owned()),
                ..session.clone()
            };
            session.id = MediaSessionId(format!("place-{number}"));
            store
                .switch_audio_source(&AudioSourceChange {
                    ended: (number > 0).then_some(ended),
                    left: Some((source.clone(), place.clone())),
                    opened: session.clone(),
                    source: Some(AudioSource::Automatic),
                })
                .expect("change of source");
        }

        for (source, place) in &places[1..] {
            assert_eq!(
                store.read_audio_place(&work, source).expect("place"),
                Some(place.clone()),
                "{source:?}"
            );
        }
        for source in [
            trial_in("mp3"),
            folder("mp3"),
            version("wav", false, "96khz"),
        ] {
            assert_eq!(store.read_audio_place(&work, &source).expect("place"), None);
        }

        store
            .rename_paths(&work, &|path| {
                path.starts_with("wav/")
                    .then(|| path.replace("wav/", "WAV/"))
                    .or_else(|| (path == "wav").then(|| "WAV".to_owned()))
            })
            .expect("rename");
        assert_eq!(
            store
                .read_audio_place(&work, &folder("WAV"))
                .expect("place")
                .map(|place| place.relative_path.as_str().to_owned()),
            Some("WAV/02.wav".to_owned())
        );
        assert!(
            store
                .read_audio_place(&work, &trial_in("WAV"))
                .expect("place")
                .is_some()
        );
    }

    #[test]
    fn a_library_from_before_0045_keeps_its_chosen_folder_and_places() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("library.sqlite");
        let (open, queue) = {
            let store = SqliteLibraryStore::open(&path).expect("library store");
            let mut open = session_fixture(&store);
            store.create_media_session(&open).expect("open session");
            open.progress.position_ms = 42_000;
            store.save_media_session(&open).expect("saved place");
            let work = &open.installation_id;
            store
                .save_audio_source(work, &folder("main/wav"), "2026-12-21T00:00:00Z")
                .expect("choice");
            let queue = store
                .read_media_queue_state(MediaSessionKind::Work, Some(work))
                .expect("queue");
            store
                .with_connection(|connection| {
                    connection.execute_batch(
                        "DROP TABLE library_installation_size;
                         DROP TABLE library_addon_layer_file;
                         DROP TABLE library_addon_layer;
                         DROP TABLE library_subtitle_word;
                         DROP TABLE library_subtitle_correction;
                         DROP TABLE library_audio_list;
                         DROP TABLE library_audio_place;
                         ALTER TABLE library_media_session_item DROP COLUMN position;
                         CREATE TABLE library_audio_choice_44 (
                             installation_id TEXT PRIMARY KEY
                                 REFERENCES library_installation(installation_id)
                                 ON DELETE CASCADE,
                             folder TEXT NOT NULL,
                             chosen_at TEXT NOT NULL
                         );
                         INSERT INTO library_audio_choice_44
                         SELECT installation_id, folder, chosen_at FROM library_audio_choice;
                         DROP TABLE library_audio_choice;
                         ALTER TABLE library_audio_choice_44 RENAME TO library_audio_choice;
                         PRAGMA user_version = 27;",
                    )
                })
                .expect("back to version 27");
            (open, queue)
        };
        {
            let before = Migrations::from_slice(&LIBRARY_MIGRATION_LIST[..27]);
            database::open(&path, &before).expect("a library of version 27");
        }

        let upgraded = SqliteLibraryStore::open(&path).expect("upgraded library");
        let work = &open.installation_id;
        assert_eq!(
            upgraded.read_audio_source(work).expect("choice"),
            folder("main/wav")
        );
        assert_eq!(
            upgraded.read_open_media_session(work).expect("session"),
            Some(open.clone())
        );
        assert_eq!(
            upgraded
                .read_media_queue_state(MediaSessionKind::Work, Some(work))
                .expect("queue"),
            queue
        );
        assert_eq!(
            upgraded
                .read_audio_place(work, &AudioSource::Automatic)
                .expect("place"),
            None
        );
    }

    #[test]
    fn a_choice_of_audio_is_replaced_dropped_and_goes_with_its_work() {
        let directory = tempdir().expect("temporary directory");
        let store = SqliteLibraryStore::open(&directory.path().join("library.sqlite"))
            .expect("library store");
        let work = session_fixture(&store).installation_id;
        let read = || store.read_audio_source(&work).expect("choice");
        assert_eq!(read(), AudioSource::Automatic);

        for source in [
            folder("main/wav"),
            AudioSource::TopFolder,
            AudioSource::Automatic,
            version("wav", true, "96khz 24bit"),
            version("mp3", false, ""),
            AudioSource::List,
            trial_in("main/mp3"),
            folder("mp3"),
        ] {
            store
                .save_audio_source(&work, &source, "2026-12-21T00:00:00Z")
                .expect("save choice");
            assert_eq!(read(), source);
        }

        store
            .with_connection(|connection| {
                connection.execute(
                    "DELETE FROM library_installation WHERE installation_id = ?1",
                    [work.0.as_str()],
                )?;
                let left = connection.query_row(
                    "SELECT count(*) FROM library_audio_choice",
                    [],
                    |row| row.get::<_, i64>(0),
                )?;
                assert_eq!(left, 0);
                Ok(())
            })
            .expect("remove the work");
    }

    #[test]
    fn a_library_from_before_0044_keeps_its_open_session_and_saved_places() {
        let directory = tempdir().expect("temporary directory");
        let path = directory.path().join("library.sqlite");
        // Written through a current store, then taken back to version 26, so
        // the rows are those a launcher of that version leaves behind.
        let (open, resume, queue) = {
            let store = SqliteLibraryStore::open(&path).expect("library store");
            let mut open = session_fixture(&store);
            store.create_media_session(&open).expect("open session");
            open.progress.position_ms = 42_000;
            open.repeat_mode = MediaRepeatMode::All;
            store.save_media_session(&open).expect("saved place");
            store
                .with_connection(|connection| {
                    connection.execute_batch(
                        "DROP TABLE library_installation_size;
                         DROP TABLE library_addon_layer_file;
                         DROP TABLE library_addon_layer;
                         DROP TABLE library_subtitle_word;
                         DROP TABLE library_subtitle_correction;
                             DROP TABLE library_audio_list;
                             DROP TABLE library_audio_place;
                             DROP TABLE library_audio_choice;
                             ALTER TABLE library_media_session_item DROP COLUMN position;
                             PRAGMA user_version = 26;",
                    )
                })
                .expect("back to version 26");
            let work = &open.installation_id;
            let resume = store
                .read_media_resume(work, open.action)
                .expect("saved place");
            let queue = store
                .read_media_queue_state(MediaSessionKind::Work, Some(work))
                .expect("queue");
            (open, resume, queue)
        };
        assert!(resume.is_some() && queue.is_some());
        {
            let before = Migrations::from_slice(&LIBRARY_MIGRATION_LIST[..26]);
            database::open(&path, &before).expect("a library of version 26");
        }

        let upgraded = SqliteLibraryStore::open(&path).expect("upgraded library");
        let work = &open.installation_id;
        assert_eq!(
            upgraded.read_open_media_session(work).expect("session"),
            Some(open.clone())
        );
        assert_eq!(
            upgraded
                .read_media_resume(work, open.action)
                .expect("saved place"),
            resume
        );
        assert_eq!(
            upgraded
                .read_media_queue_state(MediaSessionKind::Work, Some(work))
                .expect("queue"),
            queue
        );
        assert_eq!(
            upgraded.read_audio_source(work).expect("choice"),
            AudioSource::Automatic
        );
        let (ended, opened) = replacement(&open);
        upgraded
            .switch_audio_source(&change(Some(&ended), &opened, folder("wav")))
            .expect("change of source");
    }

    #[test]
    fn restart_reconciliation_preserves_progress_and_closes_open_session() {
        let directory = tempdir().expect("temporary directory");
        let store = SqliteLibraryStore::open(&directory.path().join("library.sqlite"))
            .expect("library store");
        let session = session_fixture(&store);
        store
            .create_media_session(&session)
            .expect("create session");

        assert_eq!(
            store
                .interrupt_open_media_sessions("2026-08-09T01:00:00Z", "restart")
                .expect("interrupt"),
            1
        );
        let interrupted = store
            .read_media_session(&session.id)
            .expect("read session")
            .expect("session");
        assert_eq!(interrupted.status, MediaSessionStatus::Interrupted);
        assert_eq!(interrupted.error.as_deref(), Some("restart"));
        assert_eq!(interrupted.progress.position_ms, 0);
        assert_eq!(
            store
                .read_open_media_session(&session.installation_id)
                .expect("open session"),
            None
        );
    }

    #[test]
    fn database_rejects_inconsistent_completed_session_state() {
        let directory = tempdir().expect("temporary directory");
        let store = SqliteLibraryStore::open(&directory.path().join("library.sqlite"))
            .expect("library store");
        let mut session = session_fixture(&store);
        session.status = MediaSessionStatus::Completed;
        session.ended_at = Some("2026-08-09T00:02:00Z".to_owned());

        let error = store
            .create_media_session(&session)
            .expect_err("completed status requires completed progress");

        assert!(matches!(error, MediaError::Persistence(_)));
        assert_eq!(
            store.read_media_session(&session.id).expect("read session"),
            None
        );
    }

    #[test]
    fn oversized_media_values_fail_instead_of_becoming_null() {
        let directory = tempdir().expect("temporary directory");
        let store = SqliteLibraryStore::open(&directory.path().join("library.sqlite"))
            .expect("library store");
        let mut session = session_fixture(&store);
        session.items[0].size_bytes = Some(u64::MAX);

        let error = store
            .create_media_session(&session)
            .expect_err("SQLite cannot represent an unsigned 64-bit maximum");

        assert!(matches!(error, MediaError::Persistence(_)));
        assert_eq!(
            store.read_media_session(&session.id).expect("read session"),
            None
        );
    }
}
