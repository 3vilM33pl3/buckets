#[cfg(test)]
pub mod tests {
    use assert_cmd::Command;
    use std::path::{Path, PathBuf};
    use std::{env, fs};
    use tempfile::tempdir;
    use uuid::Uuid;

    #[allow(dead_code)]
    pub fn get_test_dir() -> PathBuf {
        match env::var("TEST_DIR") {
            Ok(val) => PathBuf::from(val),
            Err(_) => tempdir().expect("error creating temp dir").keep(),
        }
    }

    /// Repositories keep their metadata in their own DuckDB file, so there is
    /// no database server to start. Kept so tests read the same.
    #[derive(Debug, Default)]
    #[allow(dead_code)]
    pub struct TestDatabase;

    #[allow(dead_code)]
    impl TestDatabase {
        pub fn new() -> Result<Self, String> {
            Ok(Self)
        }

        pub fn apply_database_url(&self) {}

        pub fn connection_string(&self) -> &str {
            ""
        }
    }

    #[derive(Debug)]
    #[allow(dead_code)]
    pub struct RepoFixture {
        pub repo_dir: PathBuf,
        pub bucket_dir: PathBuf,
        #[allow(dead_code)]
        temp_dir: PathBuf,
        #[allow(dead_code)]
        db: TestDatabase,
    }

    #[allow(dead_code)]
    impl RepoFixture {
        pub fn new() -> Result<Self, String> {
            let db = TestDatabase::new()?;
            db.apply_database_url();

            let temp_dir = get_test_dir();
            let repo_name = format!("repo_{}", Uuid::new_v4().simple());
            let bucket_name = format!("bucket_{}", Uuid::new_v4().simple());

            run_buckets_command(&temp_dir, ["init", &repo_name]);
            let repo_dir = temp_dir.join(&repo_name);
            let buckets_dir = repo_dir.join(".buckets");

            if !buckets_dir.exists() {
                return Err(format!(
                    "Init command did not create .buckets at {}",
                    buckets_dir.display()
                ));
            }

            let bucket_dir = provision_bucket(&repo_dir, &bucket_name, db.connection_string())?;

            Ok(Self {
                repo_dir,
                bucket_dir,
                temp_dir,
                db,
            })
        }
    }

    #[allow(dead_code)]
    fn run_buckets_command<'a>(dir: &Path, args: impl IntoIterator<Item = &'a str>) {
        let mut cmd = Command::cargo_bin("buckets").expect("failed to run command");
        cmd.current_dir(dir);
        for arg in args {
            cmd.arg(arg);
        }
        cmd.assert().success();
    }

    fn provision_bucket(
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
        let info_path = bucket_dir.join(".b").join("info");
        fs::write(&info_path, info_content)
            .map_err(|e| format!("Failed to write bucket info: {}", e))?;

        register_bucket(repo_dir, bucket_id, bucket_name)?;

        Ok(bucket_dir)
    }

    /// Add a bucket row to the repository's database, the way `create` does.
    #[allow(dead_code)]
    pub fn register_bucket(repo_dir: &Path, id: Uuid, name: &str) -> Result<(), String> {
        let path = repo_dir.join(".buckets").join("buckets.duckdb");
        let conn = duckdb::Connection::open(&path).map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO buckets (id, name, path) VALUES (?, ?, ?)",
            duckdb::params![id.to_string(), name, name],
        )
        .map_err(|e| format!("Failed to insert bucket row: {}", e))?;
        Ok(())
    }
}
