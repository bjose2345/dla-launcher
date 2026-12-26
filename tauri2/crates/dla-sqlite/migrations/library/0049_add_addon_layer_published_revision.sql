-- The revision of the published place (ADR 0121) that answered that the
-- add-on is for the installed version, where the launcher could not tell
-- itself. NULL: `accepted` says who answered. Not NULL: the published place
-- did; `accepted`, whose values are fixed, then holds 'player' and does not
-- mean that the player was asked.
ALTER TABLE library_addon_layer ADD COLUMN published_revision INTEGER
    CHECK (published_revision IS NULL
        OR (typeof(published_revision) = 'integer' AND published_revision >= 1));
