//! End-to-end checks of the `trello` binary against an isolated config directory.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::{Value, json};
use trello_cli::config::{Platform, default_path};

const ENV_VARS: [&str; 6] = [
    "TRELLO_PROFILE",
    "TRELLO_OUTPUT",
    "TRELLO_API_KEY",
    "TRELLO_API_TOKEN",
    "TRELLO_TOKEN",
    "TRELLO_CA_BUNDLE",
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

#[test]
fn unimplemented_explicit_format_fails_before_writing_stdout() {
    let sandbox = Sandbox::new();
    sandbox
        .trello()
        .args(["profile", "list", "-o", "yaml"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::contains("not available"));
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
