// SPDX-License-Identifier: MIT
//! Signing in through Authentik (or any OpenID Connect provider).
//!
//! The server is the only thing that talks to the provider; clients only know
//! the server's address.
//!
//! Browser sign-in (`buckets login`): the CLI listens on a loopback port and
//! opens `/auth/start` with a PKCE challenge. The server sends the browser to
//! the provider, gets the user's name and groups back at `/auth/callback`, and
//! sends the browser to the CLI's loopback address with a one-time code. The
//! CLI trades that code (with its PKCE verifier) for a token at `/auth/token`.
//!
//! Device sign-in (`buckets login --device`, for machines without a browser):
//! the CLI gets a short code from `/auth/device`, the person opens the shown
//! address anywhere and signs in, and the CLI collects its token from
//! `/auth/device/token`.
//!
//! Rights come from the provider's groups, read at every sign-in:
//! `buckets-admins` runs the server, `buckets-<repo>` is a member of a
//! repository and `buckets-<repo>-admins` its admin (names configurable).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use buckets::db::{DatabaseManager, ToParam};
use buckets::errors::BucketError;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use sha2::{Digest, Sha256};

use crate::config::Oidc;
use crate::{tokens, ApiError, AppState};

/// How long a login token stays valid.
pub const TOKEN_DAYS: i64 = 30;
const PENDING_FOR: Duration = Duration::from_secs(600);

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS users (
    username VARCHAR PRIMARY KEY,
    email VARCHAR,
    name VARCHAR,
    groups VARCHAR[] NOT NULL DEFAULT [],
    disabled BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMP NOT NULL DEFAULT current_timestamp,
    last_seen TIMESTAMP
);
CREATE TABLE IF NOT EXISTS login_tokens (
    hash VARCHAR PRIMARY KEY,
    username VARCHAR NOT NULL,
    label VARCHAR,
    created_at TIMESTAMP NOT NULL DEFAULT current_timestamp,
    last_used TIMESTAMP,
    expires_at TIMESTAMP NOT NULL
);";

/// Who a request comes from, and what they may do.
#[derive(Clone, Debug)]
pub struct User {
    pub name: String,
    pub groups: Vec<String>,
    pub server_admin: bool,
    /// Tokens made on the server's command line are members of every repository.
    pub everywhere: bool,
}

impl User {
    pub fn member(&self, prefix: &str, repo: &str) -> bool {
        self.everywhere
            || self.server_admin
            || self.groups.iter().any(|g| {
                *g == format!("{}{}", prefix, repo) || *g == format!("{}{}-admins", prefix, repo)
            })
    }

    pub fn repo_admin(&self, prefix: &str, repo: &str) -> bool {
        self.server_admin
            || self.groups.iter().any(|g| *g == format!("{}{}-admins", prefix, repo))
    }
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    buf.iter().map(|b| format!("{:02x}", b)).collect()
}

fn token_hash(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

/// The PKCE S256 challenge for a verifier.
pub fn pkce_challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// The user a bearer token belongs to: a command-line token, or an unexpired
/// login token of an enabled user.
pub async fn authenticate(state: &AppState, token: &str) -> Result<Option<User>, BucketError> {
    if let Some((name, admin)) = tokens::user_for(&state.data, token) {
        return Ok(Some(User {
            name,
            groups: Vec::new(),
            server_admin: admin,
            everywhere: true,
        }));
    }
    let hash = token_hash(token);
    let Some(row) = state
        .server_db
        .query_opt(
            "SELECT u.username, u.groups, u.disabled FROM login_tokens t
             JOIN users u ON u.username = t.username
             WHERE t.hash = $1 AND t.expires_at > current_timestamp::TIMESTAMP",
            &[&hash],
        )
        .await?
    else {
        return Ok(None);
    };
    if row.get::<_, bool>(2) {
        return Ok(None);
    }
    state
        .server_db
        .execute(
            "UPDATE login_tokens SET last_used = current_timestamp WHERE hash = $1",
            &[&hash],
        )
        .await?;
    let groups: Vec<String> = row.get(1);
    let admin = state.config.admin_group().to_string();
    Ok(Some(User {
        name: row.get(0),
        server_admin: groups.contains(&admin),
        groups,
        everywhere: false,
    }))
}

/// Make a login token for `username`.
pub async fn issue_token(db: &DatabaseManager, username: &str, label: &str) -> Result<String, BucketError> {
    let token = random_hex(32);
    let (hash, user, label) = (token_hash(&token), username.to_string(), label.to_string());
    let days = TOKEN_DAYS;
    db.execute(
        "INSERT INTO login_tokens (hash, username, label, expires_at)
         VALUES ($1, $2, $3, current_timestamp::TIMESTAMP + to_days(CAST($4 AS INTEGER)))",
        &[&hash, &user, &label, &days],
    )
    .await?;
    Ok(token)
}

/// Forget a login token (signing out).
pub async fn revoke_token(db: &DatabaseManager, token: &str) -> Result<(), BucketError> {
    let hash = token_hash(token);
    db.execute("DELETE FROM login_tokens WHERE hash = $1", &[&hash]).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Logins in progress

pub(crate) enum Waiting {
    /// Signing in to the admin pages: set the session cookie.
    Admin,
    /// A browser login: send the code to the CLI's loopback address.
    Browser {
        redirect_uri: String,
        challenge: String,
        client_state: String,
    },
    /// A device login: mark the device as signed in.
    Device { device_code: String },
}

struct Login {
    waiting: Waiting,
    at: Instant,
}

struct Code {
    username: String,
    challenge: String,
    at: Instant,
}

struct Device {
    user_code: String,
    username: Option<String>,
    at: Instant,
}

#[derive(Default)]
pub struct Pending {
    logins: Mutex<HashMap<String, Login>>,
    codes: Mutex<HashMap<String, Code>>,
    devices: Mutex<HashMap<String, Device>>,
}

fn locked<T>(m: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, ApiError> {
    m.lock().map_err(|_| ApiError::Internal("login state poisoned".into()))
}

// ---------------------------------------------------------------------------
// The provider

#[derive(Deserialize)]
struct Discovery {
    authorization_endpoint: String,
    token_endpoint: String,
    userinfo_endpoint: String,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into()
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(ApiError::BadGateway)
}

async fn discover(oidc: &Oidc) -> Result<Discovery, ApiError> {
    let url = format!(
        "{}/.well-known/openid-configuration",
        oidc.issuer.trim_end_matches('/')
    );
    blocking(move || {
        agent()
            .get(&url)
            .call()
            .map_err(|e| format!("Could not reach the sign-in provider: {}", e))?
            .body_mut()
            .read_json::<Discovery>()
            .map_err(|e| format!("The sign-in provider's settings are unreadable: {}", e))
    })
    .await
}

/// Whether the provider answers (for the admin settings page).
pub async fn provider_health(oidc: &Oidc) -> Result<(), String> {
    discover(oidc).await.map(|_| ()).map_err(|e| e.to_string())
}

/// Who signed in: from the provider's userinfo, after trading the code.
struct Claims {
    username: String,
    email: Option<String>,
    name: Option<String>,
    groups: Vec<String>,
}

async fn redeem(oidc: &Oidc, callback: &str, code: &str) -> Result<Claims, ApiError> {
    let discovery = discover(oidc).await?;
    let secret = oidc.secret().unwrap_or_default();
    let (client_id, callback, code) = (oidc.client_id.clone(), callback.to_string(), code.to_string());
    let info: JsonValue = blocking(move || {
        let tokens: JsonValue = agent()
            .post(&discovery.token_endpoint)
            .send_form([
                ("grant_type", "authorization_code"),
                ("code", code.as_str()),
                ("redirect_uri", callback.as_str()),
                ("client_id", client_id.as_str()),
                ("client_secret", secret.as_str()),
            ])
            .map_err(|e| format!("The sign-in provider refused the login: {}", e))?
            .body_mut()
            .read_json()
            .map_err(|e| e.to_string())?;
        let access = tokens["access_token"]
            .as_str()
            .ok_or("The sign-in provider sent no access token")?
            .to_string();
        agent()
            .get(&discovery.userinfo_endpoint)
            .header("Authorization", &format!("Bearer {}", access))
            .call()
            .map_err(|e| format!("Could not read who signed in: {}", e))?
            .body_mut()
            .read_json()
            .map_err(|e| e.to_string())
    })
    .await?;
    let text = |k: &str| info[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let username = text("preferred_username")
        .or_else(|| text("sub"))
        .ok_or_else(|| ApiError::BadGateway("The sign-in provider sent no user name".into()))?;
    let groups = info["groups"]
        .as_array()
        .map(|g| g.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    Ok(Claims {
        username,
        email: text("email"),
        name: text("name"),
        groups,
    })
}

fn oidc(state: &AppState) -> Result<&Oidc, ApiError> {
    state.config.oidc.as_ref().ok_or_else(|| {
        ApiError::NotFound(
            "This server has no sign-in provider set up. Ask its admin for a token and use `buckets link <url> --token <token>`.".into(),
        )
    })
}

fn public_url(state: &AppState) -> Result<String, ApiError> {
    state
        .config
        .public_url
        .as_ref()
        .map(|u| u.trim_end_matches('/').to_string())
        .ok_or_else(|| ApiError::Internal("public_url is not set in config.toml".into()))
}

fn page(title: &str, body: &str) -> Html<String> {
    Html(format!(
        "<!doctype html><meta charset=utf-8><title>{title}</title>\
         <style>body{{font:16px system-ui;max-width:32rem;margin:15vh auto;padding:0 1rem;color:#222}}\
         code{{font-size:1.4em;letter-spacing:.1em}}</style><h1>{title}</h1>{body}"
    ))
}

pub(crate) fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub(crate) async fn to_provider(state: &AppState, waiting: Waiting) -> Result<Response, ApiError> {
    let oidc = oidc(state)?;
    let discovery = discover(oidc).await?;
    let sid = random_hex(16);
    {
        let mut logins = locked(&state.auth.logins)?;
        logins.retain(|_, l| l.at.elapsed() < PENDING_FOR);
        logins.insert(sid.clone(), Login { waiting, at: Instant::now() });
    }
    let callback = format!("{}/auth/callback", public_url(state)?);
    let mut url = url_with(
        &discovery.authorization_endpoint,
        &[
            ("response_type", "code"),
            ("client_id", &oidc.client_id),
            ("redirect_uri", &callback),
            ("scope", &oidc.scopes),
            ("state", &sid),
        ],
    );
    url.push_str(&format!("&nonce={}", random_hex(8)));
    Ok(Redirect::to(&url).into_response())
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{:02X}", b),
        })
        .collect()
}

fn url_with(base: &str, params: &[(&str, &str)]) -> String {
    let sep = if base.contains('?') { '&' } else { '?' };
    let q: Vec<String> = params.iter().map(|(k, v)| format!("{}={}", k, encode(v))).collect();
    format!("{}{}{}", base, sep, q.join("&"))
}

// ---------------------------------------------------------------------------
// Routes

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/auth/start", get(start))
        .route("/auth/callback", get(callback))
        .route("/auth/token", post(token))
        .route("/auth/device", post(device_start).get(device_page))
        .route("/auth/device/token", post(device_token))
}

#[derive(Deserialize)]
struct StartQuery {
    redirect_uri: String,
    code_challenge: String,
    state: String,
}

fn loopback(uri: &str) -> bool {
    ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"]
        .iter()
        .any(|p| uri.starts_with(p))
}

async fn start(State(state): State<Arc<AppState>>, Query(q): Query<StartQuery>) -> Result<Response, ApiError> {
    if !loopback(&q.redirect_uri) {
        return Err(ApiError::BadRequest("Sign-in can only return to this computer (127.0.0.1)".into()));
    }
    if q.code_challenge.len() < 43 {
        return Err(ApiError::BadRequest("A PKCE challenge is required".into()));
    }
    to_provider(
        &state,
        Waiting::Browser {
            redirect_uri: q.redirect_uri,
            challenge: q.code_challenge,
            client_state: q.state,
        },
    )
    .await
}

#[derive(Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

async fn callback(State(state): State<Arc<AppState>>, Query(q): Query<CallbackQuery>) -> Result<Response, ApiError> {
    if let Some(e) = q.error {
        return Ok((StatusCode::FORBIDDEN, page("Not signed in", &format!("<p>The sign-in provider said: {}</p>", escape(&e)))).into_response());
    }
    let (Some(code), Some(sid)) = (q.code, q.state) else {
        return Err(ApiError::BadRequest("Missing code or state".into()));
    };
    let login = locked(&state.auth.logins)?
        .remove(&sid)
        .filter(|l| l.at.elapsed() < PENDING_FOR)
        .ok_or_else(|| ApiError::BadRequest("This sign-in expired or was already used. Start again.".into()))?;
    let oidc = oidc(&state)?.clone();
    let claims = redeem(&oidc, &format!("{}/auth/callback", public_url(&state)?), &code).await?;

    let allowed = claims.groups.iter().any(|g| *g == oidc.admin_group || g.starts_with(&oidc.group_prefix));
    if !allowed {
        return Ok((
            StatusCode::FORBIDDEN,
            page(
                "No access to Buckets",
                &format!(
                    "<p>{} is not in any Buckets group. Ask an admin to add you to <b>{}&lt;repository&gt;</b> in Authentik.</p>",
                    escape(&claims.username),
                    escape(&oidc.group_prefix)
                ),
            ),
        )
            .into_response());
    }
    let (user, email, name, groups) = (claims.username.clone(), claims.email, claims.name, claims.groups);
    let params: [&dyn ToParam; 4] = [&user, &email, &name, &groups];
    state
        .server_db
        .execute(
            "INSERT INTO users (username, email, name, groups, last_seen)
             VALUES ($1, $2, $3, $4::VARCHAR[], current_timestamp)
             ON CONFLICT (username) DO UPDATE SET email = excluded.email, name = excluded.name,
                 groups = excluded.groups, last_seen = excluded.last_seen",
            &params,
        )
        .await?;
    let disabled: bool = state
        .server_db
        .query_one("SELECT disabled FROM users WHERE username = $1", &[&user])
        .await?
        .get(0);
    if disabled {
        return Ok((StatusCode::FORBIDDEN, page("Account turned off", "<p>An admin turned off your Buckets account.</p>")).into_response());
    }

    match login.waiting {
        Waiting::Browser { redirect_uri, challenge, client_state } => {
            let one_time = random_hex(16);
            {
                let mut codes = locked(&state.auth.codes)?;
                codes.retain(|_, c| c.at.elapsed() < PENDING_FOR);
                codes.insert(one_time.clone(), Code { username: user, challenge, at: Instant::now() });
            }
            Ok(Redirect::to(&url_with(&redirect_uri, &[("code", &one_time), ("state", &client_state)])).into_response())
        }
        Waiting::Admin => {
            let token = issue_token(&state.server_db, &user, "admin pages").await?;
            Ok(crate::admin::signed_in(&state, &token))
        }
        Waiting::Device { device_code } => {
            if let Some(d) = locked(&state.auth.devices)?.get_mut(&device_code) {
                d.username = Some(user.clone());
            }
            Ok(page(
                "Signed in",
                &format!("<p>{} is signed in. Go back to the other computer; it continues by itself.</p>", escape(&user)),
            )
            .into_response())
        }
    }
}

#[derive(Deserialize)]
struct TokenRequest {
    code: String,
    code_verifier: String,
    #[serde(default)]
    label: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct TokenResponse {
    pub token: String,
    pub user: String,
    pub expires_in_days: i64,
}

async fn token(State(state): State<Arc<AppState>>, Json(body): Json<TokenRequest>) -> Result<Json<TokenResponse>, ApiError> {
    let code = locked(&state.auth.codes)?
        .remove(&body.code)
        .filter(|c| c.at.elapsed() < PENDING_FOR)
        .ok_or_else(|| ApiError::Unauthorized("This sign-in code expired or was already used".into()))?;
    if pkce_challenge(&body.code_verifier) != code.challenge {
        return Err(ApiError::Unauthorized("The sign-in code does not belong to this program".into()));
    }
    let label = body.label.unwrap_or_else(|| "buckets login".into());
    let token = issue_token(&state.server_db, &code.username, &label).await?;
    Ok(Json(TokenResponse { token, user: code.username, expires_in_days: TOKEN_DAYS }))
}

#[derive(Serialize, Deserialize)]
pub struct DeviceStart {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: u64,
    pub expires_in: u64,
}

fn user_code() -> String {
    const LETTERS: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";
    let mut buf = [0u8; 8];
    rand::thread_rng().fill_bytes(&mut buf);
    let s: String = buf.iter().map(|b| LETTERS[*b as usize % LETTERS.len()] as char).collect();
    format!("{}-{}", &s[..4], &s[4..])
}

async fn device_start(State(state): State<Arc<AppState>>) -> Result<Json<DeviceStart>, ApiError> {
    oidc(&state)?;
    let device_code = random_hex(24);
    let code = user_code();
    {
        let mut devices = locked(&state.auth.devices)?;
        devices.retain(|_, d| d.at.elapsed() < PENDING_FOR);
        devices.insert(device_code.clone(), Device { user_code: code.clone(), username: None, at: Instant::now() });
    }
    Ok(Json(DeviceStart {
        device_code,
        verification_uri: format!("{}/auth/device?code={}", public_url(&state)?, code),
        user_code: code,
        interval: 2,
        expires_in: PENDING_FOR.as_secs(),
    }))
}

#[derive(Deserialize)]
struct DeviceQuery {
    code: Option<String>,
}

async fn device_page(State(state): State<Arc<AppState>>, Query(q): Query<DeviceQuery>) -> Result<Response, ApiError> {
    let Some(code) = q.code.map(|c| c.trim().to_uppercase()) else {
        return Ok(page(
            "Sign in a computer",
            "<form><p>Type the code the other computer shows:</p><input name=code autofocus> <button>Continue</button></form>",
        )
        .into_response());
    };
    let device_code = locked(&state.auth.devices)?
        .iter()
        .find(|(_, d)| d.user_code == code && d.at.elapsed() < PENDING_FOR)
        .map(|(k, _)| k.clone())
        .ok_or_else(|| ApiError::NotFound("That code is unknown or expired".into()))?;
    to_provider(&state, Waiting::Device { device_code }).await
}

#[derive(Deserialize)]
struct DevicePoll {
    device_code: String,
}

async fn device_token(State(state): State<Arc<AppState>>, Json(body): Json<DevicePoll>) -> Result<Response, ApiError> {
    let username = {
        let mut devices = locked(&state.auth.devices)?;
        match devices.get(&body.device_code) {
            None => return Err(ApiError::Gone("This sign-in expired. Start again.".into())),
            Some(d) if d.at.elapsed() >= PENDING_FOR => {
                devices.remove(&body.device_code);
                return Err(ApiError::Gone("This sign-in expired. Start again.".into()));
            }
            Some(Device { username: None, .. }) => {
                return Ok((StatusCode::ACCEPTED, [(header::RETRY_AFTER, "2")], Json(serde_json::json!({ "pending": true }))).into_response());
            }
            Some(Device { username: Some(u), .. }) => {
                let u = u.clone();
                devices.remove(&body.device_code);
                u
            }
        }
    };
    let token = issue_token(&state.server_db, &username, "buckets login --device").await?;
    Ok(Json(TokenResponse { token, user: username, expires_in_days: TOKEN_DAYS }).into_response())
}
