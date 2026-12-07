-- Sync with a Buckets server.
-- sync_rows: the digest of every shared row as the server last had it, so a
-- sync sends only rows changed since. sync_state: last log position seen.
CREATE TABLE sync_rows (
    tbl VARCHAR NOT NULL,
    key VARCHAR NOT NULL,
    digest VARCHAR NOT NULL,
    PRIMARY KEY (tbl, key)
);

CREATE TABLE sync_state (
    name VARCHAR PRIMARY KEY,
    value VARCHAR NOT NULL
);
