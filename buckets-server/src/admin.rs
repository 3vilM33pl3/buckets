// SPDX-License-Identifier: MIT
//! The admin pages at `/admin`: people, repositories, tokens and settings.
//!
//! Plain server-rendered HTML, no build step. Only server admins get in
//! (Authentik group `buckets-admins`, or a command-line token made with
//! `--admin`). Who may do what is managed in Authentik; these pages show it,
//! and can turn an account off, create repositories, hand a bucket to
//! someone else and revoke tokens.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use axum::extract::{Form, Path as UrlPath, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::Router;
use buckets::sync::protocol::{Op, OpResult};
use buckets::sync::rows;
use serde::Deserialize;

use crate::auth::{self, escape, User};
use crate::{tokens, ApiError, AppState};

const COOKIE: &str = "buckets_session";

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/admin", get(overview))
        .route("/admin/login", get(login_page).post(login_with_token))
        .route("/admin/login/oidc", get(login_oidc))
        .route("/admin/logout", post(logout))
        .route("/admin/users", get(users))
        .route("/admin/users/{name}/{action}", post(user_action))
        .route("/admin/repos", get(repos).post(create_repo))
        .route("/admin/repos/{name}", get(repo))
        .route("/admin/repos/{name}/handover", post(handover))
        .route("/admin/tokens", get(tokens_page))
        .route("/admin/tokens/revoke", post(revoke))
        .route("/admin/settings", get(settings))
}

// ---------------------------------------------------------------------------
// Session

fn session_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| v.to_string())
}

/// A form token tied to the session, so other sites can't post forms here.
fn csrf(token: &str) -> String {
    blake3::hash(format!("csrf:{}", token).as_bytes()).to_hex()[..32].to_string()
}

struct Admin {
    user: User,
    csrf: String,
}

enum Gate {
    In(Admin),
    Out(Response),
}

async fn gate(state: &AppState, headers: &HeaderMap) -> Result<Gate, ApiError> {
    let Some(token) = session_token(headers) else {
        return Ok(Gate::Out(Redirect::to("/admin/login").into_response()));
    };
    let Some(user) = auth::authenticate(state, &token).await? else {
        return Ok(Gate::Out(Redirect::to("/admin/login").into_response()));
    };
    if !user.server_admin {
        return Ok(Gate::Out(
            (
                StatusCode::FORBIDDEN,
                layout(
                    "Not an admin",
                    None,
                    &format!(
                        "<p>{} is signed in but is not in the <b>{}</b> group, so these pages are closed.</p>",
                        escape(&user.name),
                        escape(state.config.admin_group())
                    ),
                ),
            )
                .into_response(),
        ));
    }
    Ok(Gate::In(Admin { csrf: csrf(&token), user }))
}

macro_rules! admin {
    ($state:expr, $headers:expr) => {
        match gate(&$state, &$headers).await? {
            Gate::In(a) => a,
            Gate::Out(r) => return Ok(r),
        }
    };
}

fn check_csrf(admin: &Admin, sent: &str) -> Result<(), ApiError> {
    if sent == admin.csrf {
        Ok(())
    } else {
        Err(ApiError::Forbidden("This form expired; reload the page and try again".into()))
    }
}

/// After signing in: set the session cookie and go to the overview.
pub fn signed_in(state: &AppState, token: &str) -> Response {
    let secure = state
        .config
        .public_url
        .as_deref()
        .is_some_and(|u| u.starts_with("https://"));
    let cookie = format!(
        "{}={}; Path=/admin; HttpOnly; SameSite=Lax; Max-Age={}{}",
        COOKIE,
        token,
        auth::TOKEN_DAYS * 86400,
        if secure { "; Secure" } else { "" }
    );
    ([(header::SET_COOKIE, cookie)], Redirect::to("/admin")).into_response()
}

// ---------------------------------------------------------------------------
// Layout

fn layout(title: &str, admin: Option<&Admin>, body: &str) -> Html<String> {
    let nav = match admin {
        Some(a) => format!(
            "<nav><a href=/admin>Overview</a><a href=/admin/users>People</a><a href=/admin/repos>Repositories</a>\
             <a href=/admin/tokens>Tokens</a><a href=/admin/settings>Settings</a><span class=grow></span>\
             <span class=me>{}</span><form method=post action=/admin/logout><input type=hidden name=csrf value={}>\
             <button class=link>Sign out</button></form></nav>",
            escape(&a.user.name),
            a.csrf
        ),
        None => String::new(),
    };
    Html(format!(
        r#"<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content="width=device-width">
<title>{title} · Buckets server</title>
<style>
:root{{color-scheme:light dark;--fg:#1d1d1f;--muted:#6e6e73;--line:#d2d2d7;--bg:#fff;--card:#f5f5f7;--accent:#c2410c}}
@media(prefers-color-scheme:dark){{:root{{--fg:#f5f5f7;--muted:#a1a1a6;--line:#38383a;--bg:#161617;--card:#1f1f21;--accent:#fb923c}}}}
body{{margin:0;font:15px/1.5 system-ui,sans-serif;color:var(--fg);background:var(--bg)}}
nav{{display:flex;gap:18px;align-items:center;padding:12px 24px;border-bottom:1px solid var(--line)}}
nav a{{color:var(--fg);text-decoration:none;font-weight:500}} nav a:hover{{color:var(--accent)}}
.grow{{flex:1}} .me{{color:var(--muted)}} main{{max-width:1000px;margin:0 auto;padding:24px}}
h1{{font-size:24px;margin:8px 0 16px}} h2{{font-size:17px;margin:28px 0 8px}}
table{{width:100%;border-collapse:collapse}} th,td{{text-align:left;padding:7px 8px;border-bottom:1px solid var(--line);vertical-align:top}}
th{{color:var(--muted);font-weight:500;font-size:13px}} .muted{{color:var(--muted)}} .mono{{font-family:ui-monospace,monospace;font-size:13px}}
.cards{{display:grid;grid-template-columns:repeat(auto-fit,minmax(160px,1fr));gap:12px}}
.card{{background:var(--card);border-radius:10px;padding:14px}} .card b{{display:block;font-size:26px}}
.tag{{display:inline-block;background:var(--card);border-radius:6px;padding:0 6px;margin:1px;font-size:13px}}
.off{{color:var(--accent)}} form.inline{{display:inline}} input,button{{font:inherit}}
input[type=text],input[type=password]{{padding:5px 8px;border:1px solid var(--line);border-radius:6px;background:var(--bg);color:var(--fg)}}
button{{padding:5px 12px;border:1px solid var(--line);border-radius:6px;background:var(--card);color:var(--fg);cursor:pointer}}
button.primary{{background:var(--accent);border-color:var(--accent);color:#fff}} button.link{{border:0;background:none;color:var(--muted);padding:0}}
.note{{background:var(--card);border-radius:8px;padding:10px 14px}}
</style>{nav}<main><h1>{title}</h1>{body}</main></html>"#,
        title = escape(title),
        nav = nav,
        body = body
    ))
}

fn csrf_field(admin: &Admin) -> String {
    format!("<input type=hidden name=csrf value={}>", admin.csrf)
}

// ---------------------------------------------------------------------------
// Signing in

async fn login_page(State(state): State<Arc<AppState>>) -> Html<String> {
    let mut body = String::new();
    if state.config.oidc.is_some() {
        body.push_str("<p><a href=/admin/login/oidc><button class=primary>Sign in with Authentik</button></a></p>");
    }
    body.push_str(
        "<h2>Or with an admin token</h2><p class=muted>Made on the server with <span class=mono>buckets-server token add &lt;name&gt; --admin</span>.</p>\
         <form method=post action=/admin/login><input type=password name=token size=48 autocomplete=off> <button>Sign in</button></form>",
    );
    layout("Buckets server", None, &body)
}

async fn login_oidc(State(state): State<Arc<AppState>>) -> Result<Response, ApiError> {
    auth::to_provider(&state, auth::Waiting::Admin).await
}

#[derive(Deserialize)]
struct TokenForm {
    token: String,
}

async fn login_with_token(
    State(state): State<Arc<AppState>>,
    Form(f): Form<TokenForm>,
) -> Result<Response, ApiError> {
    let token = f.token.trim().to_string();
    if auth::authenticate(&state, &token).await?.is_none() {
        return Ok((StatusCode::UNAUTHORIZED, layout("Unknown token", None, "<p>That token doesn't sign anyone in. <a href=/admin/login>Try again</a>.</p>")).into_response());
    }
    Ok(signed_in(&state, &token))
}

#[derive(Deserialize)]
struct CsrfForm {
    csrf: String,
}

async fn logout(State(state): State<Arc<AppState>>, headers: HeaderMap, Form(f): Form<CsrfForm>) -> Result<Response, ApiError> {
    let admin = admin!(state, headers);
    check_csrf(&admin, &f.csrf)?;
    if let Some(token) = session_token(&headers) {
        auth::revoke_token(&state.server_db, &token).await?;
    }
    Ok((
        [(header::SET_COOKIE, format!("{}=; Path=/admin; Max-Age=0", COOKIE))],
        Redirect::to("/admin/login"),
    )
        .into_response())
}

// ---------------------------------------------------------------------------
// Pages

fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else { return 0 };
    entries
        .filter_map(Result::ok)
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(_) => e.metadata().map(|m| m.len()).unwrap_or(0),
            Err(_) => 0,
        })
        .sum()
}

fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{} B", n)
    } else {
        format!("{:.1} {}", v, UNITS[u])
    }
}

async fn overview(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Result<Response, ApiError> {
    let admin = admin!(state, headers);
    let people: i64 = state.server_db.query_one("SELECT COUNT(*) FROM users", &[]).await?.get(0);
    let repos = state.list_repos().await?;
    let objects = state.data.join("objects");
    let size = tokio::task::spawn_blocking(move || dir_size(&objects))
        .await
        .unwrap_or(0);
    let body = format!(
        "<div class=cards><div class=card><b>{}</b>people signed in so far</div><div class=card><b>{}</b>repositories</div>\
         <div class=card><b>{}</b>file contents stored</div></div>\
         <h2>Sign-in</h2><p>{}</p>",
        people,
        repos.len(),
        bytes(size),
        match &state.config.oidc {
            Some(o) => format!("Through <span class=mono>{}</span>. Rights come from the groups <span class=mono>{}</span>, <span class=mono>{}&lt;repo&gt;</span> and <span class=mono>{}&lt;repo&gt;-admins</span>.", escape(&o.issuer), escape(&o.admin_group), escape(&o.group_prefix), escape(&o.group_prefix)),
            None => "No sign-in provider is set up: only command-line tokens work. See Settings.".into(),
        }
    );
    Ok(layout("Overview", Some(&admin), &body).into_response())
}

async fn users(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Result<Response, ApiError> {
    let admin = admin!(state, headers);
    let rows = state
        .server_db
        .query(
            "SELECT username, email, name, groups, disabled,
                    COALESCE(strftime(last_seen, '%Y-%m-%d %H:%M'), '')
             FROM users ORDER BY username",
            &[],
        )
        .await?;
    let mut body = String::from(
        "<p class=muted>Everyone who has signed in. What they may do comes from their groups in Authentik, read at each sign-in; change it there.</p>\
         <table><tr><th>Person</th><th>Groups</th><th>Last signed in</th><th></th></tr>",
    );
    for r in &rows {
        let name: String = r.get(0);
        let email: Option<String> = r.get(1);
        let full: Option<String> = r.get(2);
        let groups: Vec<String> = r.get(3);
        let disabled: bool = r.get(4);
        let seen: String = r.get(5);
        let _ = write!(
            body,
            "<tr><td><b>{}</b>{}<div class=muted>{}</div></td><td>{}</td><td class=muted>{}</td>\
             <td><form class=inline method=post action=\"/admin/users/{}/{}\">{}<button>{}</button></form>{}</td></tr>",
            escape(&name),
            full.map(|f| format!(" · {}", escape(&f))).unwrap_or_default(),
            escape(&email.unwrap_or_default()),
            groups.iter().map(|g| format!("<span class=tag>{}</span>", escape(g))).collect::<String>(),
            escape(&seen),
            escape(&name),
            if disabled { "enable" } else { "disable" },
            csrf_field(&admin),
            if disabled { "Turn on" } else { "Turn off" },
            if disabled { " <span class=off>off</span>" } else { "" },
        );
    }
    body.push_str("</table>");
    if rows.is_empty() {
        body.push_str("<p class=muted>Nobody has signed in yet.</p>");
    }
    Ok(layout("People", Some(&admin), &body).into_response())
}

async fn user_action(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    UrlPath((name, action)): UrlPath<(String, String)>,
    Form(f): Form<CsrfForm>,
) -> Result<Response, ApiError> {
    let admin = admin!(state, headers);
    check_csrf(&admin, &f.csrf)?;
    let off = match action.as_str() {
        "disable" => true,
        "enable" => false,
        _ => return Err(ApiError::NotFound("No such action".into())),
    };
    state
        .server_db
        .execute("UPDATE users SET disabled = $2 WHERE username = $1", &[&name, &off])
        .await?;
    if off {
        state
            .server_db
            .execute("DELETE FROM login_tokens WHERE username = $1", &[&name])
            .await?;
    }
    Ok(Redirect::to("/admin/users").into_response())
}

async fn repos(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Result<Response, ApiError> {
    let admin = admin!(state, headers);
    let mut body = String::from("<table><tr><th>Repository</th><th>Buckets</th><th>Commits</th><th>Changes logged</th><th>Created</th></tr>");
    for r in state.list_repos().await? {
        let (_, db) = state.find_repo(&admin.user, &r.name).await?;
        let count = |sql: &'static str| {
            let db = db.clone();
            async move { db.query_one(sql, &[]).await.map(|r| r.get::<_, i64>(0)) }
        };
        let _ = write!(
            body,
            "<tr><td><a href=\"/admin/repos/{0}\"><b>{0}</b></a></td><td>{1}</td><td>{2}</td><td>{3}</td><td class=muted>{4}</td></tr>",
            escape(&r.name),
            count("SELECT COUNT(*) FROM buckets").await?,
            count("SELECT COUNT(*) FROM commits").await?,
            count("SELECT COALESCE(MAX(seq), 0) FROM ops").await?,
            escape(&r.created_at)
        );
    }
    let _ = write!(
        body,
        "</table><h2>New repository</h2><form method=post action=/admin/repos>{}<input type=text name=name placeholder=canalgame required> <button class=primary>Create</button></form>\
         <p class=muted>Then add people to <span class=mono>{}&lt;name&gt;</span> in Authentik. Repositories are also made by <span class=mono>buckets link</span> when an admin links one.</p>",
        csrf_field(&admin),
        escape(state.config.group_prefix())
    );
    Ok(layout("Repositories", Some(&admin), &body).into_response())
}

#[derive(Deserialize)]
struct NameForm {
    csrf: String,
    name: String,
}

async fn create_repo(State(state): State<Arc<AppState>>, headers: HeaderMap, Form(f): Form<NameForm>) -> Result<Response, ApiError> {
    let admin = admin!(state, headers);
    check_csrf(&admin, &f.csrf)?;
    state.create_repo(f.name.trim(), &admin.user.name).await?;
    Ok(Redirect::to(&format!("/admin/repos/{}", f.name.trim())).into_response())
}

async fn repo(State(state): State<Arc<AppState>>, headers: HeaderMap, UrlPath(name): UrlPath<String>) -> Result<Response, ApiError> {
    let admin = admin!(state, headers);
    let (_, db) = state.find_repo(&admin.user, &name).await?;
    let rows = db
        .query(
            "SELECT b.id, b.name, b.path, COALESCE(b.owner, ''), (SELECT COUNT(*) FROM commits c WHERE c.bucket_id = b.id),
                    COALESCE((SELECT strftime(MAX(created_at), '%Y-%m-%d %H:%M') FROM commits c WHERE c.bucket_id = b.id), '')
             FROM buckets b ORDER BY b.path",
            &[],
        )
        .await?;
    let mut body = format!(
        "<p class=muted>Members: group <span class=mono>{p}{n}</span>; admins: <span class=mono>{p}{n}-admins</span>. \
         Handing a bucket over makes someone else its owner, for example when its owner leaves. Everyone gets the change at their next sync.</p>\
         <table><tr><th>Bucket</th><th>Owner</th><th>Commits</th><th>Last commit</th><th>Hand over to</th></tr>",
        p = escape(state.config.group_prefix()),
        n = escape(&name)
    );
    for r in &rows {
        let id: uuid::Uuid = r.get(0);
        let _ = write!(
            body,
            "<tr><td><b>{}</b><div class=\"muted mono\">{}</div></td><td>{}</td><td>{}</td><td class=muted>{}</td>\
             <td><form class=inline method=post action=\"/admin/repos/{}/handover\">{}<input type=hidden name=bucket value={}>\
             <input type=text name=owner size=12 placeholder=username required> <button>Hand over</button></form></td></tr>",
            escape(&r.get::<_, String>(1)),
            escape(&r.get::<_, String>(2)),
            escape(&r.get::<_, String>(3)),
            r.get::<_, i64>(4),
            escape(&r.get::<_, String>(5)),
            escape(&name),
            csrf_field(&admin),
            id
        );
    }
    body.push_str("</table>");
    if rows.is_empty() {
        body.push_str("<p class=muted>No buckets yet. Someone links a repository with <span class=mono>buckets link</span>.</p>");
    }
    Ok(layout(&name, Some(&admin), &body).into_response())
}

#[derive(Deserialize)]
struct HandoverForm {
    csrf: String,
    bucket: String,
    owner: String,
}

async fn handover(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    UrlPath(name): UrlPath<String>,
    Form(f): Form<HandoverForm>,
) -> Result<Response, ApiError> {
    let admin = admin!(state, headers);
    check_csrf(&admin, &f.csrf)?;
    let owner = f.owner.trim();
    if owner.is_empty() {
        return Err(ApiError::BadRequest("Name the new owner".into()));
    }
    let (_, db) = state.find_repo(&admin.user, &name).await?;
    let mut row = rows::read_row(&db, "buckets", &f.bucket)
        .await?
        .ok_or_else(|| ApiError::NotFound("No such bucket".into()))?;
    row["owner"] = owner.into();
    let op = Op {
        op_id: uuid::Uuid::new_v4(),
        table: "buckets".into(),
        key: f.bucket.clone(),
        row: Some(row),
    };
    // Logged like any other change, so every copy gets it at its next sync.
    let user = admin.user.name.clone();
    let st = state.clone();
    let handle = tokio::runtime::Handle::current();
    let result = tokio::task::spawn_blocking(move || handle.block_on(crate::apply_op(&st, &db, &user, true, op)))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))??;
    if let OpResult::Rejected { reason, .. } = result {
        return Err(ApiError::BadRequest(reason));
    }
    Ok(Redirect::to(&format!("/admin/repos/{}", name)).into_response())
}

async fn tokens_page(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Result<Response, ApiError> {
    let admin = admin!(state, headers);
    let rows = state
        .server_db
        .query(
            "SELECT hash, username, COALESCE(label, ''), strftime(created_at, '%Y-%m-%d %H:%M'),
                    COALESCE(strftime(last_used, '%Y-%m-%d %H:%M'), 'never'), strftime(expires_at, '%Y-%m-%d')
             FROM login_tokens WHERE expires_at > current_timestamp::TIMESTAMP ORDER BY username, created_at",
            &[],
        )
        .await?;
    let mut body = String::from("<h2>Sign-ins</h2><table><tr><th>Person</th><th>From</th><th>Since</th><th>Last used</th><th>Ends</th><th></th></tr>");
    for r in &rows {
        let _ = write!(
            body,
            "<tr><td>{}</td><td class=muted>{}</td><td class=muted>{}</td><td class=muted>{}</td><td class=muted>{}</td>\
             <td><form class=inline method=post action=/admin/tokens/revoke>{}<input type=hidden name=hash value={}><button>Revoke</button></form></td></tr>",
            escape(&r.get::<_, String>(1)),
            escape(&r.get::<_, String>(2)),
            escape(&r.get::<_, String>(3)),
            escape(&r.get::<_, String>(4)),
            escape(&r.get::<_, String>(5)),
            csrf_field(&admin),
            escape(&r.get::<_, String>(0)),
        );
    }
    body.push_str("</table><h2>Command-line tokens</h2><p class=muted>Made with <span class=mono>buckets-server token add &lt;name&gt; [--admin]</span>, for build machines. Revoke with <span class=mono>buckets-server token revoke &lt;name&gt;</span>.</p><table><tr><th>Name</th><th>Admin</th></tr>");
    for (name, is_admin) in tokens::list(&state.data) {
        let _ = write!(body, "<tr><td>{}</td><td>{}</td></tr>", escape(&name), if is_admin { "yes" } else { "" });
    }
    body.push_str("</table>");
    Ok(layout("Tokens", Some(&admin), &body).into_response())
}

#[derive(Deserialize)]
struct RevokeForm {
    csrf: String,
    hash: String,
}

async fn revoke(State(state): State<Arc<AppState>>, headers: HeaderMap, Form(f): Form<RevokeForm>) -> Result<Response, ApiError> {
    let admin = admin!(state, headers);
    check_csrf(&admin, &f.csrf)?;
    state
        .server_db
        .execute("DELETE FROM login_tokens WHERE hash = $1", &[&f.hash])
        .await?;
    Ok(Redirect::to("/admin/tokens").into_response())
}

async fn settings(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Result<Response, ApiError> {
    let admin = admin!(state, headers);
    let c = &state.config;
    let mut body = format!(
        "<table><tr><th>Data folder</th><td class=mono>{}</td></tr><tr><th>Public address</th><td class=mono>{}</td></tr>",
        escape(&state.data.display().to_string()),
        escape(c.public_url.as_deref().unwrap_or("not set (needed for sign-in)"))
    );
    match &c.oidc {
        Some(o) => {
            let health = match crate::auth::provider_health(o).await {
                Ok(()) => "<span>reachable</span>".to_string(),
                Err(e) => format!("<span class=off>{}</span>", escape(&e)),
            };
            let _ = write!(
                body,
                "<tr><th>Sign-in provider</th><td class=mono>{}</td></tr><tr><th>Provider check</th><td>{}</td></tr>\
                 <tr><th>Client id</th><td class=mono>{}</td></tr><tr><th>Client secret</th><td>{}</td></tr>\
                 <tr><th>Admin group</th><td class=mono>{}</td></tr><tr><th>Repository groups</th><td class=mono>{}&lt;repo&gt;, {}&lt;repo&gt;-admins</td></tr>",
                escape(&o.issuer),
                health,
                escape(&o.client_id),
                if o.secret().is_some() { "set" } else { "<span class=off>missing</span>" },
                escape(&o.admin_group),
                escape(&o.group_prefix),
                escape(&o.group_prefix)
            );
        }
        None => body.push_str("<tr><th>Sign-in provider</th><td>none: only command-line tokens work</td></tr>"),
    }
    body.push_str("</table><p class=muted>Settings live in <span class=mono>config.toml</span> in the data folder; restart the server after changing it.</p>");
    Ok(layout("Settings", Some(&admin), &body).into_response())
}
