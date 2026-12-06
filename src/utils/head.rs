//! The commit a bucket's working copy was last brought in line with.
//!
//! A commit stores the whole bucket, so committing from a copy that is behind
//! the latest commit would quietly put back older versions of files someone
//! else changed since. `.b/head` remembers the commit this copy was last
//! committed or pulled at; `commit` refuses when the bucket has moved on.
//! A copy without the file (made by an older version) is not checked until
//! its next commit or pull writes one.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const HEAD_FILE: &str = "head";

fn head_path(bucket_path: &Path) -> PathBuf {
    bucket_path.join(".b").join(HEAD_FILE)
}

/// The commit this working copy is based on, if known.
pub fn read(bucket_path: &Path) -> Option<Uuid> {
    let text = fs::read_to_string(head_path(bucket_path)).ok()?;
    Uuid::parse_str(text.trim()).ok()
}

/// Record that this working copy is now based on `commit_id`.
pub fn write(bucket_path: &Path, commit_id: Uuid) -> io::Result<()> {
    let path = head_path(bucket_path);
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, format!("{}\n", commit_id))?;
    fs::rename(&tmp, &path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_missing() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(".b")).unwrap();
        assert_eq!(read(dir.path()), None);
        let id = Uuid::new_v4();
        write(dir.path(), id).unwrap();
        assert_eq!(read(dir.path()), Some(id));
        fs::write(dir.path().join(".b").join(HEAD_FILE), "junk").unwrap();
        assert_eq!(read(dir.path()), None);
    }
}
