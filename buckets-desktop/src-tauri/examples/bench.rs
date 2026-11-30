// SPDX-License-Identifier: MIT
//! Time what the app does on start and on refresh:
//! `cargo run --release --example bench -- <repo>`.

use std::path::PathBuf;
use std::time::Instant;

use buckets_desktop_lib::{cli, repo, session::Session};

fn time<T>(label: &str, f: impl FnOnce() -> T) -> T {
    let t = Instant::now();
    let out = f();
    println!("{:<28} {:>8.1} ms", label, t.elapsed().as_secs_f64() * 1000.0);
    out
}

fn main() -> Result<(), String> {
    let root = PathBuf::from(std::env::args().nth(1).ok_or("usage: bench <repo>")?);
    let session = time("open (db bootstrap)", || Session::open(&root))?;
    let root = session.root.clone();
    time("cli info (buckets --version)", || cli::info(None));
    let board = time("board (first)", || repo::board(&root))?;
    for i in 0..3 {
        time(&format!("board (again {})", i + 1), || repo::board(&root))?;
    }
    time("files, every bucket", || {
        for b in &board.buckets {
            let _ = repo::bucket_files(&root, b.id);
        }
    });
    time("history, every bucket", || {
        for b in &board.buckets {
            let _ = repo::history(b.id);
        }
    });
    println!("{} buckets, {} expectations", board.buckets.len(), board.expectations.len());
    Ok(())
}
