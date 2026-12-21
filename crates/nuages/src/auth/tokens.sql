CREATE TABLE nuages_api_token (
    selector BLOB NOT NULL PRIMARY KEY,
    verifier BLOB NOT NULL,
    site_key BLOB NOT NULL,
    user_id INTEGER NOT NULL,
    auth_version INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE INDEX nuages_token_expiry ON nuages_api_token (site_key, expires_at);
CREATE TABLE nuages_api_grant (
    selector BLOB NOT NULL REFERENCES nuages_api_token(selector) ON DELETE CASCADE,
    operation_key BLOB NOT NULL,
    PRIMARY KEY (selector, operation_key)
);
