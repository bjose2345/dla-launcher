-- The hover bar over a game the bundled gamescope enlarges (ADR 0087): on
-- unless the player turns it off for the work.
ALTER TABLE library_launch_option ADD COLUMN hover_bar INTEGER NOT NULL DEFAULT 1;
