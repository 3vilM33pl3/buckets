//! The tools this server offers, and how each one turns into a `buckets` command line.
//!
//! Every tool runs one `buckets` subcommand with `--json` in a directory inside a
//! Buckets repository. The command line is built here; running it is the runner's job.

use serde_json::{json, Map, Value};

/// Turns a call's arguments into the `buckets` command line.
type Build = fn(&Map<String, Value>) -> Result<Vec<String>, String>;

/// One tool: its MCP description and how to build its command line.
pub struct Tool {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    /// Tool-specific input properties (the shared `path` property is added for every tool).
    properties: fn() -> Value,
    required: &'static [&'static str],
    pub read_only: bool,
    pub destructive: bool,
    build: Build,
}

impl Tool {
    /// The entry for this tool in a `tools/list` result.
    pub fn definition(&self) -> Value {
        let mut properties = match (self.properties)() {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        properties.insert(
            "path".to_string(),
            json!({
                "type": "string",
                "description": "Directory to run in: the repository root, or a bucket folder for commands that act on the current bucket. Defaults to the server's working directory."
            }),
        );
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "inputSchema": {
                "type": "object",
                "properties": properties,
                "required": self.required,
                "additionalProperties": false,
            },
            "annotations": {
                "title": self.title,
                "readOnlyHint": self.read_only,
                "destructiveHint": self.destructive,
                "idempotentHint": self.read_only,
                "openWorldHint": false,
            }
        })
    }

    /// The `buckets` arguments (without the program name) for a call with these arguments.
    pub fn command_line(&self, args: &Map<String, Value>) -> Result<Vec<String>, String> {
        for key in args.keys() {
            let known = key == "path"
                || (self.properties)()
                    .as_object()
                    .is_some_and(|props| props.contains_key(key));
            if !known {
                return Err(format!("Unknown argument '{}' for {}", key, self.name));
            }
        }
        (self.build)(args)
    }
}

/// Builds a command line: subcommand words, then `--json`, then options, then `--`
/// and the positional values, so a value that starts with `-` is never read as a flag.
struct Line {
    words: Vec<String>,
    options: Vec<String>,
    positionals: Vec<String>,
}

impl Line {
    fn new(subcommand: &[&str]) -> Self {
        Self {
            words: subcommand.iter().map(|s| s.to_string()).collect(),
            options: Vec::new(),
            positionals: Vec::new(),
        }
    }

    fn flag(mut self, name: &str, on: bool) -> Self {
        if on {
            self.options.push(name.to_string());
        }
        self
    }

    fn option(mut self, name: &str, value: Option<String>) -> Self {
        if let Some(value) = value {
            self.options.push(format!("{}={}", name, value));
        }
        self
    }

    fn options(mut self, name: &str, values: Vec<String>) -> Self {
        for value in values {
            self.options.push(format!("{}={}", name, value));
        }
        self
    }

    fn positional(mut self, value: Option<String>) -> Self {
        if let Some(value) = value {
            self.positionals.push(value);
        }
        self
    }

    fn positionals(mut self, values: Vec<String>) -> Self {
        self.positionals.extend(values);
        self
    }

    fn done(self) -> Result<Vec<String>, String> {
        let mut line = self.words;
        line.push("--json".to_string());
        line.extend(self.options);
        if !self.positionals.is_empty() {
            line.push("--".to_string());
            line.extend(self.positionals);
        }
        Ok(line)
    }
}

fn text(args: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("'{}' must be a string", key)),
    }
}

fn required_text(args: &Map<String, Value>, key: &str) -> Result<String, String> {
    text(args, key)?.ok_or_else(|| format!("'{}' is required", key))
}

fn boolean(args: &Map<String, Value>, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("'{}' must be true or false", key)),
    }
}

fn list(args: &Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(s)) => Ok(vec![s.clone()]),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::String(s) if !s.is_empty() => Ok(s.clone()),
                _ => Err(format!("'{}' must be a list of non-empty strings", key)),
            })
            .collect(),
        Some(_) => Err(format!("'{}' must be a list of strings", key)),
    }
}

fn required_list(args: &Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    let values = list(args, key)?;
    if values.is_empty() {
        return Err(format!("'{}' needs at least one entry", key));
    }
    Ok(values)
}

fn no_properties() -> Value {
    json!({})
}

fn string_list(description: &str) -> Value {
    json!({"type": "array", "items": {"type": "string"}, "description": description})
}

/// Every tool, in the order `tools/list` shows them.
pub fn all() -> Vec<Tool> {
    vec![
        // ---- Reading ----
        Tool {
            name: "buckets_status",
            title: "Repository status",
            description: "At the repository root: list the repository's buckets. Inside a bucket folder: which files are new, modified or deleted since the last commit.",
            properties: no_properties,
            required: &[],
            read_only: true,
            destructive: false,
            build: |_| Line::new(&["status"]).done(),
        },
        Tool {
            name: "buckets_list",
            title: "List buckets",
            description: "List the buckets in the repository with their ids and paths.",
            properties: no_properties,
            required: &[],
            read_only: true,
            destructive: false,
            build: |_| Line::new(&["list"]).done(),
        },
        Tool {
            name: "buckets_history",
            title: "Commit history",
            description: "Show commit history, newest first. Inside a bucket folder: that bucket's commits. At the repository root: every bucket's commits, with the bucket each belongs to.",
            properties: no_properties,
            required: &[],
            read_only: true,
            destructive: false,
            build: |_| Line::new(&["history"]).done(),
        },
        Tool {
            name: "buckets_stats",
            title: "Repository statistics",
            description: "Show counts and sizes for the repository: buckets, commits, files and storage.",
            properties: no_properties,
            required: &[],
            read_only: true,
            destructive: false,
            build: |_| Line::new(&["stats"]).done(),
        },
        Tool {
            name: "buckets_locks",
            title: "List file locks",
            description: "List the locked files in the current bucket and who holds each lock.",
            properties: no_properties,
            required: &[],
            read_only: true,
            destructive: false,
            build: |_| Line::new(&["locks"]).done(),
        },
        Tool {
            name: "buckets_holders",
            title: "List holding buckets",
            description: "List the buckets with what they hold and what holds them. A bucket can sit in several buckets at once.",
            properties: no_properties,
            required: &[],
            read_only: true,
            destructive: false,
            build: |_| Line::new(&["holder", "list"]).done(),
        },
        Tool {
            name: "buckets_expectations",
            title: "List expectations",
            description: "List expectations and their step (asked, in progress, delivered, met or blocked), for the whole repository or one bucket.",
            properties: || json!({"bucket": {"type": "string", "description": "Only expectations held by or expected from this bucket"}}),
            required: &[],
            read_only: true,
            destructive: false,
            build: |a| Line::new(&["expectation", "list"]).option("--bucket", text(a, "bucket")?).done(),
        },
        Tool {
            name: "buckets_check",
            title: "Check expectations",
            description: "Check a bucket's expectations against its committed files and report which are met.",
            properties: || json!({"bucket": {"type": "string", "description": "Bucket to check (defaults to the bucket at 'path')"}}),
            required: &[],
            read_only: true,
            destructive: false,
            build: |a| Line::new(&["check"]).positional(text(a, "bucket")?).done(),
        },
        // ---- Changing ----
        Tool {
            name: "buckets_create",
            title: "Create a bucket",
            description: "Create a new bucket (a folder under version control) in the repository, optionally inside one or more holding buckets.",
            properties: || json!({
                "name": {"type": "string", "description": "Name of the new bucket"},
                "in": string_list("Holding buckets to put it in"),
                "kind": {"type": "string", "description": "What kind of grouping this bucket is, e.g. discipline or place"}
            }),
            required: &["name"],
            read_only: false,
            destructive: false,
            build: |a| {
                Line::new(&["create"])
                    .options("--in", list(a, "in")?)
                    .option("--kind", text(a, "kind")?)
                    .positional(Some(required_text(a, "name")?))
                    .done()
            },
        },
        Tool {
            name: "buckets_commit",
            title: "Commit a bucket",
            description: "Commit all changes in the current bucket (run in a bucket folder). Refused when someone else committed to the bucket since this copy was last pulled: run buckets_pull first. Only use force if the user agrees to replace their changes.",
            properties: || json!({
                "message": {"type": "string", "description": "Commit message"},
                "force": {"type": "boolean", "description": "Commit even though the copy is behind; puts back older versions of files others changed"}
            }),
            required: &["message"],
            read_only: false,
            destructive: false,
            build: |a| {
                Line::new(&["commit"])
                    .flag("--force", boolean(a, "force")?)
                    .positional(Some(required_text(a, "message")?))
                    .done()
            },
        },
        Tool {
            name: "buckets_lock",
            title: "Lock files",
            description: "Lock files in the current bucket so nobody else can commit changes to them.",
            properties: || json!({"files": string_list("Files to lock, relative to the bucket")}),
            required: &["files"],
            read_only: false,
            destructive: false,
            build: |a| Line::new(&["lock"]).positionals(required_list(a, "files")?).done(),
        },
        Tool {
            name: "buckets_unlock",
            title: "Unlock files",
            description: "Release file locks in the current bucket. With force, breaks a lock someone else holds.",
            properties: || json!({
                "files": string_list("Files to unlock, relative to the bucket"),
                "force": {"type": "boolean", "description": "Break a lock held by someone else"}
            }),
            required: &["files"],
            read_only: false,
            destructive: false,
            build: |a| {
                Line::new(&["unlock"])
                    .flag("--force", boolean(a, "force")?)
                    .positionals(required_list(a, "files")?)
                    .done()
            },
        },
        Tool {
            name: "buckets_expect",
            title: "Add an expectation",
            description: "Record an expectation: what a bucket expects to receive, optionally from another bucket.",
            properties: || json!({
                "description": {"type": "string", "description": "What is expected"},
                "from": {"type": "string", "description": "Bucket expected to deliver it"},
                "in_bucket": {"type": "string", "description": "Bucket that holds the expectation (defaults to the bucket at 'path')"},
                "check_duplicates": {"type": "boolean", "description": "Look for similar existing expectations first. Needs the embedding model, which is downloaded on first use. Off by default."}
            }),
            required: &["description"],
            read_only: false,
            destructive: false,
            build: |a| {
                Line::new(&["expect"])
                    .option("--from", text(a, "from")?)
                    .option("--in-bucket", text(a, "in_bucket")?)
                    .flag("--no-similarity", !boolean(a, "check_duplicates")?)
                    .positional(Some(required_text(a, "description")?))
                    .done()
            },
        },
        Tool {
            name: "buckets_expectation_step",
            title: "Move an expectation along",
            description: "Move an expectation to its next step. start: in progress. deliver: hand the work over, pinned to the delivering bucket's latest commit. accept: met. reopen: back to in progress. block: blocked, with a reason.",
            properties: || json!({
                "action": {"type": "string", "enum": ["start", "deliver", "accept", "reopen", "block"]},
                "expectation": {"type": "string", "description": "Expectation id, id prefix or exact description"},
                "files": string_list("deliver only: committed files that satisfy it, relative to the delivering bucket"),
                "note": {"type": "string", "description": "reopen only: why it goes back"},
                "reason": {"type": "string", "description": "block only (required): what is in the way"}
            }),
            required: &["action", "expectation"],
            read_only: false,
            destructive: false,
            build: |a| {
                let action = required_text(a, "action")?;
                let expectation = Some(required_text(a, "expectation")?);
                let files = list(a, "files")?;
                let note = text(a, "note")?;
                let reason = text(a, "reason")?;
                let misplaced = |key: &str, used: bool| {
                    if used {
                        Err(format!("'{}' does not apply to '{}'", key, action))
                    } else {
                        Ok(())
                    }
                };
                if action != "deliver" {
                    misplaced("files", !files.is_empty())?;
                }
                if action != "reopen" {
                    misplaced("note", note.is_some())?;
                }
                if action != "block" {
                    misplaced("reason", reason.is_some())?;
                }
                let line = match action.as_str() {
                    "start" | "accept" => Line::new(&["expectation", &action]),
                    "deliver" => Line::new(&["expectation", "deliver"]).options("--file", files),
                    "reopen" => Line::new(&["expectation", "reopen"]).option("--note", note),
                    "block" => Line::new(&["expectation", "block"]).option(
                        "--reason",
                        Some(reason.ok_or("'reason' is required to block an expectation")?),
                    ),
                    other => return Err(format!("Unknown action '{}'", other)),
                };
                line.positional(expectation).done()
            },
        },
        Tool {
            name: "buckets_finalize",
            title: "Resolve pebbles",
            description: "Resolve a bucket's active pebbles (open issues). Give all=true, or name the pebbles to resolve.",
            properties: || json!({
                "bucket": {"type": "string", "description": "Bucket to finalize (defaults to the bucket at 'path')"},
                "all": {"type": "boolean", "description": "Resolve every active pebble"},
                "pebbles": string_list("Pebble ids or exact descriptions to resolve")
            }),
            required: &[],
            read_only: false,
            destructive: false,
            build: |a| {
                let all = boolean(a, "all")?;
                let pebbles = list(a, "pebbles")?;
                if !all && pebbles.is_empty() {
                    return Err("Give all=true or at least one entry in 'pebbles'".to_string());
                }
                Line::new(&["finalize"])
                    .flag("--all", all)
                    .options("--pebble", pebbles)
                    .positional(text(a, "bucket")?)
                    .done()
            },
        },
        Tool {
            name: "buckets_holder_update",
            title: "Change what a bucket holds",
            description: "add: put buckets in a holding bucket. remove: take them out. kind: say what kind of grouping a bucket is (\"none\" clears it).",
            properties: || json!({
                "action": {"type": "string", "enum": ["add", "remove", "kind"]},
                "holder": {"type": "string", "description": "The holding bucket"},
                "members": string_list("add/remove: the buckets to put in or take out"),
                "kind": {"type": "string", "description": "kind only: e.g. discipline or place"}
            }),
            required: &["action", "holder"],
            read_only: false,
            destructive: false,
            build: |a| {
                let action = required_text(a, "action")?;
                let holder = Some(required_text(a, "holder")?);
                match action.as_str() {
                    "add" | "remove" => {
                        if text(a, "kind")?.is_some() {
                            return Err(format!("'kind' does not apply to '{}'", action));
                        }
                        Line::new(&["holder", &action])
                            .positional(holder)
                            .positionals(required_list(a, "members")?)
                            .done()
                    }
                    "kind" => {
                        if !list(a, "members")?.is_empty() {
                            return Err("'members' does not apply to 'kind'".to_string());
                        }
                        Line::new(&["holder", "kind"])
                            .positional(holder)
                            .positional(Some(required_text(a, "kind")?))
                            .done()
                    }
                    other => Err(format!("Unknown action '{}'", other)),
                }
            },
        },
        Tool {
            name: "buckets_stash",
            title: "Stash changes",
            description: "save: set uncommitted changes aside and restore the last commit. pop: re-apply the newest stash. list: show stashes. drop: delete the newest stash without applying it.",
            properties: || json!({
                "action": {"type": "string", "enum": ["save", "pop", "list", "drop"]},
                "message": {"type": "string", "description": "save only: description of the stash"},
                "force": {"type": "boolean", "description": "pop only: apply even if the bucket has uncommitted changes"}
            }),
            required: &["action"],
            read_only: false,
            destructive: true,
            build: |a| {
                let action = required_text(a, "action")?;
                let message = text(a, "message")?;
                let force = boolean(a, "force")?;
                if message.is_some() && action != "save" {
                    return Err(format!("'message' does not apply to '{}'", action));
                }
                if force && action != "pop" {
                    return Err(format!("'force' does not apply to '{}'", action));
                }
                match action.as_str() {
                    "save" => Line::new(&["stash", "save"]).option("--message", message).done(),
                    "pop" => Line::new(&["stash", "pop"]).flag("--force", force).done(),
                    "list" | "drop" => Line::new(&["stash", &action]).done(),
                    other => Err(format!("Unknown action '{}'", other)),
                }
            },
        },
        Tool {
            name: "buckets_revert",
            title: "Revert files",
            description: "Throw away uncommitted changes: restore one file, or the whole current bucket, from a commit (the latest by default).",
            properties: || json!({
                "file": {"type": "string", "description": "File to revert, relative to the bucket (all files if left out)"},
                "commit": {"type": "string", "description": "Commit id to restore from (defaults to the latest)"}
            }),
            required: &[],
            read_only: false,
            destructive: true,
            build: |a| {
                Line::new(&["revert"])
                    .option("--commit", text(a, "commit")?)
                    .positional(text(a, "file")?)
                    .done()
            },
        },
        Tool {
            name: "buckets_rollback",
            title: "Roll back to the last commit",
            description: "Discard uncommitted changes in the current bucket, or only under one path, and go back to the last commit.",
            properties: || json!({"rollback_path": {"type": "string", "description": "Only roll back this file or folder"}}),
            required: &[],
            read_only: false,
            destructive: true,
            build: |a| Line::new(&["rollback"]).option("--path", text(a, "rollback_path")?).done(),
        },
        Tool {
            name: "buckets_push",
            title: "Push to the remote store",
            description: "Copy committed objects to the configured remote store.",
            properties: no_properties,
            required: &[],
            read_only: false,
            destructive: false,
            build: |_| Line::new(&["push"]).done(),
        },
        Tool {
            name: "buckets_pull",
            title: "Pull from the remote store",
            description: "Update the working files to the latest commit, fetching objects from the remote store. With force, overwrites local edits that are not committed.",
            properties: || json!({"force": {"type": "boolean", "description": "Overwrite uncommitted local edits"}}),
            required: &[],
            read_only: false,
            destructive: true,
            build: |a| Line::new(&["pull"]).flag("--force", boolean(a, "force")?).done(),
        },
    ]
}

/// Finds a tool by name.
pub fn find(name: &str) -> Option<Tool> {
    all().into_iter().find(|tool| tool.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(tool: &str, args: Value) -> Result<Vec<String>, String> {
        let tool = find(tool).ok_or("no such tool")?;
        let args = args.as_object().cloned().unwrap_or_default();
        tool.command_line(&args)
    }

    #[test]
    fn names_are_unique_and_schemas_are_objects() {
        let tools = all();
        let mut names: Vec<_> = tools.iter().map(|t| t.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), tools.len());
        for tool in &tools {
            let def = tool.definition();
            assert_eq!(def["inputSchema"]["type"], "object");
            assert!(def["inputSchema"]["properties"]["path"].is_object());
            for required in tool.required {
                assert!(
                    def["inputSchema"]["properties"][required].is_object(),
                    "{} requires undeclared {}",
                    tool.name,
                    required
                );
            }
        }
    }

    #[test]
    fn read_tools_are_read_only() {
        for name in [
            "buckets_status",
            "buckets_list",
            "buckets_history",
            "buckets_expectations",
        ] {
            assert!(find(name).map(|t| t.read_only).unwrap_or(false), "{}", name);
        }
        for name in ["buckets_revert", "buckets_rollback", "buckets_stash"] {
            assert!(
                find(name).map(|t| t.destructive).unwrap_or(false),
                "{}",
                name
            );
        }
    }

    #[test]
    fn simple_reads() {
        assert_eq!(
            line("buckets_status", json!({})).unwrap(),
            ["status", "--json"]
        );
        assert_eq!(
            line("buckets_holders", json!({"path": "/x"})).unwrap(),
            ["holder", "list", "--json"]
        );
        assert_eq!(
            line("buckets_expectations", json!({"bucket": "brick"})).unwrap(),
            ["expectation", "list", "--json", "--bucket=brick"]
        );
    }

    #[test]
    fn positionals_follow_a_double_dash() {
        assert_eq!(
            line("buckets_commit", json!({"message": "-not a flag"})).unwrap(),
            ["commit", "--json", "--", "-not a flag"]
        );
        assert_eq!(
            line("buckets_commit", json!({"message": "wip", "force": true})).unwrap(),
            ["commit", "--json", "--force", "--", "wip"]
        );
        assert_eq!(
            line(
                "buckets_create",
                json!({"name": "brick", "in": ["Act 1", "props"], "kind": "place"})
            )
            .unwrap(),
            [
                "create",
                "--json",
                "--in=Act 1",
                "--in=props",
                "--kind=place",
                "--",
                "brick"
            ]
        );
    }

    #[test]
    fn expect_skips_similarity_unless_asked() {
        assert_eq!(
            line(
                "buckets_expect",
                json!({"description": "a wall", "from": "brick"})
            )
            .unwrap(),
            [
                "expect",
                "--json",
                "--from=brick",
                "--no-similarity",
                "--",
                "a wall"
            ]
        );
        assert_eq!(
            line(
                "buckets_expect",
                json!({"description": "a wall", "check_duplicates": true})
            )
            .unwrap(),
            ["expect", "--json", "--", "a wall"]
        );
    }

    #[test]
    fn expectation_steps() {
        assert_eq!(
            line(
                "buckets_expectation_step",
                json!({"action": "deliver", "expectation": "ab12", "files": ["a.png", "b.png"]})
            )
            .unwrap(),
            [
                "expectation",
                "deliver",
                "--json",
                "--file=a.png",
                "--file=b.png",
                "--",
                "ab12"
            ]
        );
        assert_eq!(
            line(
                "buckets_expectation_step",
                json!({"action": "block", "expectation": "ab12", "reason": "no texture"})
            )
            .unwrap(),
            [
                "expectation",
                "block",
                "--json",
                "--reason=no texture",
                "--",
                "ab12"
            ]
        );
        assert!(line(
            "buckets_expectation_step",
            json!({"action": "block", "expectation": "ab12"})
        )
        .is_err());
        assert!(line(
            "buckets_expectation_step",
            json!({"action": "start", "expectation": "ab12", "note": "x"})
        )
        .is_err());
        assert!(line(
            "buckets_expectation_step",
            json!({"action": "explode", "expectation": "ab12"})
        )
        .is_err());
    }

    #[test]
    fn holder_updates() {
        assert_eq!(
            line(
                "buckets_holder_update",
                json!({"action": "add", "holder": "Act 1", "members": ["brick"]})
            )
            .unwrap(),
            ["holder", "add", "--json", "--", "Act 1", "brick"]
        );
        assert_eq!(
            line(
                "buckets_holder_update",
                json!({"action": "kind", "holder": "Act 1", "kind": "place"})
            )
            .unwrap(),
            ["holder", "kind", "--json", "--", "Act 1", "place"]
        );
        assert!(line(
            "buckets_holder_update",
            json!({"action": "add", "holder": "Act 1"})
        )
        .is_err());
    }

    #[test]
    fn finalize_never_prompts() {
        assert!(line("buckets_finalize", json!({})).is_err());
        assert_eq!(
            line(
                "buckets_finalize",
                json!({"pebbles": ["p1"], "bucket": "brick"})
            )
            .unwrap(),
            ["finalize", "--json", "--pebble=p1", "--", "brick"]
        );
    }

    #[test]
    fn stash_options_match_the_action() {
        assert_eq!(
            line("buckets_stash", json!({"action": "save", "message": "wip"})).unwrap(),
            ["stash", "save", "--json", "--message=wip"]
        );
        assert!(line("buckets_stash", json!({"action": "list", "force": true})).is_err());
    }

    #[test]
    fn bad_arguments_are_refused() {
        assert!(line("buckets_commit", json!({})).is_err());
        assert!(line("buckets_commit", json!({"message": 5})).is_err());
        assert!(line("buckets_status", json!({"bogus": 1})).is_err());
        assert!(line("buckets_lock", json!({"files": []})).is_err());
    }
}
