//! End-to-end: start the real buckets-mcp binary and talk MCP to it over stdio,
//! with a stand-in `buckets` script that reports how it was called.
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn fake_buckets(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("fake-buckets");
    std::fs::write(&path, format!("#!/bin/sh\n{}\n", body)).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

/// Sends each message and returns the replies, in order.
fn session(program: &Path, extra: &[&str], messages: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_buckets-mcp"))
        .arg("--buckets-bin")
        .arg(program)
        .args(extra)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for m in messages {
        writeln!(stdin, "{}", m).unwrap();
    }
    drop(stdin);
    let replies = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
        .collect();
    assert!(child.wait().unwrap().success());
    replies
}

fn call(id: i64, name: &str, args: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": args}})
}

#[cfg(unix)]
#[test]
fn handshake_list_and_call() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("my bucket")).unwrap();
    // Prints {"cwd": ..., "args": [...], "stdin_is_tty": ...} as one JSON document.
    let program = fake_buckets(
        dir.path(),
        r#"printf '{"cwd":"%s","args":[' "$(pwd)"; sep=""; for a in "$@"; do printf '%s"%s"' "$sep" "$a"; sep=","; done; printf ']}\n'"#,
    );
    let bucket = dir.path().join("my bucket");
    let replies = session(
        &program,
        &[],
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            call(
                3,
                "buckets_commit",
                json!({"path": bucket, "message": "first pass"}),
            ),
            call(4, "buckets_commit", json!({})),
        ],
    );
    assert_eq!(replies.len(), 4);
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
    assert!(replies[1]["result"]["tools"].as_array().unwrap().len() >= 15);

    let result = &replies[2]["result"];
    assert_eq!(result["isError"], false, "{}", result);
    assert_eq!(
        result["structuredContent"]["args"],
        json!(["commit", "--json", "--", "first pass"])
    );
    let cwd = result["structuredContent"]["cwd"].as_str().unwrap();
    assert_eq!(
        Path::new(cwd).canonicalize().unwrap(),
        bucket.canonicalize().unwrap()
    );

    assert_eq!(replies[3]["result"]["isError"], true);
}

#[cfg(unix)]
#[test]
fn cli_failure_and_timeout_are_tool_errors() {
    let dir = tempfile::tempdir().unwrap();
    let failing = fake_buckets(dir.path(), "echo 'Not in a buckets repository' >&2; exit 1");
    let replies = session(
        &failing,
        &[],
        &[call(1, "buckets_status", json!({"path": dir.path()}))],
    );
    assert_eq!(replies[0]["result"]["isError"], true);
    assert_eq!(
        replies[0]["result"]["content"][0]["text"],
        "Not in a buckets repository"
    );

    let slow_dir = tempfile::tempdir().unwrap();
    let slow = fake_buckets(slow_dir.path(), "sleep 30");
    let start = std::time::Instant::now();
    let replies = session(
        &slow,
        &["--timeout", "1"],
        &[call(1, "buckets_list", json!({"path": dir.path()}))],
    );
    assert!(start.elapsed().as_secs() < 10);
    assert_eq!(replies[0]["result"]["isError"], true);
    assert!(replies[0]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("did not finish"));
}

#[cfg(unix)]
#[test]
fn cli_gets_no_terminal_on_stdin() {
    let dir = tempfile::tempdir().unwrap();
    let program = fake_buckets(
        dir.path(),
        r#"if [ -t 0 ]; then echo '{"tty":true}'; else read -r line; echo "{\"tty\":false,\"read\":\"$line\"}"; fi"#,
    );
    let replies = session(
        &program,
        &[],
        &[call(1, "buckets_list", json!({"path": dir.path()}))],
    );
    assert_eq!(
        replies[0]["result"]["structuredContent"],
        json!({"tty": false, "read": ""})
    );
}
