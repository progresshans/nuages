CREATE TABLE nuages_github_identity (
    site_key BLOB NOT NULL,
    subject_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    PRIMARY KEY (site_key, subject_id),
    UNIQUE (site_key, user_id)
);
CREATE TABLE nuages_github_flow (
    session_key BLOB NOT NULL PRIMARY KEY,
    site_key BLOB NOT NULL,
    state_hash BLOB NOT NULL UNIQUE,
    verifier TEXT,
    owner_id INTEGER,
    expires_at INTEGER NOT NULL,
    subject_id INTEGER,
    handle TEXT,
    target_id INTEGER,
    auth_version INTEGER,
    ticket TEXT
);
CREATE INDEX nuages_github_expiry ON nuages_github_flow (expires_at);
