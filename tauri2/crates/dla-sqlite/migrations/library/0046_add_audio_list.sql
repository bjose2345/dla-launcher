-- The player's own list of a work's tracks (ADR 0117): his own state, in his
-- order. A file that is gone keeps its row.
CREATE TABLE library_audio_list (
    installation_id TEXT NOT NULL
        REFERENCES library_installation(installation_id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    relative_path TEXT NOT NULL CHECK (length(relative_path) > 0),
    PRIMARY KEY (installation_id, relative_path)
);

-- A session that plays the list changes with it. Its items keep their
-- ordinals, so their order is told apart; elsewhere the two are the same.
ALTER TABLE library_media_session_item
ADD COLUMN position INTEGER NOT NULL DEFAULT 0 CHECK (position >= 0);

-- The list can be the choice. The bonus tracks and the trial are chosen by
-- their folder now, and a choice of them made before is the launcher's pick.
CREATE TABLE library_audio_choice_new (
    installation_id TEXT PRIMARY KEY
        REFERENCES library_installation(installation_id) ON DELETE CASCADE,
    folder TEXT NOT NULL,
    chosen_at TEXT NOT NULL CHECK (length(chosen_at) > 0),
    source TEXT NOT NULL CHECK (source IN ('folder', 'version', 'list')),
    version TEXT NOT NULL
);
INSERT INTO library_audio_choice_new (installation_id, folder, chosen_at, source, version)
SELECT installation_id, folder, chosen_at, source, version
FROM library_audio_choice
WHERE source IN ('folder', 'version');
DROP TABLE library_audio_choice;
ALTER TABLE library_audio_choice_new RENAME TO library_audio_choice;

CREATE TABLE library_audio_place_new (
    installation_id TEXT NOT NULL
        REFERENCES library_installation(installation_id) ON DELETE CASCADE,
    source TEXT NOT NULL CHECK (source IN ('automatic', 'folder', 'version', 'list')),
    folder TEXT NOT NULL,
    version TEXT NOT NULL,
    relative_path TEXT NOT NULL CHECK (length(relative_path) > 0),
    position_ms INTEGER NOT NULL CHECK (position_ms >= 0),
    duration_ms INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0),
    completed INTEGER NOT NULL CHECK (completed IN (0, 1)),
    updated_at TEXT NOT NULL CHECK (length(updated_at) > 0),
    PRIMARY KEY (installation_id, source, folder, version)
);
INSERT INTO library_audio_place_new (
    installation_id, source, folder, version, relative_path, position_ms, duration_ms,
    completed, updated_at
)
SELECT installation_id, source, folder, version, relative_path, position_ms, duration_ms,
    completed, updated_at
FROM library_audio_place
WHERE source IN ('automatic', 'folder', 'version');
DROP TABLE library_audio_place;
ALTER TABLE library_audio_place_new RENAME TO library_audio_place;
