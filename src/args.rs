use crate::utils::checks::validate_restore_path;
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Subcommand)]
pub enum Command {
    // Repository commands
    Init(InitCommand),
    Create(CreateCommand),
    Commit(CommitCommand),
    Revert(RevertCommand),
    Rollback(RollbackCommand),
    Stash(StashCommand),
    /// Bring this repository's data over from the PostgreSQL database older versions used
    ImportPostgres(ImportPostgresCommand),
    // Sharing objects with a remote store (e.g. a NAS mount)
    Login(LoginCommand),
    Logout(LogoutCommand),
    Link(LinkCommand),
    Unlink(UnlinkCommand),
    Clone(CloneCommand),
    Sync(SyncCommand),
    Push(PushCommand),
    Pull(PullCommand),
    // Information commands
    Status(StatusCommand),
    History(HistoryCommand),
    List(ListCommand),
    Stats(StatsCommand),
    // Expectation commands
    Expect(ExpectCommand),
    Check(CheckCommand),
    Finalize(FinalizeCommand),
    #[command(alias = "exp")]
    Expectation(ExpectationCommand),
    // Buckets that hold buckets
    Holder(HolderCommand),
    Schema(SchemaCommand),
    // Global commands
    Config(ConfigCommand),
    Doctor(DoctorCommand),
    Completions(CompletionsCommand),
}

impl Command {
    pub fn shared_args(&self) -> &SharedArguments {
        match self {
            Command::Init(cmd) => &cmd.shared,
            Command::Create(cmd) => &cmd.shared,
            Command::Commit(cmd) => &cmd.shared,
            Command::Revert(cmd) => &cmd.shared,
            Command::Rollback(cmd) => &cmd.shared,
            Command::Stash(cmd) => &cmd.shared,
            Command::Login(cmd) => &cmd.shared,
            Command::Logout(cmd) => &cmd.shared,
            Command::Link(cmd) => &cmd.shared,
            Command::Unlink(cmd) => &cmd.shared,
            Command::Clone(cmd) => &cmd.shared,
            Command::Sync(cmd) => &cmd.shared,
            Command::Push(cmd) => &cmd.shared,
            Command::Pull(cmd) => &cmd.shared,
            Command::Status(cmd) => &cmd.shared,
            Command::History(cmd) => &cmd.shared,
            Command::List(cmd) => &cmd.shared,
            Command::Stats(cmd) => &cmd.shared,
            Command::Expect(cmd) => &cmd.shared,
            Command::Check(cmd) => &cmd.shared,
            Command::Finalize(cmd) => &cmd.shared,
            Command::Expectation(cmd) => &cmd.shared,
            Command::Holder(cmd) => &cmd.shared,
            Command::Schema(cmd) => &cmd.shared,
            Command::ImportPostgres(cmd) => &cmd.shared,
            Command::Config(cmd) => &cmd.shared,
            Command::Doctor(cmd) => &cmd.shared,
            Command::Completions(cmd) => &cmd.shared,
        }
    }
}

#[derive(Parser)]
#[clap(
    name = "buckets",
    version = env!("CARGO_PKG_VERSION"),
    author("3vilM33pl3"),
)]
pub struct CliArguments {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Args, Default, Debug, Clone)]
pub struct SharedArguments {
    #[clap(short, long, global = true, help = "Show debug logging")]
    pub verbose: bool,

    #[clap(long, global = true, help = "Print machine-readable JSON")]
    pub json: bool,
}

#[derive(Args, Clone)]
pub struct InitCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(required = true)]
    pub repo_name: String,
}

#[derive(Args, Clone)]
pub struct CreateCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(required = true)]
    pub bucket_name: String,

    #[clap(
        long = "in",
        value_name = "HOLDER",
        help = "Put the new bucket in this bucket (repeatable: a bucket can sit in several)"
    )]
    pub holders: Vec<String>,

    #[clap(
        long,
        help = "What kind of grouping this bucket is, e.g. discipline or place"
    )]
    pub kind: Option<String>,
}

#[derive(Args, Clone)]
pub struct CommitCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(required = true)]
    pub message: String,

    #[clap(
        long,
        help = "Commit even if someone committed to this bucket since your last pull (their changes are replaced by your copy)"
    )]
    pub force: bool,
}

#[derive(Args, Clone)]
pub struct RevertCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(required = false, help = "File path to revert (optional)")]
    pub file: Option<String>,

    #[clap(
        short = 'c',
        long = "commit",
        help = "Commit ID to revert from (defaults to most recent)"
    )]
    pub commit_id: Option<String>,
}

#[derive(Args, Clone)]
pub struct RollbackCommand {
    #[clap(short, long, value_name = "PATH", value_parser = validate_restore_path)]
    pub path: Option<PathBuf>,

    #[clap(flatten)]
    pub shared: SharedArguments,
}

#[derive(Args, Clone)]
#[command(about = "Set uncommitted changes aside and restore the last commit")]
pub struct StashCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[command(subcommand)]
    pub action: Option<StashAction>,
}

#[derive(Subcommand, Clone, Debug)]
pub enum StashAction {
    /// Save uncommitted changes and restore the last commit (the default)
    Save {
        #[clap(short, long, help = "Description of the stash")]
        message: Option<String>,
    },
    /// Re-apply the most recent stash and remove it
    Pop {
        #[clap(long, help = "Apply even if the bucket has uncommitted changes")]
        force: bool,
    },
    /// List stashes, newest first
    List,
    /// Delete the most recent stash without applying it
    Drop,
}

#[derive(Args, Clone)]
#[command(
    about = "Sign in to a Buckets server (through its sign-in page, e.g. Authentik)",
    long_about = "Sign in to a Buckets server. Opens the server's sign-in page in your browser and saves the token \
it gives back, so link, clone and sync work. Only needed to share; Buckets works without it. \
Without a URL, signs in to the server this repository is linked to."
)]
pub struct LoginCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(help = "Server address, e.g. https://buckets.example.com")]
    pub url: Option<String>,

    #[clap(long, help = "For a computer without a browser: show a code to enter on another device")]
    pub device: bool,

    #[clap(long, help = "Print the sign-in address instead of opening a browser")]
    pub no_browser: bool,
}

#[derive(Args, Clone)]
#[command(about = "Sign out of a Buckets server (forget the saved token)")]
pub struct LogoutCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(help = "Server address (default: the one this repository is linked to)")]
    pub url: Option<String>,
}

#[derive(Args, Clone)]
#[command(
    about = "Share this repository through a Buckets server (or show the current link)",
    long_about = "Link this repository to a repository on a Buckets server, so it can be synced and others can clone it. \
Creates the repository on the server when it doesn't exist yet. Your buckets become owned by your server account. \
Without a URL, shows the current link."
)]
pub struct LinkCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(help = "Server address, e.g. https://buckets.example.com")]
    pub url: Option<String>,

    #[clap(long, help = "Repository name on the server (default: this folder's name)")]
    pub repo: Option<String>,

    #[clap(long, help = "Sign-in token for the server (saved for next time)")]
    pub token: Option<String>,
}

#[derive(Args, Clone)]
#[command(about = "Stop syncing this repository (nothing is deleted)")]
pub struct UnlinkCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,
}

#[derive(Args, Clone)]
#[command(about = "Make a copy of a repository from a Buckets server")]
pub struct CloneCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(help = "Server address, e.g. https://buckets.example.com")]
    pub url: String,

    #[clap(help = "Repository name on the server")]
    pub repo: String,

    #[clap(help = "Folder to make (default: the repository name)")]
    pub dir: Option<PathBuf>,

    #[clap(long, help = "Sign-in token for the server (saved for next time)")]
    pub token: Option<String>,
}

#[derive(Args, Clone)]
#[command(about = "Send your changes to the server and bring in everyone else's (working files stay as they are)")]
pub struct SyncCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,
}

#[derive(Args, Clone)]
#[command(about = "Send your commits and other changes to the server")]
pub struct PushCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,
}

#[derive(Args, Clone)]
#[command(
    about = "Sync with the server, then bring the working files up to the latest commit"
)]
pub struct PullCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(long, help = "Overwrite local edits that are not committed")]
    pub force: bool,
}

#[derive(Args, Clone)]
pub struct StatusCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,
}

#[derive(Args, Debug, Clone)]
pub struct HistoryCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,
}

#[derive(Args, Clone)]
pub struct ListCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,
}

#[derive(Args, Clone)]
pub struct StatsCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,
}

#[derive(Args, Clone)]
pub struct ExpectCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(help = "Description of the expectation")]
    pub description: String,

    #[clap(long, help = "Bucket to expect from (optional)")]
    pub from: Option<String>,

    #[clap(
        long,
        help = "Bucket to add expectation to (optional, defaults to current)"
    )]
    pub in_bucket: Option<String>,

    #[clap(long, help = "Skip the duplicate check (no embedding model download)")]
    pub no_similarity: bool,
}

#[derive(Args, Clone)]
pub struct CheckCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(help = "Bucket to check (optional, defaults to current)")]
    pub bucket: Option<String>,
}

#[derive(Args, Clone)]
pub struct FinalizeCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(help = "Bucket to finalize (optional, defaults to current)")]
    pub bucket: Option<String>,

    #[clap(long, help = "Resolve all active pebbles without prompting")]
    pub all: bool,

    #[clap(
        long = "pebble",
        value_name = "ID_OR_DESCRIPTION",
        help = "Resolve a specific pebble without prompting (repeatable)"
    )]
    pub pebbles: Vec<String>,
}

#[derive(Args, Clone)]
#[command(about = "Move an expectation along: asked, in progress, delivered, met (or blocked)")]
pub struct ExpectationCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[command(subcommand)]
    pub action: ExpectationAction,
}

#[derive(Subcommand, Clone, Debug)]
pub enum ExpectationAction {
    /// List expectations held by or expected from a bucket (all in this repository by default)
    List {
        #[clap(long, help = "Only this bucket")]
        bucket: Option<String>,
    },
    /// Mark an expectation as in progress
    Start {
        #[clap(help = "Expectation id, id prefix or exact description")]
        expectation: String,
    },
    /// Hand the work over, pinned to the delivering bucket's latest commit
    Deliver {
        #[clap(help = "Expectation id, id prefix or exact description")]
        expectation: String,
        #[clap(
            long = "file",
            value_name = "PATH",
            help = "A committed file that satisfies it, relative to the delivering bucket (repeatable)"
        )]
        files: Vec<String>,
    },
    /// Accept a delivery: the expectation is met
    Accept {
        #[clap(help = "Expectation id, id prefix or exact description")]
        expectation: String,
    },
    /// Send a delivery back, or withdraw it: back to in progress
    Reopen {
        #[clap(help = "Expectation id, id prefix or exact description")]
        expectation: String,
        #[clap(long, help = "Why it goes back")]
        note: Option<String>,
    },
    /// Mark an expectation as blocked
    Block {
        #[clap(help = "Expectation id, id prefix or exact description")]
        expectation: String,
        #[clap(long, help = "What is in the way")]
        reason: String,
    },
}

#[derive(Args, Clone)]
#[command(
    about = "Put buckets in other buckets. A bucket can sit in several buckets at once (a semilattice, not a tree)"
)]
pub struct HolderCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[command(subcommand)]
    pub action: HolderAction,
}

#[derive(Subcommand, Clone, Debug)]
pub enum HolderAction {
    /// Put buckets in a holding bucket
    Add {
        #[clap(help = "The holding bucket")]
        holder: String,
        #[clap(required = true, help = "Buckets to put in it")]
        members: Vec<String>,
    },
    /// Take buckets out of a holding bucket
    Remove {
        #[clap(help = "The holding bucket")]
        holder: String,
        #[clap(required = true, help = "Buckets to take out")]
        members: Vec<String>,
    },
    /// Say what kind of grouping a bucket is (discipline, place, ...; "none" clears it)
    Kind {
        #[clap(help = "The bucket")]
        holder: String,
        #[clap(help = "The kind, e.g. discipline or place")]
        kind: String,
    },
    /// List the buckets in this repository with what they hold and what holds them
    List,
}

#[derive(Args, Clone)]
#[command(
    about = "Copy this repository's buckets, commits and expectations from the PostgreSQL database older versions used",
    long_about = "Copy this repository's buckets, commits, expectations, pebbles and holders from the \
PostgreSQL database older versions of Buckets used into the repository's own database \
(.buckets/buckets.duckdb). The PostgreSQL data is only read, never changed. \
The connection comes from --url, DATABASE_URL, .buckets/db_config.toml (with the password from \
BUCKETS_DB_PASSWORD or ~/.buckets_credentials.toml) or the old global configuration, in that order."
)]
pub struct ImportPostgresCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(long, help = "PostgreSQL connection, e.g. postgresql://user@host/buckets or host=/run/postgresql user=me dbname=buckets")]
    pub url: Option<String>,

    #[clap(long, help = "Show what would be copied without writing anything")]
    pub dry_run: bool,
}

#[derive(Args, Clone)]
pub struct SchemaCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,
}

#[derive(Subcommand, Clone)]
pub enum ConfigSubcommand {
    Get(ConfigGetCommand),
    Set(ConfigSetCommand),
    Unset(ConfigUnsetCommand),
    List(ConfigListCommand),
}

#[derive(Args, Clone)]
pub struct ConfigCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(subcommand)]
    pub command: ConfigSubcommand,
}

#[derive(Args, Clone)]
pub struct ConfigGetCommand {
    #[clap(required = true)]
    pub key: String,

    #[clap(long, conflicts_with = "local", help = "Use global configuration")]
    pub global: bool,

    #[clap(long, conflicts_with = "global", help = "Use repository configuration")]
    pub local: bool,
}

#[derive(Args, Clone)]
pub struct ConfigSetCommand {
    #[clap(required = true)]
    pub key: String,

    #[clap(required = true)]
    pub value: String,

    #[clap(long, conflicts_with = "local", help = "Write to global configuration")]
    pub global: bool,

    #[clap(
        long,
        conflicts_with = "global",
        help = "Write to repository configuration"
    )]
    pub local: bool,
}

#[derive(Args, Clone)]
pub struct ConfigUnsetCommand {
    #[clap(required = true)]
    pub key: String,

    #[clap(long, conflicts_with = "local", help = "Unset in global configuration")]
    pub global: bool,

    #[clap(
        long,
        conflicts_with = "global",
        help = "Unset in repository configuration"
    )]
    pub local: bool,
}

#[derive(Args, Clone)]
pub struct ConfigListCommand {
    #[clap(long, conflicts_with_all = ["local", "global"], help = "Show merged config values")]
    pub effective: bool,

    #[clap(
        long,
        conflicts_with = "global",
        help = "List repository configuration"
    )]
    pub local: bool,

    #[clap(long, conflicts_with = "local", help = "List global configuration")]
    pub global: bool,
}

#[derive(Args, Clone)]
pub struct DoctorCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(long, help = "Skip the repository database check")]
    pub skip_database: bool,

    #[clap(long, help = "Skip NTP server test")]
    pub skip_ntp: bool,

    #[clap(long, help = "Use repository config instead of global config")]
    pub use_repo: bool,
}

#[derive(ValueEnum, Clone, Debug)]
pub enum CompletionShell {
    Bash,
    Zsh,
    Fish,
    Powershell,
    Elvish,
}

#[derive(Args, Clone)]
pub struct CompletionsCommand {
    #[clap(flatten)]
    pub shared: SharedArguments,

    #[clap(value_enum)]
    pub shell: CompletionShell,

    #[clap(short, long, help = "Output file path")]
    pub output: Option<PathBuf>,

    #[clap(
        short,
        long,
        conflicts_with = "output",
        help = "Automatically install to standard shell directory (Bash, Zsh, Fish only)"
    )]
    pub install: bool,
}
