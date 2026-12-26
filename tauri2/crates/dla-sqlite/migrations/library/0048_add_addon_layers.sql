-- An add-on copied into its base game (ADR 0120), or being copied in or
-- taken out: user-owned library state. Its folder aside is
-- `.dla-addon-<operation_id>` beside the game's folder, found from the folder
-- of the moment; its path is never stored. A dropped one was in the game
-- before an update or a repair, and has no files.
CREATE TABLE library_addon_layer (
    operation_id TEXT PRIMARY KEY CHECK (length(operation_id) = 36),
    base_installation_id TEXT NOT NULL
        REFERENCES library_installation(installation_id) ON DELETE CASCADE,
    addon_installation_id TEXT
        REFERENCES library_installation(installation_id) ON DELETE SET NULL,
    addon_work_code TEXT NOT NULL CHECK (length(addon_work_code) > 0),
    position INTEGER NOT NULL CHECK (position >= 0),
    state TEXT NOT NULL CHECK (state IN ('applying', 'applied', 'undoing', 'dropped')),
    accepted TEXT NOT NULL CHECK (accepted IN
        ('replaces_nothing', 'same_in_every_version', 'same_day', 'player')),
    started_at TEXT NOT NULL,
    applied_at TEXT,
    package_prepared_at TEXT NOT NULL CHECK (length(package_prepared_at) > 0)
);

CREATE UNIQUE INDEX library_addon_layer_once
    ON library_addon_layer (base_installation_id, addon_work_code)
    WHERE state <> 'dropped';
CREATE INDEX library_addon_layer_addon
    ON library_addon_layer (addon_installation_id);

-- Every path of the add-on in the game, from the game's root, in the order
-- it went in, with its path in the add-on. A replaced original is kept as
-- `old/<slot>` in the folder aside. A `same` file was there already with the
-- add-on's content; its slot is where the original goes when the add-on that
-- wrote the file leaves first.
CREATE TABLE library_addon_layer_file (
    operation_id TEXT NOT NULL
        REFERENCES library_addon_layer(operation_id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    relative_path TEXT NOT NULL CHECK (length(relative_path) > 0),
    addon_path TEXT CHECK (addon_path IS NULL OR length(addon_path) > 0),
    change TEXT NOT NULL CHECK (change IN ('folder', 'added', 'replaced', 'same')),
    slot INTEGER CHECK (slot IS NULL OR slot >= 0),
    written_sha256 TEXT CHECK (written_sha256 IS NULL OR length(written_sha256) = 64),
    written_bytes INTEGER CHECK (written_bytes IS NULL OR written_bytes >= 0),
    original_sha256 TEXT CHECK (original_sha256 IS NULL OR length(original_sha256) = 64),
    original_bytes INTEGER CHECK (original_bytes IS NULL OR original_bytes >= 0),
    PRIMARY KEY (operation_id, position),
    UNIQUE (operation_id, relative_path),
    CHECK (
        (change = 'folder') = (addon_path IS NULL AND slot IS NULL
            AND written_sha256 IS NULL AND written_bytes IS NULL)
    ),
    CHECK (
        (change = 'replaced') = (original_sha256 IS NOT NULL AND original_bytes IS NOT NULL)
    )
);
