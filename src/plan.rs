//! Offline dry-run plans (SPECIFICATION.md, "Offline dry-run").
//!
//! A plan validates a command as far as local inputs allow and describes what
//! a live run would do. Plan builders take only what they may use: parsed
//! arguments, environment values, config metadata, and stdin for explicit
//! stdin options. They never receive an HTTP client, the credential store, a
//! browser, or the config writer, so a dry-run cannot call Trello, read or
//! write secrets, open a browser, or change files.
//!
//! Keys and tokens are redacted wherever they would appear.

use std::ffi::OsString;
use std::path::Path;

use clap::ArgMatches;
use serde::Serialize;

use crate::cli::{AuthCommand, LoginArgs, LoginMethod, ProfileCommand, ProfileSetArgs, TokenArgs};
use crate::commands::{auth, profile};
use crate::config::{Config, ProfileConfig};
use crate::console::{Console, TokenInput, read_token};
use crate::credentials::{self, API_KEY_VAR, API_TOKEN_VAR, Source};
use crate::error::Result;
use crate::http::{API_BASE, ApiRequest, REDACTED, Redactor};
use crate::inventory::Route;
use crate::profile_name::ProfileName;
use crate::transfer::{self, Destination};
use crate::{api, pagination};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanKind {
    Http,
    Auth,
    Profile,
    Skill,
}

/// The plan for a REST command.
#[derive(Debug, Serialize)]
pub struct HttpPlan {
    pub dry_run: bool,
    pub kind: PlanKind,
    pub command: String,
    pub steps: Vec<String>,
    pub method: String,
    /// The encoded path, with path secrets redacted.
    pub path: String,
    pub params: Vec<PlanParam>,
    pub body: Option<PlanBody>,
    pub auth_required: bool,
    pub pagination: Pagination,
    pub download: Option<String>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct PlanParam {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct PlanBody {
    /// `json` for a JSON body, `raw` for another media type.
    pub mode: String,
    pub media_type: Option<String>,
    /// Local files the body is read from; `-` is stdin.
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Pagination {
    Single,
    All,
}

/// The plan for an auth or profile command.
#[derive(Debug, Serialize)]
pub struct ActionPlan {
    pub dry_run: bool,
    pub kind: PlanKind,
    pub command: String,
    pub steps: Vec<String>,
    /// The selected profile, or null for `profile list`.
    pub profile: Option<String>,
    pub action: String,
}

/// What a plan may know about the environment and the selected profile.
pub struct Facts<'a> {
    pub env: &'a dyn Fn(&str) -> Option<OsString>,
    pub profile: &'a ProfileName,
    pub config: &'a Config,
    pub config_path: &'a Path,
    pub no_input: bool,
}

impl Facts<'_> {
    fn profile_config(&self) -> Option<&ProfileConfig> {
        self.config.profile(self.profile)
    }

    /// Redacts every key and token the plan could know without the
    /// credential store: environment values and the profile's API key.
    fn redactor(&self) -> Redactor {
        let mut secrets: Vec<String> = [API_KEY_VAR, API_TOKEN_VAR, credentials::TOKEN_ALIAS_VAR]
            .iter()
            .filter_map(|var| (self.env)(var))
            .filter_map(|value| value.into_string().ok())
            .collect();
        if let Some(key) = self.profile_config().and_then(|p| p.api_key.clone()) {
            secrets.push(key);
        }
        Redactor::new(secrets.iter().map(String::as_str))
    }

    fn profile_label(&self) -> String {
        format!("profile \"{}\"", self.profile)
    }

    /// Where the API key would come from, or the missing prerequisite.
    fn key_step(&self) -> Result<String> {
        let key = credentials::resolve_key(self.env, self.profile_config())?;
        Ok(match key.source {
            Source::Env => format!("Use the API key from {API_KEY_VAR}"),
            Source::Profile => format!("Use the API key saved in {}", self.profile_label()),
            Source::Missing => format!(
                "Missing API key: a live run exits 3; run `trello profile set --api-key <key>` or set {API_KEY_VAR}"
            ),
        })
    }

    /// Where the token would come from. The credential store is not read.
    fn token_step(&self) -> Result<String> {
        if let Some(var) = credentials::token_env(self.env)? {
            return Ok(format!("Use the token from {var}"));
        }
        Ok(if self.token_recorded() {
            format!(
                "Read the token for {} from the OS credential store (not read during dry-run)",
                self.profile_label()
            )
        } else {
            format!(
                "Missing token: a live run exits 3; run `trello auth login` or set {API_TOKEN_VAR}"
            )
        })
    }

    fn token_recorded(&self) -> bool {
        self.profile_config().is_some_and(|p| p.token_stored)
    }

    fn config_display(&self) -> String {
        self.config_path.display().to_string()
    }
}

/// The plan for a REST command. Arguments and local body inputs are
/// validated exactly as a live run validates them.
/// A body's plan mode and media type. A multipart boundary is random, so
/// the plan shows the media type without it.
fn body_mode(content_type: &str) -> (&'static str, &str) {
    let essence = content_type.split(';').next().unwrap_or_default().trim();
    if essence.eq_ignore_ascii_case(transfer::MULTIPART) {
        ("multipart", transfer::MULTIPART)
    } else if essence.eq_ignore_ascii_case("application/json") {
        ("json", content_type)
    } else {
        ("raw", content_type)
    }
}

pub fn http(
    facts: &Facts<'_>,
    route: &Route,
    matches: &ArgMatches,
    request: &ApiRequest,
) -> Result<HttpPlan> {
    let redactor = facts.redactor();
    let path = sanitized_path(route, request, &redactor);
    let params: Vec<PlanParam> = request
        .query_pairs()
        .iter()
        .map(|(name, value)| PlanParam {
            name: name.clone(),
            value: redactor.redact(value),
        })
        .collect();

    let mut steps = Vec::new();
    if route.auth.required {
        steps.push(facts.key_step()?);
        steps.push(facts.token_step()?);
    }
    if route.deprecated {
        steps.push(format!(
            "Warn that `trello {}` is deprecated by Trello",
            route.command
        ));
    }
    let paging = route
        .pagination
        .as_ref()
        .filter(|_| api::wants_all(matches));
    let mut target = format!("{API_BASE}{path}");
    if !request.query_pairs().is_empty() {
        let query: String = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(params.iter().map(|p| (&p.name, &p.value)))
            .finish();
        target = format!("{target}?{query}");
    }
    steps.push(format!("Send {} {target}", request.method()));
    let body = request.request_body().map(|body| {
        let (mode, media_type) = body_mode(&body.content_type);
        steps.push(format!(
            "Attach a {media_type} body of {} bytes",
            body.bytes.len()
        ));
        PlanBody {
            mode: mode.to_owned(),
            media_type: Some(media_type.to_owned()),
            files: api::body_files(route, matches),
        }
    });
    let download = api::download(matches);
    if let Some(destination) = &download {
        // Rechecked when the download runs; a dry-run creates nothing.
        destination.check()?;
    }
    match (&download, paging) {
        (Some(Destination::Stdout), _) => {
            steps.push("Stream the response bytes to stdout".to_owned());
        }
        (Some(Destination::File(path)), _) => steps.push(format!(
            "Save the response bytes to a new file {} without overwriting",
            path.display()
        )),
        (None, Some(rule)) => {
            steps.push(pagination::describe(rule));
            steps.push("Combine the pages and render the result".to_owned());
        }
        (None, None) => steps.push("Decode the response and render it".to_owned()),
    }

    Ok(HttpPlan {
        dry_run: true,
        kind: PlanKind::Http,
        command: route.command.clone(),
        steps: steps.iter().map(|step| redactor.redact(step)).collect(),
        method: request.method().to_string(),
        path,
        params,
        body,
        auth_required: route.auth.required,
        pagination: if paging.is_some() {
            Pagination::All
        } else {
            Pagination::Single
        },
        download: download.as_ref().map(Destination::label),
    })
}

/// The request path with secret path arguments, such as the token of a
/// `tokens` command, replaced by a marker.
fn sanitized_path(route: &Route, request: &ApiRequest, redactor: &Redactor) -> String {
    let path = route
        .path
        .split('/')
        .zip(request.path().split('/'))
        .map(|(template, actual)| {
            if template.eq_ignore_ascii_case("{token}") {
                REDACTED
            } else {
                actual
            }
        })
        .collect::<Vec<_>>()
        .join("/");
    redactor.redact(&path)
}

fn action_plan(
    facts: &Facts<'_>,
    kind: PlanKind,
    command: &str,
    action: &str,
    profile: Option<String>,
    steps: Vec<String>,
) -> ActionPlan {
    let redactor = facts.redactor();
    ActionPlan {
        dry_run: true,
        kind,
        command: command.to_owned(),
        steps: steps.iter().map(|step| redactor.redact(step)).collect(),
        profile,
        action: action.to_owned(),
    }
}

/// The plan for an auth command. `console` is used only to read a token
/// that an explicit stdin option supplies; it never prompts or opens a
/// browser.
pub fn auth(
    facts: &Facts<'_>,
    console: &mut dyn Console,
    command: &AuthCommand,
) -> Result<ActionPlan> {
    let (action, steps) = match command {
        AuthCommand::Login(args) => ("login", login_steps(facts, console, args)?),
        AuthCommand::Token(args) => ("token", token_steps(facts, console, args)?),
        AuthCommand::Status(args) => ("status", status_steps(facts, args.check)?),
        AuthCommand::Logout(args) => ("logout", logout_steps(facts, args.revoke)),
    };
    Ok(action_plan(
        facts,
        PlanKind::Auth,
        &format!("auth {action}"),
        action,
        Some(facts.profile.to_string()),
        steps,
    ))
}

fn login_steps(
    facts: &Facts<'_>,
    console: &mut dyn Console,
    args: &LoginArgs,
) -> Result<Vec<String>> {
    let method = auth::login_method(args)?;
    let mut steps = vec![facts.key_step()?];
    match method {
        LoginMethod::Browser => {
            let scope = auth::scope_list(&args.scope);
            let expires = args.expires.unwrap_or_default().name();
            let consent = format!(
                "Trello's consent page ({}) for scope {scope}, expiring {expires}",
                auth::AUTHORIZE_URL
            );
            steps.push(if args.no_browser {
                format!("Print the URL of {consent} to stderr")
            } else {
                format!("Open {consent} in the default browser")
            });
            steps.push(prompt_step(facts));
        }
        LoginMethod::Token if args.token_stdin => {
            steps.push(stdin_token_step(console)?);
        }
        LoginMethod::Token => steps.push(prompt_step(facts)),
    }
    steps.extend(save_steps(facts));
    Ok(steps)
}

fn token_steps(
    facts: &Facts<'_>,
    console: &mut dyn Console,
    args: &TokenArgs,
) -> Result<Vec<String>> {
    let mut steps = vec![facts.key_step()?];
    match &args.token {
        Some(token) => {
            read_token(console, &TokenInput::Argument(token.clone()), true)?;
            steps.push("Use the token given as an argument".to_owned());
        }
        None => steps.push(stdin_token_step(console)?),
    }
    steps.extend(save_steps(facts));
    Ok(steps)
}

/// Read and check a `--token-stdin` token, which the plan never shows.
fn stdin_token_step(console: &mut dyn Console) -> Result<String> {
    read_token(console, &TokenInput::Stdin, true)?;
    Ok("Read the token from stdin".to_owned())
}

/// The hidden prompt, shown as an interactive step rather than run.
fn prompt_step(facts: &Facts<'_>) -> String {
    let step = "Prompt for the token Trello shows, with hidden input (interactive)";
    if facts.no_input {
        format!("{step}; prompts are disabled, so a live run exits 2")
    } else {
        step.to_owned()
    }
}

fn save_steps(facts: &Facts<'_>) -> Vec<String> {
    vec![
        "Validate the token with GET https://api.trello.com/1/members/me".to_owned(),
        format!(
            "Store the token in the OS credential store for {}",
            facts.profile_label()
        ),
        format!(
            "Save the API key and token_stored = true for {} in {}",
            facts.profile_label(),
            facts.config_display()
        ),
    ]
}

fn status_steps(facts: &Facts<'_>, check: bool) -> Result<Vec<String>> {
    let mut steps = vec![facts.key_step()?, facts.token_step()?];
    if check {
        steps.push(
            "Validate the effective credentials with GET https://api.trello.com/1/members/me"
                .to_owned(),
        );
    }
    steps.push("Report the credential sources and state".to_owned());
    Ok(steps)
}

fn logout_steps(facts: &Facts<'_>, revoke: bool) -> Vec<String> {
    let profile = facts.profile_label();
    if !facts.token_recorded() {
        return vec![format!(
            "No token is stored for {profile}; nothing to remove or revoke"
        )];
    }
    let mut steps = Vec::new();
    if revoke {
        steps.push(format!(
            "Revoke the stored token with DELETE https://api.trello.com/1/tokens/{REDACTED}, using {profile}'s API key"
        ));
    }
    steps.push(format!(
        "Remove the token for {profile} from the OS credential store"
    ));
    steps.push(format!(
        "Save token_stored = false for {profile} in {}",
        facts.config_display()
    ));
    if credentials::token_env(facts.env).ok().flatten().is_some() {
        steps.push("Environment credentials stay in effect".to_owned());
    }
    steps
}

/// The plan for a profile command.
pub fn profile(facts: &Facts<'_>, command: &ProfileCommand) -> Result<ActionPlan> {
    let selected = Some(facts.profile.to_string());
    let (action, profile, steps) = match command {
        ProfileCommand::Set(args) => ("set", selected, set_steps(facts, args)?),
        ProfileCommand::List => (
            "list",
            None,
            vec![format!(
                "Read profiles from {} and list them by name",
                facts.config_display()
            )],
        ),
        ProfileCommand::Delete => ("delete", selected, delete_steps(facts)),
    };
    Ok(action_plan(
        facts,
        PlanKind::Profile,
        &format!("profile {action}"),
        action,
        profile,
        steps,
    ))
}

fn set_steps(facts: &Facts<'_>, args: &ProfileSetArgs) -> Result<Vec<String>> {
    let label = facts.profile_label();
    let Some(updated) = profile::updated(facts.config, facts.profile, args)? else {
        return Ok(vec![format!(
            "No change: {label} already has these settings"
        )]);
    };
    let existing = facts.profile_config();
    let mut steps = Vec::new();
    if existing.is_none() {
        steps.push(format!("Create {label}"));
    }
    if args.api_key.is_some() {
        steps.push(format!("Set the API key of {label} to {REDACTED}"));
    }
    if existing.and_then(|p| p.output) != updated.output {
        steps.push(match updated.output {
            Some(format) => format!("Set the default output of {label} to {}", format.name()),
            None => format!("Remove the default output of {label}"),
        });
    }
    steps.push(format!("Save {}", facts.config_display()));
    Ok(steps)
}

fn delete_steps(facts: &Facts<'_>) -> Vec<String> {
    let label = facts.profile_label();
    match facts.profile_config() {
        None => vec![format!("No change: {label} does not exist")],
        Some(existing) => {
            let mut steps = Vec::new();
            if existing.token_stored {
                steps.push(format!(
                    "Remove the token for {label} from the OS credential store, without revoking it"
                ));
            }
            steps.push(format!("Remove {label} from {}", facts.config_display()));
            steps
        }
    }
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
