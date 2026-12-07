// SPDX-License-Identifier: MIT
//! Tokens made on the server's command line, for build machines and for
//! servers without a sign-in provider. `tokens.toml` in the data folder maps
//! the BLAKE3 hash of each token to `{ user, admin }`, so the file never holds
//! a usable token. Such a user is a member of every repository; with `admin`
//! also a server and repository admin.

use std::fs;
use std::path::Path;

use rand::RngCore;

const FILE: &str = "tokens.toml";

fn hash(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

fn load(data: &Path) -> toml::Table {
    fs::read_to_string(data.join(FILE))
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or_default()
}

/// The user a token signs in as, and whether they are an admin. Read fresh
/// each time, so adding or revoking a token needs no restart.
pub fn user_for(data: &Path, token: &str) -> Option<(String, bool)> {
    match load(data).get(&hash(token))? {
        toml::Value::String(user) => Some((user.clone(), false)),
        toml::Value::Table(t) => Some((
            t.get("user")?.as_str()?.to_string(),
            t.get("admin").and_then(|a| a.as_bool()).unwrap_or(false),
        )),
        _ => None,
    }
}

fn user_of(v: &toml::Value) -> Option<&str> {
    match v {
        toml::Value::String(u) => Some(u),
        toml::Value::Table(t) => t.get("user")?.as_str(),
        _ => None,
    }
}

/// Make a new token for `user`; returns it (it is not stored in the clear).
pub fn add(data: &Path, user: &str, admin: bool) -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let token: String = bytes.iter().map(|b| format!("{:02x}", b)).collect();
    let mut table = load(data);
    let mut entry = toml::Table::new();
    entry.insert("user".into(), toml::Value::String(user.to_string()));
    entry.insert("admin".into(), toml::Value::Boolean(admin));
    table.insert(hash(&token), toml::Value::Table(entry));
    write(data, &table)?;
    Ok(token)
}

/// Who has command-line tokens: (name, admin), one line per token.
pub fn list(data: &Path) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = load(data)
        .values()
        .filter_map(|v| {
            let admin = v.get("admin").and_then(|a| a.as_bool()).unwrap_or(false);
            user_of(v).map(|u| (u.to_string(), admin))
        })
        .collect();
    out.sort();
    out
}

/// Remove every token of `user`; returns how many.
pub fn revoke(data: &Path, user: &str) -> std::io::Result<usize> {
    let mut table = load(data);
    let before = table.len();
    table.retain(|_, v| user_of(v) != Some(user));
    let n = before - table.len();
    write(data, &table)?;
    Ok(n)
}

fn write(data: &Path, table: &toml::Table) -> std::io::Result<()> {
    fs::create_dir_all(data)?;
    let text = toml::to_string(table).map_err(std::io::Error::other)?;
    buckets::utils::object_store::write_atomically(&data.join(FILE), |w| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            w.get_ref().set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        std::io::Write::write_all(w, text.as_bytes())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_sign_in_until_revoked() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let t = add(dir.path(), "mara", true).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(user_for(dir.path(), &t), Some(("mara".to_string(), true)));
        assert_eq!(user_for(dir.path(), "nope"), None);
        assert!(!fs::read_to_string(dir.path().join(FILE)).unwrap_or_default().contains(&t));
        assert_eq!(revoke(dir.path(), "mara").unwrap_or(0), 1);
        assert_eq!(user_for(dir.path(), &t), None);
    }
}
