// SPDX-License-Identifier: MIT
//! Sign-in tokens: `tokens.toml` in the data folder maps the BLAKE3 hash of
//! each token to a user name, so the file never holds a usable token.
//! (Phase 4 adds Authentik sign-in; these stay for build machines.)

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

/// The user a token signs in as. Read fresh each time, so adding or revoking
/// a token needs no restart.
pub fn user_for(data: &Path, token: &str) -> Option<String> {
    load(data).get(&hash(token))?.as_str().map(str::to_string)
}

/// Make a new token for `user`; returns it (it is not stored in the clear).
pub fn add(data: &Path, user: &str) -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let token: String = bytes.iter().map(|b| format!("{:02x}", b)).collect();
    let mut table = load(data);
    table.insert(hash(&token), toml::Value::String(user.to_string()));
    write(data, &table)?;
    Ok(token)
}

/// Remove every token of `user`; returns how many.
pub fn revoke(data: &Path, user: &str) -> std::io::Result<usize> {
    let mut table = load(data);
    let before = table.len();
    table.retain(|_, v| v.as_str() != Some(user));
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
        let t = add(dir.path(), "mara").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(user_for(dir.path(), &t).as_deref(), Some("mara"));
        assert_eq!(user_for(dir.path(), "nope"), None);
        assert!(!fs::read_to_string(dir.path().join(FILE)).unwrap_or_default().contains(&t));
        assert_eq!(revoke(dir.path(), "mara").unwrap_or(0), 1);
        assert_eq!(user_for(dir.path(), &t), None);
    }
}
