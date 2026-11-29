-- The version of the game a backup's saves were made with: the day that
-- release came out and, when its maker gave one, its number. Empty for a
-- backup from before, and for a game the launcher does not know the
-- version of.
ALTER TABLE library_save_backup ADD COLUMN version_day TEXT;
ALTER TABLE library_save_backup ADD COLUMN version_number TEXT;
