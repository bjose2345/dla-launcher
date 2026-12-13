-- Who chose the program Play starts (ADR 0095): the launcher, when the work
-- was added, or the player. A player's choice comes before a published
-- correction and, for a work unpacked from an archive, before the program
-- the package names. A row written before this column counts as the
-- launcher's pick.
ALTER TABLE library_installation_override ADD COLUMN preferred_chosen_by TEXT NOT NULL
    DEFAULT 'launcher' CHECK (preferred_chosen_by IN ('launcher', 'player'));
