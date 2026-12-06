mod common;

/// Two copies of one repository share a database and a remote store. A copy
/// that is behind must not commit (that would put back older files) until it
/// pulls; a pull keeps edits to files nobody else changed.
#[cfg(test)]
mod tests {
    use crate::common::tests::{get_test_dir, TestDatabase};
    use serial_test::serial;
    use std::fs;
    use std::path::Path;
    use std::process::Output;

    fn run(dir: &Path, args: &[&str]) -> Output {
        assert_cmd::Command::cargo_bin("buckets")
            .expect("buckets binary")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("run buckets")
    }

    fn ok(dir: &Path, args: &[&str]) -> String {
        let out = run(dir, args);
        assert!(
            out.status.success(),
            "buckets {:?} failed: {}{}",
            args,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn fails(dir: &Path, args: &[&str]) -> String {
        let out = run(dir, args);
        assert!(
            !out.status.success(),
            "buckets {:?} should have failed",
            args
        );
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).expect("read file")
    }

    fn copy_dir(from: &Path, to: &Path) {
        let status = std::process::Command::new("cp")
            .arg("-a")
            .arg(from)
            .arg(to)
            .status()
            .expect("cp");
        assert!(status.success());
    }

    #[test]
    #[serial]
    #[ignore = "two copies no longer share one database; returns with the sync server"]
    fn commit_refuses_when_behind_until_pulled() {
        let db = match TestDatabase::new() {
            Ok(db) => db,
            Err(message) => {
                eprintln!("Skipping commit-behind test: {message}");
                return;
            }
        };
        db.apply_database_url();
        let base = get_test_dir();
        let remote = base.join("remote_store");
        fs::create_dir_all(&remote).expect("remote dir");

        // Anna's copy: one bucket with two files.
        let anna = base.join("anna");
        fs::create_dir_all(&anna).expect("dir");
        ok(&anna, &["init", "game"]);
        let anna_root = anna.join("game");
        ok(&anna_root, &["create", "art"]);
        ok(
            &anna_root,
            &["remote", "set", remote.to_str().expect("utf8")],
        );
        let a = anna_root.join("art");
        fs::write(a.join("x.txt"), "x1").expect("write");
        fs::write(a.join("y.txt"), "y1").expect("write");
        ok(&a, &["commit", "first"]);
        ok(&anna_root, &["push"]);

        // Ben copies the repository, so he starts at the same commit.
        let ben = base.join("ben");
        fs::create_dir_all(&ben).expect("dir");
        copy_dir(&anna_root, &ben.join("game"));
        let b = ben.join("game").join("art");

        // Anna changes x and commits; Ben edits y and tries to commit.
        fs::write(a.join("x.txt"), "x2").expect("write");
        ok(&a, &["commit", "anna changes x"]);
        ok(&anna_root, &["push"]);
        fs::write(b.join("y.txt"), "y2").expect("write");
        let refused = fails(&b, &["commit", "ben changes y"]);
        assert!(refused.contains("buckets pull"), "{refused}");
        assert!(refused.contains("anna changes x"), "{refused}");

        // Pulling brings x2 and keeps Ben's edit to y; now the commit goes in
        // and does not put x back.
        let pulled = ok(&b, &["pull"]);
        assert!(pulled.contains("kept your edit: y.txt"), "{pulled}");
        assert_eq!(read(&b.join("x.txt")), "x2");
        assert_eq!(read(&b.join("y.txt")), "y2");
        ok(&b, &["commit", "ben changes y"]);
        ok(&ben.join("game"), &["push"]);
        ok(&a, &["pull"]);
        assert_eq!(read(&a.join("x.txt")), "x2");
        assert_eq!(read(&a.join("y.txt")), "y2");

        // A real conflict: both change y. Ben's pull keeps his edit but stays
        // behind, so commit still refuses; --force commits his version.
        fs::write(a.join("y.txt"), "y-anna").expect("write");
        ok(&a, &["commit", "anna changes y"]);
        ok(&anna_root, &["push"]);
        fs::write(b.join("y.txt"), "y-ben").expect("write");
        let pulled = fails(&b, &["pull"]);
        assert!(pulled.contains("conflict: y.txt"), "{pulled}");
        assert_eq!(read(&b.join("y.txt")), "y-ben");
        fails(&b, &["commit", "ben again"]);
        ok(&b, &["commit", "ben wins", "--force"]);
        ok(&b, &["commit", "nothing new"]);
    }
}
