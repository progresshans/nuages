CREATE TABLE nuages_task (
    id TEXT NOT NULL PRIMARY KEY,
    event_key BLOB NOT NULL UNIQUE,
    route TEXT NOT NULL,
    payload TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('queued','running','done','stopped','unknown')),
    attempts INTEGER NOT NULL DEFAULT 0,
    generation INTEGER NOT NULL DEFAULT 0,
    ready_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;
CREATE INDEX nuages_task_ready ON nuages_task(status, ready_at, id);
CREATE TABLE nuages_task_history (
    task_id TEXT NOT NULL REFERENCES nuages_task(id) ON DELETE RESTRICT,
    generation INTEGER NOT NULL,
    status TEXT NOT NULL,
    reason TEXT NOT NULL,
    changed_at INTEGER NOT NULL,
    PRIMARY KEY (task_id, generation)
) STRICT;
CREATE TABLE nuages_task_schedule (
    schedule_key BLOB NOT NULL PRIMARY KEY,
    definition TEXT NOT NULL,
    next_day INTEGER NOT NULL
) STRICT;
