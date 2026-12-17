CREATE TABLE stations_cache_v2 (
    telecode TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    phonetic_full TEXT NOT NULL,
    phonetic_initials TEXT NOT NULL,
    code TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

-- The version 1 station cache has the same column order and values.
INSERT INTO stations_cache_v2 (telecode, name, phonetic_full, phonetic_initials, code, updated_at)
SELECT * FROM stations_cache;

DROP TABLE stations_cache;
ALTER TABLE stations_cache_v2 RENAME TO stations_cache;
