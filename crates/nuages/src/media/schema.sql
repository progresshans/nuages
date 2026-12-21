CREATE TABLE nuages_media (
    id TEXT NOT NULL PRIMARY KEY,
    status TEXT NOT NULL CHECK (status IN ('writing', 'staged', 'linked', 'retired', 'deleting')),
    expires_at INTEGER NOT NULL
);
CREATE INDEX nuages_media_expiry ON nuages_media (status, expires_at);
CREATE TABLE nuages_variant (
    file_id TEXT NOT NULL REFERENCES nuages_media(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('display', 'thumb')),
    storage_key BLOB NOT NULL UNIQUE CHECK (length(storage_key) = 32),
    mime TEXT NOT NULL CHECK (mime IN ('image/jpeg', 'image/png')),
    width INTEGER NOT NULL CHECK (width > 0),
    height INTEGER NOT NULL CHECK (height > 0),
    size INTEGER NOT NULL CHECK (size > 0),
    digest BLOB NOT NULL CHECK (length(digest) = 32),
    PRIMARY KEY (file_id, role)
);
CREATE TABLE nuages_cover (
    owner_table TEXT NOT NULL,
    object_id INTEGER NOT NULL,
    file_id TEXT NOT NULL UNIQUE REFERENCES nuages_media(id) ON DELETE RESTRICT,
    PRIMARY KEY (owner_table, object_id)
);
