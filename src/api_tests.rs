//! Request mappings for grouped commands: method, encoded path, query, and
//! body, checked for every route and in detail for the boards group.

use std::collections::BTreeSet;

use clap::error::ErrorKind;
use clap::{CommandFactory, FromArgMatches};
use serde_json::json;
use url::Url;

use super::*;
use crate::cli::{Cli, GlobalOptions};
use crate::error::ExitStatus;
use crate::http::test_server::{Reply, TestServer};
use crate::http::{ClientOptions, NetworkSettings};
use crate::inventory::Method;

struct NoStdin;

impl BodyInput for NoStdin {
    fn read_stdin(&mut self) -> std::io::Result<Vec<u8>> {
        panic!("stdin must not be read");
    }
}

struct StdinBytes(&'static [u8]);

impl BodyInput for StdinBytes {
    fn read_stdin(&mut self) -> std::io::Result<Vec<u8>> {
        Ok(self.0.to_vec())
    }
}

fn root() -> Command {
    augment(Cli::command())
}

fn parse(args: &[&str]) -> std::result::Result<ArgMatches, clap::Error> {
    root().try_get_matches_from(std::iter::once("trello").chain(args.iter().copied()))
}

/// Parse `args` as a grouped command and build its request.
fn request(args: &[&str]) -> Result<(&'static Route, ApiRequest)> {
    request_with(args, &mut NoStdin)
}

fn request_with(args: &[&str], input: &mut dyn BodyInput) -> Result<(&'static Route, ApiRequest)> {
    let matches = parse(args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
    let (route, sub) = selected(&matches).unwrap_or_else(|| panic!("{args:?}: no route"));
    Ok((route, build_request(route, sub, input)?))
}

fn url(request: &ApiRequest) -> Url {
    request.url(&Url::parse("https://api.trello.com").unwrap())
}

fn pairs(request: &ApiRequest) -> Vec<(String, String)> {
    url(request).query_pairs().into_owned().collect()
}

fn pair(name: &str, value: &str) -> (String, String) {
    (name.to_owned(), value.to_owned())
}

fn body_json(request: &ApiRequest) -> Value {
    let body = request.request_body().expect("a body");
    assert_eq!(body.content_type, "application/json");
    serde_json::from_slice(&body.bytes).unwrap()
}

fn sample_value(param: &Param) -> &'static str {
    match param.value_type {
        ValueType::Boolean => "true",
        ValueType::Integer => "7",
        ValueType::Number => "1.5",
        ValueType::Json => "{}",
        ValueType::String => "value",
    }
}

#[test]
fn every_inventory_route_builds_a_consistent_command() {
    let all = inventory::embedded().routes.iter();
    augment_with(Cli::command(), all).debug_assert();
    root().debug_assert();
}

#[test]
fn implemented_routes_are_listed_once() {
    let commands: Vec<&str> = routes().map(|r| r.command.as_str()).collect();
    assert_eq!(commands.len(), inventory::IMPLEMENTED.len());
    let unique: BTreeSet<&str> = commands.iter().copied().collect();
    assert_eq!(unique.len(), commands.len());
}

/// Every route, parsed with sample positionals and its required flags,
/// selects itself and maps to its method, encoded path, and parameters.
#[test]
fn every_inventory_route_maps_its_arguments() {
    let all: Vec<&'static Route> = inventory::embedded().routes.iter().collect();
    let tree = tree(all.iter().copied());
    let command = augment_with(Cli::command(), all.iter().copied());
    let upload = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(upload.path(), b"upload").unwrap();
    let upload_path = upload.path().display().to_string();
    for route in &all {
        let mut args: Vec<String> = vec!["trello".into()];
        args.extend(route.words().map(str::to_owned));
        let mut expected_path = route.path.clone();
        for param in &route.path_params {
            let value = match &param.value {
                Some(fixed) => fixed.clone(),
                None => {
                    let value = format!("{}-1", param.name);
                    args.push(value.clone());
                    value
                }
            };
            expected_path = expected_path.replace(&format!("{{{}}}", param.name), &value);
        }
        let mut expected_query = Vec::new();
        let mut expected_fields = Map::new();
        if route.response.kind == ResponseKind::Binary {
            args.extend(["--download".to_owned(), "-".to_owned()]);
        }
        let mut uploads = 0;
        for param in route.params.iter().filter(|p| p.required) {
            if param.location == ParamLocation::MultipartFile {
                args.push(format!("--{}", param.flag));
                args.push(upload_path.clone());
                uploads += 1;
                continue;
            }
            let value = sample_value(param);
            args.push(format!("--{}", param.flag));
            args.push(value.to_owned());
            match param.location {
                ParamLocation::Query => expected_query.push(pair(&param.name, value)),
                ParamLocation::Body => {
                    let typed = typed_value(param, value).unwrap();
                    let typed = if param.encoding == Encoding::Repeated {
                        Value::Array(vec![typed])
                    } else {
                        typed
                    };
                    expected_fields.insert(param.name.clone(), typed);
                }
                ParamLocation::MultipartFile => {}
            }
        }
        let matches = command
            .clone()
            .try_get_matches_from(&args)
            .unwrap_or_else(|error| panic!("{}: {error}", route.command));
        let (selected, sub) = selected_in(&tree, &matches).unwrap();
        assert_eq!(selected.command, route.command);
        let request = build_request(route, sub, &mut NoStdin)
            .unwrap_or_else(|error| panic!("{}: {error}", route.command));
        if uploads > 0 {
            let body = request.request_body().expect("an upload body");
            assert!(
                body.content_type
                    .starts_with("multipart/form-data; boundary="),
                "{}",
                route.command
            );
            assert!(request.is_transfer(), "{}", route.command);
        }
        assert_eq!(request.method(), route.method, "{}", route.command);
        assert_eq!(request.path(), expected_path, "{}", route.command);
        assert_eq!(pairs(&request), expected_query, "{}", route.command);
        if !expected_fields.is_empty() {
            assert_eq!(
                body_json(&request),
                Value::Object(expected_fields),
                "{}",
                route.command
            );
        }
    }
}

#[test]
fn default_boards_command_lists_the_members_boards() {
    for args in [
        &["boards", "--fields", "name,url"][..],
        &["boards", "list", "--fields", "name,url"],
    ] {
        let (route, request) = request(args).unwrap();
        assert_eq!(route.command, "boards list");
        assert_eq!(request.method(), Method::Get);
        assert_eq!(request.path(), "/1/members/me/boards");
        assert_eq!(pairs(&request), [pair("fields", "name,url")]);
    }
    let (route, request) = request(&["boards"]).unwrap();
    assert_eq!(route.command, "boards list");
    assert!(pairs(&request).is_empty());
}

#[test]
fn default_operation_arguments_exclude_other_operations() {
    let error = parse(&["boards", "--fields", "name", "get", "b1"]).unwrap_err();
    assert_ne!(error.kind(), ErrorKind::DisplayHelp);
}

#[test]
fn boards_get_and_cards_list_map_ids_and_fields() {
    let (_, get) = request(&["boards", "get", "b1", "--fields", "name,url"]).unwrap();
    assert_eq!((get.method(), get.path()), (Method::Get, "/1/boards/b1"));
    assert_eq!(pairs(&get), [pair("fields", "name,url")]);

    let (_, cards) = request(&["boards", "cards", "list", "b1"]).unwrap();
    assert_eq!(
        (cards.method(), cards.path()),
        (Method::Get, "/1/boards/b1/cards")
    );

    let (_, filtered) = request(&["boards", "cards", "filter", "b1", "visible"]).unwrap();
    assert_eq!(filtered.path(), "/1/boards/b1/cards/visible");
}

#[test]
fn ids_are_encoded_as_single_segments() {
    let (_, request) = request(&["boards", "get", "a/b c"]).unwrap();
    assert_eq!(request.path(), "/1/boards/a%2Fb%20c");
    let error = request_with(&["boards", "get", ".."], &mut NoStdin).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Usage);
}

#[test]
fn mutations_map_method_path_and_query() {
    let (_, create) = request(&[
        "boards",
        "create",
        "--name",
        "Plan",
        "--default-lists",
        "false",
    ])
    .unwrap();
    assert_eq!(
        (create.method(), create.path()),
        (Method::Post, "/1/boards")
    );
    assert_eq!(
        pairs(&create),
        [pair("name", "Plan"), pair("defaultLists", "false")]
    );

    let (_, update) = request(&["boards", "update", "b1", "--closed", "true"]).unwrap();
    assert_eq!(
        (update.method(), update.path()),
        (Method::Put, "/1/boards/b1")
    );
    assert_eq!(pairs(&update), [pair("closed", "true")]);

    let (_, delete) = request(&["boards", "delete", "b1"]).unwrap();
    assert_eq!(
        (delete.method(), delete.path()),
        (Method::Delete, "/1/boards/b1")
    );

    let (_, add) = request(&["boards", "members", "add", "b1", "m1", "--type", "normal"]).unwrap();
    assert_eq!(
        (add.method(), add.path()),
        (Method::Put, "/1/boards/b1/members/m1")
    );
    assert_eq!(pairs(&add), [pair("type", "normal")]);

    let (_, generate) = request(&["boards", "calendar-key", "generate", "b1"]).unwrap();
    assert_eq!(
        (generate.method(), generate.path()),
        (Method::Post, "/1/boards/b1/calendarKey/generate")
    );
}

#[test]
fn flags_validate_types_and_reject_duplicate_scalars() {
    for args in [
        &["boards", "update", "b1", "--closed", "yes"][..],
        &[
            "boards", "update", "b1", "--closed", "true", "--closed", "false",
        ],
        &["boards", "get", "b1", "--fields", "a", "--fields", "b"],
        &["boards", "create"],
        &["boards", "members", "invite", "b1"],
    ] {
        assert!(parse(args).is_err(), "{args:?} must be rejected");
    }
}

#[test]
fn global_options_are_accepted_after_the_operation() {
    let matches = parse(&[
        "boards",
        "get",
        "b1",
        "-o",
        "json",
        "--profile",
        "work",
        "--retries",
        "0",
    ])
    .unwrap();
    let global = GlobalOptions::from_arg_matches(&matches).unwrap();
    assert_eq!(global.profile.unwrap().as_str(), "work");
    assert_eq!(global.retries, Some(0));
}

#[test]
fn body_fields_become_a_json_body_next_to_query_flags() {
    let (_, invite) = request(&[
        "boards",
        "members",
        "invite",
        "b1",
        "--email",
        "a@example.com",
        "--full-name",
        "Ada L",
    ])
    .unwrap();
    assert_eq!(
        (invite.method(), invite.path()),
        (Method::Put, "/1/boards/b1/members")
    );
    assert_eq!(pairs(&invite), [pair("email", "a@example.com")]);
    assert_eq!(body_json(&invite), json!({"fullName": "Ada L"}));

    let (_, without) = request(&[
        "boards",
        "members",
        "invite",
        "b1",
        "--email",
        "a@example.com",
    ])
    .unwrap();
    assert!(without.request_body().is_none());
}

#[test]
fn body_and_body_file_replace_the_body_fields() {
    let (_, inline) = request(&[
        "boards",
        "members",
        "invite",
        "b1",
        "--email",
        "e",
        "--body",
        r#"{"fullName":"X"}"#,
    ])
    .unwrap();
    assert_eq!(body_json(&inline), json!({"fullName": "X"}));

    let (_, piped) = request_with(
        &[
            "boards",
            "members",
            "invite",
            "b1",
            "--email",
            "e",
            "--body-file",
            "-",
        ],
        &mut StdinBytes(br#"{"fullName":"Y"}"#),
    )
    .unwrap();
    assert_eq!(body_json(&piped), json!({"fullName": "Y"}));

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("body.json");
    std::fs::write(&path, r#"{"fullName":"Z"}"#).unwrap();
    let path = path.to_str().unwrap();
    let (_, file) = request(&[
        "boards",
        "members",
        "invite",
        "b1",
        "--email",
        "e",
        "--body-file",
        path,
        "--content-type",
        "application/json",
    ])
    .unwrap();
    assert_eq!(body_json(&file), json!({"fullName": "Z"}));
}

#[test]
fn body_options_are_validated() {
    let base = ["boards", "members", "invite", "b1", "--email", "e"];
    let with = |extra: &[&'static str]| -> Vec<&'static str> {
        base.iter().copied().chain(extra.iter().copied()).collect()
    };
    for args in [
        with(&["--body", "{}", "--full-name", "X"]),
        with(&["--body", "{}", "--body-file", "-"]),
        with(&["--content-type", "application/json"]),
    ] {
        assert!(
            parse(&args).is_err(),
            "{args:?} must be rejected by the parser"
        );
    }
    let invalid = request(&with(&["--body", "{"])).unwrap_err();
    assert_eq!(invalid.status(), ExitStatus::Usage);

    let undocumented =
        request(&with(&["--body-file", "-", "--content-type", "text/csv"])).unwrap_err();
    assert_eq!(undocumented.status(), ExitStatus::Usage);
    assert!(
        undocumented.to_string().contains("application/json"),
        "{undocumented}"
    );

    let missing = request(&with(&["--body-file", "/no/such/body.json"])).unwrap_err();
    assert_eq!(missing.status(), ExitStatus::Local);

    let bad_file =
        request_with(&with(&["--body-file", "-"]), &mut StdinBytes(b"nope")).unwrap_err();
    assert_eq!(bad_file.status(), ExitStatus::Usage);
}

#[test]
fn deprecated_operations_are_labelled_in_help() {
    let mut command = root();
    let boards = command.find_subcommand_mut("boards").unwrap();
    let plugins = boards.find_subcommand_mut("board-plugins").unwrap();
    let create = plugins.find_subcommand_mut("create").unwrap();
    assert!(
        create
            .get_about()
            .unwrap()
            .to_string()
            .starts_with("[deprecated]")
    );
    let help = create.render_help().to_string();
    assert!(
        help.contains("Request: POST /1/boards/{id}/boardPlugins"),
        "{help}"
    );
}

#[test]
fn help_text_is_plain() {
    assert_eq!(plain("a [fields](/cloud/x) list"), "a fields list");
    assert_eq!(plain("[a](u) and [b](v)"), "a and b");
    assert_eq!(plain("unclosed [x](y"), "unclosed [x](y");
    assert_eq!(plain("  [literal] text "), "[literal] text");
    assert_eq!(screaming("idExport"), "ID_EXPORT");
    assert_eq!(screaming("full-name"), "FULL_NAME");
    assert_eq!(screaming("id"), "ID");
}

#[test]
fn default_boards_command_sends_the_documented_request() {
    let server = TestServer::start(vec![Reply::json(
        200,
        r#"[{"name":"Roadmap","url":"https://trello.com/b/x"}]"#,
    )]);
    let client = HttpClient::new(ClientOptions {
        base_url: server.url(),
        env_proxy: false,
        ..ClientOptions::new(NetworkSettings::default())
    })
    .unwrap();
    let (_, request) = request(&["boards", "--fields", "name,url"]).unwrap();
    let credentials = Credentials::new("key-1", "token-1");

    let value = call(&client, &request, Some(&credentials)).unwrap();

    assert_eq!(
        value,
        json!([{"name": "Roadmap", "url": "https://trello.com/b/x"}])
    );
    let received = server.received();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].method, "GET");
    assert_eq!(received[0].target, "/1/members/me/boards?fields=name%2Curl");
    assert_eq!(
        received[0].header("authorization"),
        Some("OAuth oauth_consumer_key=\"key-1\", oauth_token=\"token-1\"")
    );
}

/// Parse against every inventory route, implemented or not, and build the
/// request. Upload routes arrive with their command groups.
fn any_request(args: &[&str]) -> Result<ApiRequest> {
    let all = || inventory::embedded().routes.iter();
    let matches = augment_with(Cli::command(), all())
        .try_get_matches_from(std::iter::once("trello").chain(args.iter().copied()))
        .map_err(|error| CliError::usage(error.to_string()))?;
    let (route, sub) = selected_in(&tree(all()), &matches).unwrap();
    build_request(route, sub, &mut NoStdin)
}

fn upload_file(dir: &tempfile::TempDir, name: &str) -> String {
    let path = dir.path().join(name);
    std::fs::write(&path, b"image bytes").unwrap();
    path.display().to_string()
}

#[test]
fn file_flags_and_forms_build_a_multipart_transfer() {
    let dir = tempfile::tempdir().unwrap();
    let file = upload_file(&dir, "logo.png");
    let request = any_request(&["workspaces", "logo", "create", "w1", "--file", &file]).unwrap();
    let body = request.request_body().unwrap();
    assert!(
        body.content_type
            .starts_with("multipart/form-data; boundary=")
    );
    let text = String::from_utf8_lossy(&body.bytes);
    assert!(
        text.contains("name=\"file\"; filename=\"logo.png\""),
        "{text}"
    );
    assert!(text.contains("image bytes"));
    assert!(request.is_transfer());

    // Text-only forms are not transfers, and query flags still apply.
    let request = any_request(&[
        "cards",
        "create",
        "--id-list",
        "l1",
        "--form",
        "desc=@@home",
    ])
    .unwrap();
    assert!(!request.is_transfer());
    assert_eq!(pairs(&request), [pair("idList", "l1")]);
    let body = request.request_body().unwrap();
    assert!(String::from_utf8_lossy(&body.bytes).contains("\r\n\r\n@home\r\n"));
}

#[test]
fn required_files_may_come_from_a_form_entry() {
    let dir = tempfile::tempdir().unwrap();
    let file = upload_file(&dir, "a.png");
    let form = format!("file=@{file}");
    assert!(any_request(&["members", "avatar", "create", "me", "--form", &form]).is_ok());

    let missing = any_request(&["members", "avatar", "create", "me"]).unwrap_err();
    assert_eq!(missing.status(), ExitStatus::Usage);
    let other = any_request(&["members", "avatar", "create", "me", "--form", "x=1"]).unwrap_err();
    assert_eq!(other.status(), ExitStatus::Usage);
    assert!(other.to_string().contains("--file"), "{other}");
    let twice = any_request(&[
        "members", "avatar", "create", "me", "--file", &file, "--form", &form,
    ])
    .unwrap_err();
    assert_eq!(twice.status(), ExitStatus::Usage);
}

#[test]
fn uploads_refuse_stdin_and_malformed_forms_at_parse_time() {
    for args in [
        &["members", "avatar", "create", "me", "--file", "-"][..],
        &["members", "avatar", "create", "me", "--form", "file=@-"],
        &["members", "avatar", "create", "me", "--form", "novalue"],
    ] {
        let error = any_request(args).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Usage, "{args:?}");
        assert!(
            error.to_string().contains("invalid value"),
            "{args:?}: {error}"
        );
    }
}

#[test]
fn missing_upload_files_exit_1() {
    let error = any_request(&[
        "members",
        "avatar",
        "create",
        "me",
        "--file",
        "/no/such/file.png",
    ])
    .unwrap_err();
    assert_eq!(error.status(), ExitStatus::Local);
}

#[test]
fn only_binary_routes_take_and_require_download() {
    let (route, request) = request(&[
        "boards",
        "exports",
        "download",
        "b1",
        "e1",
        "--download",
        "-",
    ])
    .unwrap();
    assert_eq!(route.response.kind, ResponseKind::Binary);
    assert!(request.is_transfer());
    let matches = parse(&[
        "boards",
        "exports",
        "download",
        "b1",
        "e1",
        "--download",
        "x.json",
    ])
    .unwrap();
    let (_, sub) = selected(&matches).unwrap();
    assert_eq!(download(sub), Some(Destination::File("x.json".into())));

    let missing = parse(&["boards", "exports", "download", "b1", "e1"]).unwrap_err();
    assert_eq!(missing.kind(), ErrorKind::MissingRequiredArgument);
    let elsewhere = parse(&["boards", "get", "b1", "--download", "-"]).unwrap_err();
    assert_eq!(elsewhere.kind(), ErrorKind::UnknownArgument);
    let empty = parse(&[
        "boards",
        "exports",
        "download",
        "b1",
        "e1",
        "--download",
        "",
    ]);
    assert!(empty.is_err());
}

/// Arguments, then the expected method, path, and query pairs.
type MappingCase<'a> = (&'a [&'a str], Method, &'a str, &'a [(&'a str, &'a str)]);

/// Every action and reaction command, with the request Trello documents
/// for it, written out independently of the inventory.
#[test]
fn action_commands_map_to_the_documented_requests() {
    let cases: &[MappingCase] = &[
        (
            &[
                "actions",
                "get",
                "a1",
                "--display",
                "true",
                "--member-fields",
                "fullName",
            ],
            Method::Get,
            "/1/actions/a1",
            &[("display", "true"), ("member_fields", "fullName")],
        ),
        (
            &["actions", "update", "a1", "--text", "Edited comment"],
            Method::Put,
            "/1/actions/a1",
            &[("text", "Edited comment")],
        ),
        (
            &["actions", "delete", "a1"],
            Method::Delete,
            "/1/actions/a1",
            &[],
        ),
        (
            &["actions", "field", "get", "a1", "date"],
            Method::Get,
            "/1/actions/a1/date",
            &[],
        ),
        (
            &["actions", "board", "get", "a1", "--fields", "name,url"],
            Method::Get,
            "/1/actions/a1/board",
            &[("fields", "name,url")],
        ),
        (
            &["actions", "card", "get", "a1"],
            Method::Get,
            "/1/actions/a1/card",
            &[],
        ),
        (
            &["actions", "list", "get", "a1"],
            Method::Get,
            "/1/actions/a1/list",
            &[],
        ),
        (
            &["actions", "member", "get", "a1"],
            Method::Get,
            "/1/actions/a1/member",
            &[],
        ),
        (
            &["actions", "member-creator", "get", "a1"],
            Method::Get,
            "/1/actions/a1/memberCreator",
            &[],
        ),
        (
            &["actions", "organization", "get", "a1"],
            Method::Get,
            "/1/actions/a1/organization",
            &[],
        ),
        (
            &["actions", "text", "update", "a1", "--value", "New text"],
            Method::Put,
            "/1/actions/a1/text",
            &[("value", "New text")],
        ),
        (
            &[
                "actions",
                "reactions",
                "list",
                "a1",
                "--member",
                "true",
                "--emoji",
                "false",
            ],
            Method::Get,
            "/1/actions/a1/reactions",
            &[("member", "true"), ("emoji", "false")],
        ),
        (
            &["actions", "reactions", "get", "a1", "r1"],
            Method::Get,
            "/1/actions/a1/reactions/r1",
            &[],
        ),
        (
            &["actions", "reactions", "delete", "a1", "r1"],
            Method::Delete,
            "/1/actions/a1/reactions/r1",
            &[],
        ),
        (
            &["actions", "reactions-summary", "get", "a1"],
            Method::Get,
            "/1/actions/a1/reactionsSummary",
            &[],
        ),
    ];
    for (args, method, path, query) in cases {
        let (route, request) = request(args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
        assert_eq!(route.command.split(' ').next(), Some("actions"));
        assert_eq!(request.method(), *method, "{args:?}");
        assert_eq!(request.path(), *path, "{args:?}");
        let expected: Vec<_> = query
            .iter()
            .map(|(name, value)| pair(name, value))
            .collect();
        assert_eq!(pairs(&request), expected, "{args:?}");
        assert!(request.request_body().is_none(), "{args:?}");
    }
}

#[test]
fn reactions_are_created_with_a_json_emoji_body() {
    let (_, create) = request(&[
        "actions",
        "reactions",
        "create",
        "a1",
        "--short-name",
        "thumbsup",
        "--skin-variation",
        "1F3FD",
    ])
    .unwrap();
    assert_eq!(
        (create.method(), create.path()),
        (Method::Post, "/1/actions/a1/reactions")
    );
    assert!(pairs(&create).is_empty());
    assert_eq!(
        body_json(&create),
        json!({"shortName": "thumbsup", "skinVariation": "1F3FD"})
    );

    let (_, raw) = request(&[
        "actions",
        "reactions",
        "create",
        "a1",
        "--body",
        r#"{"unified":"1F44D"}"#,
    ])
    .unwrap();
    assert_eq!(body_json(&raw), json!({"unified": "1F44D"}));

    // Body-field flags cannot accompany --body.
    assert!(
        parse(&[
            "actions",
            "reactions",
            "create",
            "a1",
            "--native",
            "x",
            "--body",
            "{}",
        ])
        .is_err()
    );
}

#[test]
fn action_usage_errors_are_rejected_while_parsing() {
    for args in [
        &["actions", "get"][..],
        &["actions", "update", "a1"],
        &["actions", "text", "update", "a1"],
        &["actions", "reactions", "get", "a1"],
        &["actions", "reactions", "list", "a1", "--member", "yes"],
        &["actions", "get", "a1", "--fields", "a", "--fields", "b"],
        &["actions", "list", "a1"],
    ] {
        assert!(parse(args).is_err(), "{args:?} must be rejected");
    }
}
