CREATE TABLE nuages_social_recovery_site (
    user_id INTEGER NOT NULL PRIMARY KEY REFERENCES nuages_social_recovery(user_id) ON DELETE CASCADE,
    site_key BLOB NOT NULL
);
