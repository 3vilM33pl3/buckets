// SPDX-License-Identifier: MIT
//! The admin pages: who gets in, and handing a bucket over.

use std::sync::Arc;

use buckets::sync::client::Server;
use buckets::sync::protocol::Op;
use buckets_server::{tokens, AppState};
use serde_json::json;

struct Setup {
    url: String,
    admin: String,
    member: String,
    _dir: tempfile::TempDir,
}

fn start() -> Setup {
    let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let data = dir.path().join("server");
    let admin = tokens::add(&data, "root", true).unwrap_or_else(|e| panic!("{e}"));
    let member = tokens::add(&data, "sam", false).unwrap_or_else(|e| panic!("{e}"));
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap_or_else(|e| panic!("{e}"));
        rt.block_on(async move {
            let state = Arc::new(AppState::open(&data).await.unwrap_or_else(|e| panic!("{e}")));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap_or_else(|e| panic!("{e}"));
            let _ = tx.send(format!("http://{}", listener.local_addr().unwrap_or_else(|e| panic!("{e}"))));
            let _ = buckets_server::serve(listener, state, std::future::pending()).await;
        });
    });
    let url = rx.recv().unwrap_or_else(|e| panic!("{e}"));
    Setup { url, admin, member, _dir: dir }
}

fn browser() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .build()
        .into()
}

/// Sign in with a token form; returns the session cookie.
fn sign_in(s: &Setup, token: &str) -> String {
    let resp = browser()
        .post(&format!("{}/admin/login", s.url))
        .send_form([("token", token)])
        .unwrap_or_else(|e| panic!("{e}"));
    resp.headers()
        .get("set-cookie")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .unwrap_or_else(|| panic!("no session cookie (status {})", resp.status()))
        .to_string()
}

fn get(s: &Setup, cookie: &str, path: &str) -> (u16, String) {
    let mut resp = browser()
        .get(&format!("{}{}", s.url, path))
        .header("Cookie", cookie)
        .call()
        .unwrap_or_else(|e| panic!("{e}"));
    (resp.status().as_u16(), resp.body_mut().read_to_string().unwrap_or_default())
}

fn csrf_of(page: &str) -> String {
    let at = page.find("name=csrf value=").unwrap_or_else(|| panic!("no form on page"));
    page[at + 16..].chars().take_while(|c| c.is_ascii_hexdigit()).collect()
}

#[test]
fn admins_manage_and_hand_buckets_over() {
    let s = start();

    // Not signed in: sent to the sign-in page.
    let (status, _) = get(&s, "", "/admin");
    assert_eq!(status, 303);

    // A member's token gets no further than a polite refusal.
    let member = sign_in(&s, &s.member);
    let (status, body) = get(&s, &member, "/admin/users");
    assert_eq!(status, 403);
    assert!(body.contains("not in the"), "{body}");

    // The admin creates a repository from the page.
    let admin = sign_in(&s, &s.admin);
    let (status, page) = get(&s, &admin, "/admin/repos");
    assert_eq!(status, 200);
    let csrf = csrf_of(&page);
    let resp = browser()
        .post(&format!("{}/admin/repos", s.url))
        .header("Cookie", &admin)
        .send_form([("csrf", csrf.as_str()), ("name", "canal")])
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(resp.status().as_u16(), 303);

    // Without the form token, nothing happens.
    let resp = browser()
        .post(&format!("{}/admin/repos", s.url))
        .header("Cookie", &admin)
        .send_form([("csrf", "nope"), ("name", "other")])
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(resp.status().as_u16(), 403);

    // Sam makes a bucket through the API; the admin hands it to mara.
    let sam = Server::new(&s.url, Some(s.member.clone()));
    let id = uuid::Uuid::new_v4().to_string();
    let r = sam
        .push_ops(
            "canal",
            vec![Op {
                op_id: uuid::Uuid::new_v4(),
                table: "buckets".into(),
                key: id.clone(),
                row: Some(json!({"id": id, "name": "boats", "path": "boats", "kind": null, "owner": "sam", "created_at": "2026-12-07 10:00:00.000000"})),
            }],
        )
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(matches!(r.results[0], buckets::sync::protocol::OpResult::Accepted { .. }));

    let (status, page) = get(&s, &admin, "/admin/repos/canal");
    assert_eq!(status, 200);
    assert!(page.contains("boats") && page.contains(">sam<"), "{page}");
    let csrf = csrf_of(&page);
    let resp = browser()
        .post(&format!("{}/admin/repos/canal/handover", s.url))
        .header("Cookie", &admin)
        .send_form([("csrf", csrf.as_str()), ("bucket", id.as_str()), ("owner", "mara")])
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(resp.status().as_u16(), 303);

    // Everyone gets the handover through the log; Sam can no longer change it.
    let log = sam.pull_ops("canal", 0).unwrap_or_else(|e| panic!("{e}"));
    let last = log.ops.last().unwrap_or_else(|| panic!("log"));
    assert_eq!(last.op.row.as_ref().and_then(|r| r["owner"].as_str()), Some("mara"));
    let mut row = last.op.row.clone().unwrap_or_default();
    row["name"] = "sams-boats".into();
    let r = sam
        .push_ops("canal", vec![Op { op_id: uuid::Uuid::new_v4(), table: "buckets".into(), key: id, row: Some(row) }])
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(matches!(r.results[0], buckets::sync::protocol::OpResult::Rejected { .. }));

    // The other pages render.
    for page in ["/admin", "/admin/users", "/admin/tokens", "/admin/settings"] {
        let (status, body) = get(&s, &admin, page);
        assert_eq!(status, 200, "{page}: {body}");
    }
    let (_, tokens_page) = get(&s, &admin, "/admin/tokens");
    assert!(tokens_page.contains("root") && tokens_page.contains("sam"), "{tokens_page}");
}
