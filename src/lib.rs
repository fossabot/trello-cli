//! `trello`: a command-line client for the Trello REST API.
//!
//! README.md documents the behavior; docs/architectures.md describes the
//! design.
//!
//! This library is the `trello` binary's implementation, not a stable
//! API: any release may change it (README.md, "Install with Cargo").

pub mod api;
pub mod card_actions;
pub mod cli;
pub mod commands;
pub mod config;
pub mod console;
pub mod credentials;
pub mod error;
pub mod http;
pub mod inventory;
pub mod links;
pub mod moves;
pub mod names;
pub mod output;
pub mod pagination;
pub mod plan;
pub mod profile_name;
pub mod query;
pub mod settings;
#[cfg(feature = "skills")]
pub mod skill;
pub mod transfer;

use std::ffi::OsString;
use std::io::{IsTerminal, Write};

use clap::error::ErrorKind;
use clap::{ArgMatches, CommandFactory, FromArgMatches};
use serde::Serialize;
use serde_json::Value;

use crate::cli::{AuthCommand, Cli, Command, GlobalOptions, ProfileCommand};
use crate::commands::auth::AuthContext;
use crate::config::{Config, ConfigStore};
use crate::console::SystemConsole;
use crate::credentials::KeyringStore;
use crate::error::{CliError, ExitStatus, Result};
use crate::http::{ApiRequest, ClientOptions, Credentials, HttpClient};
use crate::inventory::{Method, Route};
use crate::output::{DocumentKind, OutputSelection};
use crate::profile_name::ProfileName;
use crate::query::Query;
use crate::transfer::Destination;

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
    if let Some((direction, card)) = moves::selected(&matches) {
        let result = GlobalOptions::from_arg_matches(&matches)
            .map_err(|error| CliError::usage(error.to_string()))
            .and_then(|global| {
                let query = load_query(&global, None)?;
                execute_move(&global, query, direction, card, &matches)
            });
        return finish(result);
    }
    if let Some(selected) = card_actions::selected(&matches) {
        let result = GlobalOptions::from_arg_matches(&matches)
            .map_err(|error| CliError::usage(error.to_string()))
            .and_then(|global| {
                let query = load_query(&global, None)?;
                execute_card_action(&global, query, &selected, &matches)
            });
        return finish(result);
    }
    let result = match api::selected(&matches) {
        Some((route, route_matches)) => GlobalOptions::from_arg_matches(&matches)
            .map_err(|error| CliError::usage(error.to_string()))
            .and_then(|global| {
                check_live_download(&global, route_matches)?;
                let body_stdin = api::body_files(route, route_matches)
                    .iter()
                    .any(|f| f == "-");
                let query = load_query(&global, body_stdin.then_some("--body-file -"))?;
                execute_api(&global, query, route, route_matches)
            }),
        None => match Cli::from_arg_matches(&matches) {
            Ok(cli) => load_query(&cli.global, token_stdin(&cli.command))
                .and_then(|query| execute(cli, query)),
            Err(error) => return report_parse_error(&error),
        },
    };
    finish(result)
}

fn finish(result: Result<()>) -> ExitStatus {
    match result {
        Ok(()) => ExitStatus::Success,
        Err(error) => {
            eprintln!("trello: {error}");
            error.status()
        }
    }
}

/// Compile the `--query` or `--query-file` filter before anything else
/// happens. `other_stdin` names another option that reads stdin; only one
/// may.
fn load_query(global: &GlobalOptions, other_stdin: Option<&str>) -> Result<Option<Query>> {
    if let (Some("-"), Some(other)) = (global.query_file.as_deref(), other_stdin) {
        return Err(CliError::usage(format!(
            "--query-file - and {other} both read stdin; only one option may"
        )));
    }
    Query::from_options(
        global.query.as_deref(),
        global.query_file.as_deref(),
        &mut std::io::stdin(),
    )
}

/// A live download writes raw bytes, so it takes neither a command-line
/// `--output` nor a query. A dry-run renders a plan, which may use both.
fn check_live_download(global: &GlobalOptions, matches: &ArgMatches) -> Result<()> {
    if global.dry_run || api::download(matches).is_none() {
        return Ok(());
    }
    let conflict = if global.output.is_some() {
        Some("--output")
    } else if global.query.is_some() {
        Some("--query")
    } else if global.query_file.is_some() {
        Some("--query-file")
    } else {
        None
    };
    match conflict {
        Some(flag) => Err(CliError::usage(format!(
            "--download writes the raw response and cannot be used with {flag}"
        ))
        .with_note("--dry-run accepts both, to preview the request")),
        None => Ok(()),
    }
}

/// The token option that reads stdin, if the command uses one.
fn token_stdin(command: &Command) -> Option<&'static str> {
    match command {
        Command::Auth(AuthCommand::Login(args)) if args.token_stdin => Some("--token-stdin"),
        Command::Auth(AuthCommand::Token(args)) if args.token_stdin => Some("--token-stdin"),
        _ => None,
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
    query: Option<Query>,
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

    fn resolve(global: &GlobalOptions, query: Option<Query>) -> Result<Self> {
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
            query,
        })
    }

    /// Settings for a live download, which renders nothing: the output
    /// format is never consulted, so its defaults cannot fail the command.
    fn resolve_for_download(global: &GlobalOptions) -> Result<Self> {
        let env = |name: &str| std::env::var_os(name);
        let profile = settings::profile(global.profile.clone(), &env)?;
        let store = ConfigStore::from_environment()?;
        let config = store.load()?;
        Ok(Self {
            store,
            config,
            profile,
            output: output::select(None, None, false),
            query: None,
        })
    }

    /// Render a command's result, filtered by the query if there is one.
    /// `changed` says whether the command already changed something, so a
    /// failing query can say that the change was made.
    fn emit(&self, result: &impl Serialize, changed: bool) -> Result<()> {
        let mut value = to_value(result)?;
        if let Some(query) = &self.query {
            value = query.apply(value, changed)?;
        }
        self.write(&value, DocumentKind::Result)
    }

    /// Render a dry-run plan. The query was compiled, which is all a
    /// dry-run checks; it is not evaluated.
    fn emit_plan(&self, plan: &impl Serialize) -> Result<()> {
        self.write(&to_value(plan)?, DocumentKind::DryRun)
    }

    fn write(&self, value: &Value, kind: DocumentKind) -> Result<()> {
        let bytes = output::render(value, kind, self.output)?;
        let mut stdout = std::io::stdout().lock();
        stdout
            .write_all(&bytes)
            .and_then(|()| stdout.flush())
            .map_err(|error| CliError::local("cannot write output").with_source(error))
    }
}

fn to_value(document: &impl Serialize) -> Result<Value> {
    serde_json::to_value(document)
        .map_err(|error| CliError::local("cannot encode result").with_source(error))
}

/// Run a grouped REST command: build the request, resolve credentials, call
/// Trello, and render the decoded response.
fn execute_api(
    global: &GlobalOptions,
    query: Option<Query>,
    route: &Route,
    matches: &ArgMatches,
) -> Result<()> {
    let download = api::download(matches);
    // A live download ignores the profile and environment output defaults.
    let context = if download.is_some() && !global.dry_run {
        Context::resolve_for_download(global)?
    } else {
        Context::resolve(global, query)?
    };
    let env = |name: &str| std::env::var_os(name);
    let mut request = api::build_request(route, matches, &mut api::Stdin)?;
    let lookup = names::prepare(route, matches, &env, &mut request)?;
    // `--all` exists only on routes with a pagination rule.
    let paging = route
        .pagination
        .as_ref()
        .filter(|_| api::wants_all(matches));
    if let Some(rule) = paging {
        request = pagination::first_page(rule, request);
    }
    if global.dry_run {
        warn_if_deprecated(route);
        if lookup.is_some() {
            request.set_query("idList", names::LIST_PLACEHOLDER);
        }
        let mut plan = plan::http(&context.facts(&env, global), route, matches, &request)?;
        if let Some(lookup) = &lookup {
            let redactor = context.facts(&env, global).redactor();
            names::add_plan_steps(&mut plan, lookup, &redactor)?;
        }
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
    if let Some(lookup) = &lookup {
        let redactor = credentials
            .as_ref()
            .map(Credentials::redactor)
            .unwrap_or_default();
        let list = names::resolve(lookup, &redactor, &mut |lookup_request| {
            api::call(&client, lookup_request, credentials.as_ref())
        })?;
        request.set_query("idList", list);
    }
    if let Some(destination) = download {
        return download_to(&client, &request, credentials.as_ref(), &destination);
    }
    let value = match paging {
        Some(rule) => pagination::fetch_all(rule, request, |page| {
            api::call(&client, page, credentials.as_ref())
        })?,
        None => api::call(&client, &request, credentials.as_ref())?,
    };
    // The query runs once, on the combined pages.
    context.emit(&value, route.method != Method::Get)
}

/// Run `cards next` or `cards previous`: read the card and its board's
/// lists, then move the card one open list over.
fn execute_move(
    global: &GlobalOptions,
    query: Option<Query>,
    direction: moves::Direction,
    card: &str,
    matches: &ArgMatches,
) -> Result<()> {
    let card = &links::id(card, Some(links::Kind::Card), "<CARD>")?;
    moves::check(card)?;
    let context = Context::resolve(global, query)?;
    let env = |name: &str| std::env::var_os(name);
    let route = moves::update_route();
    if global.dry_run {
        let request = moves::planned_request(card)?;
        let update = plan::http(&context.facts(&env, global), route, matches, &request)?;
        let redactor = context.facts(&env, global).redactor();
        return context.emit_plan(&moves::plan(direction, card, update, &redactor)?);
    }
    let credentials = credentials::require(
        &env,
        &context.profile,
        context.config.profile(&context.profile),
        &KeyringStore,
    )?;
    let client = HttpClient::new(ClientOptions::from_env(global.network(), env))?;
    let value = moves::run(direction, card, &mut |request| {
        api::call(&client, request, Some(&credentials))
    })?;
    context.emit(&value, true)
}

/// Run `cards archive`, `cards unarchive`, or `cards complete`.
fn execute_card_action(
    global: &GlobalOptions,
    query: Option<Query>,
    selected: &card_actions::Selected<'_>,
    matches: &ArgMatches,
) -> Result<()> {
    let card = &links::id(selected.card, Some(links::Kind::Card), "<CARD>")?;
    let env = |name: &str| std::env::var_os(name);
    let done = card_actions::check(selected, card, &env)?;
    let context = Context::resolve(global, query)?;
    if global.dry_run {
        let request = card_actions::planned_request(selected, card, done.as_ref())?;
        let route = moves::update_route();
        let update = plan::http(&context.facts(&env, global), route, matches, &request)?;
        let redactor = context.facts(&env, global).redactor();
        return context.emit_plan(&card_actions::plan(
            selected.action,
            card,
            done.as_ref(),
            update,
            &redactor,
        )?);
    }
    let credentials = credentials::require(
        &env,
        &context.profile,
        context.config.profile(&context.profile),
        &KeyringStore,
    )?;
    let client = HttpClient::new(ClientOptions::from_env(global.network(), env))?;
    let redactor = credentials.redactor();
    let value = card_actions::run(selected, card, done.as_ref(), &redactor, &mut |request| {
        api::call(&client, request, Some(&credentials))
    })?;
    context.emit(&value, true)
}

/// Stream a binary response to its destination. A file is checked again,
/// staged next to the destination, and published without overwriting.
fn download_to(
    client: &HttpClient,
    request: &ApiRequest,
    credentials: Option<&Credentials>,
    destination: &Destination,
) -> Result<()> {
    match destination {
        Destination::Stdout => {
            let mut sink = transfer::StdoutSink::new(std::io::stdout().lock());
            client.download(request, credentials, &mut sink)?;
            sink.finish()?;
        }
        Destination::File(path) => {
            let mut sink = transfer::FileSink::create(path)?;
            client.download(request, credentials, &mut sink)?;
            let bytes = sink.finish()?;
            eprintln!(
                "trello: saved {} to {}",
                transfer::describe_size(bytes),
                path.display()
            );
        }
    }
    Ok(())
}

fn warn_if_deprecated(route: &Route) {
    if route.deprecated {
        eprintln!(
            "trello: warning: `trello {}` is deprecated by Trello",
            route.command
        );
    }
}

fn execute(cli: Cli, query: Option<Query>) -> Result<()> {
    let context = Context::resolve(&cli.global, query)?;
    let env = |name: &str| std::env::var_os(name);
    if cli.global.dry_run {
        let facts = context.facts(&env, &cli.global);
        return match &cli.command {
            Command::Auth(command) => {
                context.emit_plan(&plan::auth(&facts, &mut SystemConsole, command)?)
            }
            Command::Profile(command) => context.emit_plan(&plan::profile(&facts, command)?),
            #[cfg(feature = "skills")]
            Command::Skill(cli::SkillCommand::Install(args)) => {
                let home = config::home_dir(config::Platform::current(), env)?;
                context.emit_plan(&skill::plan(args.agent, &home))
            }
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
                    context.emit(&commands::auth::login(&auth, &mut console, args)?, true)
                }
                AuthCommand::Token(args) => {
                    context.emit(&commands::auth::token(&auth, &mut console, args)?, true)
                }
                AuthCommand::Status(args) => {
                    context.emit(&commands::auth::status(&auth, args.check)?, false)
                }
                AuthCommand::Logout(args) => {
                    context.emit(&commands::auth::logout(&auth, args.revoke)?, true)
                }
            }
        }
        Command::Profile(ProfileCommand::Set(args)) => {
            let result =
                commands::profile::set(&context.store, &context.config, &context.profile, args)?;
            context.emit(&result, true)
        }
        Command::Profile(ProfileCommand::List) => {
            context.emit(&commands::profile::list(&context.config), false)
        }
        Command::Profile(ProfileCommand::Delete) => context.emit(
            &commands::profile::delete(
                &context.store,
                &context.config,
                &context.profile,
                &secrets,
            )?,
            true,
        ),
        #[cfg(feature = "skills")]
        Command::Skill(cli::SkillCommand::Install(args)) => {
            let home = config::home_dir(config::Platform::current(), env)?;
            let installed = skill::install(args.agent, &home)?;
            let changed = installed.status == skill::InstallStatus::Installed;
            context.emit(&installed, changed)
        }
    }
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
