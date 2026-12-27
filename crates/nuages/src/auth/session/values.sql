CREATE TABLE nuages_session_value (
    selector BLOB NOT NULL REFERENCES nuages_session(selector) ON DELETE CASCADE,
    slot BLOB NOT NULL,
    value_json TEXT NOT NULL,
    PRIMARY KEY(selector, slot)
);
