CREATE TABLE stations_cache (
    telecode TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    phonetic_full TEXT NOT NULL,
    phonetic_initials TEXT NOT NULL,
    code TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE tasks (
    id TEXT PRIMARY KEY,
    group_id TEXT,
    config_json TEXT NOT NULL,
    state TEXT NOT NULL,
    generation INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE order_intents (
    id TEXT PRIMARY KEY,
    task_id TEXT,
    account_id TEXT NOT NULL,
    intent_type TEXT NOT NULL,
    status TEXT NOT NULL,
    order_no TEXT,
    payload_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE cdn_scores (
    ip TEXT PRIMARY KEY,
    ewma_ms REAL NOT NULL,
    success_count INTEGER NOT NULL,
    fail_count INTEGER NOT NULL,
    circuit_until INTEGER,
    last_checked_at INTEGER NOT NULL
);
CREATE TABLE app_kv (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
