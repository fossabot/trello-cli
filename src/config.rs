//! Profile configuration stored in `config.toml`.
//!
//! Locations (SPECIFICATION.md, "Profiles and credential resolution"):
//! - Windows: `%APPDATA%/trello/config.toml`
//! - macOS: `~/Library/Application Support/trello/config.toml`
//! - Linux and other Unix: `${XDG_CONFIG_HOME:-~/.config}/trello/config.toml`

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{CliError, Result};
use crate::output::OutputFormat;
use crate::profile_name::ProfileName;

/// Settings for one `[profiles.<name>]` table.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfileConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<OutputFormat>,
    /// Whether the CLI stored a token for this profile in the OS credential store.
    #[serde(default)]
    pub token_stored: bool,
    /// Keys this version does not know, kept so a rewrite does not drop them.
    #[serde(flatten)]
    pub other: toml::Table,
}

/// The whole configuration file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub profiles: BTreeMap<String, ProfileConfig>,
    /// Top-level keys this version does not know.
    #[serde(flatten)]
    pub other: toml::Table,
}

impl Config {
    pub fn profile(&self, name: &ProfileName) -> Option<&ProfileConfig> {
        self.profiles.get(name.as_str())
    }

    /// Check that every stored profile name is valid.
    fn validate(&self) -> std::result::Result<(), String> {
        match self
            .profiles
            .keys()
            .find(|name| name.parse::<ProfileName>().is_err())
        {
            Some(name) => Err(format!("invalid profile name {name:?}")),
            None => Ok(()),
        }
    }
}

/// Reads and atomically writes the configuration file.
#[derive(Debug, Clone)]
pub struct ConfigStore {
    path: PathBuf,
}

impl ConfigStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// The store at the platform's default location.
    pub fn from_environment() -> Result<Self> {
        let path = default_path(Platform::current(), |name| std::env::var_os(name))?;
        Ok(Self::new(path))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Load the configuration. A missing file is an empty configuration.
    pub fn load(&self) -> Result<Config> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(error) => {
                return Err(CliError::local(format!(
                    "cannot read config file {}",
                    self.path.display()
                ))
                .with_source(error));
            }
        };
        let config: Config = toml::from_str(&text).map_err(|error| {
            CliError::local(format!("corrupt config file {}", self.path.display()))
                .with_source(error)
        })?;
        config.validate().map_err(|reason| {
            CliError::local(format!(
                "corrupt config file {}: {reason}",
                self.path.display()
            ))
        })?;
        Ok(config)
    }

    /// Replace the file atomically. On failure the previous file is untouched.
    pub fn save(&self, config: &Config) -> Result<()> {
        let text = toml::to_string_pretty(config)
            .map_err(|error| CliError::local("cannot encode config").with_source(error))?;
        let write_error = |error: io::Error| {
            CliError::local(format!("cannot write config file {}", self.path.display()))
                .with_source(error)
        };
        let dir = self
            .path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(dir).map_err(write_error)?;
        // The staged file is created with owner-only permissions on Unix and is
        // removed automatically if any step before `persist` fails.
        let mut staged = tempfile::Builder::new()
            .prefix(".config.toml.")
            .tempfile_in(dir)
            .map_err(write_error)?;
        staged.write_all(text.as_bytes()).map_err(write_error)?;
        staged.as_file().sync_all().map_err(write_error)?;
        staged
            .persist(&self.path)
            .map_err(|error| write_error(error.error))?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    MacOs,
    Unix,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Unix
        }
    }
}

/// The current user's home directory: `USERPROFILE` on Windows and `HOME`
/// elsewhere, then the OS user-profile lookup. Exit 1 if neither resolves.
pub fn home_dir(platform: Platform, env: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf> {
    let var = if platform == Platform::Windows {
        "USERPROFILE"
    } else {
        "HOME"
    };
    env(var)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(std::env::home_dir)
        .ok_or_else(|| CliError::local("cannot locate the home directory"))
}

/// Compute the config path for `platform`, reading environment variables
/// through `env` so the rules can be tested for every platform.
pub fn default_path(platform: Platform, env: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf> {
    let non_empty = |name: &str| {
        env(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let home = || {
        home_dir(platform, &env).map_err(|_| {
            CliError::local("cannot locate the config directory: the home directory is unknown")
        })
    };
    let base = match platform {
        Platform::Windows => match non_empty("APPDATA") {
            Some(appdata) => appdata,
            None => home()?.join("AppData").join("Roaming"),
        },
        Platform::MacOs => home()?.join("Library").join("Application Support"),
        // XDG requires an absolute path, which on Unix means a leading `/`.
        // `has_root` checks exactly that on every host; `is_absolute` would
        // also demand a drive prefix when this logic runs on Windows.
        Platform::Unix => match non_empty("XDG_CONFIG_HOME").filter(|path| path.has_root()) {
            Some(xdg) => xdg,
            None => home()?.join(".config"),
        },
    };
    Ok(base.join("trello").join("config.toml"))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn env_of(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let map: HashMap<String, OsString> = vars
            .iter()
            .map(|(key, value)| (key.to_string(), OsString::from(value)))
            .collect();
        move |name| map.get(name).cloned()
    }

    fn store_in(dir: &tempfile::TempDir) -> ConfigStore {
        ConfigStore::new(dir.path().join("trello").join("config.toml"))
    }

    #[test]
    fn windows_uses_appdata() {
        let path = default_path(Platform::Windows, env_of(&[("APPDATA", "/appdata")])).unwrap();
        assert_eq!(path, Path::new("/appdata/trello/config.toml"));
    }

    #[test]
    fn macos_uses_application_support() {
        let path = default_path(Platform::MacOs, env_of(&[("HOME", "/home/u")])).unwrap();
        assert_eq!(
            path,
            Path::new("/home/u/Library/Application Support/trello/config.toml")
        );
    }

    #[test]
    fn unix_prefers_absolute_xdg_config_home() {
        let env = env_of(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "/xdg")]);
        let path = default_path(Platform::Unix, env).unwrap();
        assert_eq!(path, Path::new("/xdg/trello/config.toml"));
    }

    #[test]
    fn unix_ignores_empty_or_relative_xdg_config_home() {
        for xdg in ["", "relative/dir"] {
            let env = env_of(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", xdg)]);
            let path = default_path(Platform::Unix, env).unwrap();
            assert_eq!(
                path,
                Path::new("/home/u/.config/trello/config.toml"),
                "{xdg:?}"
            );
        }
    }

    #[test]
    fn missing_file_loads_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(store_in(&dir).load().unwrap(), Config::default());
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        let mut config = Config::default();
        config.profiles.insert(
            "work".into(),
            ProfileConfig {
                api_key: Some("key".into()),
                output: Some(OutputFormat::Yaml),
                ..ProfileConfig::default()
            },
        );
        store.save(&config).unwrap();
        assert_eq!(store.load().unwrap(), config);

        let text = fs::read_to_string(store.path()).unwrap();
        assert!(text.contains("[profiles.work]"), "{text}");
        assert!(text.contains("token_stored = false"), "{text}");
    }

    #[test]
    fn unknown_keys_survive_a_rewrite() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        fs::create_dir_all(store.path().parent().unwrap()).unwrap();
        fs::write(
            store.path(),
            "future = 1\n[profiles.default]\napi_key = \"k\"\nlater = \"x\"\n",
        )
        .unwrap();
        let mut config = store.load().unwrap();
        config.profiles.get_mut("default").unwrap().output = Some(OutputFormat::Json);
        store.save(&config).unwrap();

        let reloaded = store.load().unwrap();
        assert_eq!(reloaded.other.get("future"), Some(&toml::Value::Integer(1)));
        let profile = &reloaded.profiles["default"];
        assert_eq!(profile.other.get("later"), Some(&toml::Value::from("x")));
        assert_eq!(profile.output, Some(OutputFormat::Json));
    }

    #[test]
    fn corrupt_file_is_a_local_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        fs::create_dir_all(store.path().parent().unwrap()).unwrap();
        for text in [
            "not toml [",
            "[profiles.default]\noutput = \"xml\"\n",
            "[profiles.default]\ntoken_stored = \"yes\"\n",
            "[profiles.\"Bad Name\"]\n",
        ] {
            fs::write(store.path(), text).unwrap();
            let error = store.load().unwrap_err();
            assert_eq!(error.status(), crate::error::ExitStatus::Local, "{text}");
            assert!(error.to_string().contains("corrupt config"), "{error}");
        }
    }

    #[test]
    fn failed_save_preserves_previous_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        store.save(&Config::default()).unwrap();
        let before = fs::read(store.path()).unwrap();

        // Saving to a path whose parent is a regular file must fail without
        // touching the existing config.
        let blocked = ConfigStore::new(store.path().join("config.toml"));
        let error = blocked.save(&Config::default()).unwrap_err();
        assert_eq!(error.status(), crate::error::ExitStatus::Local);
        assert_eq!(fs::read(store.path()).unwrap(), before);
    }
}
