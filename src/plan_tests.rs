//! Plans built from parsed arguments, environment values, and config
//! metadata, with a scripted console that records any prompt or browser use.

use std::path::PathBuf;

use clap::{CommandFactory, FromArgMatches};
use serde_json::{Value, json};

use super::*;
use crate::cli::{Cli, Command};
use crate::console::scripted::ScriptedConsole;
use crate::error::ExitStatus;
use crate::inventory;

const KEY: &str = "profile-key-0123";
const ENV_KEY: &str = "env-key-0123456";
const ENV_TOKEN: &str = "env-token-0123456";

struct Fixture {
    env: Vec<(&'static str, &'static str)>,
    config: Config,
    profile: ProfileName,
    path: PathBuf,
    no_input: bool,
}

impl Fixture {
    fn new() -> Self {
        Self {
            env: Vec::new(),
            config: Config::default(),
            profile: ProfileName::default(),
            path: PathBuf::from("/home/u/.config/trello/config.toml"),
            no_input: false,
        }
    }

    fn profile(mut self, api_key: Option<&str>, token_stored: bool) -> Self {
        self.config.profiles.insert(
            self.profile.to_string(),
            ProfileConfig {
                api_key: api_key.map(str::to_owned),
                token_stored,
                ..ProfileConfig::default()
            },
        );
        self
    }

    fn env(mut self, name: &'static str, value: &'static str) -> Self {
        self.env.push((name, value));
        self
    }

    fn with_facts<T>(&self, run: impl FnOnce(&Facts<'_>) -> T) -> T {
        let env = |name: &str| {
            self.env
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        };
        run(&Facts {
            env: &env,
            profile: &self.profile,
            config: &self.config,
            config_path: &self.path,
            no_input: self.no_input,
        })
    }

    /// The plan for a REST command line, reading `--body-file -` from `stdin`.
    fn http(&self, args: &[&str], stdin: &str) -> Result<HttpPlan> {
        let matches = api::augment(Cli::command())
            .try_get_matches_from(std::iter::once("trello").chain(args.iter().copied()))
            .map_err(|error| crate::error::CliError::usage(error.to_string()))?;
        let (route, matches) = api::selected(&matches).expect("a REST command");
        let request = api::build_request(route, matches, &mut FixedStdin(stdin.into()))?;
        self.with_facts(|facts| http(facts, route, matches, &request))
    }

    /// Like [`http`](Self::http), for any inventory route, implemented or not.
    fn http_any(&self, args: &[&str]) -> Result<HttpPlan> {
        let all = || inventory::embedded().routes.iter();
        let matches = api::augment_with(Cli::command(), all())
            .try_get_matches_from(std::iter::once("trello").chain(args.iter().copied()))
            .map_err(|error| crate::error::CliError::usage(error.to_string()))?;
        let (route, matches) = api::selected_in(&api::tree(all()), &matches).expect("a route");
        let request = api::build_request(route, matches, &mut FixedStdin(Vec::new()))?;
        self.with_facts(|facts| http(facts, route, matches, &request))
    }

    /// The plan for an auth or profile command line, and the console after it.
    fn action(&self, args: &[&str], stdin: &[&str]) -> (Result<ActionPlan>, ScriptedConsole) {
        let matches = Cli::command()
            .try_get_matches_from(std::iter::once("trello").chain(args.iter().copied()))
            .unwrap();
        let cli = Cli::from_arg_matches(&matches).unwrap();
        // An interactive terminal, so a prompt would be possible if attempted.
        let mut console = ScriptedConsole::stdin(stdin);
        console.interactive = true;
        let plan = self.with_facts(|facts| match &cli.command {
            Command::Auth(command) => auth(facts, &mut console, command),
            Command::Profile(command) => profile(facts, command),
            #[cfg(feature = "skills")]
            Command::Skill(_) => unreachable!("skill plans have their own tests"),
        });
        (plan, console)
    }

    /// An action plan that must succeed without prompting or opening a browser.
    fn plan(&self, args: &[&str], stdin: &[&str]) -> Value {
        let (plan, console) = self.action(args, stdin);
        let plan = plan.unwrap();
        assert!(console.prompts.is_empty(), "{args:?} prompted");
        assert!(console.opened.is_empty(), "{args:?} opened a browser");
        assert!(
            console.messages.is_empty(),
            "{args:?} wrote {:?}",
            console.messages
        );
        serde_json::to_value(plan).unwrap()
    }
}

struct FixedStdin(Vec<u8>);

impl api::BodyInput for FixedStdin {
    fn read_stdin(&mut self) -> std::io::Result<Vec<u8>> {
        Ok(std::mem::take(&mut self.0))
    }
}

fn steps(plan: &Value) -> Vec<String> {
    plan["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step.as_str().unwrap().to_owned())
        .collect()
}

fn has_step(plan: &Value, needle: &str) -> bool {
    steps(plan).iter().any(|step| step.contains(needle))
}

#[test]
fn default_boards_plan_matches_the_schema() {
    let plan = Fixture::new()
        .http(&["boards", "--fields", "name,url"], "")
        .unwrap();
    let plan = serde_json::to_value(plan).unwrap();
    assert_eq!(
        plan,
        json!({
            "dry_run": true,
            "kind": "http",
            "command": "boards list",
            "method": "GET",
            "path": "/1/members/me/boards",
            "params": [{"name": "fields", "value": "name,url"}],
            "body": null,
            "auth_required": true,
            "pagination": "single",
            "download": null,
            "steps": [
                "Missing API key: a live run exits 3; run `trello profile set --api-key <key>` or set TRELLO_API_KEY",
                "Missing token: a live run exits 3; run `trello auth login` or set TRELLO_API_TOKEN",
                "Send GET https://api.trello.com/1/members/me/boards?fields=name%2Curl",
                "Decode the response and render it",
            ],
        })
    );
}

#[test]
fn credential_steps_name_sources_without_reading_the_store() {
    let stored = Fixture::new().profile(Some(KEY), true);
    let plan = serde_json::to_value(stored.http(&["boards", "get", "b1"], "").unwrap()).unwrap();
    assert!(has_step(
        &plan,
        "Use the API key saved in profile \"default\""
    ));
    assert!(has_step(
        &plan,
        "from the OS credential store (not read during dry-run)"
    ));

    let env = Fixture::new()
        .env("TRELLO_API_KEY", ENV_KEY)
        .env("TRELLO_TOKEN", ENV_TOKEN);
    let plan = serde_json::to_value(env.http(&["boards", "get", "b1"], "").unwrap()).unwrap();
    assert!(has_step(&plan, "Use the API key from TRELLO_API_KEY"));
    assert!(has_step(&plan, "Use the token from TRELLO_TOKEN"));
}

#[test]
fn json_body_from_flags_and_files_is_summarized() {
    let fixture = Fixture::new();
    let invite = [
        "boards",
        "members",
        "invite",
        "b1",
        "--email",
        "a@example.com",
    ];
    let plan = fixture
        .http(&[&invite[..], &["--full-name", "Ada"]].concat(), "")
        .unwrap();
    assert_eq!(plan.method, "PUT");
    assert_eq!(
        plan.body,
        Some(PlanBody {
            mode: "json".into(),
            media_type: Some("application/json".into()),
            files: vec![],
        })
    );
    let plan = fixture
        .http(
            &[&invite[..], &["--body-file", "-"]].concat(),
            r#"{"fullName": "Ada"}"#,
        )
        .unwrap();
    assert_eq!(plan.body.unwrap().files, ["-"]);
}

#[test]
fn invalid_requests_fail_as_a_live_run_would() {
    let fixture = Fixture::new();
    let invite = [
        "boards",
        "members",
        "invite",
        "b1",
        "--email",
        "a@example.com",
    ];
    for (args, stdin) in [
        (vec!["boards", "get", ".."], ""),
        ([&invite[..], &["--body", "{"]].concat(), ""),
        ([&invite[..], &["--body-file", "-"]].concat(), "not json"),
    ] {
        let error = fixture.http(&args, stdin).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Usage, "{args:?}");
    }
    let error = fixture
        .http(
            &[&invite[..], &["--body-file", "/no/such/file"]].concat(),
            "",
        )
        .unwrap_err();
    assert_eq!(error.status(), ExitStatus::Local);
}

#[test]
fn token_path_arguments_and_known_secrets_are_redacted() {
    let fixture = Fixture::new()
        .profile(Some(KEY), false)
        .env("TRELLO_API_TOKEN", ENV_TOKEN);
    let route = inventory::embedded()
        .routes
        .iter()
        .find(|route| route.path == "/1/tokens/{token}" && route.method == inventory::Method::Get)
        .unwrap();
    let request = ApiRequest::for_route(route, &["short"])
        .unwrap()
        .query("fields", ENV_TOKEN)
        .query("other", KEY);
    let matches = clap::Command::new("t").get_matches_from(["t"]);
    let plan = fixture
        .with_facts(|facts| http(facts, route, &matches, &request))
        .unwrap();
    assert_eq!(plan.path, "/1/tokens/<redacted>");
    let text = serde_json::to_string(&plan).unwrap();
    for secret in ["short", ENV_TOKEN, KEY] {
        assert!(!text.contains(secret), "{secret} leaked: {text}");
    }
    assert_eq!(plan.params[0].value, REDACTED);
}

#[test]
fn browser_login_plans_consent_and_an_interactive_prompt() {
    let fixture = Fixture::new().profile(Some(KEY), false);
    let plan = fixture.plan(
        &[
            "auth",
            "login",
            "--scope",
            "write,read",
            "--expires",
            "1day",
        ],
        &[],
    );
    assert_eq!(plan["kind"], "auth");
    assert_eq!(plan["command"], "auth login");
    assert_eq!(plan["action"], "login");
    assert_eq!(plan["profile"], "default");
    assert!(has_step(&plan, "Open Trello's consent page"));
    assert!(has_step(&plan, "scope read,write, expiring 1day"));
    assert!(has_step(&plan, "hidden input (interactive)"));
    assert!(has_step(
        &plan,
        "Store the token in the OS credential store"
    ));
    assert!(!serde_json::to_string(&plan).unwrap().contains(KEY));

    let plan = fixture.plan(&["auth", "login", "--no-browser"], &[]);
    assert!(has_step(&plan, "Print the URL of Trello's consent page"));
}

#[test]
fn missing_api_key_is_a_step_not_a_failure() {
    let plan = Fixture::new().plan(&["auth", "login"], &[]);
    assert!(has_step(&plan, "Missing API key: a live run exits 3"));
    let plan = Fixture::new().plan(&["auth", "token", "a-token"], &[]);
    assert!(has_step(&plan, "Missing API key"));
}

#[test]
fn disabled_prompts_are_noted_in_the_plan() {
    let mut fixture = Fixture::new();
    fixture.no_input = true;
    let plan = fixture.plan(&["auth", "login", "--method", "token"], &[]);
    assert!(has_step(
        &plan,
        "prompts are disabled, so a live run exits 2"
    ));
}

#[test]
fn stdin_tokens_are_read_checked_and_never_shown() {
    let fixture = Fixture::new();
    let (plan, console) = fixture.action(&["auth", "login", "--token-stdin"], &["tok-0123456789"]);
    assert!(console.stdin.is_empty(), "the token line was read");
    let text = serde_json::to_string(&plan.unwrap()).unwrap();
    assert!(text.contains("Read the token from stdin"));
    assert!(!text.contains("tok-0123456789"));

    for args in [
        &["auth", "login", "--token-stdin"][..],
        &["auth", "token", "--token-stdin"],
    ] {
        let (plan, _) = fixture.action(args, &[""]);
        assert_eq!(plan.unwrap_err().status(), ExitStatus::Usage, "{args:?}");
    }
    let (plan, _) = fixture.action(&["auth", "token", " "], &[]);
    assert_eq!(plan.unwrap_err().status(), ExitStatus::Usage);
}

#[test]
fn login_option_conflicts_exit_2() {
    for args in [
        &["auth", "login", "--method", "browser", "--token-stdin"][..],
        &["auth", "login", "--method", "token", "--no-browser"],
    ] {
        let (plan, console) = Fixture::new().action(args, &[]);
        assert_eq!(plan.unwrap_err().status(), ExitStatus::Usage, "{args:?}");
        assert!(console.opened.is_empty() && console.prompts.is_empty());
    }
}

#[test]
fn status_plan_reports_sources_and_the_optional_check() {
    let fixture = Fixture::new().profile(Some(KEY), true);
    let plan = fixture.plan(&["auth", "status"], &[]);
    assert!(has_step(&plan, "Use the API key saved in profile"));
    assert!(!has_step(&plan, "Validate"));
    let plan = fixture.plan(&["auth", "status", "--check"], &[]);
    assert!(has_step(&plan, "Validate the effective credentials"));
}

#[test]
fn logout_plan_follows_the_recorded_token() {
    let plan = Fixture::new().plan(&["auth", "logout", "--revoke"], &[]);
    assert_eq!(steps(&plan).len(), 1);
    assert!(has_step(&plan, "nothing to remove or revoke"));

    let fixture = Fixture::new().profile(Some(KEY), true);
    let plan = fixture.plan(&["auth", "logout", "--revoke"], &[]);
    assert!(has_step(
        &plan,
        "DELETE https://api.trello.com/1/tokens/<redacted>"
    ));
    assert!(has_step(&plan, "Remove the token for profile \"default\""));
    assert!(has_step(&plan, "token_stored = false"));
    let plan = fixture.plan(&["auth", "logout"], &[]);
    assert!(!has_step(&plan, "Revoke"));
}

#[test]
fn profile_plans_describe_changes_without_secrets() {
    let fixture = Fixture::new();
    let plan = fixture.plan(
        &[
            "profile",
            "set",
            "--api-key",
            KEY,
            "--default-output",
            "tsv",
        ],
        &[],
    );
    assert_eq!(plan["kind"], "profile");
    assert_eq!(plan["action"], "set");
    assert_eq!(plan["profile"], "default");
    assert_eq!(
        steps(&plan),
        [
            "Create profile \"default\"",
            "Set the API key of profile \"default\" to <redacted>",
            "Set the default output of profile \"default\" to tsv",
            "Save /home/u/.config/trello/config.toml",
        ]
    );

    let existing = Fixture::new().profile(Some(KEY), false);
    let plan = existing.plan(&["profile", "set", "--api-key", KEY], &[]);
    assert_eq!(
        steps(&plan),
        ["No change: profile \"default\" already has these settings"]
    );
}

#[test]
fn profile_list_has_no_profile_and_delete_follows_the_token() {
    let plan = Fixture::new().plan(&["profile", "list"], &[]);
    assert_eq!(plan["profile"], Value::Null);
    assert_eq!(plan["command"], "profile list");

    let plan = Fixture::new().plan(&["profile", "delete"], &[]);
    assert_eq!(
        steps(&plan),
        ["No change: profile \"default\" does not exist"]
    );
    let plan = Fixture::new()
        .profile(None, true)
        .plan(&["profile", "delete"], &[]);
    assert!(has_step(&plan, "without revoking it"));
    assert!(has_step(&plan, "Remove profile \"default\" from"));
}

#[test]
fn multipart_plans_name_the_mode_media_type_and_files() {
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("photo.png");
    std::fs::write(&photo, b"png").unwrap();
    let photo = photo.display().to_string();
    let form = format!("file=@{photo}");
    let plan = Fixture::new()
        .http_any(&[
            "cards",
            "create",
            "--id-list",
            "l1",
            "--form",
            "desc=@@x",
            "--form",
            &form,
        ])
        .unwrap();
    let plan = serde_json::to_value(plan).unwrap();
    assert_eq!(
        plan["body"],
        json!({"mode": "multipart", "media_type": "multipart/form-data", "files": [photo]})
    );
    assert!(has_step(&plan, "Attach a multipart/form-data body of"));
    assert!(!plan.to_string().contains("boundary"));
}

#[test]
fn download_plans_name_the_destination() {
    let route = ["boards", "exports", "download", "b1", "e1", "--download"];
    let stream = Fixture::new()
        .http(&[&route[..], &["-"]].concat(), "")
        .unwrap();
    let stream = serde_json::to_value(stream).unwrap();
    assert_eq!(stream["download"], "-");
    assert!(has_step(&stream, "Stream the response bytes to stdout"));
    assert!(!has_step(&stream, "Decode the response"));

    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("export.json").display().to_string();
    let file = Fixture::new()
        .http(&[&route[..], &[&target]].concat(), "")
        .unwrap();
    let file = serde_json::to_value(file).unwrap();
    assert_eq!(file["download"], target.as_str());
    assert!(has_step(&file, "without overwriting"));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn download_plans_check_the_destination() {
    let dir = tempfile::tempdir().unwrap();
    let taken = dir.path().join("taken.json");
    std::fs::write(&taken, b"keep").unwrap();
    let missing = dir.path().join("no/such.json");
    for target in [&taken, &missing] {
        let target = target.display().to_string();
        let error = Fixture::new()
            .http(
                &[
                    "boards",
                    "exports",
                    "download",
                    "b1",
                    "e1",
                    "--download",
                    &target,
                ],
                "",
            )
            .unwrap_err();
        assert_eq!(error.status(), ExitStatus::Local, "{target}");
    }
    assert_eq!(std::fs::read(&taken).unwrap(), b"keep");
}
