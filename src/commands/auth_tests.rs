//! Auth flows against an in-memory credential store, a scripted console, and
//! a local Trello stand-in.

use std::io;

use url::Url;

use super::*;
use crate::console::scripted::ScriptedConsole;
use crate::credentials::memory::MemoryStore;
use crate::credentials::{API_KEY_VAR, TOKEN_ALIAS_VAR};
use crate::http::test_server::{Reply, TestServer};
use crate::http::{ClientOptions, NetworkSettings};

const MEMBER: &str = r#"{"id":"member-1"}"#;

struct Fixture {
    _dir: tempfile::TempDir,
    store: ConfigStore,
    config: Config,
    secrets: MemoryStore,
    env: Vec<(&'static str, &'static str)>,
    base: Option<Url>,
    no_input: bool,
    profile: ProfileName,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(dir.path().join("trello").join("config.toml"));
        Self {
            _dir: dir,
            store,
            config: Config::default(),
            secrets: MemoryStore::default(),
            env: Vec::new(),
            base: None,
            no_input: false,
            profile: ProfileName::default(),
        }
    }

    /// Add the selected profile and save the config to disk.
    fn profile(mut self, api_key: Option<&str>, token_stored: bool) -> Self {
        self.config.profiles.insert(
            self.profile.to_string(),
            ProfileConfig {
                api_key: api_key.map(str::to_owned),
                token_stored,
                ..ProfileConfig::default()
            },
        );
        self.store.save(&self.config).unwrap();
        self
    }

    fn stored_token(self, token: &str) -> Self {
        self.secrets
            .tokens
            .borrow_mut()
            .insert(self.profile.to_string(), token.to_owned());
        self
    }

    fn env(mut self, name: &'static str, value: &'static str) -> Self {
        self.env.push((name, value));
        self
    }

    fn server(mut self, server: &TestServer) -> Self {
        self.base = Some(server.url());
        self
    }

    /// Run `f` with a context. Without a server, building an HTTP client
    /// fails the test, proving the command made no network call.
    fn run<T>(&self, f: impl FnOnce(&AuthContext<'_>) -> T) -> T {
        let env = |name: &str| {
            self.env
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        };
        let http = || match &self.base {
            Some(base) => HttpClient::new(ClientOptions {
                base_url: base.clone(),
                env_proxy: false,
                ..ClientOptions::new(NetworkSettings {
                    retries: 0,
                    ..NetworkSettings::default()
                })
            }),
            None => panic!("the command must not call Trello"),
        };
        f(&AuthContext {
            config_store: &self.store,
            config: &self.config,
            profile: &self.profile,
            env: &env,
            secrets: &self.secrets,
            http: &http,
            no_input: self.no_input,
        })
    }

    fn saved(&self) -> Option<ProfileConfig> {
        self.store.load().unwrap().profiles.get("default").cloned()
    }

    fn token(&self) -> Option<String> {
        self.secrets.token("default")
    }
}

fn token_args(token: Option<&str>) -> TokenArgs {
    TokenArgs {
        token: token.map(str::to_owned),
        token_stdin: token.is_none(),
    }
}

fn login_args(method: Option<LoginMethod>, token_stdin: bool) -> LoginArgs {
    LoginArgs {
        method,
        token_stdin,
    }
}

fn authorization_of(server: &TestServer) -> Vec<String> {
    server
        .received()
        .iter()
        .map(|r| r.header("authorization").unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn token_is_validated_then_stored_with_the_key() {
    let server = TestServer::start(vec![Reply::json(200, MEMBER)]);
    let fixture = Fixture::new().profile(Some("key-1"), false).server(&server);

    let result = fixture
        .run(|c| {
            token(
                c,
                &mut ScriptedConsole::default(),
                &token_args(Some("tok-1")),
            )
        })
        .unwrap();

    assert_eq!(result.member_id, "member-1");
    assert_eq!(result.status, SaveStatus::Saved);
    assert_eq!(result.method, SignInMethod::Token);
    let received = server.received();
    assert_eq!(received[0].method, "GET");
    assert_eq!(received[0].target, "/1/members/me?fields=id");
    assert!(authorization_of(&server)[0].contains("oauth_token=\"tok-1\""));
    assert_eq!(fixture.token().as_deref(), Some("tok-1"));
    let saved = fixture.saved().unwrap();
    assert!(saved.token_stored);
    assert_eq!(saved.api_key.as_deref(), Some("key-1"));
}

#[test]
fn environment_key_is_persisted_and_explicit_token_wins() {
    let server = TestServer::start(vec![Reply::json(200, MEMBER)]);
    let fixture = Fixture::new()
        .env(API_KEY_VAR, "env-key")
        .env(API_TOKEN_VAR, "env-token")
        .server(&server);

    fixture
        .run(|c| {
            token(
                c,
                &mut ScriptedConsole::stdin(&["explicit"]),
                &token_args(None),
            )
        })
        .unwrap();

    let header = &authorization_of(&server)[0];
    assert!(
        header.contains("oauth_consumer_key=\"env-key\""),
        "{header}"
    );
    assert!(header.contains("oauth_token=\"explicit\""), "{header}");
    assert_eq!(fixture.saved().unwrap().api_key.as_deref(), Some("env-key"));
    assert_eq!(fixture.token().as_deref(), Some("explicit"));
}

#[test]
fn missing_key_exits_3_before_reading_the_token() {
    let fixture = Fixture::new().env(API_TOKEN_VAR, "t");
    let mut console = ScriptedConsole::stdin(&["tok"]);
    let error = fixture
        .run(|c| token(c, &mut console, &token_args(None)))
        .unwrap_err();
    assert_eq!(error.status(), ExitStatus::Auth);
    assert!(error.to_string().contains("TRELLO_API_KEY"), "{error}");
    assert_eq!(console.stdin.len(), 1, "stdin must not be read");

    let mut terminal = ScriptedConsole::terminal(Ok("tok".into()));
    let error = fixture
        .run(|c| {
            login(
                c,
                &mut terminal,
                &login_args(Some(LoginMethod::Token), false),
            )
        })
        .unwrap_err();
    assert_eq!(error.status(), ExitStatus::Auth);
    assert!(terminal.prompts.is_empty(), "no prompt without a key");
}

#[test]
fn rejected_token_exits_3_and_keeps_previous_credentials() {
    let server = TestServer::start(vec![Reply::new(401).body("invalid token")]);
    let fixture = Fixture::new()
        .profile(Some("key-1"), true)
        .stored_token("old")
        .server(&server);

    let error = fixture
        .run(|c| {
            token(
                c,
                &mut ScriptedConsole::default(),
                &token_args(Some("bad-token")),
            )
        })
        .unwrap_err();

    assert_eq!(error.status(), ExitStatus::Auth);
    assert!(!error.to_string().contains("bad-token"), "{error}");
    assert_eq!(fixture.token().as_deref(), Some("old"));
    assert_eq!(fixture.saved().unwrap().api_key.as_deref(), Some("key-1"));
}

#[test]
fn store_failure_exits_1_without_touching_the_profile() {
    let server = TestServer::start(vec![Reply::json(200, MEMBER)]);
    let fixture = Fixture::new().profile(Some("key-1"), false).server(&server);
    fixture.secrets.fail_set.set(true);

    let error = fixture
        .run(|c| token(c, &mut ScriptedConsole::default(), &token_args(Some("tok"))))
        .unwrap_err();

    assert_eq!(error.status(), ExitStatus::Local);
    assert!(error.to_string().contains("TRELLO_API_TOKEN"), "{error}");
    assert!(!fixture.saved().unwrap().token_stored);
}

/// Make the config file unwritable by turning its directory into a file.
fn block_config_writes(fixture: &Fixture) {
    let dir = fixture.store.path().parent().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    std::fs::write(dir, "").unwrap();
}

#[test]
fn config_failure_restores_the_previous_token() {
    let server = TestServer::start(vec![Reply::json(200, MEMBER)]);
    let fixture = Fixture::new()
        .profile(Some("key-1"), true)
        .stored_token("old")
        .server(&server);
    block_config_writes(&fixture);

    let error = fixture
        .run(|c| token(c, &mut ScriptedConsole::default(), &token_args(Some("new"))))
        .unwrap_err();

    assert_eq!(error.status(), ExitStatus::Local);
    assert_eq!(fixture.token().as_deref(), Some("old"));
}

#[test]
fn config_failure_removes_a_token_that_had_no_predecessor() {
    let server = TestServer::start(vec![Reply::json(200, MEMBER)]);
    let fixture = Fixture::new().profile(Some("key-1"), false).server(&server);
    block_config_writes(&fixture);

    fixture
        .run(|c| token(c, &mut ScriptedConsole::default(), &token_args(Some("new"))))
        .unwrap_err();

    assert_eq!(fixture.token(), None);
}

#[test]
fn token_stdin_selects_token_login() {
    let server = TestServer::start(vec![Reply::json(200, MEMBER)]);
    let fixture = Fixture::new().profile(Some("key-1"), false).server(&server);
    let result = fixture
        .run(|c| {
            login(
                c,
                &mut ScriptedConsole::stdin(&["tok\r"]),
                &login_args(None, true),
            )
        })
        .unwrap();
    assert_eq!(result.method, SignInMethod::Token);
    assert_eq!(fixture.token().as_deref(), Some("tok"));
}

#[test]
fn token_login_prompts_when_interactive() {
    let server = TestServer::start(vec![Reply::json(200, MEMBER)]);
    let fixture = Fixture::new().profile(Some("key-1"), false).server(&server);
    let mut console = ScriptedConsole::terminal(Ok("typed".into()));
    fixture
        .run(|c| {
            login(
                c,
                &mut console,
                &login_args(Some(LoginMethod::Token), false),
            )
        })
        .unwrap();
    assert_eq!(console.prompts.len(), 1);
    assert_eq!(fixture.token().as_deref(), Some("typed"));
}

#[test]
fn token_login_without_prompts_exits_2_offline() {
    let mut fixture = Fixture::new().profile(Some("key-1"), false);
    fixture.no_input = true;
    let error = fixture
        .run(|c| {
            login(
                c,
                &mut ScriptedConsole::terminal(Ok("typed".into())),
                &login_args(Some(LoginMethod::Token), false),
            )
        })
        .unwrap_err();
    assert_eq!(error.status(), ExitStatus::Usage);
}

#[test]
fn cancelled_prompt_exits_130_and_changes_nothing() {
    let fixture = Fixture::new().profile(Some("key-1"), false);
    let mut console = ScriptedConsole::terminal(Err(io::ErrorKind::Interrupted.into()));
    let error = fixture
        .run(|c| {
            login(
                c,
                &mut console,
                &login_args(Some(LoginMethod::Token), false),
            )
        })
        .unwrap_err();
    assert_eq!(error.status(), ExitStatus::Cancelled);
    assert_eq!(fixture.secrets.calls.get(), 0);
}

#[test]
fn browser_method_conflicts_with_token_stdin() {
    let fixture = Fixture::new().profile(Some("key-1"), false);
    let error = fixture
        .run(|c| {
            login(
                c,
                &mut ScriptedConsole::default(),
                &login_args(Some(LoginMethod::Browser), true),
            )
        })
        .unwrap_err();
    assert_eq!(error.status(), ExitStatus::Usage);
}

#[test]
fn browser_login_is_not_available_yet() {
    let fixture = Fixture::new().profile(Some("key-1"), false);
    let error = fixture
        .run(|c| login(c, &mut ScriptedConsole::default(), &login_args(None, false)))
        .unwrap_err();
    assert_eq!(error.status(), ExitStatus::Usage);
    assert!(error.to_string().contains("--method token"), "{error}");
}

#[test]
fn status_reports_sources_without_calling_trello() {
    let missing = Fixture::new().run(|c| status(c, false)).unwrap();
    assert_eq!(
        (missing.key_source, missing.token_source, missing.state),
        (Source::Missing, Source::Missing, State::Missing)
    );

    let stored = Fixture::new()
        .profile(Some("k"), true)
        .stored_token("t")
        .run(|c| status(c, false))
        .unwrap();
    assert_eq!(
        (stored.key_source, stored.token_source, stored.state),
        (Source::Profile, Source::Profile, State::Present)
    );

    let fixture = Fixture::new()
        .env(API_KEY_VAR, "k")
        .env(TOKEN_ALIAS_VAR, "t")
        .profile(None, true);
    fixture.secrets.unavailable.set(true);
    let headless = fixture.run(|c| status(c, false)).unwrap();
    assert_eq!(
        (headless.key_source, headless.token_source, headless.state),
        (Source::Env, Source::Env, State::Present)
    );
    assert_eq!(
        fixture.secrets.calls.get(),
        0,
        "headless use skips the store"
    );
}

#[test]
fn status_check_verifies_the_effective_pair() {
    let server = TestServer::start(vec![Reply::json(200, MEMBER)]);
    let result = Fixture::new()
        .profile(Some("profile-key"), true)
        .stored_token("stored")
        .env(API_TOKEN_VAR, "env-token")
        .server(&server)
        .run(|c| status(c, true))
        .unwrap();
    assert_eq!(result.state, State::Verified);
    assert_eq!(result.token_source, Source::Env);
    let header = &authorization_of(&server)[0];
    assert!(
        header.contains("oauth_consumer_key=\"profile-key\""),
        "{header}"
    );
    assert!(header.contains("oauth_token=\"env-token\""), "{header}");
}

#[test]
fn status_check_exits_3_for_missing_or_rejected_credentials() {
    let missing = Fixture::new()
        .env(API_KEY_VAR, "k")
        .run(|c| status(c, true))
        .unwrap_err();
    assert_eq!(missing.status(), ExitStatus::Auth);

    let server = TestServer::start(vec![Reply::new(401)]);
    let rejected = Fixture::new()
        .env(API_KEY_VAR, "k")
        .env(API_TOKEN_VAR, "t")
        .server(&server)
        .run(|c| status(c, true))
        .unwrap_err();
    assert_eq!(rejected.status(), ExitStatus::Auth);
}

#[test]
fn logout_without_recorded_token_skips_store_and_network() {
    let fixture = Fixture::new()
        .profile(Some("k"), false)
        .stored_token("orphan");
    let result = fixture.run(|c| logout(c, true)).unwrap();
    assert_eq!(
        result,
        LogoutResult {
            profile: "default".into(),
            removed: false,
            revoked: false
        }
    );
    assert_eq!(fixture.secrets.calls.get(), 0);
}

#[test]
fn logout_removes_the_stored_token() {
    let fixture = Fixture::new().profile(Some("k"), true).stored_token("t");
    let result = fixture.run(|c| logout(c, false)).unwrap();
    assert!(result.removed && !result.revoked);
    assert_eq!(fixture.token(), None);
    let saved = fixture.saved().unwrap();
    assert!(!saved.token_stored);
    assert_eq!(saved.api_key.as_deref(), Some("k"), "the key stays");
}

#[test]
fn logout_clears_a_recorded_token_that_is_already_gone() {
    let fixture = Fixture::new().profile(Some("k"), true);
    let result = fixture.run(|c| logout(c, true)).unwrap();
    assert!(!result.removed && !result.revoked);
    assert!(!fixture.saved().unwrap().token_stored);
}

#[test]
fn revoke_uses_the_stored_pair_not_the_environment() {
    let server = TestServer::start(vec![Reply::json(200, r#"{"_value":null}"#)]);
    let fixture = Fixture::new()
        .profile(Some("profile-key"), true)
        .stored_token("stored-token")
        .env(API_KEY_VAR, "env-key")
        .env(API_TOKEN_VAR, "env-token")
        .server(&server);

    let result = fixture.run(|c| logout(c, true)).unwrap();

    assert!(result.removed && result.revoked);
    let received = server.received();
    assert_eq!(received[0].method, "DELETE");
    assert_eq!(received[0].target, "/1/tokens/stored-token");
    let header = &authorization_of(&server)[0];
    assert!(
        header.contains("oauth_consumer_key=\"profile-key\""),
        "{header}"
    );
    assert!(header.contains("oauth_token=\"stored-token\""), "{header}");
    assert_eq!(fixture.token(), None);
}

#[test]
fn failed_revocation_keeps_the_stored_token() {
    let server = TestServer::start(vec![Reply::new(500)]);
    let fixture = Fixture::new()
        .profile(Some("k"), true)
        .stored_token("t")
        .server(&server);

    let error = fixture.run(|c| logout(c, true)).unwrap_err();

    assert_eq!(error.status(), ExitStatus::Api);
    assert!(
        error.to_string().contains("the stored token was kept"),
        "{error}"
    );
    assert_eq!(fixture.token().as_deref(), Some("t"));
    assert!(fixture.saved().unwrap().token_stored);
}

#[test]
fn revocation_without_a_profile_key_exits_3_and_keeps_the_token() {
    let fixture = Fixture::new()
        .profile(None, true)
        .stored_token("t")
        .env(API_KEY_VAR, "env-key");
    let error = fixture.run(|c| logout(c, true)).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Auth);
    assert_eq!(fixture.token().as_deref(), Some("t"));
}

#[test]
fn store_failure_during_logout_keeps_the_record() {
    let fixture = Fixture::new().profile(Some("k"), true).stored_token("t");
    fixture.secrets.fail_delete.set(true);
    let error = fixture.run(|c| logout(c, false)).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Local);
    assert!(fixture.saved().unwrap().token_stored);
}

#[test]
fn api_credentials_work_headless_with_an_environment_pair() {
    let fixture = Fixture::new()
        .env(API_KEY_VAR, "k")
        .env(API_TOKEN_VAR, "t")
        .profile(None, true);
    fixture.secrets.unavailable.set(true);
    let credentials = fixture.run(api_credentials).unwrap();
    assert_eq!(credentials.api_key.expose(), "k");
    assert_eq!(credentials.token.expose(), "t");
}
