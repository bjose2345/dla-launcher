-- A choice of a work's audio is a folder or a set that spans folders: a
-- version (format, with or without sound effects), the bonus tracks or the
-- trial (ADR 0116). Every choice stored before is a folder.
ALTER TABLE library_audio_choice
ADD COLUMN source TEXT NOT NULL DEFAULT 'folder'
CHECK (source IN ('folder', 'version', 'bonus', 'trial'));

ALTER TABLE library_audio_choice
ADD COLUMN version TEXT NOT NULL DEFAULT '';

-- Where the player left each set of a work's audio when he chose another.
-- The place in what plays now stays in library_media_queue_state.
CREATE TABLE library_audio_place (
    installation_id TEXT NOT NULL
        REFERENCES library_installation(installation_id) ON DELETE CASCADE,
    source TEXT NOT NULL
        CHECK (source IN ('automatic', 'folder', 'version', 'bonus', 'trial')),
    folder TEXT NOT NULL,
    version TEXT NOT NULL,
    relative_path TEXT NOT NULL CHECK (length(relative_path) > 0),
    position_ms INTEGER NOT NULL CHECK (position_ms >= 0),
    duration_ms INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0),
    completed INTEGER NOT NULL CHECK (completed IN (0, 1)),
    updated_at TEXT NOT NULL CHECK (length(updated_at) > 0),
    PRIMARY KEY (installation_id, source, folder, version)
);
