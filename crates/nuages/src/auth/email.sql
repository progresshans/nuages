CREATE TABLE nuages_email_proof (
    slot BLOB NOT NULL PRIMARY KEY,
    token_hash BLOB NOT NULL UNIQUE,
    user_id INTEGER,
    auth_version INTEGER,
    username TEXT,
    password_hash TEXT,
    address TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    CHECK ((user_id IS NULL AND auth_version IS NULL AND username IS NOT NULL AND password_hash IS NOT NULL)
        OR (user_id IS NOT NULL AND auth_version IS NOT NULL AND username IS NULL AND password_hash IS NULL))
);
CREATE INDEX nuages_email_expiry ON nuages_email_proof (expires_at);
