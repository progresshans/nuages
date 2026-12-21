CREATE TABLE nuages_staff_device (
    user_id INTEGER PRIMARY KEY,
    sealed BLOB,
    last_counter INTEGER NOT NULL
) STRICT;
CREATE TABLE nuages_staff_recovery (
    user_id INTEGER NOT NULL REFERENCES nuages_staff_device(user_id) ON DELETE CASCADE,
    verifier BLOB NOT NULL,
    PRIMARY KEY(user_id, verifier)
) STRICT;
