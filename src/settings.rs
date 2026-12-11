//! Resolution of global settings: explicit flags, then environment, then
//! profile settings, then built-in defaults. An empty environment variable is
//! treated as unset.

use std::ffi::OsString;

use clap::ValueEnum;

use crate::error::{CliError, Result};
use crate::output::OutputFormat;
use crate::profile_name::ProfileName;

pub const PROFILE_VAR: &str = "TRELLO_PROFILE";
pub const OUTPUT_VAR: &str = "TRELLO_OUTPUT";

/// Read a non-empty environment variable as UTF-8 through `env`.
fn non_empty(env: &impl Fn(&str) -> Option<OsString>, name: &str) -> Result<Option<String>> {
    match env(name) {
        None => Ok(None),
        Some(value) if value.is_empty() => Ok(None),
        Some(value) => value
            .into_string()
            .map(Some)
            .map_err(|_| CliError::usage(format!("{name} is not valid UTF-8"))),
    }
}

/// The selected profile: `--profile`, then `TRELLO_PROFILE`, then `default`.
pub fn profile(
    flag: Option<ProfileName>,
    env: &impl Fn(&str) -> Option<OsString>,
) -> Result<ProfileName> {
    if let Some(name) = flag {
        return Ok(name);
    }
    match non_empty(env, PROFILE_VAR)? {
        Some(value) => value
            .parse()
            .map_err(|error: CliError| CliError::usage(format!("{PROFILE_VAR}: {error}"))),
        None => Ok(ProfileName::default()),
    }
}

/// The explicit output format: `--output`, then `TRELLO_OUTPUT`.
pub fn explicit_output(
    flag: Option<OutputFormat>,
    env: &impl Fn(&str) -> Option<OsString>,
) -> Result<Option<OutputFormat>> {
    if flag.is_some() {
        return Ok(flag);
    }
    match non_empty(env, OUTPUT_VAR)? {
        Some(value) => OutputFormat::from_str(&value, false)
            .map(Some)
            .map_err(|_| {
                let names: Vec<&str> = OutputFormat::value_variants()
                    .iter()
                    .map(|format| format.name())
                    .collect();
                CliError::usage(format!(
                    "{OUTPUT_VAR}: invalid output format {value:?}; use one of {}",
                    names.join(", ")
                ))
            }),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ExitStatus;

    fn env_with(name: &'static str, value: &'static str) -> impl Fn(&str) -> Option<OsString> {
        move |key| (key == name).then(|| OsString::from(value))
    }

    fn no_env(_: &str) -> Option<OsString> {
        None
    }

    #[test]
    fn profile_flag_wins_over_environment() {
        let flag = Some("flag".parse().unwrap());
        let name = profile(flag, &env_with(PROFILE_VAR, "env")).unwrap();
        assert_eq!(name.as_str(), "flag");
    }

    #[test]
    fn profile_from_environment_then_default() {
        assert_eq!(
            profile(None, &env_with(PROFILE_VAR, "env"))
                .unwrap()
                .as_str(),
            "env"
        );
        assert_eq!(
            profile(None, &env_with(PROFILE_VAR, "")).unwrap().as_str(),
            "default"
        );
        assert_eq!(profile(None, &no_env).unwrap().as_str(), "default");
    }

    #[test]
    fn invalid_profile_environment_is_a_usage_error() {
        let error = profile(None, &env_with(PROFILE_VAR, "Bad")).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Usage);
        assert!(error.to_string().starts_with(PROFILE_VAR), "{error}");
    }

    #[test]
    fn output_flag_wins_over_environment() {
        let format =
            explicit_output(Some(OutputFormat::Json), &env_with(OUTPUT_VAR, "yaml")).unwrap();
        assert_eq!(format, Some(OutputFormat::Json));
    }

    #[test]
    fn output_from_environment() {
        let env = env_with(OUTPUT_VAR, "jsonc");
        assert_eq!(
            explicit_output(None, &env).unwrap(),
            Some(OutputFormat::Jsonc)
        );
        assert_eq!(
            explicit_output(None, &env_with(OUTPUT_VAR, "")).unwrap(),
            None
        );
        assert_eq!(explicit_output(None, &no_env).unwrap(), None);
    }

    #[test]
    fn invalid_output_environment_is_a_usage_error() {
        for value in ["xml", "JSON"] {
            let error = explicit_output(None, &env_with(OUTPUT_VAR, value)).unwrap_err();
            assert_eq!(error.status(), ExitStatus::Usage, "{value}");
        }
    }
}
