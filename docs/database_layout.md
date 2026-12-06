# Database layout

Each repository keeps its metadata in one DuckDB file, `.buckets/buckets.duckdb`,
created by `buckets init` (or on first use). The schema lives in
[`src/sql/duckdb/V1__schema.sql`](../src/sql/duckdb/V1__schema.sql) and is printed by
`buckets schema`. Later changes are added as new `V<n>__*.sql` files and listed in
`MIGRATIONS` in `src/db.rs`; the `schema_migrations` table records which ran.

| Table | What it holds |
|---|---|
| `repository` | One row: the repository's id. |
| `buckets` | Every bucket: name, folder (relative to the repository root), kind, **owner**. |
| `commits` | One row per commit: bucket, **parent commit**, message, **author**, whether it is a full manifest. |
| `files` | The files of each commit (path and BLAKE3 hash). Commits store every file in the bucket. |
| `bucket_members` | Which bucket holds which (a directed acyclic graph). |
| `expectations` | Asked → Working → Delivered → Met (or Blocked), with the delivered commit and files, and a 384-number embedding for the similar-expectation check. |
| `pebbles` | The work items an expectation puts in the delivering bucket. |

Relations are checked by Buckets rather than foreign keys. File contents are not in
the database: they are in `.buckets/objects`, named by hash and compressed with zstd.

## Concurrency

DuckDB lets one process at a time open the file for writing. The CLI opens it for one
command. The desktop app, TUI and `buckets-server` open it read only for the length of
a read and close it again, so they never keep the CLI out. A program that finds the
file busy retries for up to 10 seconds (`BUSY_TIMEOUT` in `src/db.rs`).

## From PostgreSQL

Versions before 0.5 used PostgreSQL. `buckets import-postgres` copies a repository's
rows across, keeping ids; see `src/commands/import_postgres.rs`.
