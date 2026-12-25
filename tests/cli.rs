//! End-to-end checks of the `trello` binary against an isolated config directory.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::{Value, json};
use trello_wrapper::config::{Platform, default_path};

const ENV_VARS: [&str; 9] = [
    "TRELLO_PROFILE",
    "TRELLO_OUTPUT",
    "TRELLO_API_KEY",
    "TRELLO_API_TOKEN",
    "TRELLO_TOKEN",
    "TRELLO_CA_BUNDLE",
    "TRELLO_DEFAULT_BOARD",
    "TRELLO_DEFAULT_LIST",
    "TRELLO_DONE_LIST",
];

/// A temporary home directory and the config path the binary will use inside it.
struct Sandbox {
    home: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        Self {
            home: tempfile::tempdir().unwrap(),
        }
    }

    fn home(&self) -> &Path {
        self.home.path()
    }

    fn appdata(&self) -> PathBuf {
        self.home().join("AppData").join("Roaming")
    }

    fn xdg(&self) -> PathBuf {
        self.home().join("xdg")
    }

    fn config_path(&self) -> PathBuf {
        let vars = [
            ("HOME", self.home().to_path_buf()),
            ("USERPROFILE", self.home().to_path_buf()),
            ("APPDATA", self.appdata()),
            ("XDG_CONFIG_HOME", self.xdg()),
        ];
        default_path(Platform::current(), |name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        })
        .unwrap()
    }

    fn write_config(&self, text: &str) {
        let path = self.config_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn trello(&self) -> Command {
        let mut command = Command::cargo_bin("trello").unwrap();
        for var in ENV_VARS {
            command.env_remove(var);
        }
        command
            .env("HOME", self.home())
            .env("USERPROFILE", self.home())
            .env("APPDATA", self.appdata())
            .env("XDG_CONFIG_HOME", self.xdg());
        command
    }

    /// Run with `args` and `-o json`, expect success, and parse stdout.
    fn json(&self, args: &[&str]) -> Value {
        let output = self
            .trello()
            .args(args)
            .args(["-o", "json"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

#[test]
fn root_help_lists_groups_and_global_options() {
    Sandbox::new()
        .trello()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("Usage: trello [OPTIONS] <GROUP>"))
        .stdout(predicate::str::contains("profile"))
        .stdout(predicate::str::contains("--output <FORMAT>"))
        .stdout(predicate::str::contains("--profile <NAME>"))
        .stderr("");
}

#[test]
fn group_help_lists_operations() {
    Sandbox::new()
        .trello()
        .args(["profile", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Operations:"))
        .stdout(predicate::str::contains("set"))
        .stdout(predicate::str::contains("list"));
}

#[test]
fn help_has_no_ansi_escapes() {
    Sandbox::new()
        .trello()
        .args(["profile", "set", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\u{1b}[").not());
}

#[test]
fn version_prints_and_exits_zero() {
    Sandbox::new()
        .trello()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("trello "));
}

#[test]
fn no_arguments_is_a_usage_error() {
    Sandbox::new().trello().assert().code(2).stdout("");
}

#[test]
fn unknown_group_is_a_usage_error() {
    Sandbox::new()
        .trello()
        .arg("nope")
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::contains("unrecognized subcommand"));
}

#[test]
fn profile_list_is_empty_without_config() {
    let sandbox = Sandbox::new();
    assert_eq!(sandbox.json(&["profile", "list"]), json!([]));
    assert!(
        !sandbox.config_path().exists(),
        "list must not create config"
    );
}

#[test]
fn profile_set_then_list() {
    let sandbox = Sandbox::new();
    assert_eq!(
        sandbox.json(&["profile", "set", "--api-key", "k1"]),
        json!({"profile": "default", "status": "saved"})
    );
    assert_eq!(
        sandbox.json(&[
            "profile",
            "set",
            "--profile",
            "work",
            "--default-output",
            "json"
        ]),
        json!({"profile": "work", "status": "saved"})
    );
    assert_eq!(
        sandbox.json(&["profile", "list"]),
        json!([
            {"profile": "default", "api_key_configured": true, "output": null},
            {"profile": "work", "api_key_configured": false, "output": "json"},
        ])
    );

    let text = fs::read_to_string(sandbox.config_path()).unwrap();
    let config: toml::Table = toml::from_str(&text).unwrap();
    assert_eq!(
        config["profiles"]["default"]["api_key"].as_str(),
        Some("k1")
    );
    assert_eq!(
        config["profiles"]["default"]["token_stored"].as_bool(),
        Some(false)
    );
}

#[test]
fn repeated_set_is_unchanged() {
    let sandbox = Sandbox::new();
    sandbox.json(&["profile", "set", "--api-key", "k1"]);
    assert_eq!(
        sandbox.json(&["profile", "set", "--api-key", "k1"]),
        json!({"profile": "default", "status": "unchanged"})
    );
}

#[test]
fn profile_from_environment() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .trello()
        .env("TRELLO_PROFILE", "ci")
        .args(["profile", "set", "--api-key", "k"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["profile"], "ci");
}

#[test]
fn profile_flag_wins_over_environment() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .trello()
        .env("TRELLO_PROFILE", "ci")
        .args(["profile", "set", "--profile", "flag", "--api-key", "k"])
        .output()
        .unwrap();
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["profile"], "flag");
}

#[test]
fn output_precedence_is_flag_then_env_then_profile() {
    let sandbox = Sandbox::new();
    sandbox.json(&["profile", "set", "--default-output", "none"]);

    // Profile setting applies.
    sandbox
        .trello()
        .args(["profile", "list"])
        .assert()
        .success()
        .stdout("");
    // Environment wins over the profile.
    sandbox
        .trello()
        .env("TRELLO_OUTPUT", "jsonc")
        .args(["profile", "list"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("// trello result\n["));
    // Flag wins over the environment.
    sandbox
        .trello()
        .env("TRELLO_OUTPUT", "jsonc")
        .args(["profile", "list", "-o", "json"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("["));
}

#[test]
fn clear_default_output_restores_default() {
    let sandbox = Sandbox::new();
    sandbox.json(&["profile", "set", "--default-output", "none"]);
    sandbox.json(&["profile", "set", "--clear-default-output"]);
    let list = sandbox.json(&["profile", "list"]);
    assert_eq!(list[0]["output"], Value::Null);
}

#[test]
fn usage_errors_exit_2_without_stdout_or_writes() {
    let sandbox = Sandbox::new();
    let cases: [&[&str]; 5] = [
        &["profile", "set"],
        &["profile", "set", "--api-key", ""],
        &[
            "profile",
            "set",
            "--default-output",
            "json",
            "--clear-default-output",
        ],
        &["profile", "set", "--api-key", "k", "--profile", "Bad Name"],
        &["profile", "set", "--api-key", "k", "--output", "xml"],
    ];
    for args in cases {
        sandbox.trello().args(args).assert().code(2).stdout("");
    }
    assert!(!sandbox.config_path().exists());
}

#[test]
fn invalid_output_environment_is_a_usage_error() {
    Sandbox::new()
        .trello()
        .env("TRELLO_OUTPUT", "xml")
        .args(["profile", "list"])
        .assert()
        .code(2)
        .stdout("");
}

#[test]
fn empty_environment_values_are_unset() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .trello()
        .env("TRELLO_PROFILE", "")
        .env("TRELLO_OUTPUT", "")
        .args(["profile", "set", "--api-key", "k"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["profile"], "default");
}

/// Two profiles, so list results have more than one row.
fn sandbox_with_profiles() -> Sandbox {
    let sandbox = Sandbox::new();
    sandbox.json(&["profile", "set", "--api-key", "k1"]);
    sandbox.json(&[
        "profile",
        "set",
        "--profile",
        "work",
        "--default-output",
        "tsv",
    ]);
    sandbox
}

#[test]
fn every_format_renders_results_on_stdout_only() {
    let sandbox = sandbox_with_profiles();
    let cases = [
        (
            "json",
            "[\n  {\n    \"api_key_configured\": true,\n    \"output\": null,\n    \"profile\": \"default\"\n  },\n  {\n    \"api_key_configured\": false,\n    \"output\": \"tsv\",\n    \"profile\": \"work\"\n  }\n]\n",
        ),
        (
            "yaml",
            "- api_key_configured: true\n  output: null\n  profile: default\n- api_key_configured: false\n  output: tsv\n  profile: work\n",
        ),
        (
            "table",
            "api_key_configured  output  profile\ntrue                null    default\nfalse               tsv     work\n",
        ),
        (
            "tsv",
            "api_key_configured\toutput\tprofile\ntrue\tnull\t\"default\"\nfalse\t\"tsv\"\t\"work\"\n",
        ),
        ("none", ""),
    ];
    for (format, expected) in cases {
        sandbox
            .trello()
            .args(["profile", "list", "-o", format])
            .assert()
            .success()
            .stdout(expected)
            .stderr("");
    }
    // The commented formats label the document as a result.
    for (format, label) in [
        ("jsonc", "// trello result\n["),
        ("yamlc", "# trello result\n- "),
    ] {
        sandbox
            .trello()
            .args(["profile", "list", "-o", format])
            .assert()
            .success()
            .stdout(predicate::str::starts_with(label))
            .stderr("");
    }
}

#[test]
fn piped_stdout_defaults_to_json() {
    let sandbox = Sandbox::new();
    sandbox
        .trello()
        .args(["profile", "list"])
        .assert()
        .success()
        .stdout("[]\n");
}

#[test]
fn empty_array_renders_nothing_in_row_formats() {
    let sandbox = Sandbox::new();
    for format in ["table", "tsv"] {
        sandbox
            .trello()
            .args(["profile", "list", "-o", format])
            .assert()
            .success()
            .stdout("");
    }
    sandbox
        .trello()
        .args(["profile", "list", "-o", "yaml"])
        .assert()
        .success()
        .stdout("[]\n");
}

#[test]
fn failures_write_diagnostics_to_stderr_and_nothing_to_stdout() {
    let sandbox = Sandbox::new();
    for format in ["json", "jsonc", "yaml", "yamlc", "table", "tsv", "none"] {
        // Missing credentials fail before any network access.
        sandbox
            .trello()
            .args(["boards", "--fields", "name,url", "-o", format])
            .assert()
            .code(3)
            .stdout("")
            .stderr(predicate::str::starts_with("trello: "));
    }
}

#[test]
fn corrupt_config_exits_1_and_is_preserved() {
    let sandbox = Sandbox::new();
    sandbox.write_config("[profiles.default\n");
    for args in [
        &["profile", "list"][..],
        &["profile", "set", "--api-key", "k"][..],
    ] {
        sandbox
            .trello()
            .args(args)
            .assert()
            .code(1)
            .stdout("")
            .stderr(predicate::str::contains("corrupt config"));
    }
    assert_eq!(
        fs::read_to_string(sandbox.config_path()).unwrap(),
        "[profiles.default\n"
    );
}

/// Run with `args` and `-o json`, expect `code`, empty stdout, and return stderr.
fn fails(command: &mut Command, args: &[&str], code: i32) -> String {
    let output = command.args(args).args(["-o", "json"]).output().unwrap();
    assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
    assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
    String::from_utf8(output.stderr).unwrap()
}

#[test]
fn root_and_auth_help_list_auth_operations_and_flags() {
    Sandbox::new()
        .trello()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("auth"))
        .stdout(predicate::str::contains("--no-input"))
        .stdout(predicate::str::contains("--timeout <SECONDS>"))
        .stdout(predicate::str::contains("--retries <COUNT>"));
    let help = Sandbox::new()
        .trello()
        .args(["auth", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(help.stdout).unwrap();
    for operation in ["login", "token", "status", "logout"] {
        assert!(help.contains(operation), "{help}");
    }
}

#[test]
fn auth_status_reports_environment_credentials_without_secrets() {
    let sandbox = Sandbox::new();
    // A recorded token would send other runs to the credential store; the
    // environment token must take precedence without consulting it.
    sandbox.write_config("[profiles.default]\napi_key = \"profile-key\"\ntoken_stored = true\n");
    let output = sandbox
        .trello()
        .env("TRELLO_API_KEY", "env-key-secret")
        .env("TRELLO_TOKEN", "env-token-secret")
        .args(["auth", "status", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        result,
        json!({"profile": "default", "key_source": "env", "token_source": "env", "state": "present"})
    );
    let all = [output.stdout, output.stderr].concat();
    let all = String::from_utf8_lossy(&all);
    assert!(!all.contains("secret"), "{all}");
}

#[test]
fn auth_status_without_credentials_is_missing_and_succeeds() {
    let sandbox = Sandbox::new();
    assert_eq!(
        sandbox.json(&["auth", "status"]),
        json!({"profile": "default", "key_source": "missing", "token_source": "missing", "state": "missing"})
    );
    let stderr = fails(&mut sandbox.trello(), &["auth", "status", "--check"], 3);
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
}

#[test]
fn auth_token_and_login_need_an_api_key_first() {
    let sandbox = Sandbox::new();
    for args in [
        &["auth", "token", "--token-stdin"][..],
        &["auth", "token", "tok"],
        &["auth", "login"],
        &["auth", "login", "--method", "token"],
    ] {
        let stderr = fails(sandbox.trello().write_stdin("tok\n"), args, 3);
        assert!(
            stderr.contains("trello profile set --api-key"),
            "{args:?}: {stderr}"
        );
    }
    assert!(!sandbox.config_path().exists());
}

#[test]
fn auth_token_input_errors_exit_2_offline() {
    let sandbox = Sandbox::new();
    sandbox.json(&["profile", "set", "--api-key", "k"]);
    let before = fs::read_to_string(sandbox.config_path()).unwrap();
    let cases: [(&[&str], &str); 6] = [
        (&["auth", "token"], ""),
        (&["auth", "token", "tok", "--token-stdin"], ""),
        (&["auth", "token", ""], ""),
        (&["auth", "token", "--token-stdin"], ""),
        (&["auth", "login", "--token-stdin"], "\n"),
        (
            &["auth", "login", "--method", "browser", "--token-stdin"],
            "tok\n",
        ),
    ];
    for (args, stdin) in cases {
        fails(sandbox.trello().write_stdin(stdin), args, 2);
    }
    assert_eq!(fs::read_to_string(sandbox.config_path()).unwrap(), before);
}

#[test]
fn token_prompt_is_disabled_without_a_terminal_or_with_no_input() {
    let sandbox = Sandbox::new();
    sandbox.json(&["profile", "set", "--api-key", "k"]);
    for args in [
        &["auth", "login", "--method", "token"][..],
        &["auth", "login", "--method", "token", "--no-input"],
    ] {
        let stderr = fails(sandbox.trello().write_stdin(""), args, 2);
        assert!(stderr.contains("prompts are disabled"), "{stderr}");
    }
}

#[test]
fn browser_login_without_a_terminal_exits_2_before_opening_anything() {
    let sandbox = Sandbox::new();
    sandbox.json(&["profile", "set", "--api-key", "visible-key"]);
    for args in [
        &["auth", "login"][..],
        &["auth", "login", "--no-browser", "--scope", "read,write"],
        &["auth", "login", "--method", "browser", "--no-input"],
    ] {
        let stderr = fails(sandbox.trello().write_stdin(""), args, 2);
        assert!(
            stderr.contains("prompts are disabled"),
            "{args:?}: {stderr}"
        );
        assert!(!stderr.contains("authorize"), "no consent URL: {stderr}");
    }
}

#[test]
fn browser_options_are_validated_before_credentials() {
    let sandbox = Sandbox::new();
    for args in [
        &["auth", "login", "--scope", "admin"][..],
        &["auth", "login", "--scope", "read,"],
        &["auth", "login", "--expires", "2days"],
        &["auth", "login", "--method", "token", "--scope", "read"],
        &["auth", "login", "--token-stdin", "--no-browser"],
        &["auth", "login", "--token-stdin", "--expires", "never"],
    ] {
        fails(sandbox.trello().write_stdin("tok\n"), args, 2);
    }
}

#[test]
fn login_help_describes_browser_options() {
    let output = Sandbox::new()
        .trello()
        .args(["auth", "login", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    for text in [
        "--scope <SCOPES>",
        "--expires <DURATION>",
        "--no-browser",
        "30days",
        "account",
    ] {
        assert!(help.contains(text), "{text}: {help}");
    }
}

#[test]
fn logout_without_a_stored_token_changes_nothing() {
    let sandbox = Sandbox::new();
    sandbox.json(&["profile", "set", "--api-key", "k"]);
    assert_eq!(
        sandbox.json(&["auth", "logout", "--revoke"]),
        json!({"profile": "default", "removed": false, "revoked": false})
    );
}

#[test]
fn profile_delete_removes_metadata_or_is_unchanged() {
    let sandbox = Sandbox::new();
    assert_eq!(
        sandbox.json(&["profile", "delete", "--profile", "work"]),
        json!({"profile": "work", "status": "unchanged"})
    );
    sandbox.json(&["profile", "set", "--profile", "work", "--api-key", "k"]);
    sandbox.json(&["profile", "set", "--api-key", "d"]);
    assert_eq!(
        sandbox.json(&["profile", "delete", "--profile", "work"]),
        json!({"profile": "work", "status": "deleted"})
    );
    let list = sandbox.json(&["profile", "list"]);
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["profile"], "default");
}

#[test]
fn invalid_network_flags_exit_2() {
    let sandbox = Sandbox::new();
    for args in [
        &["auth", "status", "--timeout", "0"][..],
        &["auth", "status", "--connect-timeout", "x"],
        &["auth", "status", "--retries", "-1"],
    ] {
        fails(&mut sandbox.trello(), args, 2);
    }
}

/// A proxy URL on a closed local port, so a live command fails to connect
/// without any traffic leaving the machine.
fn dead_proxy() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    url
}

/// A command with a complete environment credential pair and every request
/// sent to a dead proxy.
fn offline_with_credentials(sandbox: &Sandbox) -> Command {
    let mut command = sandbox.trello();
    for var in [
        "NO_PROXY",
        "no_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        command.env_remove(var);
    }
    command
        .env("HTTPS_PROXY", dead_proxy())
        .env("https_proxy", dead_proxy())
        .env("TRELLO_API_KEY", "key-secret-1")
        .env("TRELLO_API_TOKEN", "token-secret-1")
        .args(["--retries", "0", "--connect-timeout", "2"]);
    command
}

#[test]
fn root_and_boards_help_list_board_operations() {
    let sandbox = Sandbox::new();
    sandbox
        .trello()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("boards"));
    let output = sandbox
        .trello()
        .args(["boards", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("default operation: list"), "{help}");
    for operation in [
        "get", "create", "update", "delete", "cards", "members", "lists",
    ] {
        assert!(help.contains(operation), "{operation}: {help}");
    }
    let output = sandbox
        .trello()
        .args(["boards", "get", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(
        help.contains("<ID>") && help.contains("--fields <CSV>"),
        "{help}"
    );
    assert!(help.contains("Request: GET /1/boards/{id}"), "{help}");
}

#[test]
fn boards_without_credentials_exit_3() {
    let stderr = fails(
        &mut Sandbox::new().trello(),
        &["boards", "--fields", "name,url"],
        3,
    );
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
    let stderr = fails(
        Sandbox::new().trello().env("TRELLO_API_KEY", "k"),
        &["boards", "get", "b1"],
        3,
    );
    assert!(stderr.contains("missing Trello token"), "{stderr}");
}

#[test]
fn boards_usage_errors_exit_2_before_credentials() {
    let sandbox = Sandbox::new();
    for args in [
        &["boards", "get"][..],
        &["boards", "update", "b1", "--closed", "yes"],
        &["boards", "get", "b1", "--fields", "a", "--fields", "b"],
        &["boards", "get", ".."],
        &[
            "boards", "members", "invite", "b1", "--email", "e", "--body", "{",
        ],
        &["boards", "nope"],
    ] {
        fails(&mut sandbox.trello(), args, 2);
    }
}

#[test]
fn live_board_request_uses_environment_credentials_and_reports_network_failure() {
    let sandbox = Sandbox::new();
    let output = offline_with_credentials(&sandbox)
        .args(["boards", "--fields", "name,url", "-o", "json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("GET https://api.trello.com/1/members/me/boards"),
        "{stderr}"
    );
    assert!(!stderr.contains("secret"), "{stderr}");
    assert!(
        !sandbox.config_path().exists(),
        "environment credentials are not saved"
    );
}

#[test]
fn deprecated_board_operations_warn_on_stderr() {
    let output = offline_with_credentials(&Sandbox::new())
        .args([
            "boards",
            "board-plugins",
            "delete",
            "b1",
            "p1",
            "-o",
            "json",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("warning: `trello boards board-plugins delete` is deprecated"),
        "{stderr}"
    );
}

#[test]
fn cards_help_lists_operations_and_upload_flags() {
    let sandbox = Sandbox::new();
    let help = |args: &[&str]| {
        let output = sandbox.trello().args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let root = help(&["--help"]);
    assert!(root.contains("cards"), "{root}");
    let cards = help(&["cards", "--help"]);
    for operation in [
        "get",
        "create",
        "update",
        "delete",
        "attachments",
        "checklists",
        "stickers",
        "members-voted",
    ] {
        assert!(cards.contains(operation), "{operation}: {cards}");
    }
    let create = help(&["cards", "create", "--help"]);
    assert!(create.contains("--file-source <PATH>"), "{create}");
    assert!(create.contains("--form <NAME=VALUE>"), "{create}");
    assert!(create.contains("--board <NAME|ID>"), "{create}");
    assert!(create.contains("--list <NAME|ID>"), "{create}");
    let attach = help(&["cards", "attachments", "create", "--help"]);
    assert!(attach.contains("--file <PATH>"), "{attach}");
    assert!(
        attach.contains("Request: POST /1/cards/{id}/attachments"),
        "{attach}"
    );
    fails(&mut sandbox.trello(), &["cards"], 2);
}

#[test]
fn cards_need_credentials_and_valid_arguments() {
    let stderr = fails(&mut Sandbox::new().trello(), &["cards", "get", "c1"], 3);
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
    let sandbox = Sandbox::new();
    for args in [
        &["cards", "get"][..],
        &["cards", "create", "--name", "x"],
        &["cards", "update", "c1", "--closed", "maybe"],
        &["cards", "stickers", "create", "c1", "--image", "taco"],
        &["cards", "attachments", "create", "c1", "--file", "-"],
    ] {
        fails(&mut sandbox.trello(), args, 2);
    }
}

#[test]
fn card_targets_by_name_are_checked_before_credentials() {
    // No board, flag, or default: a usage error before credentials matter.
    let stderr = fails(
        &mut Sandbox::new().trello(),
        &["cards", "create", "--name", "x"],
        2,
    );
    assert!(stderr.contains("--board"), "{stderr}");
    let stderr = fails(
        Sandbox::new().trello().env("TRELLO_DEFAULT_LIST", "Inbox"),
        &["cards", "create", "--name", "x"],
        2,
    );
    assert!(stderr.contains("TRELLO_DEFAULT_BOARD"), "{stderr}");
    // `--id-list` excludes the name flags.
    fails(
        &mut Sandbox::new().trello(),
        &["cards", "create", "--id-list", "l1", "--board", "GTD"],
        2,
    );
    // A board is enough; the lookup then needs credentials.
    let stderr = fails(
        Sandbox::new().trello().env("TRELLO_DEFAULT_BOARD", "GTD"),
        &["cards", "create", "--name", "x"],
        3,
    );
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
}

#[test]
fn card_target_dry_run_shows_the_lookups_without_sending() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let before = snapshot(sandbox.home());
    let output = proxy
        .trello(&sandbox)
        .env("TRELLO_DEFAULT_BOARD", "GTD")
        .env("TRELLO_DEFAULT_LIST", "Inbox")
        .args([
            "cards",
            "create",
            "--list",
            "Waiting",
            "--name",
            "Call back",
        ])
        .args(["--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        plan["params"],
        json!([
            {"name": "name", "value": "Call back"},
            {"name": "idList", "value": "LIST_ID"},
        ])
    );
    let steps: Vec<&str> = plan["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step.as_str().unwrap())
        .collect();
    let board = steps
        .iter()
        .position(|step| step.starts_with("Find the open board named \"GTD\": GET "))
        .unwrap_or_else(|| panic!("{steps:#?}"));
    assert!(
        steps[board + 1].starts_with("Find the open list named \"Waiting\" on the board"),
        "{steps:#?}"
    );
    assert!(steps[board + 3].starts_with("Send POST "), "{steps:#?}");

    // A list ID is used as it is.
    let output = proxy
        .trello(&sandbox)
        .args(["cards", "create", "--list", "60aa11bb22cc33dd44ee55ff"])
        .args(["--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        plan["params"],
        json!([{"name": "idList", "value": "60aa11bb22cc33dd44ee55ff"}])
    );
    assert!(!plan.to_string().contains("Find the open"), "{plan}");
    assert!(!proxy.connected());
    assert_eq!(snapshot(sandbox.home()), before);
}

#[test]
fn lookup_and_move_plans_redact_secrets() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    for args in [
        &[
            "cards",
            "create",
            "--board",
            "token-secret-1",
            "--list",
            "key-secret-1",
        ][..],
        &["cards", "next", "token-secret-1"],
    ] {
        let output = proxy
            .trello(&sandbox)
            .env("TRELLO_API_KEY", "key-secret-1")
            .env("TRELLO_API_TOKEN", "token-secret-1")
            .args(args)
            .args(["--dry-run", "-o", "json"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(!stdout.contains("secret-1"), "{args:?}: {stdout}");
        assert!(stdout.contains("redacted"), "{args:?}: {stdout}");
    }
    assert!(!proxy.connected());
}

#[test]
fn card_target_lookup_reports_network_failure_without_secrets() {
    let output = offline_with_credentials(&Sandbox::new())
        .args(["cards", "create", "--board", "GTD", "--name", "x"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("GET"), "{stderr}");
    assert!(
        !stderr.contains("key-secret-1") && !stderr.contains("token-secret-1"),
        "{stderr}"
    );
}

#[test]
fn card_moves_have_help_and_check_arguments_first() {
    let sandbox = Sandbox::new();
    let output = sandbox.trello().args(["cards", "--help"]).output().unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("next") && help.contains("previous"), "{help}");
    let output = sandbox
        .trello()
        .args(["cards", "next", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("<CARD>"), "{help}");
    assert!(help.contains("PUT /1/cards/{id}"), "{help}");

    fails(&mut sandbox.trello(), &["cards", "next"], 2);
    fails(&mut sandbox.trello(), &["cards", "previous", ".."], 2);
    let stderr = fails(&mut sandbox.trello(), &["cards", "next", "c1"], 3);
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
}

#[test]
fn card_move_dry_run_sends_nothing() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let before = snapshot(sandbox.home());
    let output = proxy
        .trello(&sandbox)
        .args(["cards", "next", "c1", "--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["command"], "cards next");
    assert_eq!(plan["method"], "PUT");
    assert_eq!(plan["path"], "/1/cards/c1");
    assert_eq!(
        plan["params"],
        json!([{"name": "idList", "value": "LIST_ID"}])
    );
    let steps = plan["steps"].to_string();
    assert!(
        steps.contains("GET https://api.trello.com/1/cards/c1"),
        "{steps}"
    );
    assert!(steps.contains("on its right"), "{steps}");
    assert!(!proxy.connected());
    assert_eq!(snapshot(sandbox.home()), before);
}

#[test]
fn card_actions_have_help_and_check_arguments_first() {
    let sandbox = Sandbox::new();
    let output = sandbox.trello().args(["cards", "--help"]).output().unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    for word in ["archive", "unarchive", "complete"] {
        assert!(help.contains(word), "{word}: {help}");
    }
    let output = sandbox
        .trello()
        .args(["cards", "complete", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    for text in [
        "<CARD>",
        "--list <NAME|ID>",
        "--keep-due",
        "TRELLO_DONE_LIST",
    ] {
        assert!(help.contains(text), "{text}: {help}");
    }

    fails(&mut sandbox.trello(), &["cards", "archive"], 2);
    fails(&mut sandbox.trello(), &["cards", "unarchive", ".."], 2);
    let stderr = fails(
        &mut sandbox.trello(),
        &["cards", "complete", "c1", "--list", ""],
        2,
    );
    assert!(stderr.contains("--list is empty"), "{stderr}");
    for action in ["archive", "unarchive", "complete"] {
        let stderr = fails(&mut sandbox.trello(), &["cards", action, "c1"], 3);
        assert!(stderr.contains("missing Trello API key"), "{stderr}");
    }
}

#[test]
fn card_action_dry_runs_send_nothing() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let before = snapshot(sandbox.home());
    let id = "0123456789abcdef01234567";
    let url = "https://trello.com/c/AbCd1234/42-write-report";
    for (args, done_list, path, params, lookups) in [
        (
            &["cards", "archive", "c1"][..],
            None,
            "/1/cards/c1",
            json!([{"name": "closed", "value": "true"}]),
            false,
        ),
        (
            &["cards", "unarchive", url],
            None,
            "/1/cards/AbCd1234",
            json!([{"name": "closed", "value": "false"}]),
            false,
        ),
        (
            &["cards", "complete", "c1"],
            None,
            "/1/cards/c1",
            json!([
                {"name": "idList", "value": "LIST_ID"},
                {"name": "dueComplete", "value": "true"},
            ]),
            true,
        ),
        (
            &["cards", "complete", "c1", "--keep-due"],
            Some(id),
            "/1/cards/c1",
            json!([{"name": "idList", "value": id}]),
            false,
        ),
    ] {
        let mut command = proxy.trello(&sandbox);
        if let Some(list) = done_list {
            command.env("TRELLO_DONE_LIST", list);
        }
        let output = command
            .args(args)
            .args(["--dry-run", "-o", "json"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(plan["command"], format!("cards {}", args[1]), "{args:?}");
        assert_eq!(plan["method"], "PUT", "{args:?}");
        assert_eq!(plan["path"], path, "{args:?}");
        assert_eq!(plan["params"], params, "{args:?}");
        let steps = plan["steps"].to_string();
        assert_eq!(
            steps.contains("/lists?filter=open"),
            lookups,
            "{args:?}: {steps}"
        );
    }
    let output = proxy
        .trello(&sandbox)
        .env("TRELLO_API_KEY", "key-secret-1")
        .env("TRELLO_API_TOKEN", "token-secret-1")
        .args([
            "cards",
            "complete",
            "token-secret-1",
            "--list",
            "key-secret-1",
        ])
        .args(["--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("secret-1"), "{stdout}");
    assert!(!proxy.connected());
    assert_eq!(snapshot(sandbox.home()), before);
}

#[test]
fn card_actions_report_network_failure_without_secrets() {
    for (args, method) in [
        (&["cards", "archive", "c1"][..], "PUT"),
        (&["cards", "complete", "c1"], "GET"),
    ] {
        let output = offline_with_credentials(&Sandbox::new())
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(5), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(method), "{args:?}: {stderr}");
        assert!(
            !stderr.contains("key-secret-1") && !stderr.contains("token-secret-1"),
            "{stderr}"
        );
    }
}

#[test]
fn trello_urls_work_as_ids_in_dry_runs() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let url = "https://trello.com/c/AbCd1234/42-write-report";
    for (args, path) in [
        (&["cards", "get", url][..], "/1/cards/AbCd1234"),
        (&["cards", "next", url], "/1/cards/AbCd1234"),
        (
            &["members", "get", "https://trello.com/u/ada/boards"],
            "/1/members/ada",
        ),
    ] {
        let output = proxy
            .trello(&sandbox)
            .args(args)
            .args(["--dry-run", "-o", "json"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(plan["path"], path, "{args:?}");
    }
    let stderr = fails(
        &mut sandbox.trello(),
        &["boards", "get", url, "--dry-run"],
        2,
    );
    assert!(
        stderr.contains("<ID> takes a board ID or URL, but the URL given is a card URL"),
        "{stderr}"
    );
    let stderr = fails(
        &mut sandbox.trello(),
        &[
            "cards",
            "next",
            "https://trello.com/b/Zz9Yy8Xx",
            "--dry-run",
        ],
        2,
    );
    assert!(stderr.contains("<CARD> takes a card ID or URL"), "{stderr}");
    assert!(!proxy.connected());
}

#[test]
fn card_move_reports_network_failure_without_secrets() {
    let output = offline_with_credentials(&Sandbox::new())
        .args(["cards", "previous", "c1"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("GET"), "{stderr}");
    assert!(
        !stderr.contains("key-secret-1") && !stderr.contains("token-secret-1"),
        "{stderr}"
    );
}

#[test]
fn attachment_upload_dry_run_names_the_file_without_sending() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let file = sandbox.home().join("photo.png");
    fs::write(&file, b"png bytes").unwrap();
    let before = snapshot(sandbox.home());
    let output = proxy
        .trello(&sandbox)
        .args(["cards", "attachments", "create", "c1", "--name", "Photo"])
        .args(["--file", file.to_str().unwrap(), "--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["command"], "cards attachments create");
    assert_eq!(plan["path"], "/1/cards/c1/attachments");
    assert_eq!(
        plan["body"],
        json!({
            "mode": "multipart",
            "media_type": "multipart/form-data",
            "files": [file.to_str().unwrap()],
        })
    );
    assert_eq!(plan["params"], json!([{"name": "name", "value": "Photo"}]));
    assert!(!proxy.connected());
    assert_eq!(snapshot(sandbox.home()), before);
}

#[test]
fn unreadable_upload_files_exit_1_before_any_request() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let missing = sandbox.home().join("missing.png");
    for dry_run in [true, false] {
        let mut command = proxy.trello(&sandbox);
        command.args(["cards", "attachments", "create", "c1", "--file"]);
        command.arg(&missing);
        if dry_run {
            command.arg("--dry-run");
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty());
    }
    assert!(!proxy.connected());
}

#[test]
fn form_uploads_cannot_read_stdin() {
    let output = Sandbox::new()
        .trello()
        .args([
            "cards",
            "create",
            "--id-list",
            "l1",
            "--form",
            "fileSource=@-",
        ])
        .write_stdin("bytes")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot read stdin"), "{stderr}");
}

#[test]
fn live_upload_reports_network_failure_without_secrets() {
    let sandbox = Sandbox::new();
    let file = sandbox.home().join("notes.txt");
    fs::write(&file, b"notes").unwrap();
    let output = offline_with_credentials(&sandbox)
        .args(["cards", "attachments", "create", "c1", "--file"])
        .arg(&file)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("POST"), "{stderr}");
    assert!(
        !stderr.contains("key-secret-1") && !stderr.contains("token-secret-1"),
        "{stderr}"
    );
    assert_eq!(fs::read(&file).unwrap(), b"notes");
}

#[test]
fn webhooks_help_lists_operations() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .trello()
        .args(["webhooks", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    for operation in ["create", "get", "update", "delete", "field"] {
        assert!(help.contains(operation), "{operation}: {help}");
    }
    let output = sandbox
        .trello()
        .args(["webhooks", "create", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    for text in [
        "--callback-url",
        "--id-model",
        "--active",
        "Request: POST /1/webhooks",
    ] {
        assert!(help.contains(text), "{text}: {help}");
    }
    fails(&mut sandbox.trello(), &["webhooks"], 2);
}

#[test]
fn webhooks_need_credentials_and_valid_arguments() {
    let stderr = fails(&mut Sandbox::new().trello(), &["webhooks", "get", "w1"], 3);
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
    let sandbox = Sandbox::new();
    for args in [
        &["webhooks", "get"][..],
        &["webhooks", "create", "--id-model", "b1"],
        &["webhooks", "update", "w1", "--active", "maybe"],
        &["webhooks", "field", "get", "w1"],
    ] {
        fails(&mut sandbox.trello(), args, 2);
    }
}

#[test]
fn webhook_dry_runs_send_nothing() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let before = snapshot(sandbox.home());
    let output = proxy
        .trello(&sandbox)
        .args([
            "webhooks",
            "create",
            "--callback-url",
            "https://example.com/hook",
        ])
        .args(["--id-model", "b1", "--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["command"], "webhooks create");
    assert_eq!(plan["method"], "POST");
    assert_eq!(plan["path"], "/1/webhooks");
    assert!(!proxy.connected());
    assert_eq!(snapshot(sandbox.home()), before);
}

#[test]
fn webhooks_report_network_failure_without_secrets() {
    let output = offline_with_credentials(&Sandbox::new())
        .args(["webhooks", "delete", "w1"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("DELETE"), "{stderr}");
    assert!(
        !stderr.contains("key-secret-1") && !stderr.contains("token-secret-1"),
        "{stderr}"
    );
}

#[test]
fn tokens_help_lists_operations() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .trello()
        .args(["tokens", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    for operation in ["get", "delete", "member", "webhooks"] {
        assert!(help.contains(operation), "{operation}: {help}");
    }
    let output = sandbox
        .trello()
        .args(["tokens", "webhooks", "create", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    for text in [
        "--callback-url",
        "--id-model",
        "Request: POST /1/tokens/{token}/webhooks",
    ] {
        assert!(help.contains(text), "{text}: {help}");
    }
    fails(&mut sandbox.trello(), &["tokens"], 2);
}

#[test]
fn tokens_need_credentials_and_valid_arguments() {
    let stderr = fails(&mut Sandbox::new().trello(), &["tokens", "get", "t1"], 3);
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
    let sandbox = Sandbox::new();
    for args in [
        &["tokens", "get"][..],
        &["tokens", "get", "t1", "--webhooks", "maybe"],
        &["tokens", "webhooks", "get", "t1"],
        &["tokens", "webhooks", "create", "t1", "--id-model", "b1"],
    ] {
        fails(&mut sandbox.trello(), args, 2);
    }
}

#[test]
fn token_dry_runs_send_nothing_and_hide_the_token() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let before = snapshot(sandbox.home());
    let output = proxy
        .trello(&sandbox)
        .args(["tokens", "webhooks", "create", "inspected-token-0123456789"])
        .args([
            "--callback-url",
            "https://example.com/hook",
            "--id-model",
            "b1",
        ])
        .args(["--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(!stdout.contains("inspected-token-0123456789"), "{stdout}");
    let plan: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(plan["command"], "tokens webhooks create");
    assert_eq!(plan["method"], "POST");
    assert_eq!(plan["path"], "/1/tokens/<redacted>/webhooks");
    assert!(!proxy.connected());
    assert_eq!(snapshot(sandbox.home()), before);
}

#[test]
fn tokens_report_network_failure_without_secrets() {
    // The token argument need not be the configured one; it is hidden too.
    let output = offline_with_credentials(&Sandbox::new())
        .args(["tokens", "delete", "inspected-token-0123456789"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("DELETE"), "{stderr}");
    for secret in [
        "key-secret-1",
        "token-secret-1",
        "inspected-token-0123456789",
    ] {
        assert!(!stderr.contains(secret), "{secret}: {stderr}");
    }
}

#[test]
fn custom_fields_help_lists_operations() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .trello()
        .args(["custom-fields", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    for operation in ["create", "get", "update", "delete", "options"] {
        assert!(help.contains(operation), "{operation}: {help}");
    }
    let output = sandbox
        .trello()
        .args(["custom-fields", "create", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    for text in [
        "--id-model",
        "--type",
        "--body",
        "Request: POST /1/customFields",
    ] {
        assert!(help.contains(text), "{text}: {help}");
    }
    fails(&mut sandbox.trello(), &["custom-fields"], 2);
}

#[test]
fn custom_fields_need_credentials_and_valid_arguments() {
    let stderr = fails(
        &mut Sandbox::new().trello(),
        &["custom-fields", "get", "f1"],
        3,
    );
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
    let sandbox = Sandbox::new();
    for args in [
        &["custom-fields", "get"][..],
        &["custom-fields", "create", "--name", "Priority"],
        &[
            "custom-fields",
            "update",
            "f1",
            "--display-card-front",
            "maybe",
        ],
        &["custom-fields", "create", "--body", "{"],
        &["custom-fields", "options", "get", "f1"],
    ] {
        fails(&mut sandbox.trello(), args, 2);
    }
}

#[test]
fn custom_field_dry_runs_send_nothing() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let before = snapshot(sandbox.home());
    let output = proxy
        .trello(&sandbox)
        .args(["custom-fields", "create", "--id-model", "b1"])
        .args(["--model-type", "board", "--name", "Priority"])
        .args(["--type", "checkbox", "--pos", "top"])
        .args(["--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["command"], "custom-fields create");
    assert_eq!(plan["method"], "POST");
    assert_eq!(plan["path"], "/1/customFields");
    assert_eq!(plan["body"]["mode"], "json");
    assert!(!proxy.connected());
    assert_eq!(snapshot(sandbox.home()), before);
}

#[test]
fn custom_fields_report_network_failure_without_secrets() {
    let output = offline_with_credentials(&Sandbox::new())
        .args(["custom-fields", "options", "delete", "f1", "o1"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("DELETE"), "{stderr}");
    assert!(
        !stderr.contains("key-secret-1") && !stderr.contains("token-secret-1"),
        "{stderr}"
    );
}

#[test]
fn notifications_help_lists_operations() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .trello()
        .args(["notifications", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    for operation in [
        "get",
        "update",
        "read-all",
        "unread",
        "board",
        "card",
        "member-creator",
    ] {
        assert!(help.contains(operation), "{operation}: {help}");
    }
    let output = sandbox
        .trello()
        .args(["notifications", "read-all", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(
        help.contains("Request: POST /1/notifications/all/read"),
        "{help}"
    );
    fails(&mut sandbox.trello(), &["notifications"], 2);
}

#[test]
fn notifications_need_credentials_and_valid_arguments() {
    let stderr = fails(
        &mut Sandbox::new().trello(),
        &["notifications", "get", "n1"],
        3,
    );
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
    let sandbox = Sandbox::new();
    for args in [
        &["notifications", "get"][..],
        &["notifications", "update", "n1", "--unread", "maybe"],
        &["notifications", "read-all", "--read", "yes"],
        &["notifications", "field", "get", "n1"],
    ] {
        fails(&mut sandbox.trello(), args, 2);
    }
}

#[test]
fn notification_dry_runs_send_nothing() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let before = snapshot(sandbox.home());
    let output = proxy
        .trello(&sandbox)
        .args(["notifications", "read-all", "--ids", "n1,n2"])
        .args(["--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["command"], "notifications read-all");
    assert_eq!(plan["method"], "POST");
    assert_eq!(plan["path"], "/1/notifications/all/read");
    assert_eq!(plan["params"], json!([{"name": "ids", "value": "n1,n2"}]));
    assert!(!proxy.connected());
    assert_eq!(snapshot(sandbox.home()), before);
}

#[test]
fn notifications_report_network_failure_without_secrets() {
    let output = offline_with_credentials(&Sandbox::new())
        .args(["notifications", "update", "n1", "--unread", "false"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("PUT"), "{stderr}");
    assert!(
        !stderr.contains("key-secret-1") && !stderr.contains("token-secret-1"),
        "{stderr}"
    );
}

#[test]
fn workspaces_help_lists_operations() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .trello()
        .args(["workspaces", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    for operation in [
        "create",
        "get",
        "update",
        "delete",
        "boards",
        "members",
        "memberships",
        "exports",
        "tags",
        "logo",
        "prefs",
    ] {
        assert!(help.contains(operation), "{operation}: {help}");
    }
    let output = sandbox
        .trello()
        .args(["workspaces", "members", "invite", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("--email"), "{help}");
    assert!(
        help.contains("Request: PUT /1/organizations/{id}/members"),
        "{help}"
    );
    fails(&mut sandbox.trello(), &["workspaces"], 2);
}

#[test]
fn workspaces_need_credentials_and_valid_arguments() {
    let stderr = fails(
        &mut Sandbox::new().trello(),
        &["workspaces", "get", "o1"],
        3,
    );
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
    let sandbox = Sandbox::new();
    for args in [
        &["workspaces", "get"][..],
        &["workspaces", "create", "--name", "acme"],
        &[
            "workspaces",
            "members",
            "invite",
            "o1",
            "--email",
            "a@example.com",
        ],
        &["workspaces", "members", "update", "o1", "m1"],
        &[
            "workspaces",
            "exports",
            "create",
            "o1",
            "--attachments",
            "maybe",
        ],
        &[
            "workspaces",
            "update",
            "o1",
            "--prefs-google-apps-version",
            "two",
        ],
    ] {
        fails(&mut sandbox.trello(), args, 2);
    }
}

#[test]
fn workspace_dry_runs_send_nothing() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let file = sandbox.home().join("logo.png");
    fs::write(&file, b"png bytes").unwrap();
    let before = snapshot(sandbox.home());
    let output = proxy
        .trello(&sandbox)
        .args(["workspaces", "create", "--display-name", "Acme Team"])
        .args(["--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["command"], "workspaces create");
    assert_eq!(plan["method"], "POST");
    assert_eq!(plan["path"], "/1/organizations");
    assert_eq!(
        plan["params"],
        json!([{"name": "displayName", "value": "Acme Team"}])
    );

    let output = proxy
        .trello(&sandbox)
        .args(["workspaces", "logo", "create", "o1", "--file"])
        .arg(&file)
        .args(["--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["path"], "/1/organizations/o1/logo");
    assert_eq!(plan["body"]["mode"], "multipart");
    assert!(!proxy.connected());
    assert_eq!(snapshot(sandbox.home()), before);
}

#[test]
fn workspaces_report_network_failure_without_secrets() {
    let output = offline_with_credentials(&Sandbox::new())
        .args(["workspaces", "members", "delete", "o1", "m1"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("DELETE"), "{stderr}");
    assert!(
        !stderr.contains("key-secret-1") && !stderr.contains("token-secret-1"),
        "{stderr}"
    );
}

#[test]
fn members_help_lists_operations() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .trello()
        .args(["members", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    for operation in [
        "get",
        "update",
        "boards",
        "board-stars",
        "notifications",
        "saved-searches",
        "custom-emoji",
        "notification-channel-settings",
    ] {
        assert!(help.contains(operation), "{operation}: {help}");
    }
    let output = sandbox
        .trello()
        .args(["members", "avatar", "create", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("--file <PATH>"), "{help}");
    assert!(
        help.contains("Request: POST /1/members/{id}/avatar"),
        "{help}"
    );
    fails(&mut sandbox.trello(), &["members"], 2);
}

#[test]
fn members_need_credentials_and_valid_arguments() {
    let stderr = fails(&mut Sandbox::new().trello(), &["members", "get", "me"], 3);
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
    let sandbox = Sandbox::new();
    for args in [
        &["members", "get"][..],
        &["members", "avatar", "create", "me"],
        &["members", "board-stars", "create", "me", "--pos", "top"],
        &["members", "notifications", "list", "me", "--limit", "many"],
        &["members", "update", "me", "--prefs-color-blind", "maybe"],
        &[
            "members",
            "notification-channel-settings",
            "update",
            "me",
            "--channel",
            "email",
            "--blocked-keys",
            "[",
        ],
    ] {
        fails(&mut sandbox.trello(), args, 2);
    }
}

#[test]
fn member_dry_runs_send_nothing() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let file = sandbox.home().join("avatar.png");
    fs::write(&file, b"png bytes").unwrap();
    let before = snapshot(sandbox.home());
    let output = proxy
        .trello(&sandbox)
        .args(["members", "notifications", "list", "me", "--all"])
        .args(["--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["command"], "members notifications list");
    assert_eq!(plan["path"], "/1/members/me/notifications");
    assert_eq!(plan["pagination"], "all");

    let output = proxy
        .trello(&sandbox)
        .args(["members", "avatar", "create", "me", "--file"])
        .arg(&file)
        .args(["--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["method"], "POST");
    assert_eq!(plan["body"]["mode"], "multipart");
    assert_eq!(plan["body"]["files"], json!([file.to_str().unwrap()]));
    assert!(!proxy.connected());
    assert_eq!(snapshot(sandbox.home()), before);
}

#[test]
fn members_report_network_failure_without_secrets() {
    let output = offline_with_credentials(&Sandbox::new())
        .args(["members", "board-stars", "delete", "me", "s1"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("DELETE"), "{stderr}");
    assert!(
        !stderr.contains("key-secret-1") && !stderr.contains("token-secret-1"),
        "{stderr}"
    );
}

#[test]
fn labels_help_lists_operations_and_colors() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .trello()
        .args(["labels", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    for operation in ["get", "create", "update", "delete", "field"] {
        assert!(help.contains(operation), "{operation}: {help}");
    }
    let output = sandbox
        .trello()
        .args(["labels", "create", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("Request: POST /1/labels"), "{help}");
    assert!(help.contains("lime"), "{help}");
    fails(&mut sandbox.trello(), &["labels"], 2);
}

#[test]
fn labels_need_credentials_and_valid_arguments() {
    let stderr = fails(&mut Sandbox::new().trello(), &["labels", "get", "lb1"], 3);
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
    let sandbox = Sandbox::new();
    for args in [
        &["labels", "get"][..],
        &["labels", "create", "--name", "x", "--color", "red"],
        &["labels", "field", "update", "lb1", "color"],
    ] {
        fails(&mut sandbox.trello(), args, 2);
    }
}

#[test]
fn label_dry_run_sends_nothing() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let before = snapshot(sandbox.home());
    let output = proxy
        .trello(&sandbox)
        .args(["labels", "update", "lb1", "--color", "green"])
        .args(["--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["command"], "labels update");
    assert_eq!(plan["method"], "PUT");
    assert_eq!(plan["path"], "/1/labels/lb1");
    assert_eq!(plan["params"], json!([{"name": "color", "value": "green"}]));
    assert!(!proxy.connected());
    assert_eq!(snapshot(sandbox.home()), before);
}

#[test]
fn labels_report_network_failure_without_secrets() {
    let output = offline_with_credentials(&Sandbox::new())
        .args(["labels", "create", "--name", "x", "--color", "red"])
        .args(["--id-board", "b1"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("POST"), "{stderr}");
    assert!(
        !stderr.contains("key-secret-1") && !stderr.contains("token-secret-1"),
        "{stderr}"
    );
}

#[test]
fn checklists_help_lists_operations() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .trello()
        .args(["checklists", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    for operation in ["get", "create", "update", "delete", "check-items", "cards"] {
        assert!(help.contains(operation), "{operation}: {help}");
    }
    let output = sandbox
        .trello()
        .args(["checklists", "check-items", "create", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(
        help.contains("Request: POST /1/checklists/{id}/checkItems"),
        "{help}"
    );
    fails(&mut sandbox.trello(), &["checklists"], 2);
}

#[test]
fn checklists_need_credentials_and_valid_arguments() {
    let stderr = fails(
        &mut Sandbox::new().trello(),
        &["checklists", "get", "cl1"],
        3,
    );
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
    let sandbox = Sandbox::new();
    for args in [
        &["checklists", "get"][..],
        &["checklists", "create", "--name", "x"],
        &[
            "checklists",
            "check-items",
            "create",
            "cl1",
            "--checked",
            "maybe",
        ],
        &["checklists", "check-items", "delete", "cl1"],
    ] {
        fails(&mut sandbox.trello(), args, 2);
    }
}

#[test]
fn checklist_item_dry_run_sends_nothing() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let before = snapshot(sandbox.home());
    let output = proxy
        .trello(&sandbox)
        .args([
            "checklists",
            "check-items",
            "create",
            "cl1",
            "--name",
            "Ship",
        ])
        .args(["--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["command"], "checklists check-items create");
    assert_eq!(plan["method"], "POST");
    assert_eq!(plan["path"], "/1/checklists/cl1/checkItems");
    assert_eq!(plan["params"], json!([{"name": "name", "value": "Ship"}]));
    assert!(!proxy.connected());
    assert_eq!(snapshot(sandbox.home()), before);
}

#[test]
fn checklists_report_network_failure_without_secrets() {
    let output = offline_with_credentials(&Sandbox::new())
        .args(["checklists", "delete", "cl1"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("DELETE"), "{stderr}");
    assert!(
        !stderr.contains("key-secret-1") && !stderr.contains("token-secret-1"),
        "{stderr}"
    );
}

#[test]
fn search_help_lists_operations_and_the_query_flag() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .trello()
        .args(["search", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("all") && help.contains("members"), "{help}");
    assert!(help.contains("--api-query <API_QUERY>"), "{help}");
    let output = sandbox
        .trello()
        .args(["search", "members", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("Request: GET /1/search/members"), "{help}");
}

#[test]
fn search_needs_credentials_and_valid_arguments() {
    let stderr = fails(
        &mut Sandbox::new().trello(),
        &["search", "--api-query", "x"],
        3,
    );
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
    let sandbox = Sandbox::new();
    for args in [
        &["search"][..],
        &["search", "members"],
        &["search", "--api-query", "x", "--cards-limit", "many"],
        &["search", "--api-query", "x", "--partial", "maybe"],
    ] {
        fails(&mut sandbox.trello(), args, 2);
    }
}

#[test]
fn search_dry_run_sends_nothing() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let before = snapshot(sandbox.home());
    let output = proxy
        .trello(&sandbox)
        .args(["search", "--api-query", "release", "--all"])
        .args(["--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["command"], "search all");
    assert_eq!(plan["path"], "/1/search");
    assert_eq!(plan["pagination"], "all");
    assert_eq!(
        plan["params"][0],
        json!({"name": "query", "value": "release"})
    );
    assert!(!proxy.connected());
    assert_eq!(snapshot(sandbox.home()), before);
}

#[test]
fn search_reports_network_failure_without_secrets() {
    let output = offline_with_credentials(&Sandbox::new())
        .args(["search", "members", "--api-query", "ada"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("GET"), "{stderr}");
    assert!(
        !stderr.contains("key-secret-1") && !stderr.contains("token-secret-1"),
        "{stderr}"
    );
}

#[test]
fn lists_help_lists_operations() {
    let sandbox = Sandbox::new();
    let output = sandbox.trello().args(["lists", "--help"]).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    for operation in [
        "get",
        "create",
        "update",
        "archive-all-cards",
        "move-all-cards",
        "cards",
        "id-board",
    ] {
        assert!(help.contains(operation), "{operation}: {help}");
    }
    let output = sandbox
        .trello()
        .args(["lists", "move-all-cards", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(
        help.contains("--id-board <ID_BOARD>") && help.contains("--id-list <ID_LIST>"),
        "{help}"
    );
    assert!(
        help.contains("Request: POST /1/lists/{id}/moveAllCards"),
        "{help}"
    );
    fails(&mut sandbox.trello(), &["lists"], 2);
}

#[test]
fn lists_need_credentials_and_valid_arguments() {
    let stderr = fails(&mut Sandbox::new().trello(), &["lists", "get", "l1"], 3);
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
    let sandbox = Sandbox::new();
    for args in [
        &["lists", "get"][..],
        &["lists", "create", "--name", "Doing"],
        &["lists", "update", "l1", "--subscribed", "maybe"],
    ] {
        fails(&mut sandbox.trello(), args, 2);
    }
}

#[test]
fn moving_all_cards_dry_run_sends_nothing() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let output = proxy
        .trello(&sandbox)
        .args(["lists", "move-all-cards", "l1", "--id-board", "b2"])
        .args(["--id-list", "l2", "--dry-run", "-o", "json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["command"], "lists move-all-cards");
    assert_eq!(plan["method"], "POST");
    assert_eq!(plan["path"], "/1/lists/l1/moveAllCards");
    assert_eq!(
        plan["params"],
        json!([{"name": "idBoard", "value": "b2"}, {"name": "idList", "value": "l2"}])
    );
    assert!(!proxy.connected());
}

#[test]
fn live_list_request_reports_network_failure_without_secrets() {
    let sandbox = Sandbox::new();
    let output = offline_with_credentials(&sandbox)
        .args(["lists", "archive-all-cards", "l1"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("POST"), "{stderr}");
    assert!(
        !stderr.contains("key-secret-1") && !stderr.contains("token-secret-1"),
        "{stderr}"
    );
}

#[cfg(feature = "skills")]
const SKILL_TARGETS: [(&str, &str); 3] = [
    ("claude-code", ".claude/skills/trello/SKILL.md"),
    ("codex", ".agents/skills/trello/SKILL.md"),
    ("copilot", ".copilot/skills/trello/SKILL.md"),
];

#[cfg(feature = "skills")]
fn skill_path(sandbox: &Sandbox, relative: &str) -> PathBuf {
    relative
        .split('/')
        .fold(sandbox.home().to_path_buf(), |path, part| path.join(part))
}

#[cfg(feature = "skills")]
#[test]
fn skill_group_is_advertised_with_its_targets() {
    let sandbox = Sandbox::new();
    sandbox
        .trello()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("skill"));
    let output = sandbox
        .trello()
        .args(["skill", "install", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    for (agent, _) in SKILL_TARGETS {
        assert!(help.contains(agent), "{agent}: {help}");
    }
}

#[cfg(feature = "skills")]
#[test]
fn skill_install_repeat_and_conflict_for_every_target() {
    for (agent, relative) in SKILL_TARGETS {
        let sandbox = Sandbox::new();
        let path = skill_path(&sandbox, relative);
        let destination = path.to_str().unwrap();

        // Offline and without credentials: Sandbox sets neither.
        let first = sandbox.json(&["skill", "install", agent]);
        assert_eq!(
            first,
            json!({"agent": agent, "destination": destination, "status": "installed"})
        );
        let skill = fs::read_to_string(&path).unwrap();
        assert!(skill.starts_with("---\nname: trello\n"), "{skill}");

        let again = sandbox.json(&["skill", "install", agent]);
        assert_eq!(again["status"], "unchanged", "{agent}");
        assert_eq!(fs::read_to_string(&path).unwrap(), skill);

        fs::write(&path, "edited by hand").unwrap();
        let output = sandbox
            .trello()
            .args(["skill", "install", agent, "-o", "json"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{agent}: {output:?}");
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("different content"), "{stderr}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "edited by hand");
    }
}

#[cfg(feature = "skills")]
#[test]
fn skill_dry_run_reports_create_reuse_and_conflict_and_writes_nothing() {
    for (agent, relative) in SKILL_TARGETS {
        let sandbox = Sandbox::new();
        let path = skill_path(&sandbox, relative);
        let preview = |sandbox: &Sandbox| {
            let before = snapshot(sandbox.home());
            let plan = sandbox.json(&["skill", "install", agent, "--dry-run"]);
            assert_eq!(
                snapshot(sandbox.home()),
                before,
                "{agent} wrote during dry-run"
            );
            plan
        };

        let create = preview(&sandbox);
        assert_eq!(create["dry_run"], true);
        assert_eq!(create["kind"], "skill");
        assert_eq!(create["command"], "skill install");
        assert_eq!(create["agent"], agent);
        assert_eq!(create["destination"], path.to_str().unwrap());
        assert_eq!(create["status"], "create");
        assert!(
            !sandbox
                .home()
                .join(relative.split('/').next().unwrap())
                .exists()
        );

        sandbox.json(&["skill", "install", agent]);
        assert_eq!(preview(&sandbox)["status"], "reuse");

        fs::write(&path, "edited by hand").unwrap();
        // A previewed conflict exits 0.
        assert_eq!(preview(&sandbox)["status"], "conflict");
    }
}

#[cfg(feature = "skills")]
#[test]
fn unknown_skill_targets_exit_2_before_writing() {
    let sandbox = Sandbox::new();
    let before = snapshot(sandbox.home());
    for args in [
        &["skill", "install", "vim"][..],
        &["skill", "install"],
        &["skill", "install", "Claude-Code"],
        &["skill", "install", "vim", "--dry-run"],
    ] {
        fails(&mut sandbox.trello(), args, 2);
    }
    assert_eq!(snapshot(sandbox.home()), before);
}

#[cfg(feature = "skills")]
#[test]
fn skill_results_use_the_output_formats_and_queries() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .trello()
        .args([
            "skill",
            "install",
            "codex",
            "-o",
            "yaml",
            "--query",
            "{agent, status}",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "agent: codex\nstatus: installed\n"
    );
}

#[cfg(not(feature = "skills"))]
#[test]
fn builds_without_skills_do_not_advertise_the_skill_group() {
    let sandbox = Sandbox::new();
    let output = sandbox.trello().arg("--help").output().unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(!help.contains("skill"), "{help}");
    fails(&mut sandbox.trello(), &["skill", "install", "codex"], 2);
}

/// A proxy address that records whether anything connected to it.
struct WatchedProxy {
    listener: std::net::TcpListener,
    url: String,
}

impl WatchedProxy {
    fn new() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        Self { listener, url }
    }

    /// A command with environment credentials and every request routed here.
    fn trello(&self, sandbox: &Sandbox) -> Command {
        let mut command = offline_with_credentials(sandbox);
        command
            .env("HTTPS_PROXY", &self.url)
            .env("https_proxy", &self.url)
            .args(["--timeout", "1"]);
        command
    }

    fn connected(&self) -> bool {
        self.listener.set_nonblocking(true).unwrap();
        match self.listener.accept() {
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => false,
            Err(error) => panic!("accept failed: {error}"),
        }
    }
}

/// Every file under `dir` and its contents.
fn snapshot(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files.insert(path.clone(), Vec::new());
                pending.push(path);
            } else {
                files.insert(path.clone(), fs::read(&path).unwrap());
            }
        }
    }
    files
}

/// Dry-runs across command families, with the stdin each one reads.
const DRY_RUNS: &[(&[&str], &str)] = &[
    (&["boards", "--fields", "name,url"], ""),
    (&["boards", "get", "b1"], ""),
    (
        &[
            "boards",
            "members",
            "invite",
            "b1",
            "--email",
            "a@example.com",
            "--body-file",
            "-",
        ],
        "{\"fullName\": \"Ada\"}",
    ),
    (&["auth", "login"], ""),
    (&["auth", "login", "--no-browser"], ""),
    (&["auth", "login", "--token-stdin"], "a-token-from-stdin\n"),
    (&["auth", "token", "an-argument-token"], ""),
    (&["auth", "status", "--check"], ""),
    (&["auth", "logout", "--revoke"], ""),
    (
        &[
            "profile",
            "set",
            "--api-key",
            "new-key-0123",
            "--default-output",
            "yaml",
        ],
        "",
    ),
    (&["profile", "list"], ""),
    (&["profile", "delete"], ""),
    (
        &[
            "boards",
            "exports",
            "download",
            "b1",
            "e1",
            "--download",
            "-",
        ],
        "",
    ),
];

#[test]
fn dry_run_makes_no_network_requests_and_writes_nothing() {
    let sandbox = Sandbox::new();
    sandbox
        .write_config("[profiles.default]\napi_key = \"profile-key-0123\"\ntoken_stored = true\n");
    let before = snapshot(sandbox.home());
    let proxy = WatchedProxy::new();
    for (args, stdin) in DRY_RUNS {
        let output = proxy
            .trello(&sandbox)
            .args(*args)
            .args(["--dry-run", "-o", "json"])
            .write_stdin(*stdin)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(plan["dry_run"], true, "{args:?}");
        let all = String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned();
        for secret in [
            "key-secret-1",
            "token-secret-1",
            "profile-key-0123",
            "new-key-0123",
            "a-token-from-stdin",
            "an-argument-token",
        ] {
            assert!(!all.contains(secret), "{args:?} leaked {secret}: {all}");
        }
    }
    assert!(!proxy.connected(), "a dry-run connected to the network");
    assert_eq!(snapshot(sandbox.home()), before, "a dry-run changed files");

    // The same proxy sees a live request, so the check above is meaningful.
    let output = proxy
        .trello(&sandbox)
        .args(["boards", "-o", "json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(proxy.connected(), "the live request did not use the proxy");
}

#[test]
fn dry_run_without_credentials_or_config_succeeds_and_creates_nothing() {
    let sandbox = Sandbox::new();
    for (args, stdin) in DRY_RUNS {
        let output = sandbox
            .trello()
            .args(*args)
            .args(["--dry-run", "--no-input", "-o", "json"])
            .write_stdin(*stdin)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    }
    assert!(
        snapshot(sandbox.home()).is_empty(),
        "a dry-run created files"
    );
}

#[test]
fn dry_run_plans_are_labeled_and_suppressed_by_output_none() {
    let sandbox = Sandbox::new();
    let args = ["boards", "--fields", "name,url", "--dry-run"];
    sandbox
        .trello()
        .args(args)
        .args(["-o", "jsonc"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("// trello dry-run\n{"));
    sandbox
        .trello()
        .args(args)
        .args(["-o", "yamlc"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("# trello dry-run\n"));
    sandbox
        .trello()
        .args(args)
        .args(["-o", "none"])
        .assert()
        .success()
        .stdout("")
        .stderr("");
}

#[test]
fn dry_run_still_rejects_invalid_input() {
    let sandbox = Sandbox::new();
    for (args, stdin, code) in [
        (&["boards", "get", "..", "--dry-run"][..], "", 2),
        (
            &[
                "boards",
                "members",
                "invite",
                "b1",
                "--email",
                "e",
                "--body",
                "{",
                "--dry-run",
            ],
            "",
            2,
        ),
        (&["auth", "token", "--token-stdin", "--dry-run"], "\n", 2),
        (
            &[
                "auth",
                "login",
                "--method",
                "token",
                "--scope",
                "read",
                "--dry-run",
            ],
            "",
            2,
        ),
        (&["profile", "set", "--dry-run"], "", 2),
    ] {
        let output = sandbox
            .trello()
            .args(args)
            .args(["-o", "json"])
            .write_stdin(stdin)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
    }
}

#[test]
fn dry_run_is_listed_in_help() {
    Sandbox::new()
        .trello()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("--dry-run"));
}

#[test]
fn query_filters_results_with_jq_cardinality() {
    let sandbox = sandbox_with_profiles();
    for (query, expected) in [
        ("map(.profile)", json!(["default", "work"])),
        (".[] | .profile", json!(["default", "work"])),
        (".[0].profile", json!("default")),
        (".[] | select(.profile == \"none\")", json!([])),
        (
            "[.[] | select(.output != null) | {profile, output}]",
            json!([{"profile": "work", "output": "tsv"}]),
        ),
        ("map(.profile) | @csv", json!("\"default\",\"work\"")),
    ] {
        assert_eq!(
            sandbox.json(&["profile", "list", "--query", query]),
            expected,
            "{query}"
        );
    }
    // Queries feed every output format.
    sandbox
        .trello()
        .args(["profile", "list", "--query", "map({profile})", "-o", "tsv"])
        .assert()
        .success()
        .stdout("profile\n\"default\"\n\"work\"\n");
}

#[test]
fn query_file_reads_a_file_or_stdin() {
    let sandbox = sandbox_with_profiles();
    let path = sandbox.home().join("filter.jq");
    fs::write(&path, "map(.profile)\n").unwrap();
    let path = path.to_str().unwrap().to_owned();
    assert_eq!(
        sandbox.json(&["profile", "list", "--query-file", &path]),
        json!(["default", "work"])
    );
    let output = sandbox
        .trello()
        .args(["profile", "list", "--query-file", "-", "-o", "json"])
        .write_stdin(".[1].profile")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"\"work\"\n");
}

#[test]
fn invalid_queries_exit_2_before_requests_or_changes() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    for args in [
        &["boards", "--query", ".["][..],
        &["boards", "--query", "env"],
        &["boards", "--query", "input"],
        &["profile", "set", "--api-key", "k", "--query", "map("],
        &["profile", "delete", "--query", "$ENV"],
        &["auth", "logout", "--query", "import \"x\" as x; ."],
        &["boards", "--dry-run", "--query", ".["],
        &["profile", "list", "--query", ".", "--query-file", "f.jq"],
    ] {
        let output = proxy
            .trello(&sandbox)
            .args(args)
            .args(["-o", "json"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
    }
    assert!(!proxy.connected(), "an invalid query reached the network");
    assert!(
        snapshot(sandbox.home()).is_empty(),
        "an invalid query changed files"
    );

    let output = sandbox
        .trello()
        .args(["profile", "list", "--query-file", "missing.jq"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
}

#[test]
fn only_one_option_may_read_stdin() {
    let sandbox = Sandbox::new();
    for args in [
        &["auth", "token", "--token-stdin", "--query-file", "-"][..],
        &["auth", "login", "--token-stdin", "--query-file", "-"],
        &[
            "boards",
            "members",
            "invite",
            "b1",
            "--email",
            "e",
            "--body-file",
            "-",
            "--query-file",
            "-",
        ],
    ] {
        let output = sandbox
            .trello()
            .args(args)
            .args(["--dry-run", "-o", "json"])
            .write_stdin(".")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("only one option may"), "{args:?}: {stderr}");
    }
}

#[test]
fn dry_run_checks_query_syntax_and_renders_the_full_plan() {
    let sandbox = Sandbox::new();
    let plan = sandbox.json(&[
        "boards",
        "--fields",
        "name",
        "--dry-run",
        "--query",
        ".[0].name",
    ]);
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["path"], "/1/members/me/boards");
}

#[test]
fn evaluation_failures_exit_6_without_stdout() {
    let sandbox = sandbox_with_profiles();
    for (query, message) in [
        ("error(\"stop here\")", "query failed: stop here"),
        (".[0].profile.x", "query failed: cannot index"),
        ("[range(1e9)]", "128 MiB memory limit"),
        ("def f: [f]; f", "query worker stopped unexpectedly"),
    ] {
        for format in ["json", "none"] {
            let output = sandbox
                .trello()
                .args(["profile", "list", "--query", query, "-o", format])
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(6), "{query}: {output:?}");
            assert!(output.stdout.is_empty(), "{query}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(message), "{query}: {stderr}");
            assert!(!stderr.contains("changes were made"), "{query}: {stderr}");
        }
    }
}

#[test]
fn slow_queries_stop_at_the_time_limit() {
    let sandbox = Sandbox::new();
    let start = std::time::Instant::now();
    let output = sandbox
        .trello()
        .args(["profile", "list", "--query", "last(range(infinite))"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(6), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("5-second time limit"));
    let elapsed = start.elapsed();
    assert!(elapsed < std::time::Duration::from_secs(15), "{elapsed:?}");
}

#[test]
fn a_query_failing_after_a_change_says_the_change_was_made() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .trello()
        .args([
            "profile",
            "set",
            "--api-key",
            "k1",
            "--query",
            "error(\"x\")",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(6), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("changes were made"), "{stderr}");
    assert_eq!(
        sandbox.json(&["profile", "list", "--query", ".[0].api_key_configured"]),
        json!(true)
    );
}

#[test]
fn query_options_are_described_in_help() {
    let output = Sandbox::new().trello().arg("--help").output().unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("--query <EXPR>"), "{help}");
    assert!(help.contains("--query-file <PATH|->"), "{help}");
}

#[test]
fn all_is_offered_only_where_the_inventory_has_a_paging_rule() {
    let sandbox = Sandbox::new();
    let output = sandbox
        .trello()
        .args(["boards", "actions", "list", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("--all"), "{help}");
    assert!(
        help.contains("cannot be used with --before, --limit, --page, --since"),
        "{help}"
    );
    for args in [&["boards", "get", "b1", "--all"][..], &["boards", "--all"]] {
        let output = sandbox.trello().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
    }
}

#[test]
fn all_rejects_explicit_page_controls() {
    let sandbox = Sandbox::new();
    for control in [
        &["--limit", "5"][..],
        &["--before", "a1"],
        &["--since", "a1"],
        &["--page", "2"],
    ] {
        let output = sandbox
            .trello()
            .args(["boards", "actions", "list", "b1", "--all", "--dry-run"])
            .args(control)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{control:?}: {output:?}");
        assert!(output.stdout.is_empty());
    }
    // Without --all the same controls page by hand.
    let plan = sandbox.json(&[
        "boards",
        "actions",
        "list",
        "b1",
        "--limit",
        "5",
        "--before",
        "a1",
        "--dry-run",
    ]);
    assert_eq!(plan["pagination"], "single");
    assert_eq!(
        plan["params"],
        json!([{"name": "limit", "value": "5"}, {"name": "before", "value": "a1"}])
    );
}

#[test]
fn all_dry_run_plans_every_page() {
    let sandbox = Sandbox::new();
    let plan = sandbox.json(&[
        "boards",
        "actions",
        "list",
        "b1",
        "--all",
        "--filter",
        "createCard",
        "--dry-run",
    ]);
    assert_eq!(plan["pagination"], "all");
    assert_eq!(
        plan["params"],
        json!([
            {"name": "filter", "value": "createCard"},
            {"name": "limit", "value": "1000"},
        ])
    );
    let steps = plan["steps"].to_string();
    assert!(
        steps.contains("Fetch every page of items, 1000 per page"),
        "{steps}"
    );

    let plan = sandbox.json(&["boards", "actions", "list", "b1", "--dry-run"]);
    assert_eq!(plan["pagination"], "single");
}

#[test]
fn all_without_network_access_fails_without_stdout() {
    let sandbox = Sandbox::new();
    let output = offline_with_credentials(&sandbox)
        .args(["boards", "actions", "list", "b1", "--all", "-o", "json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
}

const DOWNLOAD: [&str; 5] = ["boards", "exports", "download", "b1", "e1"];

#[test]
fn live_downloads_reject_output_and_query_flags_before_any_request() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let target = sandbox.home().join("export.json");
    let target = target.to_str().unwrap();
    for extra in [
        &["--download", "-", "-o", "json"][..],
        &["--download", target, "--output", "none"],
        &["--download", "-", "--query", "."],
        &["--download", "-", "--query-file", "-"],
    ] {
        let output = proxy
            .trello(&sandbox)
            .args(DOWNLOAD)
            .args(extra)
            .write_stdin(".")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{extra:?}: {output:?}");
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("--download"), "{extra:?}: {stderr}");
    }
    assert!(!proxy.connected());
    assert!(!sandbox.home().join("export.json").exists());
}

#[test]
fn download_is_rejected_on_routes_without_a_binary_response() {
    let sandbox = Sandbox::new();
    for dry_run in [false, true] {
        let mut command = sandbox.trello();
        command.args(["boards", "get", "b1", "--download", "-"]);
        if dry_run {
            command.arg("--dry-run");
        }
        command.assert().code(2).stdout("");
    }
    // Binary routes require a destination.
    sandbox.trello().args(DOWNLOAD).assert().code(2).stdout("");
}

#[test]
fn download_dry_runs_accept_output_and_query_and_create_nothing() {
    let sandbox = Sandbox::new();
    let target = sandbox.home().join("export.json");
    let before = snapshot(sandbox.home());
    let output = sandbox
        .trello()
        .args(DOWNLOAD)
        .args(["--download", target.to_str().unwrap(), "--dry-run"])
        .args(["-o", "json", "--query", ".download"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["download"], target.to_str().unwrap());
    assert_eq!(plan["kind"], "http");
    assert_eq!(snapshot(sandbox.home()), before);
}

#[test]
fn download_destinations_must_be_new_files_in_existing_directories() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let taken = sandbox.home().join("taken.json");
    fs::write(&taken, b"keep").unwrap();
    let orphan = sandbox.home().join("missing").join("export.json");
    for target in [&taken, &orphan] {
        for dry_run in [true, false] {
            let mut command = proxy.trello(&sandbox);
            command
                .args(DOWNLOAD)
                .args(["--download", target.to_str().unwrap()]);
            if dry_run {
                command.arg("--dry-run");
            }
            let output = command.output().unwrap();
            assert_eq!(output.status.code(), Some(1), "{target:?}: {output:?}");
            assert!(output.stdout.is_empty());
        }
    }
    assert!(!proxy.connected());
    assert_eq!(fs::read(&taken).unwrap(), b"keep");
    assert!(!sandbox.home().join("missing").exists());
}

#[test]
fn failed_file_downloads_leave_no_partial_files() {
    let sandbox = Sandbox::new();
    let dir = sandbox.home().join("exports");
    fs::create_dir(&dir).unwrap();
    let target = dir.join("export.json");
    let output = offline_with_credentials(&sandbox)
        // Output defaults from the environment are ignored by downloads.
        .env("TRELLO_OUTPUT", "table")
        .args(DOWNLOAD)
        .args(["--download", target.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("token-secret-1"), "{stderr}");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
}

#[test]
fn root_and_actions_help_list_action_and_reaction_operations() {
    let sandbox = Sandbox::new();
    sandbox
        .trello()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("actions"));
    let output = sandbox
        .trello()
        .args(["actions", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    for operation in [
        "get",
        "update",
        "delete",
        "reactions",
        "reactions-summary",
        "member-creator",
    ] {
        assert!(help.contains(operation), "{operation}: {help}");
    }
    let output = sandbox
        .trello()
        .args(["actions", "reactions", "create", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("<ID_ACTION>"), "{help}");
    assert!(help.contains("--short-name"), "{help}");
    assert!(
        help.contains("Request: POST /1/actions/{idAction}/reactions"),
        "{help}"
    );
    // A group without a default operation needs one named.
    fails(&mut sandbox.trello(), &["actions"], 2);
}

#[test]
fn actions_need_credentials_and_valid_arguments() {
    let stderr = fails(&mut Sandbox::new().trello(), &["actions", "get", "a1"], 3);
    assert!(stderr.contains("missing Trello API key"), "{stderr}");
    let sandbox = Sandbox::new();
    for args in [
        &["actions", "get"][..],
        &["actions", "update", "a1"],
        &["actions", "reactions", "list", "a1", "--emoji", "maybe"],
        &["actions", "nope"],
    ] {
        fails(&mut sandbox.trello(), args, 2);
    }
}

#[test]
fn reaction_dry_run_shows_the_json_body_without_sending() {
    let sandbox = Sandbox::new();
    let proxy = WatchedProxy::new();
    let output = proxy
        .trello(&sandbox)
        .args([
            "actions",
            "reactions",
            "create",
            "a1",
            "--short-name",
            "thumbsup",
            "--dry-run",
            "-o",
            "json",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["command"], "actions reactions create");
    assert_eq!(plan["method"], "POST");
    assert_eq!(plan["path"], "/1/actions/a1/reactions");
    assert_eq!(plan["body"]["mode"], "json");
    assert!(!proxy.connected());
}

#[test]
fn live_action_request_reports_network_failure_without_secrets() {
    let sandbox = Sandbox::new();
    let output = offline_with_credentials(&sandbox)
        .args(["actions", "delete", "a1"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("DELETE"), "{stderr}");
    assert!(
        !stderr.contains("key-secret-1") && !stderr.contains("token-secret-1"),
        "{stderr}"
    );
}
