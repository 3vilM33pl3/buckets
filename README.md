[![Rust](https://github.com/3vilM33pl3/buckets/actions/workflows/ci.yml/badge.svg)](https://github.com/3vilM33pl3/buckets/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/3vilM33pl3/buckets/graph/badge.svg?token=Kolp8rdCwL)](https://codecov.io/gh/3vilM33pl3/buckets)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](https://opensource.org/licenses/Apache-2.0)

# Buckets

A CLI tool for game asset and expectation management that controls versions of work and sets/records expectations between collaborators.

## Overview

Buckets is a version control and workflow management tool designed specifically for game asset creation. Every stage of the workflow is represented by a bucket containing all the resources needed to create game assets at specific production pipeline stages.

### Key Features

- **Version Control**: Track and manage multiple versions of game assets
- **Bucket-based Workflow**: Organize work into buckets representing different pipeline stages
- **Expectation Management**: Define and check requirements between workflow stages
- **File Integrity**: BLAKE3 hashing ensures file integrity
- **Compression**: Built-in zstd compression for efficient storage
- **Semantic Search**: AI-powered duplicate detection for expectations
- **Zero setup**: every repository keeps its data in its own DuckDB file (`.buckets/buckets.duckdb`); no database server, configuration or login

### How It Works

The workflow is represented by linking buckets together through expectations, where the output of one bucket becomes the input of another. Expectations are simple rules that indicate what a bucket needs to finalize its work.

#### Example Workflow

Consider creating a 3D model for a game that needs concept art and textures:

**Bucket 1: Concept Art**
- Expectations:
  1. Has a mood board
  2. Has concept art
  3. Concept art is approved by art director

**Bucket 2: 3D Model**
- Expectations:
  1. Has concept art for the model
  2. Has a 3D model
  3. Has textures for the model

Once the concept art is ready and approved, you finalize the bucket. The 3D model bucket automatically receives the latest version of the concept art, satisfying its first expectation.

## Manual

The user manual is in [docs/manual](docs/manual/index.html): what Buckets is, three
quickstarts (set up a repository, create and fill a bucket, your first expectation),
guides and a full command reference. Open `docs/manual/index.html` in a browser.

## Desktop app

`buckets-desktop/` is a desktop app (Tauri) with a pipeline board, visual
texture diffs, an expectation map and history, aimed at artists as well as
programmers. See [buckets-desktop/README.md](buckets-desktop/README.md).

## MCP server (AI assistants)

`buckets-mcp/` is an [MCP](https://modelcontextprotocol.io) server, so Claude Code
and other AI assistants can read and change a Buckets repository. It speaks MCP over
stdio and runs the installed `buckets` CLI with `--json` for each tool call: status,
list, history, stats, holders, expectations, check, create, commit,
expect, expectation steps, finalize, holder changes, stash, revert, rollback,
push and pull. Every tool takes an optional `path` (the directory to run in).

```bash
cargo install --path buckets-mcp --locked
claude mcp add --scope user buckets -- buckets-mcp
```

Options: `--buckets-bin PATH` (or `BUCKETS_BIN`) picks the CLI, `--timeout SECONDS`
(default 300) stops a stuck command, `--dir DIR` sets the default directory.

## Installation

### From Source

```bash
# Clone the repository
git clone https://github.com/3vilM33pl3/buckets.git
cd buckets

# Build with Cargo
cargo build --release

# The binary will be at target/release/buckets
```

### Debian and Ubuntu

```bash
packaging/debian/build.sh        # needs Docker; builds in a Debian 12 container
sudo apt install ./target/deb/buckets_0.5.0_amd64.deb ./target/deb/buckets-desktop_0.5.0_amd64.deb
sudo apt install ./target/deb/buckets-server_0.5.0_amd64.deb   # only on the server
```

Three packages: `buckets` (the CLI and `buckets-mcp`, with the manual in
`/usr/share/buckets/manual`), `buckets-desktop` (the app, in the launcher) and
`buckets-server` (runs as the `buckets-server` systemd service; settings in
`/etc/buckets-server/config.toml`). They are built on Debian 12, so they install on
Debian 12+ and Ubuntu 22.04+. `ONLY="buckets buckets-server" packaging/debian/build.sh`
builds a subset.

### Arch Linux and Omarchy

```bash
cd packaging/arch
makepkg -f
sudo pacman -U buckets-0.5.0-1-x86_64.pkg.tar.zst buckets-desktop-0.5.0-1-x86_64.pkg.tar.zst
sudo pacman -U buckets-server-0.5.0-1-x86_64.pkg.tar.zst      # only on the server
```

The same three packages, built from this checkout. The server package adds a `buckets`
system user and the `buckets-server` service; enable it with
`sudo systemctl enable --now buckets-server` after editing its settings.

### macOS

From the release page (built for both Apple silicon and Intel, macOS 11+):

- **Desktop app:** open `Buckets_<version>_universal.dmg` and drag Buckets to
  Applications. The `buckets` CLI is inside the app, so nothing else is needed.
- **CLI:** unpack `buckets-<version>-macos.tar.gz` and put `buckets` and `buckets-mcp`
  on your PATH:

```bash
tar xzf buckets-0.5.0-macos.tar.gz
sudo install buckets-0.5.0-macos/buckets buckets-0.5.0-macos/buckets-mcp /usr/local/bin/
```

The downloads aren't notarized by Apple yet, so macOS blocks them the first time. Clear
the download flag once:

```bash
xattr -dr com.apple.quarantine /Applications/Buckets.app
xattr -d com.apple.quarantine /usr/local/bin/buckets /usr/local/bin/buckets-mcp
```

## Commands

### Moving from PostgreSQL

Versions before 0.5 kept metadata in a PostgreSQL database. Run this once inside each
such repository; it copies that repository's buckets, commits, expectations, pebbles and
holders into `.buckets/buckets.duckdb` and leaves the PostgreSQL data untouched:

```bash
buckets import-postgres --dry-run   # see what would be copied
buckets import-postgres             # uses .buckets/db_config.toml, or --url postgresql://...
```

Commands print a reminder in repositories that still need it.

### buckets-server

`buckets-server` is a separate install that makes Buckets multi-user: it holds the
shared copy of every repository (metadata in DuckDB, file contents by hash) and is
the point everyone syncs through. Nobody needs it to use Buckets alone.

```bash
buckets-server --data /var/lib/buckets-server serve --listen 0.0.0.0:8740
buckets-server --data /var/lib/buckets-server token add ci --admin   # a token for a build machine
buckets-server --data /var/lib/buckets-server repo list
```

People sign in through Authentik (any OpenID Connect provider works). Put a
`config.toml` in the data folder:

```toml
public_url = "https://buckets.example.com"   # where people reach the server

[oidc]
issuer = "https://auth.metatao.net/application/o/buckets/"
client_id = "..."
client_secret_file = "/etc/buckets-server/oidc-secret"
admin_group = "buckets-admins"   # runs the server, creates repositories
group_prefix = "buckets-"        # buckets-<repo>: member; buckets-<repo>-admins: can hand buckets over
```

In Authentik: create an OAuth2/OpenID provider (confidential client, redirect URI
`https://buckets.example.com/auth/callback`, scopes `openid profile email`; the profile
scope carries `groups`), an application for it with the slug `buckets`, and the groups
above. Rights are read from the groups at every sign-in; login tokens last 30 days.
Admin pages live at `/admin` (server admins only; sign in with Authentik or an admin
token): everyone who has signed in and their groups (turn an account off), repositories
(create one, hand a bucket to a new owner), sign-in tokens (revoke) and the settings with
a check that the sign-in provider answers.

Tokens made with `buckets-server token add <user> [--admin]` (build machines, or servers
without a provider) are members of every repository; `--admin` also makes them admins.

### Repository Management

#### `buckets init <repo_name>`
Initialize a new buckets repository.

```bash
buckets init my_game_assets
```

### Bucket Operations

#### `buckets create <bucket_name>`
Create a new bucket for content. Run it from the repository's top folder.
`--in <holder>` (repeatable) puts it in holding buckets, `--kind <kind>` says what
kind of grouping it is.

```bash
buckets create concept_art
buckets create brick --in texturing --in "Lock 12"
buckets create texturing --kind discipline
```

#### `buckets list`
List the buckets of this repository (other repositories sharing the database are left out).

```bash
buckets list
```

### Version Control

#### `buckets commit <message>`
Save the current state of a bucket with a descriptive message.

```bash
buckets commit "Added character concept sketches"
```

#### `buckets history`
Show commits, newest first: the current bucket's inside a bucket folder, every
bucket's in the repository at its top folder.

```bash
buckets history
```

#### `buckets status`
Inside a bucket: which files are new, modified or deleted since the last commit.
At the repository's top folder: the repository's buckets.

```bash
buckets status
```

#### `buckets stats`
Display statistics about the bucket and repository.

```bash
buckets stats
```

### File Management

#### `buckets revert <file>`
Restore a specific file from a previous commit.

```bash
# Restore from the most recent commit
buckets revert assets/model.blend

# Restore from a specific commit
buckets revert assets/model.blend --commit abc123def
```

#### `buckets rollback [--path <file>]`
Discard uncommitted changes and restore files to their state in the last commit.

```bash
# Rollback all changes
buckets rollback

# Rollback a specific file
buckets rollback --path assets/texture.png
```

#### `buckets stash`
Set uncommitted changes aside and put the bucket back to its last commit.
Stashes are kept per bucket in `.b/stash.json`, with contents in the shared object store.

```bash
buckets stash                   # same as: buckets stash save
buckets stash save -m "wip"
buckets stash list
buckets stash pop               # re-apply the newest stash
buckets stash drop
```

### Sharing through a server
Every bucket has one owner. Only the owner commits to it or changes it; others ask for
work with expectations and take what is delivered into buckets of their own, so two
people never edit the same bucket.

```bash
buckets login https://buckets.example.com                  # sign in through the browser (--device: no browser here)
buckets link https://buckets.example.com                   # share this repository (made on the server if new)
buckets clone https://buckets.example.com canalgame        # someone else gets a copy, files included
buckets sync                                               # send your changes, bring in everyone else's
buckets pull                                               # sync, then update working files
buckets pull --force                                       # also overwrite local, uncommitted edits
buckets link                                               # show the link; `buckets unlink` stops syncing
```

`push` is the same as `sync`. A sync sends only rows changed since the last one and the
files new commits need; the server refuses changes you may not make (another person's
bucket) and the copy goes back to the server's version. Tokens are saved per server in
`~/.config/buckets/tokens.toml`; `BUCKETS_TOKEN` overrides.

A commit stores the whole bucket, so `commit` refuses when the bucket has commits this
copy doesn't have yet (made on another of your machines). Run `buckets pull`, which keeps
your edits to files nobody else changed, then commit. The copy's base commit is kept in
`.b/head`.

### Expectations and Workflow

#### `buckets expect`
Record what a bucket expects from another bucket (`--from`), in the current bucket
or in `--in-bucket`. Without `--from` it is the bucket's own goal.

```bash
cd modelling
buckets expect "Side view of the narrowboat" --from concept
buckets expect "Hull texture, 2k" --from texturing --in-bucket modelling --no-similarity
```

#### `buckets expectation` (alias `exp`)
Move an expectation through its steps: asked, in progress, delivered, met (or blocked).
Name it by an id prefix (from `list`) or its exact description.

```bash
buckets expectation list [--bucket modelling]
buckets expectation start 9162
buckets expectation deliver 9162 --file boat_side.png   # pinned to the latest commit
buckets expectation accept 9162                         # met
buckets expectation reopen 9162 --note "Cabin windows are missing"
buckets expectation block 9162 --reason "Waiting for the hull measurements"
```

#### `buckets check`
Show a bucket's expectations with their state, and its burden (active pebbles).

```bash
buckets check [bucket]
```

#### `buckets finalize`
Resolve active pebbles in a bucket. Prompts with a menu in a terminal; scripts and
agents pass `--all` or `--pebble <id or description>` (repeatable).

```bash
buckets finalize
buckets finalize --all
buckets finalize --pebble "Concept art is approved"
```

### Buckets in buckets
A bucket can hold other buckets, and sit in several holders at once (a semilattice,
not a tree). Holders group buckets without moving folders.

```bash
buckets holder add texturing brick foliage
buckets holder remove texturing foliage
buckets holder kind "Lock 12" place      # "none" clears it
buckets holder list
```

### Diagnostics

```bash
buckets doctor              # this repository's database (if in one) and the time server
buckets doctor --use-repo   # fail when not run inside a repository
```

### Scripting and agents
Every command accepts `--json` (before or after its arguments) and prints
machine-readable output, for example `buckets status --json` or `buckets commit "msg" --json`.
`buckets expect --no-similarity` (or `BUCKETS_NO_EMBEDDINGS=1`) skips the duplicate check and
the embedding model download.

### Database Operations

#### `buckets schema`
Display or manage the database schema.

```bash
buckets schema
```

## Development

### Prerequisites

- Rust 1.70 or later
- Cargo
- A C++ compiler (DuckDB is built from source the first time; it takes a few minutes)

### Building from Source

```bash
# Debug build
cargo build

# Release build
cargo build --release

# Run tests
cargo test

# Run with verbose logging
buckets -v <command>
```

### VSCode Setup

For VSCode development:

```bash
# Copy the settings template
cp .vscode/settings.json.template .vscode/settings.json

# Adjust rust-analyzer settings to match your toolchain
```

### Project Structure

```
buckets/
├── src/
│   ├── commands/     # Command implementations
│   ├── data/         # Data structures
│   ├── utils/        # Utility functions
│   └── main.rs       # Entry point
├── tests/            # Integration tests
├── docs/             # Documentation
└── debian/           # Debian packaging files
```

## Technical Details

- **Storage**: File contents are stored once per repository, zstd-compressed and named by their
  BLAKE3 hash, in `.buckets/objects/<2 hex>/<rest>`. Identical files in different buckets are
  stored once. Writes go to a temporary file, are fsynced and then renamed, so a crash never
  leaves a half-written object. Repositories made by older versions kept objects in each
  bucket's `.b/storage/`; those are still read.
- **Commits**: Each commit records a full manifest (every file and its hash), so unchanged and
  deleted files are tracked exactly. The commit and its file rows are written in one database
  transaction after the objects are stored. Commits made by versions before 0.5 only recorded
  changed files; their history is read by folding earlier commits together.
- **Status cache**: `.b/index.json` caches each file's size, modification time and hash, so
  `status` and `commit` only re-hash files that changed. Hashing uses a 1 MiB buffer and all CPU cores.
- **Database**: each repository has one DuckDB file, `.buckets/buckets.duckdb`, holding
  buckets (each with one owner), commits (with parent and author), expectations, pebbles and
  holder links. The schema is `buckets schema`. DuckDB lets one program write at a time: the CLI
  opens it per command, while the desktop app, TUI and server only open it briefly to read, so
  they never block the CLI. A command that finds the database busy retries for a few seconds.
- **Duplicate expectations**: sentence embeddings (all-MiniLM-L6-v2, 384 numbers) are stored
  with each expectation and compared with DuckDB's `array_cosine_distance`.

## Contributing

Contributions are welcome! Please feel free to submit a Pull Request.

## License

This work is dual-licensed under Apache 2.0 and MIT.
You can choose between one of them if you use this work.

`SPDX-License-Identifier: Apache-2.0 OR MIT`
