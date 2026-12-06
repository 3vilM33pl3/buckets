// SPDX-License-Identifier: MIT
//! Dump what the app reads from a repository as JSON, for UI development
//! without the WebKit shell: `cargo run --example dump -- <repo> > fixture.json`.
//! Image previews of every committed and working file are included.

use std::collections::BTreeMap;
use std::path::PathBuf;

use buckets_desktop_lib::model::Source;
use buckets_desktop_lib::{preview, repo, session::Session};
use serde_json::{json, Value};

fn main() -> Result<(), String> {
    let root = PathBuf::from(std::env::args().nth(1).ok_or("usage: dump <repo>")?);
    let session = Session::open(&root)?;
    let root = session.root.clone();
    let board = repo::board(&root)?;
    let mut files = BTreeMap::new();
    let mut history = BTreeMap::new();
    let mut manifests = BTreeMap::new();
    let mut previews = BTreeMap::new();
    let image = |p: &str| {
        let e = p.rsplit('.').next().unwrap_or("").to_lowercase();
        ["png", "jpg", "jpeg", "tga", "exr", "tif", "tiff", "webp"].contains(&e.as_str())
    };
    for b in &board.buckets {
        let bucket = repo::find_bucket(&root, b.id)?;
        let f = repo::bucket_files(&root, b.id)?;
        for entry in &f.files {
            if !image(&entry.path) {
                continue;
            }
            if entry.status != "deleted" {
                if let Ok(p) = preview::preview(&root, &bucket, &entry.path, &Source::Working) {
                    previews.insert(format!("{}|{}|working|", b.id, entry.path), p);
                }
            }
            if let Some(h) = &entry.committed_hash {
                if let Ok(p) = preview::preview(&root, &bucket, &entry.path, &Source::Object { hash: h.clone() }) {
                    previews.insert(format!("{}|{}|object|{}", b.id, entry.path, h), p);
                }
            }
        }
        let h = repo::history(b.id)?;
        for c in &h {
            let m = repo::commit_manifest(b.id, Some(c.id))?;
            for entry in &m {
                let key = format!("{}|{}|object|{}", b.id, entry.path, entry.hash);
                if image(&entry.path) && !previews.contains_key(&key) {
                    if let Ok(p) = preview::preview(&root, &bucket, &entry.path, &Source::Object { hash: entry.hash.clone() }) {
                        previews.insert(key, p);
                    }
                }
            }
            manifests.insert(format!("{}|{}", b.id, c.id), m);
        }
        files.insert(b.id.to_string(), f);
        history.insert(b.id.to_string(), h);
    }
    let out: Value = json!({
        "status": {
            "repo": session.info(), "error": null, "me": buckets::data::identity::current_owner(),
            "recent": [root.display().to_string()], "cli": { "path": "buckets", "version": "dev" },
            "settings": { "recent": [], "cliPath": null, "similarityCheck": false, "theme": "dark", "openNext": null },
            "open": std::env::var("BUCKETS_OPEN").ok()
        },
        "board": board, "files": files, "history": history, "manifests": manifests, "previews": previews,
    });
    println!("{}", serde_json::to_string(&out).map_err(|e| e.to_string())?);
    Ok(())
}
