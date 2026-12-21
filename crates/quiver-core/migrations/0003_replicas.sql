-- Merge state per set (NUKE-292). `replica` is the JSON merge state and
-- `clock` its version counters, read alone when comparing with a peer.
-- Rows from before this migration get a replica on the next open.
ALTER TABLE tab_sets ADD COLUMN replica TEXT;
ALTER TABLE tab_sets ADD COLUMN clock TEXT;
ALTER TABLE tab_sets ADD COLUMN conflicted INTEGER NOT NULL DEFAULT 0;
