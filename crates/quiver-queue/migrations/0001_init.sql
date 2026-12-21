-- Sealed entries, each waiting for the devices in `pending` to fetch and
-- acknowledge it. The server never reads `body`.
CREATE TABLE entries (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    body    BLOB    NOT NULL,
    created INTEGER NOT NULL
) STRICT;

CREATE TABLE pending (
    entry_id INTEGER NOT NULL REFERENCES entries (id) ON DELETE CASCADE,
    device   TEXT    NOT NULL,
    PRIMARY KEY (device, entry_id)
) STRICT;

CREATE INDEX pending_entry ON pending (entry_id);
CREATE INDEX entries_created ON entries (created);
