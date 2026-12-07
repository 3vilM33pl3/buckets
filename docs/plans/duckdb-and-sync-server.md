# Plan: Buckets on DuckDB, with a separate sync server

Status: approved 2026-12-06 with the answers in "Decisions" below.

Progress:
- Phase 1 (DuckDB) and phase 2 (import-postgres): done, 0.5.0.
- Phase 3 (server and sync): done. `link`, `unlink`, `clone`, `sync`, `push`, `pull`;
  server with per-repository DuckDB, operation log, shared object store, token sign-in
  and ownership checks; NAS remote removed. Sync sends rows changed since the last sync
  (digests in `sync_rows`), the server refuses changes to other people's buckets and
  commits not on the bucket's latest commit, and refused rows go back to the server's
  version. Still open from the ownership decisions: copying delivered files into the
  receiver's bucket on accept, and `create --from`. The read-only dashboard routes of the
  old buckets-server were dropped.
- Phase 4 (Authentik login): done. Server brokers OIDC (browser with PKCE, device code),
  keeps users and 30-day login tokens; rights from groups (`buckets-admins`,
  `buckets-<repo>`, `buckets-<repo>-admins`). `buckets login` / `logout`; desktop signs in
  from Settings. Tested against a stand-in provider; the real Authentik application on
  auth.metatao.net still has to be created.
- Phase 5 (admin UI): done. `/admin`: overview, people (turn off/on), repositories
  (create, hand a bucket over through the operation log), tokens (revoke), settings with a
  provider check. Admin sign-in with Authentik or an admin token; HttpOnly SameSite
  cookie plus a per-session form token.
- Phase 6 (packaging and docs): .deb with a hardened systemd unit (built in a Debian 12
  container so it runs on Debian/Ubuntu; a native build on Arch needs glibc 2.44), config in
  /etc/buckets-server, manual chapter "Running a Buckets server". Waiting on: the server's
  host and address, and the Authentik application.

## Goal

- A plain install of Buckets works on its own: `buckets init` asks nothing, needs no database server, no login.
- A separate `buckets-server` install makes Buckets multi-user. It holds every file and all metadata, is the
  central point everyone syncs through, and handles login through Authentik. Logging in is only needed to sync.
- The server has a small admin backend for users and configuration.

## What exists today (what this changes)

- All metadata lives in PostgreSQL (`postgres_db.rs`, refinery migrations V1–V5, optional pgvector). About 130 queries
  across the CLI, `buckets-tui/src/db.rs`, `buckets-desktop/src-tauri/src/repo.rs` and `buckets-server/src/db.rs`.
- There is no repository id in the database: one Postgres database can hold several repositories, told apart by
  bucket paths on disk (`holder::in_this_repo`).
- File contents are content-addressed (BLAKE3, zstd) in `.buckets/objects`; `push`/`pull` copy them to a folder remote
  (a NAS mount). Metadata is "shared" by everyone pointing at the same Postgres.
- Commits have no author and no parent; the base a working copy is on lives in `.b/head`.

## 1. Architecture

```
 artist machine                                   server machine
 ┌───────────────────────────────┐                ┌─────────────────────────────────┐
 │ buckets CLI / desktop / MCP   │                │ buckets-server (axum, 1 process)│
 │  └ buckets::store (DuckDB)    │  HTTPS + JSON  │  ├ sync API  /api/v1/...         │
 │     .buckets/buckets.duckdb   │ ◄────────────► │  ├ object API (blobs)            │
 │     .buckets/objects/…        │  bearer token  │  ├ OIDC broker  /auth/...        │
 │  sync state + outbox          │                │  ├ admin UI     /admin           │
 └───────────────────────────────┘                │  ├ server.duckdb (metadata)      │
                                                  │  └ objects/ (content-addressed)  │
                                                  └──────────────┬──────────────────┘
                                                                 │ OIDC (code flow)
                                                            Authentik
```

- **Local store**: one DuckDB file per repository at `.buckets/buckets.duckdb`. One file per repository also fixes the
  "which repository is this bucket in" problem for good. `db_config.toml`, the credentials file and every Postgres
  dependency go away (`postgres`, `tokio-postgres`, `deadpool`, `refinery`, `pgvector`, rustls-for-Postgres,
  `testcontainers`).
- **One shared library API** (`buckets::store`) used by the CLI, TUI, desktop app, MCP server and the server, instead of
  four copies of SQL. Synchronous (DuckDB is in-process), which also removes most of the tokio plumbing in the CLI.
- **Server**: the existing `buckets-server` crate is reworked from a read-only Postgres REST API into the sync server.
  Its metadata is DuckDB too (the server is a single process, so DuckDB's single-writer rule is no problem); file
  contents sit in a content-addressed directory next to it (see question 1).

### DuckDB constraint that shapes the design

DuckDB allows **one read-write process per database file** (other processes can only open it read-only, and only while
no writer has it). The desktop app, TUI and MCP server must therefore never hold the database open: every command opens,
does its work and closes, and a busy database is retried with a short backoff (a few seconds) before saying
"another Buckets window is busy". The desktop app's watcher switches to short read-only opens. Inside one process
(desktop app, server) threads share one connection pool.

## 2. Data model (local DuckDB)

Same entities as today, cleaned up while porting:

| Table | Notes |
|---|---|
| `meta` | schema version, repository id (UUID, created by `init`), server URL once linked |
| `buckets` | `id, name, path (relative to repo root), kind, created_at` |
| `bucket_members` | `holder_id, member_id` (semilattice, unchanged) |
| `commits` | **new:** `parent_id`, `author`; plus `bucket_id, message, created_at, manifest` |
| `files` | `commit_id, file_path, hash` (manifest rows) |
| `expectations` | as V5; `delivered_files` becomes `VARCHAR[]`; `embedding FLOAT[384]` |
| `pebbles` | unchanged |
| `locks` | `bucket_id, file_path, owner, created_at` (+ `server_held` when synced) |
| `outbox` | local changes not yet accepted by the server (see sync) |
| `sync_state` | last server sequence seen, per repository |

Porting notes:
- DuckDB has no `ON DELETE CASCADE`; deletes of children are done explicitly in the store (only rollback/revert
  delete anything).
- `= ANY($1)` becomes list parameters; `TEXT[]` becomes `VARCHAR[]`; `ON CONFLICT` and `RETURNING` work as is.
- Duplicate-expectation check: pgvector `<=>` becomes `array_cosine_distance` over `FLOAT[384]`, a plain scan. A
  repository has hundreds of expectations, not millions, so no index extension is needed and it is always on (today
  it silently turns off when pgvector is missing).
- Migrations: a small built-in versioned migration runner (refinery has no DuckDB driver).
- Bucket paths become relative to the repository root, so a clone on another machine works.

## 3. Sync protocol

Two kinds of data, handled differently:

1. **Immutable, content-addressed**: commits, their manifests, file objects. Append only, identified by UUID / BLAKE3,
   so pushing twice is harmless.
2. **Mutable state**: buckets (rename, kind), holder links, expectation steps, pebbles, locks.

Every local write that should be shared also appends an operation to `outbox`
(`op_id, kind, entity_id, payload JSON, author, created_at`). The server is the single authority: it checks each
operation, gives accepted ones a global sequence number per repository, and everyone applies them in that order.

`buckets sync` (also what `push`/`pull` become when a server is set):

1. `POST /api/v1/repos/{repo}/objects/missing` with the hashes of unsent commits → server answers which it lacks.
2. `PUT /api/v1/repos/{repo}/objects/{hash}` for each (zstd body, server re-hashes and rejects a mismatch;
   resumable, parallel).
3. `POST /api/v1/repos/{repo}/ops` with the outbox → per op: accepted (seq) or rejected (reason).
   A commit is rejected when its `parent_id` is not the bucket's current head on the server: the same
   "you are behind, pull first" rule `commit` already applies locally (760d437), now enforced centrally.
4. `GET /api/v1/repos/{repo}/ops?since={seq}` → apply other people's operations, advance `sync_state`.
5. Working files are only fetched for buckets you pull (`GET /objects/{hash}`), so a big repository can be cloned
   without downloading every asset.

Other endpoints: `buckets clone <url>` (repo metadata + ops from 0), locks (`POST/DELETE /locks`, answered
immediately), `GET /api/v1/me`, repo list. The desktop app syncs in the background every N seconds when logged in;
the CLI syncs on `buckets sync` (and optionally after commit, see question 3).

Conflicts:
- Two people commit the same bucket while one is offline: the second sync is rejected for that commit; `pull` then
  merges as it already does (keeps your edits nobody else touched) and you commit again on top (question 3).
- Expectation steps: server order wins; a step that is no longer valid (e.g. "accept" on something sent back) is
  rejected with a message.
- Locks: removed (see Decisions).

## 4. Server components (`buckets-server`, separate install)

- **axum** HTTP server, TLS terminated by a reverse proxy or built in (rustls).
- **Metadata**: `server.duckdb` holding `users`, `repositories`, `repo_members (role)`, `tokens`, `settings`,
  `ops (repo_id, seq, …)` and the same entity tables as the client, keyed by `repo_id`.
- **Objects**: `data/objects/<repo>/<aa>/<hash>` on disk (same layout as `.buckets/objects`), shared across repos by
  hash if wanted later.
- **Config**: `/etc/buckets-server/config.toml` or env: public URL, data dir, Authentik issuer URL, client id/secret,
  admin group name.
- **Packaging**: its own `.deb` with a systemd unit, and a container image (question 6).
- The current read-only routes (buckets, commits, expectations, graph, search) stay, now behind login and served from
  the server's own data, so dashboards keep working.

## 5. Login through Authentik

The server is the only thing that talks to Authentik; clients only know the server URL. That keeps Authentik
settings off artist machines and lets the admin revoke access in one place.

- Authentik: one OAuth2/OpenID provider + application for Buckets (confidential client, redirect
  `https://<server>/auth/callback`). The server reads `sub`, `preferred_username`, `email`, `name`, `groups`.
- **`buckets login <server-url>`** (and a "Sign in" button in the desktop app):
  1. Client starts a loopback listener on `127.0.0.1:<random>` and opens the browser at
     `https://<server>/auth/start?redirect=http://127.0.0.1:<port>/cb&code_challenge=…` (PKCE).
  2. Server redirects to Authentik (authorization code flow), Authentik logs the user in (SSO, MFA, whatever is set
     up there), server handles `/auth/callback`, creates or updates the user from the claims.
  3. Server redirects to the loopback address with a one-time code; client exchanges it (with the PKCE verifier) for
     a server-issued token pair (short access token, long refresh token).
  4. Token stored in the OS keyring (Secret Service / Keychain / Credential Manager), falling back to a 0600 file.
- Headless machines (build servers): `buckets login --device` shows a code and URL to open elsewhere (device flow,
  brokered the same way), or an admin-issued API token from the admin UI.
- Local commands never look at the token. Only `sync`, `clone`, `lock` (when linked) and the desktop's background sync do.
- After login, new commits and expectation steps record the Authentik username as author; before that, the OS user name.

## 6. Admin UI

Server-rendered pages at `/admin` (no separate frontend build), visible to members of an Authentik admin group:

- **Users**: everyone who has logged in, last seen, enable/disable, server admin flag.
- **Repositories**: create, rename, archive; members and their role (read / write / admin).
- **Tokens**: API tokens for build machines, revoke sessions.
- **Settings**: show OIDC config and its health, storage path and usage per repository, sync activity log.

## 7. Migration from today's Postgres data

- `buckets import-postgres` (a one-off command, run inside an existing repository): reads the old
  `.buckets/db_config.toml` + stored password, copies this repository's buckets, commits, files, expectations,
  pebbles, holders and locks into the new `buckets.duckdb`, turns absolute bucket paths into relative ones, keeps
  UUIDs, and renames `db_config.toml` to `db_config.toml.imported`. Running any command in an un-migrated repository
  says exactly that one command to run.
- Embeddings are copied when pgvector had them, recomputed otherwise.
- To get it onto the server: `buckets link <server-url>` + `buckets sync` from the migrated repository uploads
  everything; others then `buckets clone`. Objects already on the NAS remote can be bulk-loaded on the server with
  `buckets-server import-objects /mnt/nas/buckets-objects` instead of uploading again.
- The Postgres code lives behind a `postgres-import` cargo feature for a release or two, then is deleted.

## 8. Phases (each ends with tests passing, a commit on main, and CLI + MCP + desktop installed on monolith)

1. **Local DuckDB store.** `buckets::store`, schema + migration runner, port every command, TUI, desktop app and MCP;
   zero-question `init`; tests move from testcontainers Postgres to temp directories. Adds `parent_id`/`author`.
2. **Import from Postgres.** `buckets import-postgres`, tested against a Postgres fixture; manual updated.
3. **Server core + sync, no login yet.** Server crate rework, object + ops endpoints, `link`/`clone`/`sync`, outbox,
   conflict rules; tests run a real server in-process with two client repositories. Temporary static admin token.
4. **Authentik login.** OIDC broker, `buckets login/logout`, keyring, desktop sign-in and background sync,
   server-held locks; tests with a mock OIDC provider.
5. **Admin UI.** Users, repositories and roles, tokens, settings.
6. **Packaging and docs.** Server `.deb` + systemd + container image, NAS object import, manual chapters for
   "sharing with a server" and "running a server".

Out of scope for now: the Android/iOS folders, per-bucket permissions, web file browsing beyond today's REST routes.

## Decisions (2026-12-06)

1. Server metadata in DuckDB, file contents as content-addressed files on the server's disk.
2. One server hosts many repositories.
3. **Every bucket has exactly one owner.** Only the owner commits to it or changes it. Others never write into
   someone else's bucket: they take work out of it (through expectations) and put it in their own bucket.
4. Locks go away: with one owner per bucket there is nobody to lock against.
5. Repository access comes straight from Authentik groups. A user always has full control over their own buckets.
6. Server installs as a .deb with a systemd unit. Authentik runs at `https://auth.metatao.net`.
7. The NAS folder remote is dropped once the server exists.

### What single ownership changes in the plan above

- `buckets.owner` is a new column. Locally (no login) the owner is the OS user name; when a repository is first
  linked to a server, buckets owned by the local user are claimed by the logged-in account.
- **Who may do what** (enforced by the server, checked early by the client for a friendly message):
  - Bucket owner: commit, rollback, revert, rename, set kind, delete, add or remove members of a holder they own,
    and the producer side of expectations on their bucket (start, deliver, block).
  - Owner of the asking bucket: ask, accept ("met"), send back.
  - Repository admin: hand a bucket to another owner (someone left), archive buckets.
- **Taking work out of someone's bucket**:
  - Accepting a delivery copies the delivered files into your own bucket as a new commit that records where they
    came from (expectation, source bucket, source commit). Objects are shared by hash, so nothing is uploaded twice.
  - `buckets create <name> --from <their-bucket>` starts a bucket of your own as a copy of theirs at its latest
    (or a given) commit, with the same provenance.
- **Conflicts between people cannot happen.** The only remaining case is the same owner committing from two machines;
  the server rejects a commit whose parent is not the bucket's head, and `pull` then works exactly as today.
- Commits do not sync on their own: `buckets sync` (and the desktop's background sync when signed in) sends them.
- **Locks are removed** in phase 1 (`lock`/`unlock`/`locks` commands, MCP tools, desktop UI, `locks` table).
- **Roles from Authentik groups** (read on every login and token refresh; prefix configurable):
  - `buckets-admins`: server admin (admin UI, create repositories).
  - `buckets-<repo>`: member of that repository: sees all its buckets, creates own buckets, asks for and takes work.
  - `buckets-<repo>-admins`: repository admin (hand over buckets) on top of member rights.
  - The admin UI shows users, their groups and resulting rights, but does not edit them; that lives in Authentik.
- Admin UI therefore becomes: users (read-only roles, disable), repositories (create, archive, bucket handover),
  API tokens, settings.
- Server packaging: `.deb` + systemd only.
