CREATE TABLE meta (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
) STRICT;

CREATE TABLE tab_sets (
    id         TEXT PRIMARY KEY NOT NULL,          -- UUID v7
    name       TEXT NOT NULL,
    color      TEXT,
    browser    TEXT,                               -- NULL = system default
    profile    TEXT,
    updated_at INTEGER NOT NULL,                   -- unix millis
    updated_by TEXT NOT NULL,                      -- device id
    deleted    INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1))
) STRICT;

CREATE TABLE tab_entries (
    set_id   TEXT NOT NULL REFERENCES tab_sets (id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    url      TEXT NOT NULL,
    title    TEXT,
    PRIMARY KEY (set_id, position)
) STRICT;
