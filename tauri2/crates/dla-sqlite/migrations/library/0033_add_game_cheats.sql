-- Games with the launcher's cheat script, the cheats switched on, and the
-- copy of the saves made before. A row outlives `enabled`: the copy of the
-- saves stays after cheats are turned off.
CREATE TABLE library_game_cheats (
    installation_id TEXT PRIMARY KEY
        REFERENCES library_installation(installation_id) ON DELETE CASCADE,
    engine TEXT NOT NULL,
    game_folder TEXT,
    enabled INTEGER NOT NULL,
    plugin TEXT NOT NULL,
    -- A JSON array of cheat ids.
    cheats_on TEXT NOT NULL,
    turned_on_at TEXT NOT NULL,
    saves_copied_at TEXT,
    saves_copied_files INTEGER
);

-- What the launcher added to or changed in the game's folder for the cheat
-- script; `original` is NULL for a file or folder it added.
CREATE TABLE library_game_cheats_change (
    installation_id TEXT NOT NULL
        REFERENCES library_game_cheats(installation_id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    original BLOB,
    written_sha256 TEXT,
    written_bytes INTEGER,
    PRIMARY KEY (installation_id, path)
);
