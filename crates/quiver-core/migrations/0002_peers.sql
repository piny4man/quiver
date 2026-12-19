-- Devices this one syncs with. Filled in by pairing.
CREATE TABLE peers (
    endpoint_id TEXT PRIMARY KEY NOT NULL,         -- iroh endpoint id
    name        TEXT,
    relay_url   TEXT
) STRICT;
