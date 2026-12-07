// SPDX-License-Identifier: MIT
//! `buckets login`: sign in to a server through its sign-in provider
//! (Authentik), without the CLI ever seeing a password.
//!
//! Browser sign-in listens on a loopback port, opens the server's
//! `/auth/start` with a PKCE challenge, and receives a one-time code there
//! once the person has signed in; the code and the PKCE verifier buy a
//! token. Device sign-in shows a short code to type on any other device.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use base64::Engine;
use rand::RngCore;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::client::normalize_url;
use crate::errors::BucketError;

const WAIT: Duration = Duration::from_secs(300);

#[derive(Debug, Deserialize)]
pub struct Token {
    pub token: String,
    pub user: String,
    #[serde(default)]
    pub expires_in_days: i64,
}

#[derive(Debug, Deserialize)]
pub struct DeviceStart {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: u64,
    pub expires_in: u64,
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    buf.iter().map(|b| format!("{:02x}", b)).collect()
}

fn challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into()
}

fn error_text(resp: &mut ureq::http::Response<ureq::Body>) -> String {
    let body = resp.body_mut().read_to_string().unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_string))
        .unwrap_or(body)
}

fn query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == name).then(|| percent_decode(v))
    })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 3;
                        continue;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b'+' => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn answer(mut stream: &TcpStream, status: &str, body: &str) {
    let page = format!(
        "<!doctype html><meta charset=utf-8><title>Buckets</title>\
         <body style=\"font:16px system-ui;max-width:30rem;margin:20vh auto\"><h1>{}</h1></body>",
        body
    );
    let _ = write!(
        stream,
        "HTTP/1.1 {}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status,
        page.len(),
        page
    );
}

/// Wait on the loopback listener for the browser to come back with a code.
fn wait_for_code(listener: &TcpListener, expected_state: &str) -> Result<String, BucketError> {
    listener.set_nonblocking(true)?;
    let started = Instant::now();
    loop {
        if started.elapsed() > WAIT {
            return Err(BucketError::from("Gave up waiting for the browser sign-in (5 minutes)"));
        }
        let stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line)?;
        let target = line.split_whitespace().nth(1).unwrap_or("");
        let Some(query) = target.strip_prefix("/callback?") else {
            answer(&stream, "404 Not Found", "Not here");
            continue;
        };
        let (Some(code), Some(state)) = (query_param(query, "code"), query_param(query, "state")) else {
            answer(&stream, "400 Bad Request", "Sign-in failed: no code came back.");
            return Err(BucketError::from("The sign-in came back without a code"));
        };
        if state != expected_state {
            answer(&stream, "400 Bad Request", "Sign-in failed: this answer is for another sign-in.");
            return Err(BucketError::from("The sign-in answer did not match (state)"));
        }
        answer(&stream, "200 OK", "Signed in to Buckets. You can close this tab.");
        return Ok(code);
    }
}

/// Sign in through the browser. `show` gets the address to open (and is
/// where a caller can open a browser or print it).
pub fn login_browser(url: &str, label: &str, show: impl Fn(&str)) -> Result<Token, BucketError> {
    let url = normalize_url(url);
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let verifier = random_hex(32);
    let state = random_hex(16);
    let redirect = format!("http://127.0.0.1:{}/callback", port);
    let start = format!(
        "{}/auth/start?redirect_uri={}&code_challenge={}&state={}",
        url,
        redirect.replace(':', "%3A").replace('/', "%2F"),
        challenge(&verifier),
        state
    );
    // Fail early (and clearly) when the server has no sign-in provider.
    let probe_agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .new_agent();
    let mut probe = probe_agent
        .get(&start)
        .call()
        .map_err(|e| BucketError::from(format!("Could not reach {}: {}", url, e)))?;
    if !probe.status().is_redirection() {
        return Err(BucketError::from(format!("Sign-in is not available: {}", error_text(&mut probe))));
    }
    // The probe's half-started login simply expires; the browser starts its own.
    show(&start);
    let code = wait_for_code(&listener, &state)?;
    let mut resp = agent()
        .post(&format!("{}/auth/token", url))
        .send_json(serde_json::json!({ "code": code, "code_verifier": verifier, "label": label }))
        .map_err(|e| BucketError::from(format!("Could not reach {}: {}", url, e)))?;
    if !resp.status().is_success() {
        return Err(BucketError::from(format!("Sign-in refused: {}", error_text(&mut resp))));
    }
    resp.body_mut()
        .read_json()
        .map_err(|e| BucketError::from(format!("Unreadable sign-in answer: {}", e)))
}

/// Sign in a machine without a browser: `show` gets the address and code to
/// enter elsewhere; this waits until that is done.
pub fn login_device(url: &str, show: impl Fn(&DeviceStart)) -> Result<Token, BucketError> {
    let url = normalize_url(url);
    let mut resp = agent()
        .post(&format!("{}/auth/device", url))
        .send_empty()
        .map_err(|e| BucketError::from(format!("Could not reach {}: {}", url, e)))?;
    if !resp.status().is_success() {
        return Err(BucketError::from(format!("Sign-in is not available: {}", error_text(&mut resp))));
    }
    let start: DeviceStart = resp
        .body_mut()
        .read_json()
        .map_err(|e| BucketError::from(e.to_string()))?;
    show(&start);
    let until = Instant::now() + Duration::from_secs(start.expires_in);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_secs(start.interval.max(1)));
        let mut resp = agent()
            .post(&format!("{}/auth/device/token", url))
            .send_json(serde_json::json!({ "device_code": start.device_code }))
            .map_err(|e| BucketError::from(format!("Could not reach {}: {}", url, e)))?;
        match resp.status().as_u16() {
            200 => {
                return resp
                    .body_mut()
                    .read_json()
                    .map_err(|e| BucketError::from(e.to_string()))
            }
            202 => continue,
            _ => return Err(BucketError::from(format!("Sign-in failed: {}", error_text(&mut resp)))),
        }
    }
    Err(BucketError::from("The sign-in code expired before it was used"))
}

/// Tell the server to forget a token.
pub fn logout(url: &str, token: &str) -> Result<(), BucketError> {
    agent()
        .post(&format!("{}/api/v1/logout", normalize_url(url)))
        .header("Authorization", &format!("Bearer {}", token))
        .send_empty()
        .map_err(|e| BucketError::from(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_query_values() {
        assert_eq!(query_param("code=ab12&state=x%2Fy", "state").as_deref(), Some("x/y"));
        assert_eq!(query_param("code=ab12", "state"), None);
        assert_eq!(percent_decode("a%20b+c"), "a b c");
        assert_eq!(percent_decode("100%"), "100%");
    }

    #[test]
    fn pkce_challenge_is_base64url_sha256() {
        // Expected value computed with: printf %s <verifier> | openssl dgst -sha256 -binary | base64 (url-safe, unpadded)
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gXjE-cM"),
            "pCU69kl7u_W7F_JT5bIaZJgekXH3jOBzRJeSeUd6fC4"
        );
    }
}
