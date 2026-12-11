//! Validated profile names.

use std::fmt;
use std::str::FromStr;

use crate::error::CliError;

pub const DEFAULT_PROFILE: &str = "default";
const MAX_LEN: usize = 64;

/// A profile name matching `^[a-z0-9][a-z0-9_-]{0,63}$`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProfileName(String);

impl ProfileName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for ProfileName {
    fn default() -> Self {
        Self(DEFAULT_PROFILE.to_owned())
    }
}

impl FromStr for ProfileName {
    type Err = CliError;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        let mut chars = name.chars();
        let valid_first = chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        let valid_rest =
            chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
        if valid_first && valid_rest && name.len() <= MAX_LEN {
            Ok(Self(name.to_owned()))
        } else {
            Err(CliError::usage(format!(
                "invalid profile name {name:?}: use 1-64 characters from a-z, 0-9, '_' and '-', starting with a letter or digit"
            )))
        }
    }
}

impl fmt::Display for ProfileName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// clap value parser for `--profile` and `TRELLO_PROFILE`.
pub fn parse(value: &str) -> Result<ProfileName, String> {
    value.parse().map_err(|error: CliError| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_names() {
        for name in ["default", "a", "0", "work-2", "ci_bot", &"a".repeat(64)] {
            assert_eq!(name.parse::<ProfileName>().unwrap().as_str(), name);
        }
    }

    #[test]
    fn rejects_invalid_names() {
        for name in [
            "",
            "-lead",
            "_lead",
            "Upper",
            "has space",
            "dot.name",
            "naïve",
            &"a".repeat(65),
        ] {
            let error = name.parse::<ProfileName>().unwrap_err();
            assert_eq!(error.status(), crate::error::ExitStatus::Usage, "{name:?}");
        }
    }

    #[test]
    fn default_is_named_default() {
        assert_eq!(ProfileName::default().as_str(), "default");
    }
}
