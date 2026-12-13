-- The installer a package held, when the launcher unpacked it as data while
-- preparing the package: its family, path, size and SHA-256. NULL otherwise.
ALTER TABLE library_prepared_package ADD COLUMN inner_unpack TEXT
    CHECK (
        inner_unpack IS NULL
        OR (json_valid(inner_unpack) AND json_type(inner_unpack) = 'object')
    );

-- The files that installer was unpacked into: the final tree of the
-- installation, kept apart so that reading prepared packages never carries
-- them.
CREATE TABLE library_prepared_file (
    installation_id TEXT NOT NULL REFERENCES library_installation(installation_id) ON DELETE CASCADE,
    relative_path TEXT NOT NULL CHECK (length(relative_path) > 0),
    size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
    PRIMARY KEY (installation_id, relative_path)
);
