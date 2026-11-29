-- The release unpacked into a game's folder. A scan of the folder the work
-- was added from reads the archive lying there, which an update leaves
-- behind as the older release.
ALTER TABLE library_prepared_package ADD COLUMN version_day TEXT;
ALTER TABLE library_prepared_package ADD COLUMN version_number TEXT;

-- The folder of the version a game had before an update, kept until the
-- player deletes it.
CREATE TABLE library_old_version (
    installation_id TEXT NOT NULL
        REFERENCES library_installation(installation_id) ON DELETE CASCADE,
    folder TEXT NOT NULL,
    version_day TEXT,
    version_number TEXT,
    bytes INTEGER NOT NULL,
    kept_at TEXT NOT NULL,
    PRIMARY KEY (installation_id, folder)
);
