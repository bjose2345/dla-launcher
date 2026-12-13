CREATE TABLE catalog_voice_actor (
    voice_actor_id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE
);

CREATE TABLE catalog_work_voice_actor (
    work_code TEXT NOT NULL REFERENCES catalog_work(work_code) ON DELETE CASCADE,
    voice_actor_id INTEGER NOT NULL REFERENCES catalog_voice_actor(voice_actor_id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    PRIMARY KEY (work_code, voice_actor_id)
);

CREATE INDEX catalog_work_voice_actor_actor
    ON catalog_work_voice_actor(voice_actor_id, work_code);
