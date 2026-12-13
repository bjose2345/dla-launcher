-- A fix from the DLA archive applied to an installation (ADR 0094), or being
-- applied or undone: user-owned library state, one per installation. Its
-- folder aside is `.dla-fix-<operation_id>` beside the installation's folder,
-- found from the folder of the moment; its path is never stored.
CREATE TABLE library_applied_fix (
    installation_id TEXT PRIMARY KEY
        REFERENCES library_installation(installation_id) ON DELETE CASCADE,
    operation_id TEXT NOT NULL UNIQUE CHECK (length(operation_id) = 36),
    work_code TEXT NOT NULL CHECK (length(work_code) > 0),
    version_day TEXT NOT NULL CHECK (length(version_day) = 10),
    letter TEXT NOT NULL CHECK (length(letter) = 1 AND letter BETWEEN 'A' AND 'Z'),
    zip_sha256 TEXT NOT NULL CHECK (length(zip_sha256) = 64),
    base TEXT CHECK (base IS NULL OR length(base) > 0),
    state TEXT NOT NULL CHECK (state IN ('applying', 'applied', 'undoing')),
    started_at TEXT NOT NULL,
    applied_at TEXT
);

-- Every path the fix changed, from the installation's root, in the order it
-- was switched in. A replaced original is kept as `old/<slot>` in the folder
-- aside; a file of the fix waits there as `new/<slot>` while applying.
CREATE TABLE library_applied_fix_file (
    installation_id TEXT NOT NULL
        REFERENCES library_applied_fix(installation_id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    relative_path TEXT NOT NULL CHECK (length(relative_path) > 0),
    change TEXT NOT NULL CHECK (change IN ('folder', 'added', 'replaced')),
    slot INTEGER CHECK (slot IS NULL OR slot >= 0),
    written_sha256 TEXT CHECK (written_sha256 IS NULL OR length(written_sha256) = 64),
    written_bytes INTEGER CHECK (written_bytes IS NULL OR written_bytes >= 0),
    original_sha256 TEXT CHECK (original_sha256 IS NULL OR length(original_sha256) = 64),
    original_bytes INTEGER CHECK (original_bytes IS NULL OR original_bytes >= 0),
    PRIMARY KEY (installation_id, position),
    UNIQUE (installation_id, relative_path),
    CHECK (
        (change = 'folder') = (slot IS NULL AND written_sha256 IS NULL AND written_bytes IS NULL)
    ),
    CHECK (
        (change = 'replaced') = (original_sha256 IS NOT NULL AND original_bytes IS NOT NULL)
    )
);
