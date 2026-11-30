mod common;

#[cfg(test)]
mod tests {
    use crate::common::tests::RepoFixture;
    use serial_test::serial;
    use std::path::Path;

    fn buckets(dir: &Path, args: &[&str]) -> assert_cmd::assert::Assert {
        assert_cmd::Command::cargo_bin("buckets")
            .expect("failed to run command")
            .current_dir(dir)
            .env("BUCKETS_NO_EMBEDDINGS", "1")
            .args(args)
            .assert()
    }

    fn json(dir: &Path, args: &[&str]) -> serde_json::Value {
        let mut all = args.to_vec();
        all.push("--json");
        let out = buckets(dir, &all).success().get_output().stdout.clone();
        serde_json::from_slice(&out).expect("valid JSON")
    }

    fn fixture() -> Option<RepoFixture> {
        match RepoFixture::new() {
            Ok(f) => Some(f),
            Err(message) => {
                eprintln!("Skipping holder test: {message}");
                None
            }
        }
    }

    /// A bucket can sit in several holders at once, holders can be nested,
    /// and cycles are refused.
    #[test]
    #[serial]
    fn test_cli_holder_semilattice() {
        let Some(f) = fixture() else { return };
        let repo = f.repo_dir.as_path();
        for name in ["texturing", "island", "act1"] {
            buckets(repo, &["create", name]).success();
        }
        buckets(repo, &["create", "brick", "--in", "texturing", "--in", "island"]).success();
        buckets(repo, &["holder", "add", "act1", "island"]).success();
        buckets(repo, &["holder", "kind", "texturing", "Discipline"]).success();

        let list = json(repo, &["holder", "list"]);
        let find = |name: &str| {
            list["buckets"]
                .as_array()
                .and_then(|a| a.iter().find(|b| b["name"] == name).cloned())
                .expect("bucket listed")
        };
        let brick = find("brick");
        let held_by: Vec<&str> = brick["held_by"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
        assert!(held_by.contains(&"texturing") && held_by.contains(&"island"));
        assert_eq!(find("texturing")["kind"], "discipline");
        assert_eq!(find("act1")["holds"][0], "island");

        // act1 holds island holds brick: brick cannot hold act1.
        buckets(repo, &["holder", "add", "brick", "act1"]).failure();
        buckets(repo, &["holder", "add", "brick", "brick"]).failure();

        let removed = json(repo, &["holder", "remove", "island", "brick"]);
        assert_eq!(removed["removed"][0], "brick");
    }

    /// Asked -> Working -> Delivered (pinned to a commit) -> Met.
    #[test]
    #[serial]
    fn test_cli_expectation_lifecycle() {
        let Some(f) = fixture() else { return };
        let repo = f.repo_dir.as_path();
        buckets(repo, &["create", "texturing"]).success();
        buckets(repo, &["create", "engine"]).success();
        let tex = repo.join("texturing");
        std::fs::write(tex.join("T_Brick.png"), b"not really a png").unwrap();
        buckets(&tex, &["commit", "brick"]).success();

        let made = json(repo, &["expect", "Brick set", "--from", "texturing", "--in-bucket", "engine"]);
        let id = made["expectation"].as_str().unwrap().to_string();

        assert_eq!(json(repo, &["expectation", "start", &id])["status"], "working");
        // Files must be committed.
        buckets(repo, &["expectation", "deliver", &id, "--file", "missing.png"]).failure();
        let delivered = json(repo, &["expectation", "deliver", &id, "--file", "T_Brick.png"]);
        assert_eq!(delivered["status"], "delivered");
        assert!(delivered["delivered_commit"].is_string());

        let list = json(repo, &["expectation", "list", "--bucket", "engine"]);
        let e = &list["expectations"][0];
        assert_eq!(e["delivered_files"][0], "T_Brick.png");
        assert_eq!(e["from"], "texturing");

        // Sent back, delivered again, then accepted.
        assert_eq!(json(repo, &["expectation", "reopen", &id, "--note", "darker"])["status"], "working");
        json(repo, &["expectation", "deliver", &id]);
        assert_eq!(json(repo, &["expectation", "accept", &id])["status"], "met");
        buckets(repo, &["expectation", "block", &id, "--reason", "x"]).failure();
    }

    /// Finalizing a request from another bucket delivers it; it is not met
    /// until that bucket accepts.
    #[test]
    #[serial]
    fn test_cli_finalize_delivers_but_does_not_meet() {
        let Some(f) = fixture() else { return };
        let repo = f.repo_dir.as_path();
        buckets(repo, &["create", "modelling"]).success();
        buckets(repo, &["create", "engine"]).success();
        json(repo, &["expect", "Lock gate", "--from", "modelling", "--in-bucket", "engine"]);
        json(repo, &["finalize", "modelling", "--all"]);
        let list = json(repo, &["expectation", "list", "--bucket", "engine"]);
        assert_eq!(list["expectations"][0]["status"], "delivered");
    }
}
