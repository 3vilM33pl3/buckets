// SPDX-License-Identifier: MIT
//! End to end: a real server in this process, and the real `buckets` CLI as
//! two people (mara and sam) and a second machine of mara's.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;

use buckets_server::{tokens, AppState};

fn cli() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let status = Command::new(env!("CARGO"))
        .args(["build", "-q", "-p", "buckets", "--bin", "buckets"])
        .current_dir(manifest.join(".."))
        .status()
        .unwrap_or_else(|e| panic!("cargo build: {e}"));
    assert!(status.success(), "building the buckets CLI failed");
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("..").join("target"));
    target.join("debug").join(format!("buckets{}", std::env::consts::EXE_SUFFIX))
}

struct Person {
    token: String,
    tokens_file: PathBuf,
}

struct World {
    cli: PathBuf,
    url: String,
    _dir: tempfile::TempDir,
    base: PathBuf,
}

impl World {
    fn run(&self, who: &Person, dir: &Path, args: &[&str]) -> Output {
        Command::new(&self.cli)
            .args(args)
            .current_dir(dir)
            .env_remove("BUCKETS_USER")
            .env("BUCKETS_TOKEN", &who.token)
            .env("BUCKETS_TOKENS_FILE", &who.tokens_file)
            .env("BUCKETS_NO_EMBEDDINGS", "1")
            .output()
            .unwrap_or_else(|e| panic!("run buckets: {e}"))
    }

    fn ok(&self, who: &Person, dir: &Path, args: &[&str]) -> String {
        let out = self.run(who, dir, args);
        assert!(
            out.status.success(),
            "buckets {:?} failed:\n{}{}",
            args,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn fails(&self, who: &Person, dir: &Path, args: &[&str]) -> String {
        let out = self.run(who, dir, args);
        assert!(!out.status.success(), "buckets {:?} should have failed", args);
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    }

    fn json(&self, who: &Person, dir: &Path, args: &[&str]) -> serde_json::Value {
        let mut a = args.to_vec();
        a.push("--json");
        serde_json::from_str(&self.ok(who, dir, &a)).unwrap_or_else(|e| panic!("json: {e}"))
    }
}

fn start() -> (World, Person, Person) {
    let cli = cli();
    let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let data = dir.path().join("server");
    let (tx, rx) = std::sync::mpsc::channel();
    let data_for_server = data.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap_or_else(|e| panic!("{e}"));
        rt.block_on(async move {
            let state = Arc::new(
                AppState::open(&data_for_server)
                    .await
                    .unwrap_or_else(|e| panic!("open server: {e}")),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .unwrap_or_else(|e| panic!("{e}"));
            let addr = listener.local_addr().unwrap_or_else(|e| panic!("{e}"));
            let _ = tx.send(addr);
            let _ = buckets_server::serve(listener, state, std::future::pending()).await;
        });
    });
    let addr = rx.recv().unwrap_or_else(|e| panic!("{e}"));
    // Mara runs the server (creates repositories); Sam is a member.
    let person = |name: &str| Person {
        token: tokens::add(&data, name, name == "mara").unwrap_or_else(|e| panic!("{e}")),
        tokens_file: dir.path().join(format!("tokens-{}.toml", name)),
    };
    let (mara, sam) = (person("mara"), person("sam"));
    let base = dir.path().join("work");
    std::fs::create_dir_all(&base).unwrap_or_else(|e| panic!("{e}"));
    (
        World {
            cli,
            url: format!("http://{}", addr),
            base,
            _dir: dir,
        },
        mara,
        sam,
    )
}

fn write(path: &Path, text: &str) {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).unwrap_or_else(|e| panic!("{e}"));
    }
    std::fs::write(path, text).unwrap_or_else(|e| panic!("{e}"));
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{} {e}", path.display()))
}

#[test]
fn two_people_share_a_repository_through_the_server() {
    let (w, mara, sam) = start();

    // Mara works alone first, then links the repository to the server.
    w.ok(&mara, &w.base, &["init", "studio"]);
    let studio = w.base.join("studio");
    w.ok(&mara, &studio, &["create", "concept"]);
    let concept = studio.join("concept");
    write(&concept.join("brief.md"), "warm reds\n");
    write(&concept.join("refs/boat.txt"), "a narrowboat\n");
    w.ok(&mara, &concept, &["commit", "First brief"]);
    let out = w.ok(&mara, &studio, &["link", &w.url, "--repo", "studio"]);
    assert!(out.contains("Linked to studio"), "{out}");
    assert!(w.ok(&mara, &studio, &["link"]).contains("as mara"));
    // Nothing changed since, so a sync sends nothing.
    let report = w.json(&mara, &studio, &["sync"]);
    assert_eq!(report["sent"], 0, "{report}");

    // Sam clones it and gets the files.
    w.ok(&sam, &w.base, &["clone", &w.url, "studio", "sam-studio"]);
    let sam_studio = w.base.join("sam-studio");
    assert_eq!(read(&sam_studio.join("concept/brief.md")), "warm reds\n");
    assert_eq!(read(&sam_studio.join("concept/refs/boat.txt")), "a narrowboat\n");

    // Sam can't commit to Mara's bucket...
    write(&sam_studio.join("concept/brief.md"), "cold blues\n");
    let refused = w.fails(&sam, &sam_studio.join("concept"), &["commit", "mine now"]);
    assert!(refused.contains("belongs to mara"), "{refused}");
    write(&sam_studio.join("concept/brief.md"), "warm reds\n");

    // ...but makes his own bucket and asks concept for something.
    w.ok(&sam, &sam_studio, &["create", "engine"]);
    write(&sam_studio.join("engine/level.txt"), "towpath\n");
    w.ok(&sam, &sam_studio.join("engine"), &["commit", "Level"]);
    w.ok(
        &sam,
        &sam_studio,
        &["expect", "Sky texture at dusk", "--from", "concept", "--in-bucket", "engine", "--no-similarity"],
    );
    let report = w.json(&sam, &sam_studio, &["sync"]);
    assert!(report["sent"].as_u64().unwrap_or(0) >= 3, "{report}");
    assert!(report["refused"].as_array().is_some_and(|r| r.is_empty()), "{report}");

    // Mara gets Sam's bucket (with its files on pull) and his request, and delivers.
    let out = w.ok(&mara, &studio, &["pull"]);
    assert!(out.contains("new bucket from the server: engine"), "{out}");
    assert_eq!(read(&studio.join("engine/level.txt")), "towpath\n");
    let list = w.json(&mara, &studio, &["expectation", "list"]);
    let exp = list["expectations"]
        .as_array()
        .and_then(|a| a.iter().find(|e| e["description"] == "Sky texture at dusk"))
        .unwrap_or_else(|| panic!("expectation came across: {list}"));
    let id = exp["id"].as_str().unwrap_or_default().to_string();
    w.ok(&mara, &concept, &["expectation", "deliver", &id, "--file", "brief.md"]);
    w.ok(&mara, &studio, &["sync"]);

    w.ok(&sam, &sam_studio, &["sync"]);
    let list = w.json(&sam, &sam_studio, &["expectation", "list"]);
    let exp = list["expectations"]
        .as_array()
        .and_then(|a| a.iter().find(|e| e["id"] == id.as_str()))
        .unwrap_or_else(|| panic!("{list}"));
    assert_eq!(exp["status"], "delivered", "{exp}");
}

#[test]
fn a_second_machine_must_pull_before_committing() {
    let (w, mara, _sam) = start();
    w.ok(&mara, &w.base, &["init", "shop"]);
    let one = w.base.join("shop");
    w.ok(&mara, &one, &["create", "props"]);
    write(&one.join("props/crate.txt"), "v1\n");
    w.ok(&mara, &one.join("props"), &["commit", "v1"]);
    w.ok(&mara, &one, &["link", &w.url]);

    // The same person on another machine moves the bucket on.
    w.ok(&mara, &w.base, &["clone", &w.url, "shop", "shop-laptop"]);
    let two = w.base.join("shop-laptop");
    write(&two.join("props/crate.txt"), "v2 from the laptop\n");
    w.ok(&mara, &two.join("props"), &["commit", "v2"]);
    w.ok(&mara, &two, &["sync"]);

    // The first machine commits without pulling: the server refuses that
    // commit and the copy goes back to what the server has.
    write(&one.join("props/barrel.txt"), "new\n");
    w.ok(&mara, &one.join("props"), &["commit", "barrel"]);
    let report = w.json(&mara, &one, &["sync"]);
    let refused = report["refused"].as_array().cloned().unwrap_or_default();
    assert_eq!(refused.len(), 1, "{report}");
    assert!(refused[0].as_str().unwrap_or("").contains("buckets pull"), "{report}");

    // Pull brings the laptop's version; the uncommitted barrel stays.
    w.ok(&mara, &one.join("props"), &["pull"]);
    assert_eq!(read(&one.join("props/crate.txt")), "v2 from the laptop\n");
    assert_eq!(read(&one.join("props/barrel.txt")), "new\n");
    w.ok(&mara, &one.join("props"), &["commit", "barrel again"]);
    let report = w.json(&mara, &one, &["sync"]);
    assert!(report["refused"].as_array().is_some_and(|r| r.is_empty()), "{report}");
}

#[test]
fn the_server_refuses_changes_to_someone_elses_bucket() {
    use buckets::sync::client::Server;
    use buckets::sync::protocol::{Op, OpResult};

    let (w, mara, sam) = start();
    w.ok(&mara, &w.base, &["init", "yard"]);
    let yard = w.base.join("yard");
    w.ok(&mara, &yard, &["create", "boats"]);
    w.ok(&mara, &yard, &["link", &w.url]);

    // Sam, going around the CLI, tries to rename Mara's bucket.
    let as_sam = Server::new(&w.url, Some(sam.token.clone()));
    let page = as_sam.pull_ops("yard", 0).unwrap_or_else(|e| panic!("{e}"));
    let bucket = page
        .ops
        .iter()
        .find(|o| o.op.table == "buckets")
        .unwrap_or_else(|| panic!("bucket in log"));
    let mut row = bucket.op.row.clone().unwrap_or_default();
    row["name"] = "sams-boats".into();
    let result = as_sam
        .push_ops(
            "yard",
            vec![Op {
                op_id: uuid::Uuid::new_v4(),
                table: "buckets".into(),
                key: bucket.op.key.clone(),
                row: Some(row),
            }],
        )
        .unwrap_or_else(|e| panic!("{e}"));
    match &result.results[0] {
        OpResult::Rejected { reason, current } => {
            assert!(reason.contains("belongs to mara"), "{reason}");
            assert_eq!(current.as_ref().and_then(|c| c["name"].as_str()), Some("boats"));
        }
        other => panic!("expected a refusal, got {other:?}"),
    }

    // A wrong token gets nowhere.
    let stranger = Server::new(&w.url, Some("not-a-token".into()));
    let err = stranger.me().err().map(|e| e.to_string()).unwrap_or_default();
    assert!(err.contains("not signed in"), "{err}");
}
