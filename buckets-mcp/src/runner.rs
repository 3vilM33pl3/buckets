//! Runs the `buckets` CLI.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// What one run of the CLI produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Something that can run `buckets <args>` in a directory.
pub trait Runner {
    fn run(&self, dir: &Path, args: &[String]) -> Result<Output, String>;
}

/// Runs the real `buckets` binary, with no terminal on stdin so it never waits on a prompt.
pub struct CliRunner {
    pub program: PathBuf,
    pub timeout: Duration,
}

impl Runner for CliRunner {
    fn run(&self, dir: &Path, args: &[String]) -> Result<Output, String> {
        let mut child = Command::new(&self.program)
            .args(args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("NO_COLOR", "1")
            .env("CLICOLOR", "0")
            .spawn()
            .map_err(|e| format!("Could not run {}: {}", self.program.display(), e))?;

        let stdout = child.stdout.take().map(read_all);
        let stderr = child.stderr.take().map(read_all);

        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "buckets {} did not finish within {} seconds and was stopped",
                        args.join(" "),
                        self.timeout.as_secs()
                    ));
                }
                Ok(None) => thread::sleep(Duration::from_millis(20)),
                Err(e) => return Err(format!("Waiting for buckets failed: {}", e)),
            }
        };

        let join = |handle: Option<thread::JoinHandle<String>>| {
            handle.and_then(|h| h.join().ok()).unwrap_or_default()
        };
        Ok(Output {
            success: status.success(),
            stdout: join(stdout),
            stderr: join(stderr),
        })
    }
}

fn read_all<R: Read + Send + 'static>(mut source: R) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = source.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    })
}
