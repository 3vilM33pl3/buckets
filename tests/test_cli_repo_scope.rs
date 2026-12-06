mod common;

/// One database can hold several repositories. `list`, `status`, `stats` and
/// `history` must only show the buckets and commits of the repository they run in,
/// and `history` inside a bucket only that bucket's commits.
#[cfg(test)]
mod tests {
    use crate::common::tests::{get_test_dir, TestDatabase};
    use serial_test::serial;
    use std::path::Path;

    fn buckets(dir: &Path, args: &[&str]) -> String {
        let out = assert_cmd::Command::cargo_bin("buckets")
            .expect("buckets binary")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("run buckets");
        assert!(
            out.status.success(),
            "buckets {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn make_repo(base: &Path, repo: &str, bucket: &str) -> std::path::PathBuf {
        buckets(base, &["init", repo]);
        let root = base.join(repo);
        buckets(&root, &["create", bucket]);
        let bucket_dir = root.join(bucket);
        std::fs::write(bucket_dir.join(format!("{bucket}.txt")), bucket).expect("write file");
        buckets(&bucket_dir, &["commit", &format!("first {bucket}")]);
        root
    }

    #[test]
    #[serial]
    fn commands_only_show_their_own_repository() {
        let db = match TestDatabase::new() {
            Ok(db) => db,
            Err(message) => {
                eprintln!("Skipping repository scope test: {message}");
                return;
            }
        };
        db.apply_database_url();
        let base = get_test_dir();
        let a = make_repo(&base, "scope_repo_a", "alpha");
        let b = make_repo(&base, "scope_repo_b", "beta");
        buckets(&a, &["create", "gamma"]);
        std::fs::write(a.join("gamma").join("g.txt"), "g").expect("write file");
        buckets(&a.join("gamma"), &["commit", "first gamma"]);

        let list = buckets(&a, &["list"]);
        assert!(list.contains("alpha") && list.contains("gamma"), "{list}");
        assert!(
            !list.contains("beta"),
            "repo a lists repo b's bucket: {list}"
        );

        let status = buckets(&a, &["status"]);
        assert!(status.contains("2 buckets"), "{status}");
        assert!(!status.contains("beta"), "{status}");
        assert!(
            !status.contains("RepositoryConfig"),
            "debug output: {status}"
        );

        let stats: serde_json::Value =
            serde_json::from_str(&buckets(&a, &["stats", "--json"])).expect("stats json");
        assert_eq!(stats["bucket_count"], 2);
        assert_eq!(stats["total_commits"], 2);

        let history = buckets(&a, &["history"]);
        assert!(history.contains("first alpha") && history.contains("first gamma"));
        assert!(!history.contains("first beta"), "{history}");

        let in_bucket = buckets(&a.join("alpha"), &["history"]);
        assert!(in_bucket.contains("first alpha"), "{in_bucket}");
        assert!(
            !in_bucket.contains("first gamma"),
            "bucket history shows another bucket: {in_bucket}"
        );

        let other = buckets(&b, &["list"]);
        assert!(
            other.contains("beta") && !other.contains("alpha"),
            "{other}"
        );
    }
}
