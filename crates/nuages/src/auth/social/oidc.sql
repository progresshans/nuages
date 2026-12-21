CREATE TABLE nuages_oidc_identity (
    site_key BLOB NOT NULL,
    subject_id BLOB NOT NULL,
    user_id INTEGER NOT NULL,
    PRIMARY KEY (site_key, subject_id),
    UNIQUE (site_key, user_id)
);
CREATE TABLE nuages_oidc_flow (
    session_key BLOB NOT NULL PRIMARY KEY,
    site_key BLOB NOT NULL,
    state_hash BLOB NOT NULL UNIQUE,
    verifier TEXT,
    owner_id INTEGER,
    expires_at INTEGER NOT NULL,
    subject_id BLOB,
    handle TEXT,
    target_id INTEGER,
    auth_version INTEGER,
    ticket TEXT
);
CREATE INDEX nuages_oidc_expiry ON nuages_oidc_flow (expires_at);
