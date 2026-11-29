-- The cheat script in an RPG Maker XP, VX or VX Ace game is a patch of the
-- game's archive, recorded as the translation's is: `original` holds the
-- bytes overwritten at `patched_at`, and the archive was `original_bytes`
-- long before.
ALTER TABLE library_game_cheats_change ADD COLUMN patched_at INTEGER;
ALTER TABLE library_game_cheats_change ADD COLUMN original_bytes INTEGER;
