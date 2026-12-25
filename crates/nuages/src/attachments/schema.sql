CREATE TABLE nuages_attachment_store (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    backend TEXT NOT NULL UNIQUE
);
CREATE TABLE nuages_attachment (
    id TEXT NOT NULL PRIMARY KEY,
    batch_id TEXT NOT NULL,
    owner_table TEXT NOT NULL,
    owner_key TEXT NOT NULL,
    slot TEXT NOT NULL,
    position_in_slot INTEGER NOT NULL CHECK (position_in_slot >= 0),
    file_name TEXT NOT NULL,
    backend TEXT NOT NULL REFERENCES nuages_attachment_store(backend) ON DELETE RESTRICT,
    storage_key BLOB NOT NULL UNIQUE CHECK (length(storage_key) = 32),
    size INTEGER NOT NULL CHECK (size > 0),
    digest BLOB NOT NULL CHECK (length(digest) = 32),
    status TEXT NOT NULL CHECK (status IN ('writing', 'staged', 'linked', 'retired', 'deleting')),
    publishing INTEGER NOT NULL DEFAULT 0 CHECK (publishing IN (0, 1)),
    expires_at INTEGER NOT NULL
);
CREATE INDEX nuages_attachment_owner ON nuages_attachment (owner_table, owner_key, status, slot, position_in_slot);
CREATE INDEX nuages_attachment_expiry ON nuages_attachment (status, expires_at);
CREATE INDEX nuages_attachment_batch ON nuages_attachment (batch_id);
