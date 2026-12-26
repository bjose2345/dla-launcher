-- The player's corrections of subtitle lines (ADR 0118), apart from the
-- subtitles themselves: one for each text of a line he changed or added.
CREATE TABLE library_subtitle_correction (
    installation_id TEXT NOT NULL
        REFERENCES library_installation(installation_id) ON DELETE CASCADE,
    relative_path TEXT NOT NULL CHECK (length(relative_path) > 0),
    language TEXT NOT NULL CHECK (language IN ('ja', 'en')),
    start_ms INTEGER NOT NULL CHECK (start_ms >= 0),
    end_ms INTEGER NOT NULL CHECK (end_ms >= start_ms),
    -- The text it was made on; for a text he added, the line's Japanese.
    original TEXT NOT NULL,
    added INTEGER NOT NULL CHECK (added IN (0, 1)),
    text TEXT NOT NULL CHECK (length(text) > 0),
    -- He keeps it over new subtitles that are not all in yet.
    unsettled INTEGER NOT NULL CHECK (unsettled IN (0, 1)),
    PRIMARY KEY (installation_id, relative_path, language, start_ms, original)
);

-- The player's word list of a work (ADR 0119): how his AI writes each
-- Japanese word in the subtitles it makes.
CREATE TABLE library_subtitle_word (
    installation_id TEXT NOT NULL
        REFERENCES library_installation(installation_id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    japanese TEXT NOT NULL CHECK (length(japanese) > 0),
    english TEXT NOT NULL CHECK (length(english) > 0),
    PRIMARY KEY (installation_id, japanese)
);
