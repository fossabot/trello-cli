//! `trello`: a command-line client for the Trello REST API.
//!
//! See SPECIFICATION.md for the product contract.

pub mod api;
pub mod cli;
pub mod commands;
pub mod config;
pub mod console;
pub mod credentials;
pub mod error;
pub mod http;
pub mod inventory;
pub mod output;
pub mod pagination;
pub mod plan;
pub mod profile_name;
pub mod settings;

use std::ffi::OsString;
use std::io::{IsTerminal, Write};

use clap::error::ErrorKind;
use clap::{ArgMatches, CommandFactory, FromArgMatches};
use serde::Serialize;

use crate::cli::{AuthCommand, Cli, Command, GlobalOptions, ProfileCommand};
use crate::commands::auth::AuthContext;
use crate::config::{Config, ConfigStore};
use crate::console::SystemConsole;
use crate::credentials::KeyringStore;
use crate::error::{CliError, ExitStatus, Result};
use crate::http::{ClientOptions, HttpClient};
use crate::inventory::Route;
use crate::output::{DocumentKind, OutputSelection};
use crate::profile_name::ProfileName;

/// Parse `args`, run the command, and return the process exit status.
/// Results go to stdout and diagnostics to stderr.
pub fn run<I, T>(args: I) -> ExitStatus
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let matches = match api::augment(Cli::command()).try_get_matches_from(args) {
        Ok(matches) => matches,
        Err(error) => return report_parse_error(&error),
    };
    let result = match api::selected(&matches) {
        Some((route, route_matches)) => GlobalOptions::from_arg_matches(&matches)
            .map_err(|error| CliError::usage(error.to_string()))
            .and_then(|global| execute_api(&global, route, route_matches)),
        None => match Cli::from_arg_matches(&matches) {
            Ok(cli) => execute(cli),
            Err(error) => return report_parse_error(&error),
        },
    };
    match result {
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
    fn facts<'a>(
        &'a self,
        env: &'a dyn Fn(&str) -> Option<OsString>,
        global: &GlobalOptions,
    ) -> plan::Facts<'a> {
        plan::Facts {
            env,
            profile: &self.profile,
            config: &self.config,
            config_path: self.store.path(),
            no_input: global.no_input,
        }
    }

    fn resolve(global: &GlobalOptions) -> Result<Self> {
        let env = |name: &str| std::env::var_os(name);
        let profile = settings::profile(global.profile.clone(), &env)?;
        let explicit_output = settings::explicit_output(global.output, &env)?;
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
        self.render(result, DocumentKind::Result)
    }

    fn emit_plan(&self, plan: &impl Serialize) -> Result<()> {
        self.render(plan, DocumentKind::DryRun)
    }

    fn render(&self, document: &impl Serialize, kind: DocumentKind) -> Result<()> {
        let value = serde_json::to_value(document)
            .map_err(|error| CliError::local("cannot encode result").with_source(error))?;
        let bytes = output::render(&value, kind, self.output)?;
        let mut stdout = std::io::stdout().lock();
        stdout
            .write_all(&bytes)
            .and_then(|()| stdout.flush())
            .map_err(|error| CliError::local("cannot write output").with_source(error))
    }
}

/// Run a grouped REST command: build the request, resolve credentials, call
/// Trello, and render the decoded response.
fn execute_api(global: &GlobalOptions, route: &Route, matches: &ArgMatches) -> Result<()> {
    let context = Context::resolve(global)?;
    let mut request = api::build_request(route, matches, &mut api::Stdin)?;
    // `--all` exists only on routes with a pagination rule.
    let paging = route
        .pagination
        .as_ref()
        .filter(|_| api::wants_all(matches));
    if let Some(rule) = paging {
        request = pagination::first_page(rule, request);
    }
    let env = |name: &str| std::env::var_os(name);
    if global.dry_run {
        warn_if_deprecated(route);
        let plan = plan::http(&context.facts(&env, global), route, matches, &request)?;
        return context.emit_plan(&plan);
    }
    let credentials = if route.auth.required {
        Some(credentials::require(
            &env,
            &context.profile,
            context.config.profile(&context.profile),
            &KeyringStore,
        )?)
    } else {
        None
    };
    warn_if_deprecated(route);
    let client = HttpClient::new(ClientOptions::from_env(global.network(), env))?;
    let value = match paging {
        Some(rule) => pagination::fetch_all(rule, request, |page| {
            api::call(&client, page, credentials.as_ref())
        })?,
        None => api::call(&client, &request, credentials.as_ref())?,
    };
    context.emit(&value)
}

fn warn_if_deprecated(route: &Route) {
    if route.deprecated {
        eprintln!(
            "trello: warning: `trello {}` is deprecated by Trello",
            route.command
        );
    }
}

fn execute(cli: Cli) -> Result<()> {
    let context = Context::resolve(&cli.global)?;
    let env = |name: &str| std::env::var_os(name);
    if cli.global.dry_run {
        let facts = context.facts(&env, &cli.global);
        return match &cli.command {
            Command::Auth(command) => {
                context.emit_plan(&plan::auth(&facts, &mut SystemConsole, command)?)
            }
            Command::Profile(command) => context.emit_plan(&plan::profile(&facts, command)?),
        };
    }
    let network = cli.global.network();
    let http = || HttpClient::new(ClientOptions::from_env(network, env));
    let secrets = KeyringStore;
    match &cli.command {
        Command::Auth(command) => {
            let auth = AuthContext {
                config_store: &context.store,
                config: &context.config,
                profile: &context.profile,
                env: &env,
                secrets: &secrets,
                http: &http,
                no_input: cli.global.no_input,
            };
            let mut console = SystemConsole;
            match command {
                AuthCommand::Login(args) => {
                    context.emit(&commands::auth::login(&auth, &mut console, args)?)
                }
                AuthCommand::Token(args) => {
                    context.emit(&commands::auth::token(&auth, &mut console, args)?)
                }
                AuthCommand::Status(args) => {
                    context.emit(&commands::auth::status(&auth, args.check)?)
                }
                AuthCommand::Logout(args) => {
                    context.emit(&commands::auth::logout(&auth, args.revoke)?)
                }
            }
        }
        Command::Profile(ProfileCommand::Set(args)) => {
            let result =
                commands::profile::set(&context.store, &context.config, &context.profile, args)?;
            context.emit(&result)
        }
        Command::Profile(ProfileCommand::List) => {
            context.emit(&commands::profile::list(&context.config))
        }
        Command::Profile(ProfileCommand::Delete) => context.emit(&commands::profile::delete(
            &context.store,
            &context.config,
            &context.profile,
            &secrets,
        )?),
    }
}
