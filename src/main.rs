#![cfg_attr(test, allow(clippy::unwrap_used))]

use crate::args::{CliArguments, Command};
use crate::commands::BucketCommand;
use crate::errors::BucketError;
use clap::error::ErrorKind;
use clap::Parser;
use env_logger::Builder;
use log::LevelFilter;
use once_cell::sync::Lazy;
use std::cell::Cell;
use std::path::PathBuf;
use std::process::ExitCode;

mod args;
mod commands;
mod config;
mod data;
// Shared with the library; the binary does not use every helper.
#[allow(dead_code)]
mod db;
#[allow(dead_code)]
mod sync;
mod errors;
#[cfg(test)]
mod test_support;
mod utils;
mod world;

static ARGS: Lazy<CliArguments> = Lazy::new(|| {
    CliArguments::try_parse().unwrap_or_else(|error| {
        if error.kind() == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand {
            println!("Please provide a subcommand: {}", error);
            std::process::exit(0); // Exit with success code after showing help
        }
        error.exit();
    })
});

// Define the thread-local EXIT variable with initial value of SUCCESS
thread_local! {
    static EXIT: Cell<ExitCode> = const { Cell::new(ExitCode::SUCCESS) };
    pub static CURRENT_DIR: PathBuf = std::env::current_dir().unwrap_or_else(|_| {
        eprintln!("Error: Failed to get current directory. Using current directory as fallback.");
        PathBuf::from(".")
    });
}

// Function to set the exit code to failure
fn set_failed() {
    EXIT.with(|cell| cell.set(ExitCode::FAILURE));
}

fn init_logging(verbose: bool) {
    let log_level = if verbose {
        LevelFilter::Debug // -v: debug level
    } else {
        LevelFilter::Warn // Default: warnings and errors only
    };

    Builder::from_default_env().filter_level(log_level).init();
}

fn main() -> ExitCode {
    // Initialize logging based on verbose flag
    init_logging(ARGS.command.shared_args().verbose);

    let res = dispatch();

    if let Err(msg) = res {
        set_failed();
        eprintln!("{}", msg);
    }

    EXIT.with(|cell| cell.get())
}

fn dispatch() -> Result<(), BucketError> {
    if command_requires_repository(&ARGS.command) {
        // Open (or create) the repository database up front, so a busy or
        // missing repository is reported before the command starts.
        let db = db::get_database_sync()?;
        if !matches!(ARGS.command, Command::ImportPostgres(_)) {
            let current_dir = CURRENT_DIR.with(|dir| dir.clone());
            if let Some(buckets_dir) = utils::utils::find_bucket_repo(&current_dir) {
                if let Some(hint) = utils::runtime::RuntimeManager::block_on(async {
                    Ok(commands::import_postgres::needs_import_hint(&buckets_dir, &db).await)
                })? {
                    eprintln!("{}", hint);
                }
            }
        }
    }

    match &ARGS.command {
        // Commands that modify the repository
        Command::Init(command) => commands::init::Init::new(command).execute()?,
        Command::Create(command) => commands::create::Create::new(command).execute()?,
        Command::Commit(command) => commands::commit::Commit::new(command).execute()?,
        Command::Revert(command) => commands::revert::Revert::new(command).execute()?,
        Command::Rollback(command) => commands::rollback::Rollback::new(command).execute()?,
        Command::Stash(command) => commands::stash::Stash::new(command).execute()?,
        // Locks and remote store
        Command::Login(command) => commands::remote::Login::new(command).execute()?,
        Command::Logout(command) => commands::remote::Logout::new(command).execute()?,
        Command::Link(command) => commands::remote::Link::new(command).execute()?,
        Command::Unlink(command) => commands::remote::Unlink::new(command).execute()?,
        Command::Clone(command) => commands::remote::CloneRepo::new(command).execute()?,
        Command::Sync(command) => commands::remote::Sync::new(command).execute()?,
        Command::Push(command) => commands::remote::Push::new(command).execute()?,
        Command::Pull(command) => commands::remote::Pull::new(command).execute()?,
        // Informational commands
        Command::Status(command) => commands::status::Status::new(command).execute()?,
        Command::History(command) => commands::history::execute(command.clone())?,
        Command::List(command) => commands::list::List::new(command).execute()?,
        Command::Stats(command) => commands::stats::Stats::new(command).execute()?,
        // Expectation commands
        Command::Expect(command) => commands::expect::Expect::new(command).execute()?,
        Command::Check(command) => commands::check::Check::new(command).execute()?,
        Command::Finalize(command) => commands::finalize::Finalize::new(command).execute()?,
        Command::Expectation(command) => {
            commands::expectation::ExpectationCmd::new(command).execute()?
        }
        Command::Holder(command) => commands::holder::Holder::new(command).execute()?,
        Command::Schema(command) => commands::schema::Schema::new(command).execute()?,
        Command::ImportPostgres(command) => {
            commands::import_postgres::ImportPostgres::new(command).execute()?
        }
        // Global commands
        Command::Config(command) => commands::config::Config::new(command).execute()?,
        Command::Doctor(command) => commands::doctor::Doctor::new(command).execute()?,
        Command::Completions(command) => {
            commands::completions::Completions::new(command).execute()?
        }
    }

    Ok(())
}

fn command_requires_repository(command: &Command) -> bool {
    match command {
        Command::Init(_)
        | Command::Schema(_)
        | Command::Completions(_)
        | Command::Config(_)
        | Command::Clone(_)
        | Command::Login(_)
        | Command::Logout(_) => false,
        Command::Doctor(args) => args.use_repo,
        _ => true,
    }
}
