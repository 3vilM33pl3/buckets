-- Buckets can hold buckets, and one bucket can sit in several holders at once.
-- The relation is a semilattice (a directed acyclic graph), not a tree, so it
-- lives in its own table instead of a parent column. Folders on disk stay flat.
CREATE TABLE IF NOT EXISTS bucket_members (
    holder_id UUID NOT NULL REFERENCES buckets (id) ON DELETE CASCADE,
    member_id UUID NOT NULL REFERENCES buckets (id) ON DELETE CASCADE,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (holder_id, member_id),
    CHECK (holder_id <> member_id)
);
CREATE INDEX IF NOT EXISTS bucket_members_member ON bucket_members (member_id);

-- What kind of grouping a holding bucket is ("discipline", "place", ...).
-- The desktop app offers one "Group by" lens per kind.
ALTER TABLE buckets ADD COLUMN IF NOT EXISTS kind TEXT;

-- Expectations move through Asked (pending) -> Working -> Delivered -> Met.
-- Delivered means the producer handed it over; Met needs the receiver to accept.
ALTER TABLE expectations DROP CONSTRAINT IF EXISTS expectations_status_check;
ALTER TABLE expectations ADD CONSTRAINT expectations_status_check
    CHECK (status IN ('pending', 'working', 'delivered', 'met', 'blocked'));

ALTER TABLE expectations ADD COLUMN IF NOT EXISTS created_by TEXT;
ALTER TABLE expectations ADD COLUMN IF NOT EXISTS updated_at TIMESTAMP;
-- The producer's commit the delivery is pinned to, and the files in it that
-- satisfy the expectation (paths relative to the producing bucket).
ALTER TABLE expectations ADD COLUMN IF NOT EXISTS delivered_commit_id UUID;
ALTER TABLE expectations ADD COLUMN IF NOT EXISTS delivered_files TEXT[] NOT NULL DEFAULT '{}';
ALTER TABLE expectations ADD COLUMN IF NOT EXISTS delivered_by TEXT;
ALTER TABLE expectations ADD COLUMN IF NOT EXISTS delivered_at TIMESTAMP;
ALTER TABLE expectations ADD COLUMN IF NOT EXISTS accepted_by TEXT;
ALTER TABLE expectations ADD COLUMN IF NOT EXISTS accepted_at TIMESTAMP;
-- Why it is blocked, or a note left when a delivery was sent back.
ALTER TABLE expectations ADD COLUMN IF NOT EXISTS note TEXT;

-- Before this version, finalizing an extrinsic request resolved its pebble but
-- left the expectation pending. Those were delivered, not yet accepted.
UPDATE expectations e SET status = 'delivered'
WHERE e.status = 'pending'
  AND e.target_bucket_id IS NOT NULL
  AND EXISTS (SELECT 1 FROM pebbles p WHERE p.created_via_expectation_id = e.id)
  AND NOT EXISTS (SELECT 1 FROM pebbles p WHERE p.created_via_expectation_id = e.id AND p.status = 'active');
