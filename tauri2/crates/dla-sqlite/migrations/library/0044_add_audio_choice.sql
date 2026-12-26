-- The folder of a work whose audio the player chose to play (ADR 0116): the
-- player's own state, one row per installation. An empty folder is the
-- work's top folder. No row means the launcher picks, as for every work
-- before this table.
CREATE TABLE library_audio_choice (
    installation_id TEXT PRIMARY KEY
        REFERENCES library_installation(installation_id) ON DELETE CASCADE,
    folder TEXT NOT NULL,
    chosen_at TEXT NOT NULL CHECK (length(chosen_at) > 0)
);
