// SPDX-License-Identifier: MIT
//! Sharing a repository through a Buckets server.
//!
//! `link` connects a repository to a repository on a server (making it there
//! if needed); `clone` makes a new copy from a server. `sync` (and `push`)
//! send this copy's changes and bring in everyone else's: buckets, commits,
//! holders, expectations and the file contents commits need. `pull` syncs and
//! then brings the working files up to their buckets' latest commits.
//! Metadata lives in the repository's own database; the server is the shared
//! copy everyone syncs through.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use walkdir::WalkDir;

use crate::args::{
    CloneCommand, LinkCommand, LoginCommand, LogoutCommand, PullCommand, PushCommand, SyncCommand,
    UnlinkCommand,
};
use crate::commands::BucketCommand;
use crate::data::bucket::{read_bucket_info, Bucket, BucketTrait};
use crate::data::identity::local_identity;
use crate::data::manifest::{known_hashes_by_path, load_commit_with_store};
use crate::db::{get_database, DatabaseManager};
use crate::errors::BucketError;
use crate::sync::client::{
    claim_local_buckets, load_link, normalize_url, remove_link, save_link, save_token, sync,
    token_for, Server, SyncReport,
};
use crate::utils::head;
use crate::utils::object_store::{
    is_safe_relative, remove_file_and_prune, unsafe_path_error, ObjectStore,
};
use crate::utils::runtime::RuntimeManager;
use crate::utils::scan::scan_bucket;
use crate::utils::utils::{find_bucket_path, find_bucket_repo};
use crate::CURRENT_DIR;

fn repo_root() -> Result<PathBuf, BucketError> {
    let current_dir = CURRENT_DIR.with(|dir| dir.clone());
    let buckets_dir = find_bucket_repo(&current_dir).ok_or(BucketError::NotInRepo)?;
    buckets_dir
        .parent()
        .map(Path::to_path_buf)
        .ok_or(BucketError::NotInRepo)
}

fn require_link(root: &Path) -> Result<(crate::sync::client::Link, Server), BucketError> {
    let link = load_link(root)?.ok_or_else(|| {
        BucketError::from(
            "This repository is not linked to a server. Run `buckets link <server-url>` first.",
        )
    })?;
    let server = Server::for_url(&link.url);
    Ok((link, server))
}

fn print_report(report: &SyncReport) {
    println!(
        "Synced with {} ({}): sent {} change(s){}, received {}.",
        report.server,
        report.repo,
        report.sent,
        if report.objects_uploaded > 0 {
            format!(" and {} file(s)", report.objects_uploaded)
        } else {
            String::new()
        },
        report.received
    );
    for name in &report.new_buckets {
        println!("  new bucket from the server: {}", name);
    }
    for reason in &report.refused {
        println!("  refused, put back as on the server: {}", reason);
    }
}

fn run_sync(root: &Path) -> Result<SyncReport, BucketError> {
    let (link, server) = require_link(root)?;
    RuntimeManager::block_on(async {
        let db = get_database().await?;
        sync(&db, root, &server, &link).await
    })
}

/// Every bucket directory in the repository with its metadata, at any depth.
fn discover_buckets(repo_root: &Path) -> Vec<(Bucket, PathBuf)> {
    let mut found = Vec::new();
    for entry in WalkDir::new(repo_root)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            e.depth() == 0 || (name != ".buckets" && name != ".b" && name != ".git")
        })
        .filter_map(Result::ok)
    {
        if entry.file_type().is_dir() && entry.path().join(".b").join("info").is_file() {
            if let Ok(bucket) = read_bucket_info(entry.path()) {
                found.push((bucket, entry.path().to_path_buf()));
            }
        }
    }
    found
}

fn print_json<T: Serialize>(value: &T) {
    match serde_json::to_string_pretty(value) {
        Ok(text) => println!("{}", text),
        Err(e) => eprintln!("Error serializing to JSON: {}", e),
    }
}

/// The server meant: the one given, or the one this repository is linked to.
fn server_url(given: Option<&String>) -> Result<String, BucketError> {
    if let Some(u) = given {
        return Ok(normalize_url(u));
    }
    let root = repo_root().map_err(|_| {
        BucketError::from("Give the server address, e.g. `buckets login https://buckets.example.com`")
    })?;
    load_link(&root)?
        .map(|l| l.url)
        .ok_or_else(|| BucketError::from("This repository is not linked; give the server address"))
}

pub struct Login {
    args: LoginCommand,
}

impl BucketCommand for Login {
    type Args = LoginCommand;

    fn new(args: &Self::Args) -> Self {
        Self { args: args.clone() }
    }

    fn execute(&self) -> Result<(), BucketError> {
        let url = server_url(self.args.url.as_ref())?;
        let host = crate::data::identity::local_identity();
        let token = if self.args.device {
            crate::sync::login::login_device(&url, |d| {
                println!(
                    "On any device, open {}\nand sign in; the code is {}",
                    d.verification_uri, d.user_code
                );
                println!("Waiting...");
            })?
        } else {
            let open = !self.args.no_browser && std::env::var_os("BUCKETS_NO_BROWSER").is_none();
            crate::sync::login::login_browser(&url, &format!("buckets login ({})", host), |addr| {
                println!("Sign in at: {}", addr);
                if open && webbrowser::open(addr).is_err() {
                    println!("(Could not open a browser; open the address above yourself.)");
                }
                use std::io::Write;
                let _ = std::io::stdout().flush();
            })?
        };
        save_token(&url, &token.token)?;
        if self.args.shared.json {
            print_json(&serde_json::json!({ "server": url, "user": token.user, "expires_in_days": token.expires_in_days }));
        } else {
            println!("Signed in to {} as {}.", url, token.user);
        }
        Ok(())
    }
}

pub struct Logout {
    args: LogoutCommand,
}

impl BucketCommand for Logout {
    type Args = LogoutCommand;

    fn new(args: &Self::Args) -> Self {
        Self { args: args.clone() }
    }

    fn execute(&self) -> Result<(), BucketError> {
        let url = server_url(self.args.url.as_ref())?;
        if let Some(token) = token_for(&url) {
            // Best effort: the server forgets it; the local copy goes either way.
            let _ = crate::sync::login::logout(&url, &token);
        }
        crate::sync::client::forget_token(&url)?;
        if !self.args.shared.json {
            println!("Signed out of {}.", url);
        }
        Ok(())
    }
}

pub struct Link {
    args: LinkCommand,
}

impl BucketCommand for Link {
    type Args = LinkCommand;

    fn new(args: &Self::Args) -> Self {
        Self { args: args.clone() }
    }

    fn execute(&self) -> Result<(), BucketError> {
        let root = repo_root()?;
        let Some(url) = &self.args.url else {
            let link = load_link(&root)?;
            match (&link, self.args.shared.json) {
                (_, true) => print_json(&link),
                (Some(l), false) => println!("{} on {} (as {})", l.repo, l.url, l.user),
                (None, false) => println!("Not linked to a server"),
            }
            return Ok(());
        };
        let url = normalize_url(url);
        let token = self.args.token.clone().or_else(|| token_for(&url));
        let server = Server::new(&url, token.clone());
        let me = server.me()?;
        if let Some(t) = &self.args.token {
            save_token(&url, t)?;
        }
        let repo = match &self.args.repo {
            Some(r) => r.clone(),
            None => root
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .ok_or_else(|| BucketError::from("Give the repository a name with --repo"))?,
        };
        if !server.repos()?.iter().any(|r| r.name == repo) {
            server.create_repo(&repo)?;
            if !self.args.shared.json {
                println!("Created repository {} on {}", repo, url);
            }
        }
        let link = crate::sync::client::Link {
            url: url.clone(),
            repo,
            user: me.user.clone(),
        };
        let report = RuntimeManager::block_on(async {
            let db = get_database().await?;
            claim_local_buckets(&db, &local_identity(), &me.user).await?;
            save_link(&root, &link)?;
            sync(&db, &root, &server, &link).await
        })?;
        if self.args.shared.json {
            print_json(&report);
        } else {
            println!("Linked to {} on {} as {}", link.repo, link.url, link.user);
            print_report(&report);
        }
        Ok(())
    }
}

pub struct Unlink {
    args: UnlinkCommand,
}

impl BucketCommand for Unlink {
    type Args = UnlinkCommand;

    fn new(args: &Self::Args) -> Self {
        Self { args: args.clone() }
    }

    fn execute(&self) -> Result<(), BucketError> {
        let root = repo_root()?;
        remove_link(&root)?;
        if !self.args.shared.json {
            println!("No longer linked to a server. Nothing was deleted.");
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct CloneSummary {
    path: String,
    sync: SyncReport,
    buckets: Vec<PullSummary>,
}

pub struct CloneRepo {
    args: CloneCommand,
}

impl BucketCommand for CloneRepo {
    type Args = CloneCommand;

    fn new(args: &Self::Args) -> Self {
        Self { args: args.clone() }
    }

    fn execute(&self) -> Result<(), BucketError> {
        let url = normalize_url(&self.args.url);
        let token = self.args.token.clone().or_else(|| token_for(&url));
        let server = Server::new(&url, token);
        let me = server.me()?;
        if !server.repos()?.iter().any(|r| r.name == self.args.repo) {
            return Err(BucketError::from(format!(
                "There is no repository called {} on {}",
                self.args.repo, url
            )));
        }
        if let Some(t) = &self.args.token {
            save_token(&url, t)?;
        }
        let here = CURRENT_DIR.with(|dir| dir.clone());
        let dir = here.join(self.args.dir.clone().unwrap_or_else(|| PathBuf::from(&self.args.repo)));
        if dir.exists() {
            return Err(BucketError::from(format!("{} already exists", dir.display())));
        }
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .ok_or_else(|| BucketError::from("Pick a folder name"))?;
        let parent = dir.parent().map(Path::to_path_buf).unwrap_or(here);
        crate::commands::init::create_repository(&name, &parent)?;

        let link = crate::sync::client::Link {
            url,
            repo: self.args.repo.clone(),
            user: me.user,
        };
        save_link(&dir, &link)?;
        let db = DatabaseManager::open(&crate::db::db_path(&dir.join(".buckets")))?;
        let report = RuntimeManager::block_on(sync(&db, &dir, &server, &link))?;
        let mut buckets = Vec::new();
        for (bucket, path) in discover_buckets(&dir) {
            buckets.push(pull_bucket(&db, &dir, Some((&server, &link.repo)), &bucket, &path, false)?);
        }
        let summary = CloneSummary {
            path: dir.display().to_string(),
            sync: report,
            buckets,
        };
        if self.args.shared.json {
            print_json(&summary);
        } else {
            let files: usize = summary.buckets.iter().map(|b| b.updated.len()).sum();
            println!(
                "Cloned {} into {}: {} bucket(s), {} file(s).",
                link.repo,
                summary.path,
                summary.buckets.len(),
                files
            );
        }
        Ok(())
    }
}

pub struct Sync {
    args: SyncCommand,
}

impl BucketCommand for Sync {
    type Args = SyncCommand;

    fn new(args: &Self::Args) -> Self {
        Self { args: args.clone() }
    }

    fn execute(&self) -> Result<(), BucketError> {
        let report = run_sync(&repo_root()?)?;
        if self.args.shared.json {
            print_json(&report);
        } else {
            print_report(&report);
        }
        Ok(())
    }
}

pub struct Push {
    args: PushCommand,
}

impl BucketCommand for Push {
    type Args = PushCommand;

    fn new(args: &Self::Args) -> Self {
        Self { args: args.clone() }
    }

    fn execute(&self) -> Result<(), BucketError> {
        let report = run_sync(&repo_root()?)?;
        if self.args.shared.json {
            print_json(&report);
        } else {
            print_report(&report);
        }
        Ok(())
    }
}

pub struct Pull {
    args: PullCommand,
}

impl BucketCommand for Pull {
    type Args = PullCommand;

    fn new(args: &Self::Args) -> Self {
        Self { args: args.clone() }
    }

    fn execute(&self) -> Result<(), BucketError> {
        let root = repo_root()?;
        let link = load_link(&root)?;
        let server = link.as_ref().map(|l| Server::for_url(&l.url));
        if link.is_some() {
            let report = run_sync(&root)?;
            if !self.args.shared.json {
                print_report(&report);
            }
        }
        let remote = match (&server, &link) {
            (Some(s), Some(l)) => Some((s, l.repo.as_str())),
            _ => None,
        };
        let current_dir = CURRENT_DIR.with(|dir| dir.clone());

        // Inside a bucket: pull that bucket. At the repository root: pull all of them.
        let targets: Vec<(Bucket, PathBuf)> = match find_bucket_path(&current_dir) {
            Some(path) => vec![(Bucket::from_meta_data(&path)?, path)],
            None => discover_buckets(&root),
        };

        let db = crate::db::get_database_sync()?;
        let mut summaries = Vec::new();
        for (bucket, path) in targets {
            summaries.push(pull_bucket(&db, &root, remote, &bucket, &path, self.args.force)?);
        }

        if self.args.shared.json {
            print_json(&summaries);
        } else {
            for s in &summaries {
                match &s.commit_id {
                    None => println!("{}: no commits yet", s.bucket),
                    Some(id) => println!(
                        "{}: at {} ({} updated, {} removed, {} object(s) fetched)",
                        s.bucket,
                        id,
                        s.updated.len(),
                        s.removed.len(),
                        s.objects_fetched
                    ),
                }
                for k in &s.kept {
                    println!("  kept your edit: {}", k);
                }
                for c in &s.conflicts {
                    println!(
                        "  conflict: {} changed upstream and you edited it; not updated (use --force to take theirs)",
                        c
                    );
                }
            }
        }
        if summaries.iter().any(|s| !s.conflicts.is_empty()) {
            return Err(BucketError::from(
                "Some files have local edits and were not updated",
            ));
        }
        Ok(())
    }
}

#[derive(Serialize, Default, Debug)]
pub struct PullSummary {
    pub bucket: String,
    pub commit_id: Option<String>,
    pub updated: Vec<String>,
    pub removed: Vec<String>,
    /// Local edits to files that did not change upstream: kept as they are.
    pub kept: Vec<String>,
    /// Local edits to files that changed upstream (or that can't be told apart): not updated.
    pub conflicts: Vec<String>,
    pub objects_fetched: usize,
}

/// Bring one bucket's working files up to its latest commit.
pub fn pull_bucket(
    db: &DatabaseManager,
    repo_root: &Path,
    remote: Option<(&Server, &str)>,
    bucket: &Bucket,
    bucket_path: &Path,
    force: bool,
) -> Result<PullSummary, BucketError> {
    let local = ObjectStore::for_repo(repo_root);
    let mut summary = PullSummary {
        bucket: bucket.name.clone(),
        ..Default::default()
    };

    let (resolved, known) = RuntimeManager::block_on(async {
        let resolved = load_commit_with_store(db, bucket.id, None).await?;
        let known = known_hashes_by_path(db, bucket.id).await?;
        Ok::<_, BucketError>((resolved, known))
    })?;
    // Commits made on Windows by older versions may use `\` separators.
    let portable = |p: &str| p.replace('\\', "/");
    let mut known_portable: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (path, hashes) in known.into_iter().filter(|(p, _)| is_safe_relative(p)) {
        known_portable
            .entry(portable(&path))
            .or_default()
            .extend(hashes);
    }
    let known = known_portable;
    let Some(resolved) = resolved else {
        return Ok(summary);
    };
    summary.commit_id = Some(resolved.id.to_string());

    // Never trust a stored path to stay inside the bucket.
    if let Some(bad) = resolved
        .data
        .files
        .iter()
        .find(|f| !is_safe_relative(&f.name))
    {
        return Err(BucketError::from(unsafe_path_error(&bad.name)));
    }
    // Two stored names that differ only in separator (`a/b` and a literal
    // `a\b`) would land on the same file, so refuse rather than pick one.
    let mut target: BTreeMap<String, String> = BTreeMap::new();
    for f in &resolved.data.files {
        if target
            .insert(portable(&f.name), f.hash.to_hex().to_string())
            .is_some()
        {
            return Err(BucketError::from(
                format!(
                    "The commit lists '{}' twice once '\\' is read as '/'; it can't be pulled safely",
                    portable(&f.name)
                )
                .as_str(),
            ));
        }
    }
    let scanned = scan_bucket(bucket_path)?;
    // On this system `\` is part of a name, which a manifest would read as a
    // folder separator; ask for a rename instead of guessing.
    if let Some(f) = scanned.iter().find(|f| f.path.contains('\\')) {
        return Err(BucketError::from(
            format!(
                "'{}' has a backslash in its name, which other systems read as a folder separator. Rename it before pulling.",
                f.path
            )
            .as_str(),
        ));
    }
    let local_files: BTreeMap<String, String> = scanned
        .into_iter()
        .map(|f| (f.path, f.hash.to_hex().to_string()))
        .collect();
    let is_known = |path: &str, hash: &str| {
        known
            .get(path)
            .map(|hashes| hashes.iter().any(|h| h == hash))
            .unwrap_or(false)
    };

    // Fetch the objects we will need before touching any working file.
    let mut needed: BTreeSet<String> = BTreeSet::new();
    for (path, hash) in &target {
        match local_files.get(path) {
            Some(current) if current == hash => {}
            Some(current) if !force && !is_known(path, current) => {
                summary.conflicts.push(path.clone())
            }
            _ => {
                needed.insert(hash.clone());
            }
        }
    }
    for hash in &needed {
        if local.locate(hash, Some(bucket_path)).is_some() {
            continue;
        }
        let Some((server, repo)) = remote else {
            return Err(BucketError::from(format!(
                "Object {} is not on this machine, and the repository is not linked to a server",
                hash
            )));
        };
        server.get_object(repo, hash, &local)?;
        summary.objects_fetched += 1;
    }

    // Remove files deleted in the latest commit first, so a path that turns
    // from a file into a directory (or back) can be restored afterwards.
    // Files this bucket never committed are untracked and always left alone.
    for (path, hash) in &local_files {
        if target.contains_key(path) || !known.contains_key(path) {
            continue;
        }
        if force || is_known(path, hash) {
            let full = bucket_path.join(path);
            remove_file_and_prune(&full, bucket_path)?;
            summary.removed.push(path.clone());
        } else {
            summary.conflicts.push(path.clone());
        }
    }

    // Conflicts so far are local edits; any found below are files or folders
    // in the way (or a symlinked parent), which are never just "kept".
    let edit_conflicts = summary.conflicts.len();
    for (path, hash) in &target {
        if summary.conflicts.contains(path) || local_files.get(path) == Some(hash) {
            continue;
        }
        let dest = bucket_path.join(path);
        // Something still in the way (a kept local file where a directory must
        // go, or a non-empty directory where a file must go) is a conflict. A
        // symlinked parent is one too: writing through it could land outside
        // the bucket.
        let blocked_by_ancestor = Path::new(path)
            .ancestors()
            .skip(1)
            .filter(|a| !a.as_os_str().is_empty())
            .any(|a| match fs::symlink_metadata(bucket_path.join(a)) {
                Ok(meta) => !meta.is_dir() || meta.file_type().is_symlink(),
                Err(_) => false,
            });
        // On case-insensitive filesystems `model.blend` and a local
        // `Model.blend` are the same file. The scanner only knows the local
        // spelling, so a destination that exists but was not scanned under
        // this name is someone's file (untracked, or a kept local edit).
        let alias_in_place =
            !force && !local_files.contains_key(path) && fs::symlink_metadata(&dest).is_ok();
        if blocked_by_ancestor || dest.is_dir() || alias_in_place {
            summary.conflicts.push(path.clone());
            continue;
        }
        local.restore(hash, &dest, Some(bucket_path))?;
        summary.updated.push(path.clone());
    }

    // A local edit to a file the latest commit did not change (it is the same
    // as in the commit this copy is based on) is simply kept: it is your
    // uncommitted work. An edit to a file that did change upstream is a real
    // conflict: committing would undo the other change, so `.b/head` stays
    // where it was and `commit` keeps refusing until it is sorted out.
    if !summary.conflicts.is_empty() {
        if let Some(base) = head::read(bucket_path) {
            let base_files: BTreeMap<String, String> = RuntimeManager::block_on(async {
                load_commit_with_store(db, bucket.id, Some(base)).await
            })?
            .map(|r| {
                r.data
                    .files
                    .iter()
                    .map(|f| (portable(&f.name), f.hash.to_hex().to_string()))
                    .collect()
            })
            .unwrap_or_default();
            let structural = summary.conflicts.split_off(edit_conflicts);
            let (kept, mut conflicts): (Vec<String>, Vec<String>) = summary
                .conflicts
                .drain(..)
                .partition(|p| base_files.get(p) == target.get(p) && !structural.contains(p));
            conflicts.extend(structural);
            summary.kept = kept;
            summary.conflicts = conflicts;
        }
    }
    if summary.conflicts.is_empty() {
        head::write(bucket_path, resolved.id)?;
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;
    use tempfile::tempdir;

    #[test]
    fn discovers_nested_buckets() {
        let dir = tempdir().unwrap();
        for (name, rel) in [
            ("art", "art"),
            ("tex", "stage/tex"),
            ("deep", "a/b/c/d/e/f/g/deep"),
        ] {
            let b = dir.path().join(rel).join(".b");
            fs::create_dir_all(&b).unwrap();
            fs::write(
                b.join("info"),
                format!(
                    "id = \"{}\"\nname = \"{}\"\nrelative_bucket_path = \"{}\"\n",
                    Uuid::new_v4(),
                    name,
                    rel
                ),
            )
            .unwrap();
        }
        let mut names: Vec<_> = discover_buckets(dir.path())
            .into_iter()
            .map(|(b, _)| b.name)
            .collect();
        names.sort();
        assert_eq!(names, vec!["art", "deep", "tex"]);
    }
}
