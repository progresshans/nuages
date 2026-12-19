CREATE TABLE nuages_user (
    id BIGINT AUTO_INCREMENT PRIMARY KEY,
    username LONGTEXT NOT NULL,
    username_key VARBINARY(32) NOT NULL CHECK (OCTET_LENGTH(username_key) = 32),
    password_hash LONGTEXT NOT NULL,
    active BIGINT NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    staff BIGINT NOT NULL DEFAULT 0 CHECK (staff IN (0, 1)),
    verified_email LONGTEXT,
    email_key VARBINARY(32) CHECK (OCTET_LENGTH(email_key) = 32),
    auth_version BIGINT NOT NULL DEFAULT 1,
    UNIQUE KEY nuages_account_username (username_key),
    UNIQUE KEY nuages_account_email (email_key),
    CHECK ((verified_email IS NULL) = (email_key IS NULL))
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_bin;
CREATE TABLE nuages_auth_group (
    group_key VARBINARY(32) NOT NULL PRIMARY KEY CHECK (OCTET_LENGTH(group_key) = 32),
    group_name LONGTEXT NOT NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_bin;
CREATE TABLE nuages_membership (
    user_id BIGINT NOT NULL,
    group_key VARBINARY(32) NOT NULL,
    PRIMARY KEY (user_id, group_key),
    KEY nuages_membership_group (group_key, user_id),
    FOREIGN KEY (user_id) REFERENCES nuages_user(id) ON DELETE CASCADE,
    FOREIGN KEY (group_key) REFERENCES nuages_auth_group(group_key) ON DELETE RESTRICT
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_bin;
CREATE TABLE nuages_permission (
    group_key VARBINARY(32) NOT NULL,
    permission_key VARBINARY(32) NOT NULL CHECK (OCTET_LENGTH(permission_key) = 32),
    permission LONGTEXT NOT NULL,
    PRIMARY KEY (group_key, permission_key),
    FOREIGN KEY (group_key) REFERENCES nuages_auth_group(group_key) ON DELETE RESTRICT
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_bin;
CREATE TABLE nuages_session (
    selector VARBINARY(32) NOT NULL PRIMARY KEY CHECK (OCTET_LENGTH(selector) = 32),
    verifier VARBINARY(32) NOT NULL CHECK (OCTET_LENGTH(verifier) = 32),
    user_id BIGINT,
    idle_until BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    CHECK (idle_until <= expires_at),
    KEY nuages_session_user (user_id),
    KEY nuages_session_expiry (idle_until),
    FOREIGN KEY (user_id) REFERENCES nuages_user(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_bin;
CREATE TABLE nuages_attempt (
    subject VARBINARY(32) NOT NULL PRIMARY KEY CHECK (OCTET_LENGTH(subject) = 32),
    attempts BIGINT NOT NULL,
    retry_at BIGINT NOT NULL,
    KEY nuages_attempt_expiry (retry_at)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_bin;
CREATE TABLE nuages_reset (
    user_id BIGINT NOT NULL PRIMARY KEY,
    token_hash VARBINARY(32) NOT NULL CHECK (OCTET_LENGTH(token_hash) = 32),
    UNIQUE KEY nuages_reset_token (token_hash),
    expires_at BIGINT NOT NULL,
    FOREIGN KEY (user_id) REFERENCES nuages_user(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_bin;
CREATE TABLE nuages_account_audit (
    id BIGINT AUTO_INCREMENT PRIMARY KEY,
    operation_id VARCHAR(32) NOT NULL,
    UNIQUE KEY nuages_account_operation (operation_id),
    user_id BIGINT,
    group_name LONGTEXT,
    permission LONGTEXT,
    action LONGTEXT NOT NULL,
    created_at BIGINT NOT NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_bin;
