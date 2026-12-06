//! The MCP protocol: JSON-RPC 2.0 messages in, responses out.

use crate::runner::Runner;
use crate::tools;
use serde_json::{json, Map, Value};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

/// Protocol versions this server speaks, newest first.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "Tools for Buckets, a version control system for game assets. \
A repository holds buckets (folders under version control, which can sit inside other buckets) \
and expectations between buckets (asked, in progress, delivered, met or blocked). \
Every tool takes an optional 'path': the directory to run in. Commands about the current bucket \
(status details, history, commit, locks, stash, revert, rollback) need a path inside that bucket's \
folder; repository-wide commands work from anywhere in the repository. Results are the CLI's JSON output.";

pub struct Server<R: Runner> {
    runner: R,
    default_dir: PathBuf,
}

impl<R: Runner> Server<R> {
    pub fn new(runner: R, default_dir: PathBuf) -> Self {
        Self {
            runner,
            default_dir,
        }
    }

    /// Reads messages from `input` until it closes, writing a response line for each request.
    pub fn serve(&self, input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
        for line in input.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            if let Some(response) = self.handle_line(&line) {
                writeln!(output, "{}", response)?;
                output.flush()?;
            }
        }
        Ok(())
    }

    /// Handles one line of input. Returns the response to send, if any.
    pub fn handle_line(&self, line: &str) -> Option<Value> {
        match serde_json::from_str::<Value>(line) {
            Ok(Value::Array(batch)) => {
                let responses: Vec<Value> = batch
                    .iter()
                    .filter_map(|m| self.handle_message(m))
                    .collect();
                if responses.is_empty() {
                    None
                } else {
                    Some(Value::Array(responses))
                }
            }
            Ok(message) => self.handle_message(&message),
            Err(e) => Some(error(Value::Null, -32700, &format!("Parse error: {}", e))),
        }
    }

    /// Handles one JSON-RPC message. Notifications (no id) get no response.
    pub fn handle_message(&self, message: &Value) -> Option<Value> {
        let id = message.get("id").cloned();
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            // A response from the client, or junk: nothing to answer.
            return id.map(|id| error(id, -32600, "Invalid request: no method"));
        };
        let id = id?; // Notifications such as notifications/initialized need no reply.
        let params = message.get("params").cloned().unwrap_or(json!({}));

        let result = match method {
            "initialize" => Ok(self.initialize(&params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({
                "tools": tools::all().iter().map(|t| t.definition()).collect::<Vec<_>>()
            })),
            "tools/call" => self.call_tool(&params),
            "resources/list" => Ok(json!({"resources": []})),
            "prompts/list" => Ok(json!({"prompts": []})),
            other => Err((-32601, format!("Method not found: {}", other))),
        };
        Some(match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, msg)) => error(id, code, &msg),
        })
    }

    fn initialize(&self, params: &Value) -> Value {
        let requested = params.get("protocolVersion").and_then(Value::as_str);
        let version = requested
            .filter(|v| PROTOCOL_VERSIONS.contains(v))
            .unwrap_or(PROTOCOL_VERSIONS[0]);
        json!({
            "protocolVersion": version,
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {
                "name": "buckets",
                "title": "Buckets",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "instructions": INSTRUCTIONS,
        })
    }

    fn call_tool(&self, params: &Value) -> Result<Value, (i64, String)> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or((-32602, "tools/call needs a tool 'name'".to_string()))?;
        let tool = tools::find(name).ok_or((-32602, format!("Unknown tool: {}", name)))?;
        let args = match params.get("arguments") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(_) => return Err((-32602, "'arguments' must be an object".to_string())),
        };

        // Mistakes in the arguments are tool errors, so the model sees them and can retry.
        let dir = match self.directory(&args) {
            Ok(dir) => dir,
            Err(msg) => return Ok(tool_error(&msg)),
        };
        let line = match tool.command_line(&args) {
            Ok(line) => line,
            Err(msg) => return Ok(tool_error(&msg)),
        };

        Ok(match self.runner.run(&dir, &line) {
            Err(msg) => tool_error(&msg),
            Ok(out) if out.success => {
                let stdout = out.stdout.trim();
                match serde_json::from_str::<Value>(stdout) {
                    Ok(structured @ Value::Object(_)) => json!({
                        "content": [{"type": "text", "text": stdout}],
                        "structuredContent": structured,
                        "isError": false,
                    }),
                    _ => {
                        let text = if stdout.is_empty() { "Done." } else { stdout };
                        json!({"content": [{"type": "text", "text": text}], "isError": false})
                    }
                }
            }
            Ok(out) => {
                let mut msg = out.stderr.trim().to_string();
                let stdout = out.stdout.trim();
                if !stdout.is_empty() {
                    if !msg.is_empty() {
                        msg.push('\n');
                    }
                    msg.push_str(stdout);
                }
                if msg.is_empty() {
                    msg = format!("buckets {} failed", line.join(" "));
                }
                tool_error(&msg)
            }
        })
    }

    fn directory(&self, args: &Map<String, Value>) -> Result<PathBuf, String> {
        let dir = match args.get("path") {
            None | Some(Value::Null) => self.default_dir.clone(),
            Some(Value::String(s)) if s.is_empty() => self.default_dir.clone(),
            Some(Value::String(s)) => {
                let path = expand_home(s);
                if path.is_absolute() {
                    path
                } else {
                    self.default_dir.join(path)
                }
            }
            Some(_) => return Err("'path' must be a string".to_string()),
        };
        if !dir.is_dir() {
            return Err(format!("{} is not a directory", dir.display()));
        }
        Ok(dir)
    }
}

fn expand_home(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return Path::new(&home).join(rest);
        }
    }
    PathBuf::from(path)
}

fn tool_error(message: &str) -> Value {
    json!({"content": [{"type": "text", "text": message}], "isError": true})
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::Output;
    use std::cell::RefCell;

    type Calls = RefCell<Vec<(PathBuf, Vec<String>)>>;

    struct FakeRunner {
        reply: Result<Output, String>,
        calls: Calls,
    }

    impl FakeRunner {
        fn new(success: bool, stdout: &str, stderr: &str) -> Self {
            Self {
                reply: Ok(Output {
                    success,
                    stdout: stdout.to_string(),
                    stderr: stderr.to_string(),
                }),
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl Runner for &FakeRunner {
        fn run(&self, dir: &Path, args: &[String]) -> Result<Output, String> {
            self.calls
                .borrow_mut()
                .push((dir.to_path_buf(), args.to_vec()));
            self.reply.clone()
        }
    }

    fn tmp() -> PathBuf {
        std::env::temp_dir()
    }

    fn call(server: &Server<&FakeRunner>, name: &str, args: Value) -> Value {
        let msg = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
                         "params": {"name": name, "arguments": args}});
        server.handle_message(&msg).unwrap()
    }

    #[test]
    fn initialize_agrees_on_a_version() {
        let fake = FakeRunner::new(true, "", "");
        let server = Server::new(&fake, tmp());
        let reply = server
            .handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#)
            .unwrap();
        assert_eq!(reply["id"], 1);
        assert_eq!(reply["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(reply["result"]["serverInfo"]["name"], "buckets");
        assert!(reply["result"]["capabilities"]["tools"].is_object());

        let reply = server
            .handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#)
            .unwrap();
        assert_eq!(reply["result"]["protocolVersion"], PROTOCOL_VERSIONS[0]);
    }

    #[test]
    fn notifications_get_no_reply_and_unknown_methods_an_error() {
        let fake = FakeRunner::new(true, "", "");
        let server = Server::new(&fake, tmp());
        assert!(server
            .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .is_none());
        let reply = server
            .handle_line(r#"{"jsonrpc":"2.0","id":"a","method":"nope"}"#)
            .unwrap();
        assert_eq!(reply["error"]["code"], -32601);
        let reply = server.handle_line("{not json").unwrap();
        assert_eq!(reply["error"]["code"], -32700);
    }

    #[test]
    fn tools_list_has_every_tool() {
        let fake = FakeRunner::new(true, "", "");
        let server = Server::new(&fake, tmp());
        let reply = server
            .handle_line(r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#)
            .unwrap();
        let listed = reply["result"]["tools"].as_array().unwrap();
        assert_eq!(listed.len(), tools::all().len());
        assert!(listed.iter().any(|t| t["name"] == "buckets_commit"));
    }

    #[test]
    fn json_output_comes_back_structured() {
        let fake = FakeRunner::new(true, "{\"buckets\": []}\n", "");
        let server = Server::new(&fake, tmp());
        let reply = call(&server, "buckets_list", json!({}));
        assert_eq!(reply["result"]["isError"], false);
        assert_eq!(reply["result"]["structuredContent"]["buckets"], json!([]));
        let calls = fake.calls.borrow();
        assert_eq!(calls[0].0, tmp());
        assert_eq!(calls[0].1, ["list", "--json"]);
    }

    #[test]
    fn plain_output_comes_back_as_text() {
        let fake = FakeRunner::new(true, "Created bucket brick\n", "");
        let server = Server::new(&fake, tmp());
        let reply = call(&server, "buckets_create", json!({"name": "brick"}));
        assert_eq!(
            reply["result"]["content"][0]["text"],
            "Created bucket brick"
        );
        assert!(reply["result"].get("structuredContent").is_none());
    }

    #[test]
    fn failures_are_tool_errors_with_stderr() {
        let fake = FakeRunner::new(false, "", "Not in a buckets repository\n");
        let server = Server::new(&fake, tmp());
        let reply = call(&server, "buckets_status", json!({}));
        assert_eq!(reply["result"]["isError"], true);
        assert_eq!(
            reply["result"]["content"][0]["text"],
            "Not in a buckets repository"
        );
    }

    #[test]
    fn bad_arguments_never_reach_the_cli() {
        let fake = FakeRunner::new(true, "", "");
        let server = Server::new(&fake, tmp());
        let reply = call(&server, "buckets_commit", json!({}));
        assert_eq!(reply["result"]["isError"], true);
        let reply = call(
            &server,
            "buckets_status",
            json!({"path": "/no/such/dir/here"}),
        );
        assert_eq!(reply["result"]["isError"], true);
        assert!(fake.calls.borrow().is_empty());

        let reply = call(&server, "buckets_nope", json!({}));
        assert_eq!(reply["error"]["code"], -32602);
    }

    #[test]
    fn relative_paths_resolve_against_the_default_dir() {
        let base = tempfile::tempdir().unwrap();
        std::fs::create_dir(base.path().join("brick")).unwrap();
        let fake = FakeRunner::new(true, "{}", "");
        let server = Server::new(&fake, base.path().to_path_buf());
        call(&server, "buckets_history", json!({"path": "brick"}));
        assert_eq!(fake.calls.borrow()[0].0, base.path().join("brick"));
    }

    #[test]
    fn serve_answers_each_request_on_its_own_line() {
        let fake = FakeRunner::new(true, "{}", "");
        let server = Server::new(&fake, tmp());
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            "\n",
        );
        let mut out = Vec::new();
        server.serve(input.as_bytes(), &mut out).unwrap();
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1], json!({"jsonrpc": "2.0", "id": 2, "result": {}}));
    }
}
