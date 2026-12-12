//! `trello auth login | token | status | logout` (SPECIFICATION.md, "Auth
//! operations").
//!
//! Browser consent is delivered by the `feat/auth-browser` branch; this
//! module implements token sign-in and the shared save, status, and logout
//! rules it builds on.

use std::ffi::OsString;

use serde::Serialize;

use crate::cli::{LoginArgs, LoginMethod, TokenArgs};
use crate::config::{Config, ConfigStore, ProfileConfig};
use crate::console::{Console, TokenInput, read_token};
use crate::credentials::{
    self, API_TOKEN_VAR, CredentialStore, Source, missing_key, resolve_key, resolve_token,
};
use crate::error::{CliError, ExitStatus, Result};
use crate::http::{ApiRequest, Credentials, HttpClient, Secret};
use crate::inventory::Method;
use crate::profile_name::ProfileName;

/// What the auth commands work with. `http` builds the client only when a
/// command calls Trello.
pub struct AuthContext<'a> {
    pub config_store: &'a ConfigStore,
    pub config: &'a Config,
    pub profile: &'a ProfileName,
    pub env: &'a dyn Fn(&str) -> Option<OsString>,
    pub secrets: &'a dyn CredentialStore,
    pub http: &'a dyn Fn() -> Result<HttpClient>,
    pub no_input: bool,
}

impl AuthContext<'_> {
    fn profile_config(&self) -> Option<&ProfileConfig> {
        self.config.profile(self.profile)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SignInMethod {
    Browser,
    Token,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SaveStatus {
    Saved,
}

/// Result of `auth login` and `auth token`.
#[derive(Debug, Serialize)]
pub struct LoginResult {
    pub profile: String,
    pub method: SignInMethod,
    pub status: SaveStatus,
    pub member_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Missing,
    Present,
    Verified,
}

/// Result of `auth status`.
#[derive(Debug, Serialize)]
pub struct StatusResult {
    pub profile: String,
    pub key_source: Source,
    pub token_source: Source,
    pub state: State,
}

/// Result of `auth logout`.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct LogoutResult {
    pub profile: String,
    pub removed: bool,
    pub revoked: bool,
}

/// `auth login`: browser consent by default, token sign-in with
/// `--method token` or `--token-stdin`.
pub fn login(
    context: &AuthContext<'_>,
    console: &mut dyn Console,
    args: &LoginArgs,
) -> Result<LoginResult> {
    let method = match (args.method, args.token_stdin) {
        (Some(LoginMethod::Browser), true) => {
            return Err(CliError::usage(
                "--token-stdin selects token sign-in and conflicts with --method browser",
            ));
        }
        (Some(method), _) => method,
        (None, true) => LoginMethod::Token,
        (None, false) => LoginMethod::Browser,
    };
    // The key is checked before any prompt, stdin read, or browser launch.
    let key = effective_key(context)?;
    match method {
        LoginMethod::Browser => Err(CliError::usage(
            "browser sign-in is not available in this build",
        )
        .with_note("use `trello auth login --method token` or `trello auth token --token-stdin`")),
        LoginMethod::Token => {
            let input = if args.token_stdin {
                TokenInput::Stdin
            } else {
                TokenInput::Prompt
            };
            let token = read_token(console, &input, context.no_input)?;
            save(context, key, token, SignInMethod::Token)
        }
    }
}

/// `auth token`: validate and save an existing token.
pub fn token(
    context: &AuthContext<'_>,
    console: &mut dyn Console,
    args: &TokenArgs,
) -> Result<LoginResult> {
    let key = effective_key(context)?;
    let input = match &args.token {
        Some(token) => TokenInput::Argument(token.clone()),
        None => TokenInput::Stdin,
    };
    let token = read_token(console, &input, context.no_input)?;
    save(context, key, token, SignInMethod::Token)
}

fn effective_key(context: &AuthContext<'_>) -> Result<Secret> {
    resolve_key(context.env, context.profile_config())?
        .value
        .ok_or_else(missing_key)
}

/// Validate `token` with `key`, then store the token and record the key on
/// the profile. If either write fails, the previous credentials remain.
fn save(
    context: &AuthContext<'_>,
    key: Secret,
    token: Secret,
    method: SignInMethod,
) -> Result<LoginResult> {
    // The explicit token is used here even when an environment token is set.
    let credentials = Credentials {
        api_key: key,
        token,
    };
    let member_id = validate(&(context.http)()?, &credentials)?;

    let existing = context.profile_config().cloned().unwrap_or_default();
    let previous = if existing.token_stored {
        context.secrets.get(context.profile)?
    } else {
        None
    };
    context.secrets.set(context.profile, &credentials.token)?;

    let mut config = context.config.clone();
    config.profiles.insert(
        context.profile.to_string(),
        ProfileConfig {
            api_key: Some(credentials.api_key.expose().to_owned()),
            token_stored: true,
            ..existing
        },
    );
    if let Err(error) = context.config_store.save(&config) {
        let restored = match &previous {
            Some(token) => context.secrets.set(context.profile, token),
            None => context.secrets.delete(context.profile).map(drop),
        };
        return Err(match restored {
            Ok(()) => error,
            Err(_) => error.with_note(
                "the new token could not be removed from the credential store; run `trello auth logout`",
            ),
        });
    }
    Ok(LoginResult {
        profile: context.profile.to_string(),
        method,
        status: SaveStatus::Saved,
        member_id,
    })
}

/// Check credentials with `GET /1/members/me` and return the member ID.
/// Rejected credentials exit 3.
fn validate(client: &HttpClient, credentials: &Credentials) -> Result<String> {
    let request = ApiRequest::new(Method::Get, "/1/members/{id}", &["me"])?.query("fields", "id");
    let member = client.send(&request, Some(credentials))?.decode()?;
    member
        .get("id")
        .and_then(|id| id.as_str())
        .map(str::to_owned)
        .ok_or_else(|| {
            CliError::new(
                ExitStatus::Api,
                "Trello's response for the current member has no id",
            )
        })
}

/// `auth status`: report credential sources; with `--check`, validate them.
pub fn status(context: &AuthContext<'_>, check: bool) -> Result<StatusResult> {
    let key = resolve_key(context.env, context.profile_config())?;
    let token = resolve_token(
        context.env,
        context.profile,
        context.profile_config(),
        context.secrets,
    )?;
    let mut state = match (&key.value, &token.value) {
        (Some(_), Some(_)) => State::Present,
        _ => State::Missing,
    };
    if check {
        let credentials = match (key.value.clone(), token.value.clone()) {
            (Some(api_key), Some(token)) => Credentials { api_key, token },
            (None, _) => return Err(missing_key()),
            (_, None) => {
                return Err(CliError::new(ExitStatus::Auth, "missing Trello token")
                    .with_note(format!("run `trello auth login` or set {API_TOKEN_VAR}")));
            }
        };
        validate(&(context.http)()?, &credentials)?;
        state = State::Verified;
    }
    Ok(StatusResult {
        profile: context.profile.to_string(),
        key_source: key.source,
        token_source: token.source,
        state,
    })
}

/// `auth logout`: remove the profile's stored token, revoking it first with
/// `--revoke`. Environment credentials are never touched or revoked.
pub fn logout(context: &AuthContext<'_>, revoke: bool) -> Result<LogoutResult> {
    let profile = context.profile.to_string();
    let Some(existing) = context.profile_config().filter(|p| p.token_stored) else {
        return Ok(LogoutResult {
            profile,
            removed: false,
            revoked: false,
        });
    };
    let stored = context.secrets.get(context.profile)?;
    let mut revoked = false;
    if let (true, Some(token)) = (revoke, &stored) {
        let api_key = existing
            .api_key
            .clone()
            .filter(|key| !key.is_empty())
            .ok_or_else(|| {
                missing_key().with_note(
                    "revocation uses the profile's own API key; the stored token was kept",
                )
            })?;
        let credentials = Credentials {
            api_key: Secret::new(api_key),
            token: token.clone(),
        };
        let request = ApiRequest::new(Method::Delete, "/1/tokens/{token}", &[token.expose()])?;
        (context.http)()?
            .send(&request, Some(&credentials))
            .map_err(|error| error.with_note("the stored token was kept"))?;
        revoked = true;
    }
    let removed = match stored {
        Some(_) => context.secrets.delete(context.profile)?,
        None => false,
    };
    let mut config = context.config.clone();
    if let Some(entry) = config.profiles.get_mut(context.profile.as_str()) {
        entry.token_stored = false;
    }
    context.config_store.save(&config)?;
    Ok(LogoutResult {
        profile,
        removed,
        revoked,
    })
}

/// The credentials an API command uses: environment first, then the
/// selected profile. Missing credentials exit 3.
pub fn api_credentials(context: &AuthContext<'_>) -> Result<Credentials> {
    credentials::require(
        context.env,
        context.profile,
        context.profile_config(),
        context.secrets,
    )
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
