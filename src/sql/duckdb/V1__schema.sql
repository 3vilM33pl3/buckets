-- Buckets repository database (DuckDB), one per repository.
-- Folded from the PostgreSQL migrations V1-V5, plus bucket owners, commit
-- parents and authors. Locks are gone: every bucket has one owner.
-- Relations are checked by Buckets itself rather than by foreign keys.

-- One row: who this repository is.
CREATE TABLE repository (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    created_at TIMESTAMP NOT NULL DEFAULT current_timestamp
);
INSERT INTO repository DEFAULT VALUES;

CREATE TABLE buckets (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name VARCHAR NOT NULL,
    -- Folder of the bucket, relative to the repository root.
    path VARCHAR NOT NULL,
    -- What kind of grouping a holding bucket is ("discipline", "place", ...).
    kind VARCHAR,
    -- The one person who may change this bucket.
    owner VARCHAR,
    created_at TIMESTAMP NOT NULL DEFAULT current_timestamp
);

CREATE TABLE commits (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    bucket_id UUID NOT NULL,
    -- The commit this one was made on top of (NULL for the first).
    parent_id UUID,
    message VARCHAR NOT NULL,
    author VARCHAR,
    -- TRUE: the commit lists every file in the bucket. Imported commits from
    -- before manifests list only changed files and are folded when read.
    manifest BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMP NOT NULL DEFAULT current_timestamp
);
CREATE INDEX commits_bucket_id ON commits (bucket_id);

CREATE TABLE files (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    commit_id UUID NOT NULL,
    file_path VARCHAR NOT NULL,
    hash VARCHAR NOT NULL,
    UNIQUE (commit_id, file_path, hash)
);
CREATE INDEX files_commit_id ON files (commit_id);
CREATE INDEX files_hash ON files (hash);

-- Buckets can hold buckets; one bucket can sit in several holders.
CREATE TABLE bucket_members (
    holder_id UUID NOT NULL,
    member_id UUID NOT NULL,
    created_at TIMESTAMP NOT NULL DEFAULT current_timestamp,
    PRIMARY KEY (holder_id, member_id),
    CHECK (holder_id <> member_id)
);

-- Asked (pending) -> Working -> Delivered -> Met, or Blocked.
CREATE TABLE expectations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    bucket_id UUID NOT NULL,       -- the bucket waiting on it
    target_bucket_id UUID,         -- the bucket expected to deliver (NULL: own goal)
    description VARCHAR NOT NULL,
    status VARCHAR NOT NULL CHECK (status IN ('pending', 'working', 'delivered', 'met', 'blocked')),
    -- all-MiniLM-L6-v2 sentence embedding, for the similar-expectation check.
    embedding FLOAT[384],
    created_by VARCHAR,
    created_at TIMESTAMP NOT NULL DEFAULT current_timestamp,
    updated_at TIMESTAMP,
    delivered_commit_id UUID,
    delivered_files VARCHAR[] NOT NULL DEFAULT [],
    delivered_by VARCHAR,
    delivered_at TIMESTAMP,
    accepted_by VARCHAR,
    accepted_at TIMESTAMP,
    note VARCHAR
);

CREATE TABLE pebbles (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    description VARCHAR NOT NULL,
    origin_bucket_id UUID NOT NULL,
    current_bucket_id UUID NOT NULL,
    original_pebble_id UUID,
    created_via_expectation_id UUID,
    status VARCHAR NOT NULL CHECK (status IN ('active', 'resolved')),
    created_at TIMESTAMP NOT NULL DEFAULT current_timestamp
);
