//! Credential storage and resolution (SPECIFICATION.md, "Profiles and
//! credential resolution").
//!
//! - The API key comes from `TRELLO_API_KEY`, then the selected profile.
//! - The token comes from `TRELLO_API_TOKEN`, then `TRELLO_TOKEN`, then the
//!   OS credential store under the profile name. The store is consulted only
//!   when the profile records `token_stored = true`, so a complete
//!   environment pair never touches it.
//! - An empty environment variable counts as missing.
//! - Tokens are never written anywhere but the OS credential store.

use std::ffi::OsString;

use serde::Serialize;

use crate::config::ProfileConfig;
use crate::error::{CliError, ExitStatus, Result};
use crate::http::{Credentials, Secret};
use crate::profile_name::ProfileName;

pub const API_KEY_VAR: &str = "TRELLO_API_KEY";
pub const API_TOKEN_VAR: &str = "TRELLO_API_TOKEN";
pub const TOKEN_ALIAS_VAR: &str = "TRELLO_TOKEN";

/// Service name the CLI's tokens are stored under in the OS credential store.
pub const KEYRING_SERVICE: &str = "trello-cli";

/// Where a credential came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Env,
    /// The selected profile: its `api_key`, or its token in the credential store.
    Profile,
    Missing,
}

/// The OS credential store, or a stand-in for tests.
pub trait CredentialStore {
    /// The stored token for `profile`, or `None` if there is none.
    fn get(&self, profile: &ProfileName) -> Result<Option<Secret>>;
    fn set(&self, profile: &ProfileName, token: &Secret) -> Result<()>;
    /// Remove the stored token. Returns whether one existed.
    fn delete(&self, profile: &ProfileName) -> Result<bool>;
}

/// Windows Credential Manager, macOS Keychain, or Linux Secret Service.
#[derive(Debug, Default, Clone, Copy)]
pub struct KeyringStore;

impl KeyringStore {
    fn entry(profile: &ProfileName) -> Result<keyring::Entry> {
        keyring::Entry::new(KEYRING_SERVICE, profile.as_str()).map_err(store_error)
    }
}

impl CredentialStore for KeyringStore {
    fn get(&self, profile: &ProfileName) -> Result<Option<Secret>> {
        match Self::entry(profile)?.get_password() {
            Ok(token) => Ok(Some(Secret::new(token))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(store_error(error)),
        }
    }

    fn set(&self, profile: &ProfileName, token: &Secret) -> Result<()> {
        Self::entry(profile)?
            .set_password(token.expose())
            .map_err(store_error)
    }

    fn delete(&self, profile: &ProfileName) -> Result<bool> {
        match Self::entry(profile)?.delete_credential() {
            Ok(()) => Ok(true),
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(error) => Err(store_error(error)),
        }
    }
}

/// A credential-store failure: exit 1, with the headless alternative.
pub fn store_error(error: impl std::error::Error + Send + Sync + 'static) -> CliError {
    CliError::local("the OS credential store is unavailable")
        .with_source(error)
        .with_note(format!(
            "set {API_KEY_VAR} and {API_TOKEN_VAR} to run without the credential store; \
             tokens are never stored in plain text"
        ))
}

/// One resolved credential.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub value: Option<Secret>,
    pub source: Source,
}

impl Resolved {
    fn found(value: String, source: Source) -> Self {
        Self {
            value: Some(Secret::new(value)),
            source,
        }
    }

    fn missing() -> Self {
        Self {
            value: None,
            source: Source::Missing,
        }
    }
}

/// Read a non-empty environment variable. A value that is not UTF-8 cannot
/// be a Trello credential, so it is a usage error.
fn env_value(env: &dyn Fn(&str) -> Option<OsString>, name: &str) -> Result<Option<String>> {
    match env(name) {
        Some(value) if !value.is_empty() => value
            .into_string()
            .map(Some)
            .map_err(|_| CliError::usage(format!("{name} is not valid UTF-8"))),
        _ => Ok(None),
    }
}

/// The effective API key.
pub fn resolve_key(
    env: &dyn Fn(&str) -> Option<OsString>,
    profile: Option<&ProfileConfig>,
) -> Result<Resolved> {
    if let Some(key) = env_value(env, API_KEY_VAR)? {
        return Ok(Resolved::found(key, Source::Env));
    }
    Ok(match profile.and_then(|p| p.api_key.clone()) {
        Some(key) if !key.is_empty() => Resolved::found(key, Source::Profile),
        _ => Resolved::missing(),
    })
}

/// The environment variable that supplies the token, if one is set.
pub fn token_env(env: &dyn Fn(&str) -> Option<OsString>) -> Result<Option<&'static str>> {
    for var in [API_TOKEN_VAR, TOKEN_ALIAS_VAR] {
        if env_value(env, var)?.is_some() {
            return Ok(Some(var));
        }
    }
    Ok(None)
}

/// The effective token. The credential store is read only when no
/// environment token is set and the profile records a stored token.
pub fn resolve_token(
    env: &dyn Fn(&str) -> Option<OsString>,
    name: &ProfileName,
    profile: Option<&ProfileConfig>,
    store: &dyn CredentialStore,
) -> Result<Resolved> {
    for var in [API_TOKEN_VAR, TOKEN_ALIAS_VAR] {
        if let Some(token) = env_value(env, var)? {
            return Ok(Resolved::found(token, Source::Env));
        }
    }
    if !profile.is_some_and(|p| p.token_stored) {
        return Ok(Resolved::missing());
    }
    Ok(match store.get(name)? {
        Some(token) if !token.expose().is_empty() => Resolved {
            value: Some(token),
            source: Source::Profile,
        },
        _ => Resolved::missing(),
    })
}

/// The effective key and token for an API request. Missing credentials exit 3.
pub fn require(
    env: &dyn Fn(&str) -> Option<OsString>,
    name: &ProfileName,
    profile: Option<&ProfileConfig>,
    store: &dyn CredentialStore,
) -> Result<Credentials> {
    let key = resolve_key(env, profile)?.value.ok_or_else(missing_key)?;
    let token = resolve_token(env, name, profile, store)?
        .value
        .ok_or_else(|| {
            CliError::new(ExitStatus::Auth, "missing Trello token")
                .with_note(format!("run `trello auth login` or set {API_TOKEN_VAR}"))
        })?;
    Ok(Credentials {
        api_key: key,
        token,
    })
}

/// The error for a missing API key (exit 3).
pub fn missing_key() -> CliError {
    CliError::new(ExitStatus::Auth, "missing Trello API key").with_note(format!(
        "run `trello profile set --api-key <key>` or set {API_KEY_VAR}"
    ))
}

#[cfg(test)]
pub mod memory {
    //! An in-memory credential store with injectable failures.

    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    use super::*;

    #[derive(Debug, Default)]
    pub struct MemoryStore {
        pub tokens: RefCell<BTreeMap<String, String>>,
        /// Fail every operation, as an unavailable store does.
        pub unavailable: Cell<bool>,
        /// Fail `set` only.
        pub fail_set: Cell<bool>,
        /// Fail `delete` only.
        pub fail_delete: Cell<bool>,
        /// Number of operations performed.
        pub calls: Cell<usize>,
    }

    impl MemoryStore {
        pub fn with(profile: &str, token: &str) -> Self {
            let store = Self::default();
            store
                .tokens
                .borrow_mut()
                .insert(profile.to_owned(), token.to_owned());
            store
        }

        pub fn token(&self, profile: &str) -> Option<String> {
            self.tokens.borrow().get(profile).cloned()
        }

        fn check(&self, fail: bool) -> Result<()> {
            self.calls.set(self.calls.get() + 1);
            if self.unavailable.get() || fail {
                return Err(store_error(std::io::Error::other("store locked")));
            }
            Ok(())
        }
    }

    impl CredentialStore for MemoryStore {
        fn get(&self, profile: &ProfileName) -> Result<Option<Secret>> {
            self.check(false)?;
            Ok(self.token(profile.as_str()).map(Secret::new))
        }

        fn set(&self, profile: &ProfileName, token: &Secret) -> Result<()> {
            self.check(self.fail_set.get())?;
            self.tokens
                .borrow_mut()
                .insert(profile.to_string(), token.expose().to_owned());
            Ok(())
        }

        fn delete(&self, profile: &ProfileName) -> Result<bool> {
            self.check(self.fail_delete.get())?;
            Ok(self.tokens.borrow_mut().remove(profile.as_str()).is_some())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::memory::MemoryStore;
    use super::*;

    fn env_of(vars: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    fn default() -> ProfileName {
        ProfileName::default()
    }

    fn profile(key: Option<&str>, token_stored: bool) -> ProfileConfig {
        ProfileConfig {
            api_key: key.map(str::to_owned),
            token_stored,
            ..ProfileConfig::default()
        }
    }

    #[test]
    fn key_prefers_environment_then_profile() {
        let stored = profile(Some("profile-key"), false);
        let env = resolve_key(&env_of(&[(API_KEY_VAR, "env-key")]), Some(&stored)).unwrap();
        assert_eq!(
            (env.value.unwrap().expose(), env.source),
            ("env-key", Source::Env)
        );
        let from_profile = resolve_key(&env_of(&[(API_KEY_VAR, "")]), Some(&stored)).unwrap();
        assert_eq!(from_profile.source, Source::Profile);
        assert_eq!(
            resolve_key(&env_of(&[]), None).unwrap().source,
            Source::Missing
        );
    }

    #[test]
    fn token_prefers_api_token_then_alias_then_store() {
        let store = MemoryStore::with("default", "stored");
        let stored = profile(None, true);
        let token = |vars| {
            let resolved = resolve_token(&env_of(vars), &default(), Some(&stored), &store).unwrap();
            (
                resolved.value.map(|v| v.expose().to_owned()),
                resolved.source,
            )
        };
        assert_eq!(
            token(&[(API_TOKEN_VAR, "primary"), (TOKEN_ALIAS_VAR, "alias")]),
            (Some("primary".into()), Source::Env)
        );
        assert_eq!(
            token(&[(API_TOKEN_VAR, ""), (TOKEN_ALIAS_VAR, "alias")]),
            (Some("alias".into()), Source::Env)
        );
        assert_eq!(
            token(&[(TOKEN_ALIAS_VAR, "")]),
            (Some("stored".into()), Source::Profile)
        );
    }

    #[test]
    fn environment_token_never_touches_the_store() {
        let store = MemoryStore::default();
        store.unavailable.set(true);
        let stored = profile(Some("k"), true);
        let env = env_of(&[(API_TOKEN_VAR, "t")]);
        let credentials = require(&env, &default(), Some(&stored), &store).unwrap();
        assert_eq!(credentials.token.expose(), "t");
        assert_eq!(store.calls.get(), 0);
    }

    #[test]
    fn store_is_skipped_unless_a_token_is_recorded() {
        let store = MemoryStore::with("default", "orphan");
        let resolved = resolve_token(
            &env_of(&[]),
            &default(),
            Some(&profile(None, false)),
            &store,
        )
        .unwrap();
        assert_eq!(resolved.source, Source::Missing);
        assert_eq!(store.calls.get(), 0);
    }

    #[test]
    fn recorded_token_missing_from_the_store_is_missing() {
        let store = MemoryStore::default();
        let resolved =
            resolve_token(&env_of(&[]), &default(), Some(&profile(None, true)), &store).unwrap();
        assert_eq!(resolved.source, Source::Missing);
    }

    #[test]
    fn unavailable_store_exits_1_and_explains_environment_credentials() {
        let store = MemoryStore::default();
        store.unavailable.set(true);
        let error = resolve_token(&env_of(&[]), &default(), Some(&profile(None, true)), &store)
            .unwrap_err();
        assert_eq!(error.status(), ExitStatus::Local);
        let message = error.to_string();
        assert!(
            message.contains(API_TOKEN_VAR) && message.contains("plain text"),
            "{message}"
        );
    }

    #[test]
    fn missing_credentials_exit_3() {
        let store = MemoryStore::default();
        let no_key =
            require(&env_of(&[(API_TOKEN_VAR, "t")]), &default(), None, &store).unwrap_err();
        assert_eq!(no_key.status(), ExitStatus::Auth);
        assert!(
            no_key.to_string().contains("trello profile set --api-key"),
            "{no_key}"
        );
        let no_token =
            require(&env_of(&[(API_KEY_VAR, "k")]), &default(), None, &store).unwrap_err();
        assert_eq!(no_token.status(), ExitStatus::Auth);
        assert!(
            no_token.to_string().contains("trello auth login"),
            "{no_token}"
        );
    }
}
