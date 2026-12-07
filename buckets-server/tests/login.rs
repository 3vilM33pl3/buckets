// SPDX-License-Identifier: MIT
//! Signing in through an OpenID Connect provider (a stand-in for Authentik
//! that signs in whoever the test says), with the real CLI.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use axum::extract::{Query, State};
use axum::response::{IntoResponse, Redirect};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use buckets_server::AppState;
use serde_json::json;

type Who = Arc<Mutex<(String, Vec<String>, HashMap<String, (String, Vec<String>)>)>>;

/// A tiny OIDC provider: /authorize signs in the current "who" at once.
async fn provider(who: Who) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap_or_else(|e| panic!("{e}"));
    let base = format!("http://{}", listener.local_addr().unwrap_or_else(|e| panic!("{e}")));
    let b = base.clone();
    let app = Router::new()
        .route(
            "/.well-known/openid-configuration",
            get(move || {
                let b = b.clone();
                async move {
                    Json(json!({
                        "issuer": b,
                        "authorization_endpoint": format!("{b}/authorize"),
                        "token_endpoint": format!("{b}/token"),
                        "userinfo_endpoint": format!("{b}/userinfo"),
                    }))
                }
            }),
        )
        .route(
            "/authorize",
            get(|State(who): State<Who>, Query(q): Query<HashMap<String, String>>| async move {
                let code = uuid::Uuid::new_v4().simple().to_string();
                {
                    let mut w = who.lock().unwrap_or_else(|e| panic!("{e}"));
                    let (name, groups) = (w.0.clone(), w.1.clone());
                    w.2.insert(code.clone(), (name, groups));
                }
                let to = format!("{}?code={}&state={}", q["redirect_uri"], code, q["state"]);
                Redirect::to(&to).into_response()
            }),
        )
        .route(
            "/token",
            post(|Form(f): Form<HashMap<String, String>>| async move {
                assert_eq!(f.get("client_secret").map(String::as_str), Some("s3cret"));
                Json(json!({ "access_token": f["code"], "token_type": "Bearer" }))
            }),
        )
        .route(
            "/userinfo",
            get(|State(who): State<Who>, headers: axum::http::HeaderMap| async move {
                let code = headers["authorization"].to_str().unwrap_or("").trim_start_matches("Bearer ").to_string();
                let w = who.lock().unwrap_or_else(|e| panic!("{e}"));
                let (name, groups) = w.2.get(&code).cloned().unwrap_or_default();
                Json(json!({ "sub": format!("id-{name}"), "preferred_username": name, "email": format!("{name}@example.com"), "groups": groups }))
            }),
        )
        .with_state(who);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    base
}

struct Setup {
    url: String,
    who: Who,
    cli: PathBuf,
    dir: tempfile::TempDir,
}

fn cli() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let ok = Command::new(env!("CARGO"))
        .args(["build", "-q", "-p", "buckets", "--bin", "buckets"])
        .current_dir(manifest.join(".."))
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    assert!(ok, "building the buckets CLI failed");
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("..").join("target"))
        .join("debug")
        .join(format!("buckets{}", std::env::consts::EXE_SUFFIX))
}

fn start() -> Setup {
    let cli = cli();
    let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let data = dir.path().join("server");
    std::fs::create_dir_all(&data).unwrap_or_else(|e| panic!("{e}"));
    let who: Who = Arc::new(Mutex::new((String::new(), Vec::new(), HashMap::new())));
    let (tx, rx) = std::sync::mpsc::channel();
    let who2 = who.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap_or_else(|e| panic!("{e}"));
        rt.block_on(async move {
            let issuer = provider(who2).await;
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap_or_else(|e| panic!("{e}"));
            let url = format!("http://{}", listener.local_addr().unwrap_or_else(|e| panic!("{e}")));
            std::fs::write(
                data.join("config.toml"),
                format!(
                    "public_url = \"{url}\"\n[oidc]\nissuer = \"{issuer}\"\nclient_id = \"buckets\"\nclient_secret = \"s3cret\"\n"
                ),
            )
            .unwrap_or_else(|e| panic!("{e}"));
            let state = Arc::new(AppState::open(&data).await.unwrap_or_else(|e| panic!("{e}")));
            let _ = tx.send(url);
            let _ = buckets_server::serve(listener, state, std::future::pending()).await;
        });
    });
    let url = rx.recv().unwrap_or_else(|e| panic!("{e}"));
    Setup { url, who, cli, dir }
}

impl Setup {
    fn sign_in_as(&self, name: &str, groups: &[&str]) {
        let mut w = self.who.lock().unwrap_or_else(|e| panic!("{e}"));
        w.0 = name.to_string();
        w.1 = groups.iter().map(|g| g.to_string()).collect();
    }

    fn cmd(&self, who: &str, dir: &Path, args: &[&str]) -> Command {
        let mut c = Command::new(&self.cli);
        c.args(args)
            .current_dir(dir)
            .env_remove("BUCKETS_USER")
            .env_remove("BUCKETS_TOKEN")
            .env("BUCKETS_TOKENS_FILE", self.dir.path().join(format!("tokens-{who}.toml")))
            .env("BUCKETS_NO_BROWSER", "1")
            .env("BUCKETS_NO_EMBEDDINGS", "1");
        c
    }

    fn run(&self, who: &str, dir: &Path, args: &[&str]) -> (bool, String) {
        let out = self.cmd(who, dir, args).output().unwrap_or_else(|e| panic!("{e}"));
        (
            out.status.success(),
            format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        )
    }

    /// Run `buckets login` (browser or device) and play the browser's part.
    fn login(&self, who: &str, device: bool) -> String {
        let mut args = vec!["login", &self.url];
        if device {
            args.push("--device");
        }
        let mut child = self
            .cmd(who, self.dir.path(), &args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("{e}"));
        let stdout = child.stdout.take().unwrap_or_else(|| panic!("stdout"));
        let mut lines = BufReader::new(stdout).lines();
        let address = loop {
            let line = lines.next().unwrap_or_else(|| panic!("login printed no address")).unwrap_or_default();
            if let Some(a) = line.strip_prefix("Sign in at: ") {
                break a.to_string();
            }
            if let Some(a) = line.strip_prefix("On any device, open ") {
                break a.to_string();
            }
        };
        // The "browser": follows the redirects through the provider and back.
        let resp = ureq::get(&address).call().unwrap_or_else(|e| panic!("browser: {e}"));
        assert!(resp.status().is_success());
        let rest: Vec<String> = lines.map_while(Result::ok).collect();
        let status = child.wait().unwrap_or_else(|e| panic!("{e}"));
        assert!(status.success(), "login failed: {rest:?}");
        rest.join("\n")
    }
}

#[test]
fn people_sign_in_and_their_groups_decide_what_they_reach() {
    let s = start();
    let work = s.dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap_or_else(|e| panic!("{e}"));

    // Mara runs Buckets: she signs in through the browser and shares a repository.
    s.sign_in_as("mara", &["buckets-admins"]);
    let out = s.login("mara", false);
    assert!(out.contains("Signed in to") && out.contains("as mara"), "{out}");
    assert!(s.run("mara", &work, &["init", "canal"]).0);
    let canal = work.join("canal");
    assert!(s.run("mara", &canal, &["create", "concept"]).0);
    std::fs::write(canal.join("concept/brief.md"), "warm reds\n").unwrap_or_else(|e| panic!("{e}"));
    assert!(s.run("mara", &canal.join("concept"), &["commit", "Brief"]).0);
    let (ok, out) = s.run("mara", &canal, &["link", &s.url]);
    assert!(ok, "{out}");

    // Sam is in the canal group: signs in on a machine without a browser and clones.
    s.sign_in_as("sam", &["buckets-canal"]);
    let out = s.login("sam", true);
    assert!(out.contains("as sam"), "{out}");
    let (ok, out) = s.run("sam", &work, &["clone", &s.url, "canal", "sam-canal"]);
    assert!(ok, "{out}");
    assert_eq!(
        std::fs::read_to_string(work.join("sam-canal/concept/brief.md")).unwrap_or_default(),
        "warm reds\n"
    );
    // ...but may not create repositories.
    assert!(s.run("sam", &work, &["init", "mine"]).0);
    let (ok, out) = s.run("sam", &work.join("mine"), &["link", &s.url]);
    assert!(!ok && out.contains("Only server admins"), "{out}");

    // Eve works on another project: signed in, but canal is not hers.
    s.sign_in_as("eve", &["buckets-harbour"]);
    s.login("eve", false);
    let (ok, out) = s.run("eve", &work, &["clone", &s.url, "canal", "eve-canal"]);
    assert!(!ok && out.contains("no repository called canal"), "{out}");

    // Signing out ends the token on the server too.
    let (ok, _) = s.run("sam", &work, &["logout", &s.url]);
    assert!(ok);
    let (ok, out) = s.run("sam", &work.join("sam-canal"), &["sync"]);
    assert!(!ok && out.contains("buckets login"), "{out}");
}

#[test]
fn people_outside_every_buckets_group_are_turned_away() {
    let s = start();
    s.sign_in_as("visitor", &["staff"]);
    // Play the CLI's first step by hand: nobody will come back to it.
    let start = format!(
        "{}/auth/start?redirect_uri=http%3A%2F%2F127.0.0.1%3A9%2Fcallback&code_challenge={}&state=x",
        s.url,
        "a".repeat(43)
    );
    let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
    let mut resp = agent.get(&start).call().unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(resp.status().as_u16(), 403);
    let body = resp.body_mut().read_to_string().unwrap_or_default();
    assert!(body.contains("not in any Buckets group"), "{body}");

    // And a sign-in can't be sent anywhere but this computer.
    let resp = agent
        .get(&format!("{}/auth/start?redirect_uri=https%3A%2F%2Fevil.example%2F&code_challenge={}&state=x", s.url, "a".repeat(43)))
        .call()
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(resp.status().as_u16(), 400);
}
