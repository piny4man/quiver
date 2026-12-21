-- Sync group: every member keeps the same member list and key.
-- A member record wins with a higher version; at the same version a removal
-- wins. Devices paired before groups become version-1 members.
ALTER TABLE peers ADD COLUMN version INTEGER NOT NULL DEFAULT 1;
ALTER TABLE peers ADD COLUMN removed INTEGER NOT NULL DEFAULT 0;

-- The key the group shares. Made on first use, changed when a member is removed.
CREATE TABLE group_key (
    id    INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
    epoch INTEGER NOT NULL,
    key   BLOB    NOT NULL
) STRICT;
