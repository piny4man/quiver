-- The change queue: what each member already has from this device, so the
-- queue carries only what it is missing. `clocks` is JSON, set id to clock.
-- `members` is a digest of the member list last sent.
CREATE TABLE queue_delivered (
    endpoint_id TEXT PRIMARY KEY NOT NULL,
    clocks      TEXT NOT NULL,
    members     TEXT
) STRICT;
