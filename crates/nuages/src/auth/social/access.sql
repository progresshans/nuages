CREATE TABLE nuages_social_intent (
    state_hash BLOB NOT NULL PRIMARY KEY,
    purpose TEXT NOT NULL,
    address TEXT,
    email_proof BLOB UNIQUE,
    expires_at INTEGER NOT NULL
);
CREATE INDEX nuages_intent_expiry ON nuages_social_intent (expires_at);
CREATE TABLE nuages_social_fresh (
    session_key BLOB NOT NULL PRIMARY KEY,
    user_id INTEGER NOT NULL,
    auth_version INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE INDEX nuages_fresh_expiry ON nuages_social_fresh (expires_at);
CREATE TABLE nuages_social_recovery (
    user_id INTEGER NOT NULL PRIMARY KEY,
    verifier BLOB NOT NULL UNIQUE,
    auth_version INTEGER NOT NULL
);
