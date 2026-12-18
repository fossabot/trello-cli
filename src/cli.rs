//! Command-line grammar: `trello <group> [<operation>] [<arguments>] [<options>]`.
//!
//! Each command group lives in its own module and registers here as a
//! `Command` variant. Options shared by every command are in `GlobalOptions`.
//! Environment fallbacks for global options are resolved in `crate::settings`,
//! so an empty variable counts as unset.

use clap::{Args, Parser, Subcommand, ValueEnum};

use std::time::Duration;

use crate::http::NetworkSettings;
use crate::output::OutputFormat;
use crate::profile_name::{self, ProfileName};

#[derive(Debug, Parser)]
#[command(
    name = "trello",
    // Fixed so help and usage say `trello` however the binary was invoked,
    // rather than clap's default of argv[0] (`trello.exe` on Windows).
    bin_name = "trello",
    version,
    about = "Work with Trello from the command line",
    long_about = None,
    arg_required_else_help = true,
    subcommand_value_name = "GROUP",
    subcommand_help_heading = "Groups",
)]
pub struct Cli {
    #[command(flatten)]
    pub global: GlobalOptions,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Args)]
#[command(next_help_heading = "Global options")]
pub struct GlobalOptions {
    /// Result format [env: TRELLO_OUTPUT] [default: table when stdout is a terminal, json otherwise]
    #[arg(short = 'o', long, global = true, value_enum, value_name = "FORMAT")]
    pub output: Option<OutputFormat>,

    /// Filter the result with a jq-style expression before rendering it
    #[arg(
        long,
        global = true,
        value_name = "EXPR",
        conflicts_with = "query_file",
        long_help = "Filter the result with a jq-style expression before rendering it. One output is rendered as is, several as an array, and none as []. Wrap the filter in [...] for a stable array. The filter sees only the result: no files, environment, network, or other input. It has 5 seconds and 128 MiB. Supported syntax: docs/query.md"
    )]
    pub query: Option<String>,

    /// Read the --query filter from a file, or from stdin with -
    #[arg(long, global = true, value_name = "PATH|-")]
    pub query_file: Option<String>,

    /// Profile to use [env: TRELLO_PROFILE] [default: default]
    #[arg(long, global = true, value_name = "NAME", value_parser = profile_name::parse)]
    pub profile: Option<ProfileName>,

    /// Validate the command and show what it would do, without calling Trello, reading stored tokens, or changing files
    #[arg(long, global = true)]
    pub dry_run: bool,

    /// Never prompt; fail when input is required (redirected stdin also disables prompts)
    #[arg(long, global = true)]
    pub no_input: bool,

    /// Seconds allowed to establish a connection [default: 10]
    #[arg(long, global = true, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..))]
    pub connect_timeout: Option<u64>,

    /// Seconds allowed per HTTP attempt, including the body [default: 30, or 300 for file transfers]
    #[arg(long, global = true, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..))]
    pub timeout: Option<u64>,

    /// Retries after the first attempt, for reads only [default: 2]
    #[arg(long, global = true, value_name = "COUNT")]
    pub retries: Option<u32>,
}

impl GlobalOptions {
    /// Network limits from the flags, with built-in defaults for the rest.
    pub fn network(&self) -> NetworkSettings {
        let defaults = NetworkSettings::default();
        NetworkSettings {
            connect_timeout: self
                .connect_timeout
                .map_or(defaults.connect_timeout, Duration::from_secs),
            timeout: self.timeout.map(Duration::from_secs),
            retries: self.retries.unwrap_or(defaults.retries),
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Sign in, check credentials, and sign out
    #[command(
        subcommand,
        subcommand_value_name = "OPERATION",
        subcommand_help_heading = "Operations"
    )]
    Auth(AuthCommand),
    /// Manage profiles: API keys and output defaults
    #[command(
        subcommand,
        subcommand_value_name = "OPERATION",
        subcommand_help_heading = "Operations"
    )]
    Profile(ProfileCommand),
    /// Install the bundled Trello skill for a coding agent
    #[cfg(feature = "skills")]
    #[command(
        subcommand,
        subcommand_value_name = "OPERATION",
        subcommand_help_heading = "Operations"
    )]
    Skill(SkillCommand),
}

#[cfg(feature = "skills")]
#[derive(Debug, Subcommand)]
pub enum SkillCommand {
    /// Install the skill in the agent's personal skills directory
    #[command(
        after_help = "Works offline and without credentials. An existing file with the same content is left unchanged; different content is kept and the command exits 1."
    )]
    Install(SkillInstallArgs),
}

#[cfg(feature = "skills")]
#[derive(Debug, clap::Args)]
pub struct SkillInstallArgs {
    /// The agent to install the skill for
    #[arg(value_enum)]
    pub agent: crate::skill::Agent,
}

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    /// Create or update the selected profile
    #[command(after_help = "At least one setting is required.")]
    Set(ProfileSetArgs),
    /// List profiles, sorted by name
    List,
    /// Delete the selected profile and its stored token, without revoking it
    Delete,
}

#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Sign in and save a token for the selected profile
    #[command(
        after_help = "Browser sign-in opens Trello's consent page; approve access, then paste the token Trello shows into the hidden prompt. Token sign-in reads an existing token from a hidden prompt, or from stdin with --token-stdin. Prefer stdin or TRELLO_API_TOKEN for automation."
    )]
    Login(LoginArgs),
    /// Validate and save an existing token for the selected profile
    #[command(
        after_help = "A token given as an argument can appear in process listings and shell history; prefer --token-stdin."
    )]
    Token(TokenArgs),
    /// Show where the API key and token come from
    Status(StatusArgs),
    /// Remove the selected profile's stored token
    #[command(after_help = "Environment credentials are not affected.")]
    Logout(LogoutArgs),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LoginMethod {
    /// Approve access in a browser
    Browser,
    /// Enter an existing token
    Token,
}

#[derive(Debug, Args)]
pub struct LoginArgs {
    /// Sign-in method [default: browser, or token with --token-stdin]
    #[arg(long, value_enum, value_name = "METHOD")]
    pub method: Option<LoginMethod>,

    /// Read the token from one line of stdin; selects token sign-in
    #[arg(long)]
    pub token_stdin: bool,

    /// Access to request, comma-separated (browser sign-in) [default: read]
    #[arg(long, value_enum, value_name = "SCOPES", value_delimiter = ',')]
    pub scope: Vec<Scope>,

    /// How long the token stays valid (browser sign-in) [default: 30days]
    #[arg(long, value_enum, value_name = "DURATION")]
    pub expires: Option<Expiration>,

    /// Print the consent URL to stderr instead of opening a browser (browser sign-in)
    #[arg(long)]
    pub no_browser: bool,
}

impl LoginArgs {
    /// Whether any option that applies only to browser sign-in was given.
    pub fn has_browser_options(&self) -> bool {
        !self.scope.is_empty() || self.expires.is_some() || self.no_browser
    }
}

/// Trello token scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub enum Scope {
    /// Read boards, cards, and member data
    Read,
    /// Create and change data
    Write,
    /// Read and change the member's account
    Account,
}

impl Scope {
    pub fn name(self) -> &'static str {
        match self {
            Scope::Read => "read",
            Scope::Write => "write",
            Scope::Account => "account",
        }
    }
}

/// Token lifetimes Trello accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum Expiration {
    #[value(name = "1hour")]
    OneHour,
    #[value(name = "1day")]
    OneDay,
    #[default]
    #[value(name = "30days")]
    ThirtyDays,
    #[value(name = "never")]
    Never,
}

impl Expiration {
    pub fn name(self) -> &'static str {
        match self {
            Expiration::OneHour => "1hour",
            Expiration::OneDay => "1day",
            Expiration::ThirtyDays => "30days",
            Expiration::Never => "never",
        }
    }
}

#[derive(Debug, Args)]
#[group(id = "token-input", required = true, multiple = false)]
pub struct TokenArgs {
    /// The token to save
    #[arg(value_name = "TOKEN")]
    pub token: Option<String>,

    /// Read the token from one line of stdin
    #[arg(long)]
    pub token_stdin: bool,
}

#[derive(Debug, Args)]
pub struct StatusArgs {
    /// Validate the effective credentials with Trello
    #[arg(long)]
    pub check: bool,
}

#[derive(Debug, Args)]
pub struct LogoutArgs {
    /// Revoke the stored token with Trello before removing it
    #[arg(long)]
    pub revoke: bool,
}

#[derive(Debug, Args)]
#[group(id = "setting", required = true, multiple = true)]
pub struct ProfileSetArgs {
    /// Trello API key for the profile
    #[arg(
        long,
        value_name = "KEY",
        value_parser = clap::builder::NonEmptyStringValueParser::new()
    )]
    pub api_key: Option<String>,

    /// Output format the profile uses when neither --output nor TRELLO_OUTPUT is set
    #[arg(long, value_enum, value_name = "FORMAT")]
    pub default_output: Option<OutputFormat>,

    /// Remove the profile's output format so the environment or built-in default applies
    #[arg(long, conflicts_with = "default_output")]
    pub clear_default_output: bool,
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;
    use clap::error::ErrorKind;

    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("trello").chain(args.iter().copied()))
    }

    #[test]
    fn command_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn usage_names_trello_whatever_argv0_is() {
        for argv0 in [
            r"C:\tools\trello.exe",
            "/usr/local/bin/trello-dev",
            "trello",
        ] {
            for args in [
                vec![argv0, "--help"],
                vec![argv0, "profile", "set", "--help"],
            ] {
                let help = Cli::try_parse_from(&args).unwrap_err().to_string();
                assert!(help.contains("Usage: trello "), "{args:?}:\n{help}");
                assert!(!help.contains(".exe"), "{args:?}:\n{help}");
            }
        }
    }

    #[test]
    fn global_options_are_accepted_after_the_operation() {
        let cli = parse(&["profile", "list", "-o", "jsonc", "--profile", "work"]).unwrap();
        assert_eq!(cli.global.output, Some(OutputFormat::Jsonc));
        assert_eq!(cli.global.profile.unwrap().as_str(), "work");
    }

    #[test]
    fn profile_set_requires_a_setting() {
        let error = parse(&["profile", "set"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::MissingRequiredArgument);
    }

    #[test]
    fn profile_set_rejects_empty_api_key() {
        let error = parse(&["profile", "set", "--api-key", ""]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidValue);
    }

    #[test]
    fn output_flags_are_mutually_exclusive() {
        let error = parse(&[
            "profile",
            "set",
            "--default-output",
            "json",
            "--clear-default-output",
        ])
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn invalid_profile_name_is_rejected() {
        let error = parse(&["profile", "list", "--profile", "Bad"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ValueValidation);
    }

    #[test]
    fn auth_token_requires_exactly_one_input() {
        let none = parse(&["auth", "token"]).unwrap_err();
        assert_eq!(none.kind(), ErrorKind::MissingRequiredArgument);
        let both = parse(&["auth", "token", "t", "--token-stdin"]).unwrap_err();
        assert_eq!(both.kind(), ErrorKind::ArgumentConflict);
        for args in [
            &["auth", "token", "t"][..],
            &["auth", "token", "--token-stdin"],
        ] {
            parse(args).unwrap();
        }
    }

    #[test]
    fn network_flags_override_defaults() {
        let cli = parse(&[
            "auth",
            "status",
            "--connect-timeout",
            "3",
            "--timeout",
            "9",
            "--retries",
            "0",
        ])
        .unwrap();
        let network = cli.global.network();
        assert_eq!(network.connect_timeout, Duration::from_secs(3));
        assert_eq!(network.timeout, Some(Duration::from_secs(9)));
        assert_eq!(network.retries, 0);
        assert_eq!(
            parse(&["auth", "status"]).unwrap().global.network(),
            NetworkSettings::default()
        );
    }

    #[test]
    fn timeouts_must_be_positive_and_retries_nonnegative() {
        for args in [
            &["auth", "status", "--timeout", "0"][..],
            &["auth", "status", "--connect-timeout", "0"],
            &["auth", "status", "--timeout", "1.5"],
            &["auth", "status", "--retries", "-1"],
        ] {
            let error = parse(args).unwrap_err();
            assert!(
                matches!(
                    error.kind(),
                    ErrorKind::ValueValidation
                        | ErrorKind::InvalidValue
                        | ErrorKind::UnknownArgument
                ),
                "{args:?}: {:?}",
                error.kind()
            );
        }
    }

    #[test]
    fn login_parses_scopes_and_expiry() {
        let cli = parse(&[
            "auth",
            "login",
            "--scope",
            "read,write",
            "--scope",
            "account",
            "--expires",
            "never",
        ])
        .unwrap();
        let Command::Auth(AuthCommand::Login(args)) = cli.command else {
            panic!("expected auth login");
        };
        assert_eq!(args.scope, [Scope::Read, Scope::Write, Scope::Account]);
        assert_eq!(args.expires, Some(Expiration::Never));
        for value in ["1hour", "1day", "30days"] {
            parse(&["auth", "login", "--expires", value]).unwrap();
        }
    }

    #[test]
    fn login_rejects_unknown_scopes_and_durations() {
        for args in [
            &["auth", "login", "--scope", "admin"][..],
            &["auth", "login", "--scope", ""],
            &["auth", "login", "--scope", "read,"],
            &["auth", "login", "--expires", "2days"],
        ] {
            let error = parse(args).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidValue, "{args:?}");
        }
    }

    #[test]
    fn unknown_output_format_is_rejected() {
        let error = parse(&["profile", "list", "--output", "xml"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidValue);
    }
}
