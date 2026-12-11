//! Command-line grammar: `trello <group> [<operation>] [<arguments>] [<options>]`.
//!
//! Each command group lives in its own module and registers here as a
//! `Command` variant. Options shared by every command are in `GlobalOptions`.
//! Environment fallbacks for global options are resolved in `crate::settings`,
//! so an empty variable counts as unset.

use clap::{Args, Parser, Subcommand};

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

    /// Profile to use [env: TRELLO_PROFILE] [default: default]
    #[arg(long, global = true, value_name = "NAME", value_parser = profile_name::parse)]
    pub profile: Option<ProfileName>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Manage profiles: API keys and output defaults
    #[command(
        subcommand,
        subcommand_value_name = "OPERATION",
        subcommand_help_heading = "Operations"
    )]
    Profile(ProfileCommand),
}

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    /// Create or update the selected profile
    #[command(after_help = "At least one setting is required.")]
    Set(ProfileSetArgs),
    /// List profiles, sorted by name
    List,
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
    fn unknown_output_format_is_rejected() {
        let error = parse(&["profile", "list", "--output", "xml"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidValue);
    }
}
