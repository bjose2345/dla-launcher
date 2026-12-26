-- What each work's folder takes on the disk (ADR 0124): read from the folder
-- by the launcher, never by the player, and measured again when it is gone.
CREATE TABLE library_installation_size (
    installation_id TEXT PRIMARY KEY NOT NULL
        REFERENCES library_installation(installation_id) ON DELETE CASCADE,
    folder TEXT NOT NULL CHECK (length(folder) > 0),
    -- The unpacked package it was measured on; none for a work added from a folder.
    package_prepared_at TEXT,
    bytes INTEGER NOT NULL CHECK (typeof(bytes) = 'integer' AND bytes >= 0),
    files INTEGER NOT NULL CHECK (typeof(files) = 'integer' AND files >= 0),
    measured_at TEXT NOT NULL CHECK (length(measured_at) > 0),
    -- The launcher changed files in the folder since.
    changed INTEGER NOT NULL DEFAULT 0 CHECK (changed IN (0, 1))
);
