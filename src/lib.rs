//! `trello`: a command-line client for the Trello REST API.
//!
//! See SPECIFICATION.md for the product contract.

pub mod cli;
pub mod commands;
pub mod config;
pub mod error;
pub mod http;
pub mod inventory;
pub mod output;
pub mod profile_name;
pub mod settings;

use std::ffi::OsString;
use std::io::{IsTerminal, Write};

use clap::Parser;
use clap::error::ErrorKind;
use serde::Serialize;

use crate::cli::{Cli, Command, ProfileCommand};
use crate::config::{Config, ConfigStore};
use crate::error::{CliError, ExitStatus, Result};
use crate::output::{DocumentKind, OutputSelection};
use crate::profile_name::ProfileName;

/// Parse `args`, run the command, and return the process exit status.
/// Results go to stdout and diagnostics to stderr.
pub fn run<I, T>(args: I) -> ExitStatus
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) => return report_parse_error(&error),
    };
    match execute(cli) {
        Ok(()) => ExitStatus::Success,
        Err(error) => {
            eprintln!("trello: {error}");
            error.status()
        }
    }
}

fn report_parse_error(error: &clap::Error) -> ExitStatus {
    // Help and version are successful results; clap routes them to stdout.
    let status = match error.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => ExitStatus::Success,
        _ => ExitStatus::Usage,
    };
    // A failure to print help or a usage message leaves nothing else to report.
    let _ = error.print();
    status
}

/// Settings shared by every command once flags, environment, and the selected
/// profile are resolved.
struct Context {
    store: ConfigStore,
    config: Config,
    profile: ProfileName,
    output: OutputSelection,
}

impl Context {
    fn resolve(cli: &Cli) -> Result<Self> {
        let env = |name: &str| std::env::var_os(name);
        let profile = settings::profile(cli.global.profile.clone(), &env)?;
        let explicit_output = settings::explicit_output(cli.global.output, &env)?;
        let store = ConfigStore::from_environment()?;
        let config = store.load()?;
        let profile_output = config.profile(&profile).and_then(|p| p.output);
        let output = output::select(
            explicit_output,
            profile_output,
            std::io::stdout().is_terminal(),
        );
        Ok(Self {
            store,
            config,
            profile,
            output,
        })
    }

    fn emit(&self, result: &impl Serialize) -> Result<()> {
        let value = serde_json::to_value(result)
            .map_err(|error| CliError::local("cannot encode result").with_source(error))?;
        let bytes = output::render(&value, DocumentKind::Result, self.output)?;
        let mut stdout = std::io::stdout().lock();
        stdout
            .write_all(&bytes)
            .and_then(|()| stdout.flush())
            .map_err(|error| CliError::local("cannot write output").with_source(error))
    }
}

fn execute(cli: Cli) -> Result<()> {
    let context = Context::resolve(&cli)?;
    match &cli.command {
        Command::Profile(ProfileCommand::Set(args)) => {
            let result =
                commands::profile::set(&context.store, &context.config, &context.profile, args)?;
            context.emit(&result)
        }
        Command::Profile(ProfileCommand::List) => {
            context.emit(&commands::profile::list(&context.config))
        }
    }
}
