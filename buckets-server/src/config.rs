// SPDX-License-Identifier: MIT
//! `config.toml` in the data folder (or `BUCKETS_SERVER_CONFIG`).
//!
//! ```toml
//! # Address people reach the server on (used for the sign-in redirect).
//! public_url = "https://buckets.example.com"
//!
//! [oidc]
//! issuer = "https://auth.metatao.net/application/o/buckets/"
//! client_id = "..."
//! client_secret = "..."        # or client_secret_file = "/etc/buckets-server/oidc-secret"
//! admin_group = "buckets-admins"
//! group_prefix = "buckets-"    # buckets-<repo> = member, buckets-<repo>-admins = repository admin
//! ```
//!
//! Without an `[oidc]` section the server only accepts tokens made with
//! `buckets-server token add`.

use std::path::Path;

use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Config {
    pub public_url: Option<String>,
    pub oidc: Option<Oidc>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Oidc {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub client_secret_file: Option<String>,
    #[serde(default = "default_admin_group")]
    pub admin_group: String,
    #[serde(default = "default_prefix")]
    pub group_prefix: String,
    /// Scopes asked for; Authentik puts `groups` in `profile`.
    #[serde(default = "default_scopes")]
    pub scopes: String,
}

fn default_admin_group() -> String {
    "buckets-admins".into()
}

fn default_prefix() -> String {
    "buckets-".into()
}

fn default_scopes() -> String {
    "openid profile email".into()
}

impl Oidc {
    pub fn secret(&self) -> Option<String> {
        if let Some(s) = &self.client_secret {
            return Some(s.clone());
        }
        let file = self.client_secret_file.as_ref()?;
        std::fs::read_to_string(file).ok().map(|s| s.trim().to_string())
    }
}

impl Config {
    /// `BUCKETS_SERVER_CONFIG` when set (the package uses
    /// /etc/buckets-server/config.toml), else `config.toml` in the data folder.
    pub fn load(data: &Path) -> Result<Self, String> {
        let path = std::env::var_os("BUCKETS_SERVER_CONFIG")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| data.join("config.toml"));
        if !path.is_file() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        toml::from_str(&text).map_err(|e| format!("{}: {}", path.display(), e))
    }

    pub fn group_prefix(&self) -> &str {
        self.oidc.as_ref().map(|o| o.group_prefix.as_str()).unwrap_or("buckets-")
    }

    pub fn admin_group(&self) -> &str {
        self.oidc.as_ref().map(|o| o.admin_group.as_str()).unwrap_or("buckets-admins")
    }
}
