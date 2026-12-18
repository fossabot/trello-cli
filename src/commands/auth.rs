//! `trello auth login | token | status | logout` (README.md, "Authentication
//! and profiles").
//!
//! Browser sign-in opens Trello's consent page, where the user approves
//! access and copies the token Trello shows; the CLI then reads it through a
//! hidden prompt. Both sign-in methods validate and save the token the same
//! way.

use std::ffi::OsString;

use serde::Serialize;

use url::Url;

use crate::cli::{Expiration, LoginArgs, LoginMethod, Scope, TokenArgs};
use crate::config::{Config, ConfigStore, ProfileConfig};
use crate::console::{Console, TokenInput, read_token, require_prompt};
use crate::credentials::{
    self, API_TOKEN_VAR, CredentialStore, Source, missing_key, resolve_key, resolve_token,
};
use crate::error::{CliError, ExitStatus, Result};
use crate::http::{ApiRequest, Credentials, HttpClient, Secret};
use crate::inventory::Method;
use crate::profile_name::ProfileName;

/// Trello's consent page for issuing a token.
pub const AUTHORIZE_URL: &str = "https://trello.com/1/authorize";
/// The application name Trello shows on the consent page.
pub const APP_NAME: &str = "Trello CLI";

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
    let method = login_method(args)?;
    // The key is checked before any prompt, stdin read, or browser launch.
    let key = effective_key(context)?;
    match method {
        LoginMethod::Browser => {
            // The token comes back through a prompt, so fail before opening
            // a browser that could not be used.
            require_prompt(
                console,
                context.no_input,
                "use `trello auth login --token-stdin` with a token you already have",
            )?;
            let url = consent_url(&key, &args.scope, args.expires.unwrap_or_default());
            let manual =
                format!("Open this URL, approve access, and paste the token Trello shows:\n{url}");
            if args.no_browser {
                console.notify(&manual);
            } else if console.open_browser(url.as_str()).is_ok() {
                console
                    .notify("Approve access in your browser, then paste the token Trello shows.");
            } else {
                console.notify(&format!("Could not open a browser. {manual}"));
            }
            let token = read_token(console, &TokenInput::Prompt, context.no_input)?;
            save(context, key, token, SignInMethod::Browser)
        }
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

/// The sign-in method `args` select. Conflicting options exit 2.
pub fn login_method(args: &LoginArgs) -> Result<LoginMethod> {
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
    if method == LoginMethod::Token && args.has_browser_options() {
        return Err(CliError::usage(
            "--scope, --expires, and --no-browser apply only to browser sign-in",
        ));
    }
    Ok(method)
}

/// The consent URL for `key`. Scopes default to `read`, are deduplicated, and
/// are listed in a fixed order.
pub fn consent_url(key: &Secret, scopes: &[Scope], expiration: Expiration) -> Url {
    let scope = scope_list(scopes);
    let mut url = Url::parse(AUTHORIZE_URL).expect("AUTHORIZE_URL is a valid URL");
    url.query_pairs_mut()
        .append_pair("expiration", expiration.name())
        .append_pair("name", APP_NAME)
        .append_pair("scope", &scope)
        .append_pair("response_type", "token")
        .append_pair("key", key.expose());
    url
}

/// The requested scopes as Trello takes them: `read` by default,
/// deduplicated, in a fixed order, and comma-separated.
pub fn scope_list(scopes: &[Scope]) -> String {
    let mut scopes = scopes.to_vec();
    if scopes.is_empty() {
        scopes.push(Scope::Read);
    }
    scopes.sort();
    scopes.dedup();
    let names: Vec<&str> = scopes.iter().map(|s| s.name()).collect();
    names.join(",")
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
