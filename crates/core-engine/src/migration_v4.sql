CREATE TABLE IF NOT EXISTS alternative_groups (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    stop_siblings_on_lock INTEGER NOT NULL,
    stop_siblings_on_waitlist INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS tasks_group_state ON tasks(group_id, state);
