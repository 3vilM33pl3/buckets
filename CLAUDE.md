# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## About Buckets

Buckets is a CLI tool for game asset and expectation management. It controls versions of work and sets/records expectations between collaborators. Each stage of the workflow is represented by a bucket containing resources to create game assets at specific production pipeline stages.

## Development Commands

### Building and Testing
- `cargo build` - Build the project
- `cargo build --release` - Build optimized release version
- `cargo test` - Run all tests
- `cargo test --release` - Run tests in release mode
- `cargo clippy` - Run linting checks (unwrap_used is denied)
- `cargo fmt` - Format code

### Running Single Tests
```bash
# Run a specific test file
cargo test --test test_cli_init

# Run a specific test function
cargo test test_cli_init

# Run with output visible (for debugging)
cargo test test_cli_init -- --nocapture

# Run ignored tests
cargo test -- --ignored
```

### Advanced Testing
- `cargo llvm-cov nextest --all-features --workspace --lcov --output-path lcov.info` - Generate code coverage report (requires cargo-llvm-cov and cargo-nextest)
- Tests use `#[serial]` from the `serial_test` crate for tests that need sequential execution
- Some tests use `#[ignore]` and must be explicitly run with `-- --ignored`

### Environment Variables for Tests
Tests need no database server or Docker: every test repository gets its own DuckDB file.
- `NO_NETWORK=1` - Skip tests requiring network
- `BUCKETS_NO_EMBEDDINGS=1` - Skip the embedding model (duplicate-expectation check)

The first build compiles DuckDB from C++ (a few minutes). Linking many test binaries in
parallel needs memory; `cargo test -j 8` keeps it in check.

## Architecture Overview

### Command Structure and Pattern
All commands follow a consistent trait-based pattern:

1. **Command Definition**: Each subcommand is defined as a struct in [args.rs](src/args.rs) (e.g., `InitCommand`, `CreateCommand`)
2. **Command Implementation**: Implementation lives in `src/commands/<command>.rs`
3. **BucketCommand Trait**: All commands implement the `BucketCommand` trait with:
   - `type Args` - The command's argument type
   - `fn new(args: &Self::Args) -> Self` - Constructor
   - `fn execute(&self) -> Result<(), BucketError>` - Execution logic
4. **Dispatch**: [main.rs](src/main.rs) dispatches commands via pattern matching on the `Command` enum

Example command structure:
```rust
pub struct MyCommand {
    args: MyCommandArgs,
}

impl BucketCommand for MyCommand {
    type Args = MyCommandArgs;

    fn new(args: &Self::Args) -> Self {
        Self { args: args.clone() }
    }

    fn execute(&self) -> Result<(), BucketError> {
        // Implementation
        Ok(())
    }
}
```

### Key Components
- **[args.rs](src/args.rs)**: CLI argument parsing using clap with `SharedArguments` (verbose, json flags) common to all commands
- **[errors.rs](src/errors.rs)**: Centralized error handling with `BucketError` enum using thiserror
- **[world.rs](src/world.rs)**: Global state management - tracks working directory, repo root, database path, active bucket, and verbose flag
- **[commands/mod.rs](src/commands/mod.rs)**: Defines `BucketCommand` trait and optional `CommandDispatcher` for centralized execution
- **utils/**: Reusable functions (path validation, security checks, compression, directory validation)
- **data/**: Core data structures (`Bucket`, `Commit`) with trait-based interfaces

### Configuration System
Buckets has a two-tier configuration system:

1. **Global Configuration** (`~/.buckets_config.toml`):
   - Managed via `buckets config --global`
   - Contains the NTP server setting
   - Inherited by new repositories

2. **Repository Configuration** (`.buckets/config`):
   - Created during `buckets init`
   - Inherits from global config
   - Can override global settings

### Database & Storage
- **DuckDB**, one file per repository: `.buckets/buckets.duckdb`. No server, setup or login.
- `src/db.rs`: `DatabaseManager` (`query`/`execute` with `$n` params, `row.get(i)`, transactions),
  migrations (`src/sql/duckdb/V<n>__*.sql`, listed in `MIGRATIONS`), busy-retry.
- One process may write at a time: the CLI opens the database per command; long-running
  readers (desktop, TUI, buckets-server) use `open_read_only` per read and never hold it.
- Lists are passed as parameters, e.g. `list_contains($1::UUID[], bucket_id)`.
- Every bucket has one owner (`buckets.owner`); commits record `parent_id` and `author`.
  There are no file locks.
- `buckets import-postgres` copies a pre-0.5 repository from PostgreSQL.
- File storage: Content-addressable, shared per repository in `.buckets/objects/` (legacy `.b/storage/` still read); commits store full manifests (V4 migration)
- File hashing: BLAKE3 for content integrity
- Compression: zstd for efficient storage
- UUID-based object identification

### Semantic Search
- Expectations use vector embeddings for duplicate detection
- Embedding model: `all-MiniLM-L6-v2` (384 dimensions) via Candle
- Model is lazily loaded and cached globally in `src/utils/embeddings.rs`
- First run downloads ~90MB model from HuggingFace Hub
- Stored as `FLOAT[384]`, compared with `array_cosine_distance` (>85% similarity warns)

### Thread-Local State
Defined in [main.rs](src/main.rs):
- `CURRENT_DIR`: Current working directory (used throughout the codebase)
- `EXIT`: Program exit code tracking
- Access via `CURRENT_DIR.with(|dir| dir.clone())`

### Error Handling
All errors use the centralized `BucketError` enum with:
- `From<io::Error>` implementation for seamless propagation with `?` operator
- `DatabaseError(String)` for database errors
- Custom error variants for domain-specific errors

### Logging
- Uses `env_logger` with configurable verbosity
- Default: warnings and errors only
- `-v` flag enables debug-level logging
- Initialize via `init_logging(verbose)` in [main.rs](src/main.rs:47)

## Testing Structure
- Integration tests in `tests/` directory
- One test file per command (e.g., `test_cli_init.rs`, `test_cli_commit.rs`)
- Common test utilities in [tests/common.rs](tests/common.rs)
- Uses `tempfile` crate for isolated test environments
- Uses `serial_test` crate with `#[serial]` for tests requiring sequential execution
- Uses `assert_cmd` for CLI testing

Test naming convention: `test_cli_<command>`

### Test Fixtures
- `RepoFixture` - Creates a test repository (with its DuckDB database) and a bucket
- `TestDatabase` - Kept only so older tests read the same; it no longer starts anything

## Project Structure
```
buckets/
├── src/
│   ├── args.rs              # CLI argument definitions
│   ├── main.rs              # Entry point, command dispatch
│   ├── errors.rs            # Error types
│   ├── world.rs             # Global state
│   ├── db.rs                # DuckDB repository database
│   ├── commands/            # Command implementations
│   │   ├── mod.rs          # BucketCommand trait
│   │   ├── init.rs, create.rs, commit.rs, expect.rs, ...
│   ├── data/                # Core data structures (Bucket, Commit)
│   ├── utils/               # Utility functions (compression, security, embeddings)
│   └── sql/duckdb/          # Schema migrations (V1, ...)
├── tests/                   # Integration tests (test_cli_*.rs)
│   └── common.rs           # Test fixtures (TestDatabase, RepoFixture)
└── debian/                  # Debian packaging
```

## Key Implementation Details

### Repository Structure
A buckets repository has this structure:
```
repo_name/
├── .buckets/
│   ├── config              # Repository configuration (TOML)
│   ├── buckets.duckdb      # Repository database
│   └── objects/            # Content-addressed file store (zstd)
└── bucket_name/            # Individual buckets
    └── .b/
        ├── info            # Bucket metadata (TOML: id, name, relative_bucket_path)
        └── storage/        # Compressed file storage (content-addressable)
```

### Static Arguments
The `ARGS` static in [main.rs](src/main.rs:23) is initialized lazily using `once_cell::Lazy` to parse CLI arguments once and make them globally available.

### Debian Packaging
- Build scripts: `build-deb.sh` (clean build) and `build-deb-fast.sh` (incremental)
- Package files in `debian/` directory
- Makefile at `Makefile.deb` for package building

### Diagnostics
- `buckets doctor` - Opens the repository database and tests the NTP server
- Useful for troubleshooting setup issues
