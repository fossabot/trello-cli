//! `trello profile set` and `trello profile list`.

use serde::Serialize;

use crate::cli::ProfileSetArgs;
use crate::config::{Config, ConfigStore};
use crate::error::{CliError, Result};
use crate::profile_name::ProfileName;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ProfileStatus {
    Saved,
    Unchanged,
}

/// Result of `profile set`.
#[derive(Debug, Serialize)]
pub struct ProfileSetResult {
    pub profile: String,
    pub status: ProfileStatus,
}

/// One entry of `profile list`.
#[derive(Debug, Serialize, PartialEq)]
pub struct ProfileListEntry {
    pub profile: String,
    pub api_key_configured: bool,
    pub output: Option<String>,
}

/// Apply `args` to the selected profile. Returns `unchanged` without writing
/// when the profile already holds the requested settings.
pub fn set(
    store: &ConfigStore,
    config: &Config,
    name: &ProfileName,
    args: &ProfileSetArgs,
) -> Result<ProfileSetResult> {
    if args.api_key.as_deref() == Some("") {
        return Err(CliError::usage("--api-key must not be empty"));
    }
    let existing = config.profile(name);
    let mut profile = existing.cloned().unwrap_or_default();
    if let Some(key) = &args.api_key {
        profile.api_key = Some(key.clone());
    }
    if let Some(format) = args.default_output {
        profile.output = Some(format);
    }
    if args.clear_default_output {
        profile.output = None;
    }

    let status = if existing == Some(&profile) {
        ProfileStatus::Unchanged
    } else {
        let mut updated = config.clone();
        updated.profiles.insert(name.to_string(), profile);
        store.save(&updated)?;
        ProfileStatus::Saved
    };
    Ok(ProfileSetResult {
        profile: name.to_string(),
        status,
    })
}

/// All profiles, sorted by name.
pub fn list(config: &Config) -> Vec<ProfileListEntry> {
    // `profiles` is a BTreeMap, so iteration is already sorted by name.
    config
        .profiles
        .iter()
        .map(|(name, profile)| ProfileListEntry {
            profile: name.clone(),
            api_key_configured: profile
                .api_key
                .as_deref()
                .is_some_and(|key| !key.is_empty()),
            output: profile.output.map(|format| format.name().to_owned()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProfileConfig;
    use crate::output::OutputFormat;

    fn args(
        api_key: Option<&str>,
        default_output: Option<OutputFormat>,
        clear: bool,
    ) -> ProfileSetArgs {
        ProfileSetArgs {
            api_key: api_key.map(str::to_owned),
            default_output,
            clear_default_output: clear,
        }
    }

    fn fixture() -> (tempfile::TempDir, ConfigStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("config.toml"));
        (dir, store)
    }

    fn work() -> ProfileName {
        "work".parse().unwrap()
    }

    #[test]
    fn set_creates_a_profile() {
        let (_dir, store) = fixture();
        let result = set(
            &store,
            &Config::default(),
            &work(),
            &args(Some("k"), None, false),
        )
        .unwrap();
        assert_eq!(result.status, ProfileStatus::Saved);
        assert_eq!(result.profile, "work");
        let saved = store.load().unwrap();
        assert_eq!(saved.profiles["work"].api_key.as_deref(), Some("k"));
        assert!(!saved.profiles["work"].token_stored);
    }

    #[test]
    fn identical_set_is_unchanged_and_does_not_write() {
        let (_dir, store) = fixture();
        let mut config = Config::default();
        config.profiles.insert(
            "work".into(),
            ProfileConfig {
                api_key: Some("k".into()),
                output: Some(OutputFormat::Json),
                ..ProfileConfig::default()
            },
        );
        let result = set(
            &store,
            &config,
            &work(),
            &args(Some("k"), Some(OutputFormat::Json), false),
        )
        .unwrap();
        assert_eq!(result.status, ProfileStatus::Unchanged);
        assert!(!store.path().exists(), "unchanged set must not write");
    }

    #[test]
    fn clear_default_output_removes_override_and_keeps_other_settings() {
        let (_dir, store) = fixture();
        let mut config = Config::default();
        config.profiles.insert(
            "work".into(),
            ProfileConfig {
                api_key: Some("k".into()),
                output: Some(OutputFormat::Yaml),
                token_stored: true,
                ..ProfileConfig::default()
            },
        );
        let result = set(&store, &config, &work(), &args(None, None, true)).unwrap();
        assert_eq!(result.status, ProfileStatus::Saved);
        let saved = &store.load().unwrap().profiles["work"];
        assert_eq!(saved.output, None);
        assert_eq!(saved.api_key.as_deref(), Some("k"));
        assert!(saved.token_stored);
    }

    #[test]
    fn set_leaves_other_profiles_alone() {
        let (_dir, store) = fixture();
        let mut config = Config::default();
        config.profiles.insert(
            "default".into(),
            ProfileConfig {
                api_key: Some("d".into()),
                ..ProfileConfig::default()
            },
        );
        set(&store, &config, &work(), &args(Some("k"), None, false)).unwrap();
        let saved = store.load().unwrap();
        assert_eq!(saved.profiles["default"].api_key.as_deref(), Some("d"));
    }

    #[test]
    fn empty_api_key_is_a_usage_error() {
        let (_dir, store) = fixture();
        let error = set(
            &store,
            &Config::default(),
            &work(),
            &args(Some(""), None, false),
        )
        .unwrap_err();
        assert_eq!(error.status(), crate::error::ExitStatus::Usage);
    }

    #[test]
    fn list_is_sorted_and_reports_settings() {
        let mut config = Config::default();
        config.profiles.insert(
            "zeta".into(),
            ProfileConfig {
                output: Some(OutputFormat::Tsv),
                ..ProfileConfig::default()
            },
        );
        config.profiles.insert(
            "alpha".into(),
            ProfileConfig {
                api_key: Some("k".into()),
                ..ProfileConfig::default()
            },
        );
        assert_eq!(
            list(&config),
            vec![
                ProfileListEntry {
                    profile: "alpha".into(),
                    api_key_configured: true,
                    output: None,
                },
                ProfileListEntry {
                    profile: "zeta".into(),
                    api_key_configured: false,
                    output: Some("tsv".into()),
                },
            ]
        );
    }
}
