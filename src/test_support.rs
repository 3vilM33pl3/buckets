/// Helpers for tests that need a repository with buckets.
///
/// Repositories keep their metadata in their own DuckDB file, so tests need
/// no database server. `TestDatabase` and `connection_string` remain so older
/// tests read the same; they no longer start or point at anything.
pub mod docker {
    use std::fs;
    use std::path::{Path, PathBuf};
    use uuid::Uuid;

    #[derive(Debug, Default)]
    pub struct TestDatabase;

    impl TestDatabase {
        pub fn new() -> Option<Self> {
            Some(Self)
        }

        pub fn connection_string(&self) -> &str {
            ""
        }
    }

    /// Make a bucket folder and register it in the repository's database.
    pub fn create_bucket_for_tests(
        repo_dir: &Path,
        bucket_name: &str,
        _connection_string: &str,
    ) -> Result<PathBuf, String> {
        let bucket_dir = repo_dir.join(bucket_name);
        let storage_dir = bucket_dir.join(".b").join("storage");
        fs::create_dir_all(&storage_dir)
            .map_err(|e| format!("Failed to create bucket storage: {}", e))?;

        let bucket_id = Uuid::new_v4();
        let info_content = format!(
            "id = \"{}\"\nname = \"{}\"\nrelative_bucket_path = \"{}\"\n",
            bucket_id, bucket_name, bucket_name
        );
        fs::write(bucket_dir.join(".b").join("info"), info_content)
            .map_err(|e| format!("Failed to write bucket info: {}", e))?;

        let path = crate::db::db_path(&repo_dir.join(".buckets"));
        let db = crate::db::DatabaseManager::open(&path).map_err(|e| e.to_string())?;
        let name = bucket_name.to_string();
        let runtime =
            tokio::runtime::Runtime::new().map_err(|e| format!("Runtime error: {}", e))?;
        runtime
            .block_on(db.execute(
                "INSERT INTO buckets (id, name, path) VALUES ($1, $2, $3)",
                &[&bucket_id, &name, &name],
            ))
            .map_err(|e| format!("Failed to insert bucket row: {}", e))?;
        Ok(bucket_dir)
    }

    /// Nothing to prepare: each repository creates its own database.
    pub fn ensure_database_initialized(_connection_string: &str) {}
}

/// A command for the `buckets` binary, for unit tests inside the binary crate.
///
/// `assert_cmd::Command::cargo_bin` guesses the binary's location from the test
/// executable's path. Newer Cargo versions put test executables under a
/// separate build directory, so that guess fails; fall back to the binary
/// Cargo uplifts into `target/<profile>/`.
#[allow(clippy::expect_used)]
pub fn buckets_command() -> assert_cmd::Command {
    if let Ok(cmd) = assert_cmd::Command::cargo_bin("buckets") {
        return cmd;
    }
    let exe = std::env::current_exe().expect("current test executable");
    let name = format!("buckets{}", std::env::consts::EXE_SUFFIX);
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target"));
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join(&name))
        .chain(std::iter::once(target_dir.join(profile).join(&name)))
        .find(|candidate| candidate.is_file())
        .map(assert_cmd::Command::new)
        .expect("buckets binary not found; run `cargo build` first")
}
