CREATE TABLE nuages_user (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    username TEXT COLLATE "C" NOT NULL,
    username_key BYTEA NOT NULL UNIQUE CHECK (octet_length(username_key) = 32),
    password_hash TEXT NOT NULL,
    active BIGINT NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    staff BIGINT NOT NULL DEFAULT 0 CHECK (staff IN (0, 1)),
    verified_email TEXT COLLATE "C",
    email_key BYTEA UNIQUE CHECK (octet_length(email_key) = 32),
    auth_version BIGINT NOT NULL DEFAULT 1,
    CHECK ((verified_email IS NULL) = (email_key IS NULL))
);
CREATE TABLE nuages_auth_group (
    group_key BYTEA NOT NULL PRIMARY KEY CHECK (octet_length(group_key) = 32),
    group_name TEXT COLLATE "C" NOT NULL
);
CREATE TABLE nuages_membership (
    user_id BIGINT NOT NULL,
    group_key BYTEA NOT NULL,
    PRIMARY KEY (user_id, group_key),
    FOREIGN KEY (user_id) REFERENCES nuages_user(id) ON DELETE CASCADE,
    FOREIGN KEY (group_key) REFERENCES nuages_auth_group(group_key) ON DELETE RESTRICT
);
CREATE INDEX nuages_membership_group ON nuages_membership (group_key, user_id);
CREATE TABLE nuages_permission (
    group_key BYTEA NOT NULL,
    permission_key BYTEA NOT NULL CHECK (octet_length(permission_key) = 32),
    permission TEXT COLLATE "C" NOT NULL,
    PRIMARY KEY (group_key, permission_key),
    FOREIGN KEY (group_key) REFERENCES nuages_auth_group(group_key) ON DELETE RESTRICT
);
CREATE TABLE nuages_session (
    selector BYTEA NOT NULL PRIMARY KEY CHECK (octet_length(selector) = 32),
    verifier BYTEA NOT NULL CHECK (octet_length(verifier) = 32),
    user_id BIGINT,
    idle_until BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    CHECK (idle_until <= expires_at),
    FOREIGN KEY (user_id) REFERENCES nuages_user(id) ON DELETE CASCADE
);
CREATE INDEX nuages_session_user ON nuages_session (user_id);
CREATE INDEX nuages_session_expiry ON nuages_session (idle_until);
CREATE TABLE nuages_attempt (
    subject BYTEA NOT NULL PRIMARY KEY CHECK (octet_length(subject) = 32),
    attempts BIGINT NOT NULL,
    retry_at BIGINT NOT NULL
);
CREATE INDEX nuages_attempt_expiry ON nuages_attempt (retry_at);
CREATE TABLE nuages_reset (
    user_id BIGINT NOT NULL PRIMARY KEY,
    token_hash BYTEA NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    expires_at BIGINT NOT NULL,
    FOREIGN KEY (user_id) REFERENCES nuages_user(id) ON DELETE CASCADE
);
CREATE TABLE nuages_account_audit (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    operation_id VARCHAR(32) COLLATE "C" NOT NULL UNIQUE,
    user_id BIGINT,
    group_name TEXT,
    permission TEXT,
    action TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
