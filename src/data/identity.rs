// SPDX-License-Identifier: MIT
//! The local identity used before anyone signs in to a server.

/// Who is working here: `BUCKETS_USER`; else, in a repository linked to a
/// server, your account there; else `user@host` from the OS.
///
/// Recorded as the owner of new buckets, the author of commits and the
/// person behind expectation steps.
pub fn current_owner() -> String {
    if let Ok(user) = std::env::var("BUCKETS_USER") {
        if !user.trim().is_empty() {
            return user.trim().to_string();
        }
    }
    let here = crate::CURRENT_DIR.with(|dir| dir.clone());
    if let Some(root) = crate::utils::utils::find_bucket_repo(&here).and_then(|b| b.parent().map(|p| p.to_path_buf())) {
        if let Ok(Some(link)) = crate::sync::client::load_link(&root) {
            return link.user;
        }
    }
    local_identity()
}

/// `user@host` from the OS: who you are before a repository is linked.
pub fn local_identity() -> String {
    let non_empty = |s: String| {
        let s = s.trim().to_string();
        (!s.is_empty()).then_some(s)
    };
    let user = whoami::username()
        .ok()
        .and_then(non_empty)
        .or_else(|| std::env::var("USER").ok().and_then(non_empty))
        .or_else(|| std::env::var("USERNAME").ok().and_then(non_empty))
        .unwrap_or_else(|| "unknown".to_string());
    // Ask the OS (works on Windows and macOS too, where /etc/hostname and
    // $HOSTNAME are usually missing), so two machines never share an identity.
    let host = whoami::hostname()
        .ok()
        .and_then(non_empty)
        .or_else(|| std::env::var("COMPUTERNAME").ok().and_then(non_empty))
        .or_else(|| std::env::var("HOSTNAME").ok().and_then(non_empty))
        .unwrap_or_else(|| "localhost".to_string());
    format!("{}@{}", user, host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;

    #[test]
    #[serial]
    fn owner_prefers_buckets_user() {
        std::env::set_var("BUCKETS_USER", "agent-7");
        assert_eq!(current_owner(), "agent-7");
        std::env::remove_var("BUCKETS_USER");
        assert!(current_owner().contains('@'));
    }
}
