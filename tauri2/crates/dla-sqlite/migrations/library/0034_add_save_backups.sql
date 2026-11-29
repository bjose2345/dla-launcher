-- Copies of a game's saves in the launcher's own folder. `kept` ones stay
-- until the player deletes them; of the others only the newest of each
-- reason stay.
CREATE TABLE library_save_backup (
    installation_id TEXT NOT NULL
        REFERENCES library_installation(installation_id) ON DELETE CASCADE,
    backup_id TEXT NOT NULL,
    made_at TEXT NOT NULL,
    reason TEXT NOT NULL,
    label TEXT NOT NULL,
    kept INTEGER NOT NULL,
    files INTEGER NOT NULL,
    bytes INTEGER NOT NULL,
    -- Of the saves copied; empty for a copy from before this table.
    fingerprint TEXT NOT NULL,
    PRIMARY KEY (installation_id, backup_id)
);

CREATE INDEX library_save_backup_newest
    ON library_save_backup (installation_id, made_at DESC);

-- A row only for a game whose saves the player told the launcher not to
-- back up after playing.
CREATE TABLE library_save_backup_off (
    installation_id TEXT PRIMARY KEY
        REFERENCES library_installation(installation_id) ON DELETE CASCADE
);

-- The copy made when cheats were turned on becomes a backup like the others.
INSERT INTO library_save_backup
    (installation_id, backup_id, made_at, reason, label, kept, files, bytes, fingerprint)
SELECT installation_id, 'BEFORECHEATS', saves_copied_at, 'before_cheats', '', 0,
       coalesce(saves_copied_files, 0), 0, ''
FROM library_game_cheats
WHERE saves_copied_at IS NOT NULL;

ALTER TABLE library_game_cheats DROP COLUMN saves_copied_at;
ALTER TABLE library_game_cheats DROP COLUMN saves_copied_files;
