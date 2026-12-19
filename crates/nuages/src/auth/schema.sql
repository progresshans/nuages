CREATE TABLE nuages_user (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    username TEXT COLLATE NOCASE NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    active INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    staff INTEGER NOT NULL DEFAULT 0 CHECK (staff IN (0, 1)),
    verified_email TEXT COLLATE NOCASE UNIQUE,
    auth_version INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE nuages_membership (
    user_id INTEGER NOT NULL REFERENCES nuages_user(id) ON DELETE CASCADE,
    group_name TEXT NOT NULL,
    PRIMARY KEY (user_id, group_name)
);
CREATE INDEX nuages_membership_group ON nuages_membership (group_name, user_id);
CREATE TABLE nuages_permission (
    group_name TEXT NOT NULL,
    permission TEXT NOT NULL,
    PRIMARY KEY (group_name, permission)
);
CREATE TABLE nuages_session (
    selector BLOB NOT NULL PRIMARY KEY,
    verifier BLOB NOT NULL,
    user_id INTEGER REFERENCES nuages_user(id) ON DELETE CASCADE,
    idle_until INTEGER NOT NULL,
    expires_at INTEGER NOT NULL CHECK (idle_until <= expires_at)
);
CREATE INDEX nuages_session_user ON nuages_session (user_id);
CREATE INDEX nuages_session_expiry ON nuages_session (idle_until);
CREATE TABLE nuages_attempt (
    subject BLOB NOT NULL PRIMARY KEY,
    attempts INTEGER NOT NULL,
    retry_at INTEGER NOT NULL
);
CREATE INDEX nuages_attempt_expiry ON nuages_attempt (retry_at);
CREATE TABLE nuages_reset (
    user_id INTEGER PRIMARY KEY REFERENCES nuages_user(id) ON DELETE CASCADE,
    token_hash BLOB NOT NULL UNIQUE,
    expires_at INTEGER NOT NULL
);
CREATE TABLE nuages_account_audit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    operation_id TEXT NOT NULL UNIQUE,
    user_id INTEGER,
    group_name TEXT,
    permission TEXT,
    action TEXT NOT NULL,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
