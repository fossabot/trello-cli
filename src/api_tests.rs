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

/// Arguments, then the expected method, path, and query pairs.
type CardCase<'a> = (&'a [&'a str], Method, &'a str, &'a [(&'a str, &'a str)]);

/// Every card command without an upload, with the request Trello documents
/// for it, written out independently of the inventory.
#[test]
fn card_commands_map_to_the_documented_requests() {
    use Method::{Delete, Get, Post, Put};
    let cases: &[CardCase] = &[
        (
            &[
                "cards",
                "get",
                "c1",
                "--fields",
                "name,due",
                "--attachments",
                "true",
                "--member-fields",
                "fullName",
            ],
            Get,
            "/1/cards/c1",
            &[
                ("fields", "name,due"),
                ("attachments", "true"),
                ("member_fields", "fullName"),
            ],
        ),
        (
            &[
                "cards",
                "update",
                "c1",
                "--name",
                "Ship",
                "--closed",
                "false",
                "--id-labels",
                "l1,l2",
                "--due-complete",
                "true",
            ],
            Put,
            "/1/cards/c1",
            &[
                ("name", "Ship"),
                ("closed", "false"),
                ("idLabels", "l1,l2"),
                ("dueComplete", "true"),
            ],
        ),
        (&["cards", "delete", "c1"], Delete, "/1/cards/c1", &[]),
        (
            &["cards", "field", "get", "c1", "desc"],
            Get,
            "/1/cards/c1/desc",
            &[],
        ),
        (
            &[
                "cards",
                "actions",
                "list",
                "c1",
                "--filter",
                "commentCard",
                "--page",
                "2",
            ],
            Get,
            "/1/cards/c1/actions",
            &[("filter", "commentCard"), ("page", "2")],
        ),
        (
            &[
                "cards",
                "actions",
                "comments",
                "create",
                "c1",
                "--text",
                "Looks good",
            ],
            Post,
            "/1/cards/c1/actions/comments",
            &[("text", "Looks good")],
        ),
        (
            &[
                "cards", "actions", "comments", "update", "c1", "a1", "--text", "Edited",
            ],
            Put,
            "/1/cards/c1/actions/a1/comments",
            &[("text", "Edited")],
        ),
        (
            &["cards", "actions", "comments", "delete", "c1", "a1"],
            Delete,
            "/1/cards/c1/actions/a1/comments",
            &[],
        ),
        (
            &[
                "cards",
                "attachments",
                "list",
                "c1",
                "--fields",
                "name,url",
                "--filter",
                "cover",
            ],
            Get,
            "/1/cards/c1/attachments",
            &[("fields", "name,url"), ("filter", "cover")],
        ),
        (
            &[
                "cards",
                "attachments",
                "get",
                "c1",
                "at1",
                "--fields",
                "name",
            ],
            Get,
            "/1/cards/c1/attachments/at1",
            &[("fields", "name")],
        ),
        (
            &["cards", "attachments", "delete", "c1", "at1"],
            Delete,
            "/1/cards/c1/attachments/at1",
            &[],
        ),
        (
            &["cards", "board", "get", "c1", "--fields", "name"],
            Get,
            "/1/cards/c1/board",
            &[("fields", "name")],
        ),
        (
            &["cards", "list", "get", "c1"],
            Get,
            "/1/cards/c1/list",
            &[],
        ),
        (
            &[
                "cards",
                "check-item",
                "get",
                "c1",
                "ci1",
                "--fields",
                "name,state",
            ],
            Get,
            "/1/cards/c1/checkItem/ci1",
            &[("fields", "name,state")],
        ),
        (
            &[
                "cards",
                "check-item",
                "update",
                "c1",
                "ci1",
                "--state",
                "complete",
                "--id-checklist",
                "cl1",
            ],
            Put,
            "/1/cards/c1/checkItem/ci1",
            &[("state", "complete"), ("idChecklist", "cl1")],
        ),
        (
            &["cards", "check-item", "delete", "c1", "ci1"],
            Delete,
            "/1/cards/c1/checkItem/ci1",
            &[],
        ),
        (
            &["cards", "check-item-states", "list", "c1"],
            Get,
            "/1/cards/c1/checkItemStates",
            &[],
        ),
        (
            &[
                "cards",
                "checklist",
                "check-item",
                "update",
                "c1",
                "cl1",
                "ci1",
                "--pos",
                "top",
            ],
            Put,
            "/1/cards/c1/checklist/cl1/checkItem/ci1",
            &[("pos", "top")],
        ),
        (
            &[
                "cards",
                "checklists",
                "list",
                "c1",
                "--check-items",
                "all",
                "--check-item-fields",
                "name",
            ],
            Get,
            "/1/cards/c1/checklists",
            &[("checkItems", "all"), ("checkItem_fields", "name")],
        ),
        (
            &[
                "cards",
                "checklists",
                "create",
                "c1",
                "--name",
                "Launch",
                "--pos",
                "bottom",
            ],
            Post,
            "/1/cards/c1/checklists",
            &[("name", "Launch"), ("pos", "bottom")],
        ),
        (
            &["cards", "checklists", "delete", "c1", "cl1"],
            Delete,
            "/1/cards/c1/checklists/cl1",
            &[],
        ),
        (
            &["cards", "custom-field-items", "list", "c1"],
            Get,
            "/1/cards/c1/customFieldItems",
            &[],
        ),
        (
            &["cards", "id-labels", "create", "c1", "--value", "l1"],
            Post,
            "/1/cards/c1/idLabels",
            &[("value", "l1")],
        ),
        (
            &["cards", "id-labels", "delete", "c1", "l1"],
            Delete,
            "/1/cards/c1/idLabels/l1",
            &[],
        ),
        (
            &["cards", "id-members", "create", "c1", "--value", "m1"],
            Post,
            "/1/cards/c1/idMembers",
            &[("value", "m1")],
        ),
        (
            &["cards", "id-members", "delete", "c1", "m1"],
            Delete,
            "/1/cards/c1/idMembers/m1",
            &[],
        ),
        (
            &[
                "cards", "labels", "create", "c1", "--color", "green", "--name", "Ready",
            ],
            Post,
            "/1/cards/c1/labels",
            &[("color", "green"), ("name", "Ready")],
        ),
        (
            &["cards", "mark-associated-notifications-read", "c1"],
            Post,
            "/1/cards/c1/markAssociatedNotificationsRead",
            &[],
        ),
        (
            &["cards", "members", "list", "c1", "--fields", "fullName"],
            Get,
            "/1/cards/c1/members",
            &[("fields", "fullName")],
        ),
        (
            &["cards", "members-voted", "list", "c1"],
            Get,
            "/1/cards/c1/membersVoted",
            &[],
        ),
        (
            &["cards", "members-voted", "create", "c1", "--value", "m1"],
            Post,
            "/1/cards/c1/membersVoted",
            &[("value", "m1")],
        ),
        (
            &["cards", "members-voted", "delete", "c1", "m1"],
            Delete,
            "/1/cards/c1/membersVoted/m1",
            &[],
        ),
        (
            &["cards", "plugin-data", "get", "c1"],
            Get,
            "/1/cards/c1/pluginData",
            &[],
        ),
        (
            &["cards", "stickers", "list", "c1", "--fields", "image"],
            Get,
            "/1/cards/c1/stickers",
            &[("fields", "image")],
        ),
        (
            &["cards", "stickers", "get", "c1", "s1"],
            Get,
            "/1/cards/c1/stickers/s1",
            &[],
        ),
        (
            &[
                "cards",
                "stickers",
                "create",
                "c1",
                "--image",
                "taco-cool",
                "--top",
                "10",
                "--left",
                "20",
                "--z-index",
                "1",
                "--rotate",
                "45",
            ],
            Post,
            "/1/cards/c1/stickers",
            &[
                ("image", "taco-cool"),
                ("top", "10"),
                ("left", "20"),
                ("zIndex", "1"),
                ("rotate", "45"),
            ],
        ),
        (
            &[
                "cards",
                "stickers",
                "update",
                "c1",
                "s1",
                "--top",
                "5",
                "--left",
                "6",
                "--z-index",
                "2",
            ],
            Put,
            "/1/cards/c1/stickers/s1",
            &[("top", "5"), ("left", "6"), ("zIndex", "2")],
        ),
        (
            &["cards", "stickers", "delete", "c1", "s1"],
            Delete,
            "/1/cards/c1/stickers/s1",
            &[],
        ),
    ];
    for (args, method, path, query) in cases {
        let (route, request) = request(args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
        assert!(route.command.starts_with("cards "), "{args:?}");
        assert_eq!(request.method(), *method, "{args:?}");
        assert_eq!(request.path(), *path, "{args:?}");
        let expected: Vec<_> = query
            .iter()
            .map(|(name, value)| pair(name, value))
            .collect();
        assert_eq!(pairs(&request), expected, "{args:?}");
        assert!(request.request_body().is_none(), "{args:?}");
        assert!(!request.is_transfer(), "{args:?}");
    }
}

#[test]
fn custom_field_values_are_sent_as_json_bodies() {
    let (_, item) = request(&[
        "cards",
        "custom-field",
        "item",
        "update",
        "c1",
        "cf1",
        "--body",
        r#"{"value":{"text":"Q3"}}"#,
    ])
    .unwrap();
    assert_eq!(
        (item.method(), item.path()),
        (Method::Put, "/1/cards/c1/customField/cf1/item")
    );
    assert_eq!(body_json(&item), json!({"value": {"text": "Q3"}}));

    let (_, items) = request(&[
        "cards",
        "custom-fields",
        "update",
        "c1",
        "--custom-field-items",
        r#"[{"idCustomField":"cf1","value":{"number":"2"}}]"#,
    ])
    .unwrap();
    assert_eq!(
        (items.method(), items.path()),
        (Method::Put, "/1/cards/c1/customFields")
    );
    assert_eq!(
        body_json(&items),
        json!({"customFieldItems": [{"idCustomField": "cf1", "value": {"number": "2"}}]})
    );
    assert!(
        parse(&[
            "cards",
            "custom-fields",
            "update",
            "c1",
            "--custom-field-items",
            "{"
        ])
        .is_err()
    );
}

#[test]
fn cards_are_created_with_query_fields_and_an_optional_upload() {
    let (route, plain) =
        request(&["cards", "create", "--id-list", "l1", "--name", "Ship it"]).unwrap();
    assert_eq!(route.command, "cards create");
    assert_eq!((plain.method(), plain.path()), (Method::Post, "/1/cards"));
    assert_eq!(
        pairs(&plain),
        [pair("name", "Ship it"), pair("idList", "l1")]
    );
    assert!(plain.request_body().is_none());
    assert!(!plain.is_transfer());

    let dir = tempfile::tempdir().unwrap();
    let file = upload_file(&dir, "spec.pdf");
    let (_, upload) =
        request(&["cards", "create", "--id-list", "l1", "--file-source", &file]).unwrap();
    assert_eq!(pairs(&upload), [pair("idList", "l1")]);
    let body = upload.request_body().unwrap();
    assert!(
        body.content_type
            .starts_with("multipart/form-data; boundary=")
    );
    let text = String::from_utf8_lossy(&body.bytes);
    assert!(
        text.contains("name=\"fileSource\"; filename=\"spec.pdf\""),
        "{text}"
    );
    assert!(upload.is_transfer());

    // `--board` and `--list` stand in for `--id-list`; `names` resolves them.
    assert!(parse(&["cards", "create", "--name", "x"]).is_ok());
    assert!(parse(&["cards", "create", "--list", "Inbox", "--id-list", "l1"]).is_err());
}

#[test]
fn attachments_upload_files_or_link_urls() {
    let dir = tempfile::tempdir().unwrap();
    let file = upload_file(&dir, "photo.png");
    let (route, upload) = request(&[
        "cards",
        "attachments",
        "create",
        "c1",
        "--file",
        &file,
        "--name",
        "Photo",
        "--set-cover",
        "true",
    ])
    .unwrap();
    assert_eq!(route.command, "cards attachments create");
    assert_eq!(
        (upload.method(), upload.path()),
        (Method::Post, "/1/cards/c1/attachments")
    );
    assert_eq!(
        pairs(&upload),
        [pair("name", "Photo"), pair("setCover", "true")]
    );
    let body = upload.request_body().unwrap();
    let text = String::from_utf8_lossy(&body.bytes);
    assert!(
        text.contains("name=\"file\"; filename=\"photo.png\""),
        "{text}"
    );
    assert!(text.contains("image bytes"), "{text}");
    assert!(upload.is_transfer());

    // The same file through --form, with an extra text field.
    let form = format!("file=@{file}");
    let (_, formed) = request(&[
        "cards",
        "attachments",
        "create",
        "c1",
        "--form",
        &form,
        "--form",
        "mimeType=image/png",
    ])
    .unwrap();
    let text = String::from_utf8_lossy(&formed.request_body().unwrap().bytes).into_owned();
    assert!(text.contains("filename=\"photo.png\""), "{text}");
    assert!(
        text.contains("name=\"mimeType\"\r\n\r\nimage/png\r\n"),
        "{text}"
    );

    // A link attachment has no body at all.
    let (_, link) = request(&[
        "cards",
        "attachments",
        "create",
        "c1",
        "--url",
        "https://example.com/doc",
    ])
    .unwrap();
    assert_eq!(pairs(&link), [pair("url", "https://example.com/doc")]);
    assert!(link.request_body().is_none());
    assert!(!link.is_transfer());

    for args in [
        &["cards", "attachments", "create", "c1", "--file", "-"][..],
        &["cards", "attachments", "create", "c1", "--form", "file=@-"],
    ] {
        assert!(parse(args).is_err(), "{args:?} must be rejected");
    }
    let twice = request(&[
        "cards",
        "attachments",
        "create",
        "c1",
        "--file",
        &file,
        "--form",
        &form,
    ]);
    assert_eq!(twice.unwrap_err().status(), ExitStatus::Usage);
}

#[test]
fn card_actions_page_with_all() {
    let matches = parse(&["cards", "actions", "list", "c1", "--all"]).unwrap();
    let (route, sub) = selected(&matches).unwrap();
    assert!(wants_all(sub));
    let rule = route.pagination.as_ref().expect("a page rule");
    let first =
        crate::pagination::first_page(rule, build_request(route, sub, &mut NoStdin).unwrap());
    assert_eq!(pairs(&first), [pair("page", "0")]);
    assert!(parse(&["cards", "actions", "list", "c1", "--all", "--page", "1"]).is_err());
}

/// Every member command, with the request Trello documents for it,
/// written out independently of the inventory. Uploads and JSON bodies
/// have their own tests below.
#[test]
fn member_commands_map_to_the_documented_requests() {
    use Method::{Delete, Get, Post, Put};
    let cases: &[MappingCase] = &[
        (
            &[
                "members",
                "get",
                "me",
                "--fields",
                "fullName,username",
                "--boards",
                "open",
                "--board-stars",
                "true",
                "--organizations",
                "all",
                "--paid-account",
                "false",
            ],
            Get,
            "/1/members/me",
            &[
                ("boards", "open"),
                ("boardStars", "true"),
                ("fields", "fullName,username"),
                ("organizations", "all"),
                ("paid_account", "false"),
            ],
        ),
        (
            &[
                "members",
                "update",
                "me",
                "--full-name",
                "Ada Lovelace",
                "--initials",
                "AL",
                "--bio",
                "Engines",
                "--prefs-color-blind",
                "true",
                "--prefs-locale",
                "en-GB",
                "--prefs-minutes-between-summaries",
                "60",
            ],
            Put,
            "/1/members/me",
            &[
                ("fullName", "Ada Lovelace"),
                ("initials", "AL"),
                ("bio", "Engines"),
                ("prefs/colorBlind", "true"),
                ("prefs/locale", "en-GB"),
                ("prefs/minutesBetweenSummaries", "60"),
            ],
        ),
        (
            &["members", "field", "get", "ada", "username"],
            Get,
            "/1/members/ada/username",
            &[],
        ),
        (
            &[
                "members",
                "actions",
                "list",
                "me",
                "--filter",
                "commentCard,updateCard",
            ],
            Get,
            "/1/members/me/actions",
            &[("filter", "commentCard,updateCard")],
        ),
        (
            &[
                "members",
                "board-backgrounds",
                "list",
                "me",
                "--filter",
                "custom",
            ],
            Get,
            "/1/members/me/boardBackgrounds",
            &[("filter", "custom")],
        ),
        (
            &[
                "members",
                "board-backgrounds",
                "get",
                "me",
                "bg1",
                "--fields",
                "brightness",
            ],
            Get,
            "/1/members/me/boardBackgrounds/bg1",
            &[("fields", "brightness")],
        ),
        (
            &[
                "members",
                "board-backgrounds",
                "update",
                "me",
                "bg1",
                "--brightness",
                "dark",
                "--tile",
                "true",
            ],
            Put,
            "/1/members/me/boardBackgrounds/bg1",
            &[("brightness", "dark"), ("tile", "true")],
        ),
        (
            &["members", "board-backgrounds", "delete", "me", "bg1"],
            Delete,
            "/1/members/me/boardBackgrounds/bg1",
            &[],
        ),
        (
            &["members", "board-stars", "list", "me"],
            Get,
            "/1/members/me/boardStars",
            &[],
        ),
        (
            &[
                "members",
                "board-stars",
                "create",
                "me",
                "--id-board",
                "b1",
                "--pos",
                "top",
            ],
            Post,
            "/1/members/me/boardStars",
            &[("idBoard", "b1"), ("pos", "top")],
        ),
        (
            &["members", "board-stars", "get", "me", "s1"],
            Get,
            "/1/members/me/boardStars/s1",
            &[],
        ),
        (
            &[
                "members",
                "board-stars",
                "update",
                "me",
                "s1",
                "--pos",
                "bottom",
            ],
            Put,
            "/1/members/me/boardStars/s1",
            &[("pos", "bottom")],
        ),
        (
            &["members", "board-stars", "delete", "me", "s1"],
            Delete,
            "/1/members/me/boardStars/s1",
            &[],
        ),
        (
            &[
                "members",
                "boards",
                "list",
                "ada",
                "--filter",
                "open,starred",
                "--fields",
                "name,url",
                "--lists",
                "open",
                "--organization",
                "true",
                "--organization-fields",
                "displayName",
            ],
            Get,
            "/1/members/ada/boards",
            &[
                ("filter", "open,starred"),
                ("fields", "name,url"),
                ("lists", "open"),
                ("organization", "true"),
                ("organization_fields", "displayName"),
            ],
        ),
        (
            &[
                "members",
                "boards-invited",
                "list",
                "me",
                "--fields",
                "name",
            ],
            Get,
            "/1/members/me/boardsInvited",
            &[("fields", "name")],
        ),
        (
            &["members", "cards", "list", "me", "--filter", "visible"],
            Get,
            "/1/members/me/cards",
            &[("filter", "visible")],
        ),
        (
            &["members", "custom-board-backgrounds", "list", "me"],
            Get,
            "/1/members/me/customBoardBackgrounds",
            &[],
        ),
        (
            &["members", "custom-board-backgrounds", "get", "me", "bg2"],
            Get,
            "/1/members/me/customBoardBackgrounds/bg2",
            &[],
        ),
        (
            &[
                "members",
                "custom-board-backgrounds",
                "update",
                "me",
                "bg2",
                "--brightness",
                "light",
                "--tile",
                "false",
            ],
            Put,
            "/1/members/me/customBoardBackgrounds/bg2",
            &[("brightness", "light"), ("tile", "false")],
        ),
        (
            &["members", "custom-board-backgrounds", "delete", "me", "bg2"],
            Delete,
            "/1/members/me/customBoardBackgrounds/bg2",
            &[],
        ),
        (
            &["members", "custom-emoji", "list", "me"],
            Get,
            "/1/members/me/customEmoji",
            &[],
        ),
        (
            &[
                "members",
                "custom-emoji",
                "get",
                "me",
                "e1",
                "--fields",
                "name,url",
            ],
            Get,
            "/1/members/me/customEmoji/e1",
            &[("fields", "name,url")],
        ),
        (
            &["members", "custom-stickers", "list", "me"],
            Get,
            "/1/members/me/customStickers",
            &[],
        ),
        (
            &[
                "members",
                "custom-stickers",
                "get",
                "me",
                "st1",
                "--fields",
                "url",
            ],
            Get,
            "/1/members/me/customStickers/st1",
            &[("fields", "url")],
        ),
        (
            &["members", "custom-stickers", "delete", "me", "st1"],
            Delete,
            "/1/members/me/customStickers/st1",
            &[],
        ),
        (
            &["members", "notification-channel-settings", "list", "me"],
            Get,
            "/1/members/me/notificationChannelSettings",
            &[],
        ),
        (
            &[
                "members",
                "notification-channel-settings",
                "get",
                "me",
                "email",
            ],
            Get,
            "/1/members/me/notificationChannelSettings/email",
            &[],
        ),
        (
            &[
                "members",
                "notification-channel-settings",
                "blocked-keys",
                "update",
                "me",
                "email",
                "notification_comment_card",
            ],
            Put,
            "/1/members/me/notificationChannelSettings/email/notification_comment_card",
            &[],
        ),
        (
            &[
                "members",
                "notifications",
                "list",
                "me",
                "--read-filter",
                "unread",
                "--limit",
                "20",
                "--page",
                "1",
                "--member-creator",
                "false",
                "--fields",
                "type,date",
            ],
            Get,
            "/1/members/me/notifications",
            &[
                ("read_filter", "unread"),
                ("fields", "type,date"),
                ("limit", "20"),
                ("page", "1"),
                ("memberCreator", "false"),
            ],
        ),
        (
            &[
                "members",
                "one-time-messages",
                "dismiss",
                "me",
                "--value",
                "welcome",
            ],
            Post,
            "/1/members/me/oneTimeMessagesDismissed",
            &[("value", "welcome")],
        ),
        (
            &[
                "members",
                "organizations",
                "list",
                "me",
                "--filter",
                "public",
                "--fields",
                "name",
                "--paid-account",
                "true",
            ],
            Get,
            "/1/members/me/organizations",
            &[
                ("filter", "public"),
                ("fields", "name"),
                ("paid_account", "true"),
            ],
        ),
        (
            &[
                "members",
                "organizations-invited",
                "list",
                "me",
                "--fields",
                "displayName",
            ],
            Get,
            "/1/members/me/organizationsInvited",
            &[("fields", "displayName")],
        ),
        (
            &["members", "saved-searches", "list", "me"],
            Get,
            "/1/members/me/savedSearches",
            &[],
        ),
        (
            &[
                "members",
                "saved-searches",
                "create",
                "me",
                "--name",
                "Due soon",
                "--api-query",
                "due:week",
                "--pos",
                "top",
            ],
            Post,
            "/1/members/me/savedSearches",
            &[("name", "Due soon"), ("query", "due:week"), ("pos", "top")],
        ),
        (
            &["members", "saved-searches", "get", "me", "ss1"],
            Get,
            "/1/members/me/savedSearches/ss1",
            &[],
        ),
        (
            &[
                "members",
                "saved-searches",
                "update",
                "me",
                "ss1",
                "--name",
                "Overdue",
                "--api-query",
                "due:overdue",
            ],
            Put,
            "/1/members/me/savedSearches/ss1",
            &[("name", "Overdue"), ("query", "due:overdue")],
        ),
        (
            &["members", "saved-searches", "delete", "me", "ss1"],
            Delete,
            "/1/members/me/savedSearches/ss1",
            &[],
        ),
        (
            &["members", "tokens", "list", "me", "--webhooks", "true"],
            Get,
            "/1/members/me/tokens",
            &[("webhooks", "true")],
        ),
    ];
    let mut covered: BTreeSet<&str> = BTreeSet::new();
    for (args, method, path, query) in cases {
        let (route, request) = request(args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
        covered.insert(route.command.as_str());
        assert_eq!(request.method(), *method, "{args:?}");
        assert_eq!(request.path(), *path, "{args:?}");
        let expected: Vec<_> = query
            .iter()
            .map(|(name, value)| pair(name, value))
            .collect();
        assert_eq!(pairs(&request), expected, "{args:?}");
        assert!(request.request_body().is_none(), "{args:?}");
    }
    covered.extend(member_upload_cases().iter().map(|(command, ..)| *command));
    covered.extend([
        "members notification-channel-settings update",
        "members notification-channel-settings update-channel",
    ]);
    let members: BTreeSet<&str> = routes()
        .map(|route| route.command.as_str())
        .filter(|command| command.starts_with("members "))
        .collect();
    assert_eq!(covered, members, "every member command has a case");

    // Notifications page backwards with --all, which excludes the window
    // flags; other required flags are enforced.
    assert!(parse(&["members", "notifications", "list", "me", "--all"]).is_ok());
    assert!(
        parse(&[
            "members",
            "notifications",
            "list",
            "me",
            "--all",
            "--before",
            "n1"
        ])
        .is_err()
    );
    assert!(parse(&["members", "board-stars", "create", "me", "--pos", "top"]).is_err());
    assert!(parse(&["members", "saved-searches", "create", "me", "--name", "x"]).is_err());
    assert!(parse(&["members", "get"]).is_err());
}

/// An upload command, its arguments without the file, and the expected
/// path and query.
type UploadCase = (
    &'static str,
    Vec<&'static str>,
    &'static str,
    Vec<(String, String)>,
);

/// The member upload commands.
fn member_upload_cases() -> Vec<UploadCase> {
    vec![
        (
            "members avatar create",
            vec!["members", "avatar", "create", "me"],
            "/1/members/me/avatar",
            vec![],
        ),
        (
            "members board-backgrounds create",
            vec!["members", "board-backgrounds", "create", "me"],
            "/1/members/me/boardBackgrounds",
            vec![],
        ),
        (
            "members custom-board-backgrounds create",
            vec!["members", "custom-board-backgrounds", "create", "me"],
            "/1/members/me/customBoardBackgrounds",
            vec![],
        ),
        (
            "members custom-emoji create",
            vec!["members", "custom-emoji", "create", "me", "--name", "party"],
            "/1/members/me/customEmoji",
            vec![pair("name", "party")],
        ),
        (
            "members custom-stickers create",
            vec!["members", "custom-stickers", "create", "me"],
            "/1/members/me/customStickers",
            vec![],
        ),
    ]
}

#[test]
fn member_uploads_send_the_file_as_multipart() {
    let dir = tempfile::tempdir().unwrap();
    let file = upload_file(&dir, "picture.png");
    for (command, args, path, query) in member_upload_cases() {
        let mut with_file = args.clone();
        with_file.extend(["--file", file.as_str()]);
        let (route, upload) =
            request(&with_file).unwrap_or_else(|error| panic!("{command}: {error}"));
        assert_eq!(route.command, command);
        assert_eq!(
            (upload.method(), upload.path()),
            (Method::Post, path),
            "{command}"
        );
        assert_eq!(pairs(&upload), query, "{command}");
        let body = upload.request_body().unwrap();
        assert!(
            body.content_type
                .starts_with("multipart/form-data; boundary="),
            "{command}"
        );
        let text = String::from_utf8_lossy(&body.bytes);
        assert!(
            text.contains("name=\"file\"; filename=\"picture.png\""),
            "{command}: {text}"
        );
        assert!(upload.is_transfer(), "{command}");
        // The file is required, from --file or --form.
        assert!(parse(&args).is_err(), "{command}");
    }
}

#[test]
fn member_notification_channel_settings_take_a_json_body() {
    let (_, update) = request(&[
        "members",
        "notification-channel-settings",
        "update",
        "me",
        "--channel",
        "email",
        "--blocked-keys",
        r#"["notification_comment_card"]"#,
    ])
    .unwrap();
    assert_eq!(
        (update.method(), update.path()),
        (Method::Put, "/1/members/me/notificationChannelSettings")
    );
    assert_eq!(
        body_json(&update),
        json!({"blockedKeys": ["notification_comment_card"], "channel": "email"})
    );
    let (_, channel) = request(&[
        "members",
        "notification-channel-settings",
        "update-channel",
        "me",
        "email",
        "--body",
        r#"{"blockedKeys":"notification_added_a_due_date"}"#,
    ])
    .unwrap();
    assert_eq!(
        channel.path(),
        "/1/members/me/notificationChannelSettings/email"
    );
    assert_eq!(
        body_json(&channel),
        json!({"blockedKeys": "notification_added_a_due_date"})
    );
}

/// Every custom field command, with the request Trello documents for it,
/// written out independently of the inventory. Creating and updating a
/// field send JSON bodies; the rest take no parameters.
#[test]
fn webhook_commands_map_to_the_documented_requests() {
    use Method::{Delete, Get, Post, Put};
    let cases: &[MappingCase] = &[
        (
            &[
                "webhooks",
                "create",
                "--callback-url",
                "https://example.com/hook",
                "--id-model",
                "b1",
                "--description",
                "Board feed",
                "--active",
                "false",
            ],
            Post,
            "/1/webhooks",
            &[
                ("active", "false"),
                ("callbackURL", "https://example.com/hook"),
                ("description", "Board feed"),
                ("idModel", "b1"),
            ],
        ),
        (&["webhooks", "get", "w1"], Get, "/1/webhooks/w1", &[]),
        (
            &[
                "webhooks",
                "update",
                "w1",
                "--callback-url",
                "https://example.com/new",
                "--id-model",
                "c1",
                "--description",
                "Card feed",
                "--active",
                "true",
            ],
            Put,
            "/1/webhooks/w1",
            &[
                ("active", "true"),
                ("callbackURL", "https://example.com/new"),
                ("description", "Card feed"),
                ("idModel", "c1"),
            ],
        ),
        (&["webhooks", "update", "w1"], Put, "/1/webhooks/w1", &[]),
        (&["webhooks", "delete", "w1"], Delete, "/1/webhooks/w1", &[]),
        (
            &["webhooks", "field", "get", "w1", "callbackURL"],
            Get,
            "/1/webhooks/w1/callbackURL",
            &[],
        ),
    ];
    let mut covered = BTreeSet::new();
    for (args, method, path, query) in cases {
        let (route, request) = request(args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
        covered.insert(route.command.as_str());
        assert_eq!(request.method(), *method, "{args:?}");
        assert_eq!(request.path(), *path, "{args:?}");
        let mut sent = pairs(&request);
        sent.sort();
        let expected: Vec<_> = query
            .iter()
            .map(|(name, value)| pair(name, value))
            .collect();
        assert_eq!(sent, expected, "{args:?}");
        assert!(request.request_body().is_none(), "{args:?}");
    }

    let webhooks: BTreeSet<&str> = routes()
        .map(|route| route.command.as_str())
        .filter(|command| command.starts_with("webhooks "))
        .collect();
    assert_eq!(covered, webhooks, "every webhook command has a case");

    // A webhook needs a callback URL and a model; `--active` is a boolean.
    for args in [
        &["webhooks", "create", "--id-model", "b1"][..],
        &[
            "webhooks",
            "create",
            "--callback-url",
            "https://example.com",
        ],
        &["webhooks", "update", "w1", "--active", "maybe"],
        &["webhooks", "field", "get", "w1"],
    ] {
        assert!(parse(args).is_err(), "{args:?}");
    }
}

#[test]
fn token_commands_map_to_the_documented_requests() {
    use Method::{Delete, Get, Post, Put};
    let cases: &[MappingCase] = &[
        (&["tokens", "get", "t1"], Get, "/1/tokens/t1", &[]),
        (
            &[
                "tokens",
                "get",
                "t1",
                "--fields",
                "dateCreated,permissions",
                "--webhooks",
                "true",
            ],
            Get,
            "/1/tokens/t1",
            &[("fields", "dateCreated,permissions"), ("webhooks", "true")],
        ),
        (&["tokens", "delete", "t1"], Delete, "/1/tokens/t1", &[]),
        (
            &["tokens", "member", "get", "t1", "--fields", "id,username"],
            Get,
            "/1/tokens/t1/member",
            &[("fields", "id,username")],
        ),
        (
            &["tokens", "webhooks", "list", "t1"],
            Get,
            "/1/tokens/t1/webhooks",
            &[],
        ),
        (
            &[
                "tokens",
                "webhooks",
                "create",
                "t1",
                "--callback-url",
                "https://example.com/hook",
                "--id-model",
                "b1",
                "--description",
                "Board feed",
            ],
            Post,
            "/1/tokens/t1/webhooks",
            &[
                ("callbackURL", "https://example.com/hook"),
                ("description", "Board feed"),
                ("idModel", "b1"),
            ],
        ),
        (
            &["tokens", "webhooks", "get", "t1", "w1"],
            Get,
            "/1/tokens/t1/webhooks/w1",
            &[],
        ),
        (
            &[
                "tokens",
                "webhooks",
                "update",
                "t1",
                "w1",
                "--callback-url",
                "https://example.com/new",
                "--id-model",
                "c1",
                "--description",
                "Card feed",
            ],
            Put,
            "/1/tokens/t1/webhooks/w1",
            &[
                ("callbackURL", "https://example.com/new"),
                ("description", "Card feed"),
                ("idModel", "c1"),
            ],
        ),
        (
            &["tokens", "webhooks", "delete", "t1", "w1"],
            Delete,
            "/1/tokens/t1/webhooks/w1",
            &[],
        ),
    ];
    let mut covered = BTreeSet::new();
    for (args, method, path, query) in cases {
        let (route, request) = request(args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
        covered.insert(route.command.as_str());
        assert_eq!(request.method(), *method, "{args:?}");
        assert_eq!(request.path(), *path, "{args:?}");
        let mut sent = pairs(&request);
        sent.sort();
        let expected: Vec<_> = query
            .iter()
            .map(|(name, value)| pair(name, value))
            .collect();
        assert_eq!(sent, expected, "{args:?}");
        assert!(request.request_body().is_none(), "{args:?}");
        assert!(!request.path_secrets().is_empty(), "{args:?}");
    }

    let tokens: BTreeSet<&str> = routes()
        .map(|route| route.command.as_str())
        .filter(|command| command.starts_with("tokens "))
        .collect();
    assert_eq!(covered, tokens, "every token command has a case");

    // A token webhook needs a callback URL and a model.
    for args in [
        &["tokens", "webhooks", "create", "t1", "--id-model", "b1"][..],
        &[
            "tokens",
            "webhooks",
            "create",
            "t1",
            "--callback-url",
            "https://example.com",
        ],
    ] {
        assert!(parse(args).is_err(), "{args:?}");
    }
    assert!(parse(&["tokens", "get", "t1", "--webhooks", "maybe"]).is_err());
}

#[test]
fn custom_field_commands_map_to_the_documented_requests() {
    use Method::{Delete, Get, Post, Put};
    let without_body: &[MappingCase] = &[
        (
            &["custom-fields", "get", "f1"],
            Get,
            "/1/customFields/f1",
            &[],
        ),
        (
            &["custom-fields", "delete", "f1"],
            Delete,
            "/1/customFields/f1",
            &[],
        ),
        (
            &["custom-fields", "options", "list", "f1"],
            Get,
            "/1/customFields/f1/options",
            &[],
        ),
        (
            &["custom-fields", "options", "get", "f1", "o1"],
            Get,
            "/1/customFields/f1/options/o1",
            &[],
        ),
        (
            &["custom-fields", "options", "delete", "f1", "o1"],
            Delete,
            "/1/customFields/f1/options/o1",
            &[],
        ),
    ];
    let mut covered = BTreeSet::new();
    for (args, method, path, query) in without_body {
        let (route, request) = request(args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
        covered.insert(route.command.as_str());
        assert_eq!(request.method(), *method, "{args:?}");
        assert_eq!(request.path(), *path, "{args:?}");
        assert_eq!(pairs(&request).len(), query.len(), "{args:?}");
        assert!(request.request_body().is_none(), "{args:?}");
    }

    let (route, create) = request(&[
        "custom-fields",
        "create",
        "--id-model",
        "b1",
        "--model-type",
        "board",
        "--name",
        "Priority",
        "--type",
        "checkbox",
        "--pos",
        "top",
        "--display-card-front",
        "true",
    ])
    .unwrap();
    covered.insert(route.command.as_str());
    assert_eq!((create.method(), create.path()), (Post, "/1/customFields"));
    assert!(pairs(&create).is_empty());
    assert_eq!(
        body_json(&create),
        json!({
            "idModel": "b1",
            "modelType": "board",
            "name": "Priority",
            "type": "checkbox",
            "pos": "top",
            "display_cardFront": true,
        })
    );

    let (route, update) = request(&[
        "custom-fields",
        "update",
        "f1",
        "--name",
        "Urgency",
        "--pos",
        "bottom",
        "--display-card-front",
        "false",
    ])
    .unwrap();
    covered.insert(route.command.as_str());
    assert_eq!(
        (update.method(), update.path()),
        (Put, "/1/customFields/f1")
    );
    assert!(pairs(&update).is_empty());
    assert_eq!(
        body_json(&update),
        json!({"name": "Urgency", "pos": "bottom", "display/cardFront": false})
    );
    // An update with no fields sends no body.
    let (_, empty) = request(&["custom-fields", "update", "f1"]).unwrap();
    assert!(empty.request_body().is_none());

    // A dropdown option is a JSON body; the export omits it (see
    // `inventory/overrides.toml`).
    let (route, option) = request(&[
        "custom-fields",
        "options",
        "create",
        "f1",
        "--value",
        r#"{"text": "High"}"#,
        "--color",
        "red",
        "--pos",
        "bottom",
    ])
    .unwrap();
    covered.insert(route.command.as_str());
    assert_eq!(
        (option.method(), option.path()),
        (Post, "/1/customFields/f1/options")
    );
    assert!(pairs(&option).is_empty());
    assert_eq!(
        body_json(&option),
        json!({"value": {"text": "High"}, "color": "red", "pos": "bottom"})
    );
    // `--value` is required and must be JSON.
    assert!(parse(&["custom-fields", "options", "create", "f1"]).is_err());
    let invalid = ["custom-fields", "options", "create", "f1", "--value", "{"];
    assert!(parse(&invalid).is_err() || request(&invalid).is_err());

    let custom_fields: BTreeSet<&str> = routes()
        .map(|route| route.command.as_str())
        .filter(|command| command.starts_with("custom-fields "))
        .collect();
    assert_eq!(
        covered, custom_fields,
        "every custom field command has a case"
    );

    // A field needs a board, the model type, a name, a type, and a position.
    let complete = [
        ("--id-model", "b1"),
        ("--model-type", "board"),
        ("--name", "Priority"),
        ("--type", "text"),
        ("--pos", "top"),
    ];
    for skip in 0..complete.len() {
        let mut args = vec!["custom-fields", "create"];
        for (index, (flag, value)) in complete.iter().enumerate() {
            if index != skip {
                args.extend([*flag, *value]);
            }
        }
        assert!(parse(&args).is_err(), "{args:?}");
    }
}

#[test]
fn list_custom_fields_take_their_options_in_a_raw_body() {
    // Trello's export types `options` as a string, but a list field's
    // options are an array; `--body` sends them as JSON.
    let body = r#"{"idModel":"b1","modelType":"board","name":"Size","type":"list","pos":"bottom","options":[{"value":{"text":"S"}},{"value":{"text":"L"}}]}"#;
    let (_, create) = request(&["custom-fields", "create", "--body", body]).unwrap();
    assert_eq!(
        (create.method(), create.path()),
        (Method::Post, "/1/customFields")
    );
    assert_eq!(
        body_json(&create)["options"],
        json!([{"value": {"text": "S"}}, {"value": {"text": "L"}}])
    );
}

/// Every notification command, with the request Trello documents for it,
/// written out independently of the inventory.
#[test]
fn notification_commands_map_to_the_documented_requests() {
    use Method::{Get, Post, Put};
    let cases: &[MappingCase] = &[
        (
            &[
                "notifications",
                "get",
                "n1",
                "--board",
                "true",
                "--board-fields",
                "name",
                "--card",
                "true",
                "--card-fields",
                "name,idList",
                "--display",
                "true",
                "--entities",
                "false",
                "--fields",
                "type,unread",
                "--list",
                "true",
                "--member",
                "true",
                "--member-fields",
                "fullName",
                "--member-creator",
                "true",
                "--member-creator-fields",
                "username",
                "--organization",
                "true",
                "--organization-fields",
                "displayName",
            ],
            Get,
            "/1/notifications/n1",
            &[
                ("board", "true"),
                ("board_fields", "name"),
                ("card", "true"),
                ("card_fields", "name,idList"),
                ("display", "true"),
                ("entities", "false"),
                ("fields", "type,unread"),
                ("list", "true"),
                ("member", "true"),
                ("member_fields", "fullName"),
                ("memberCreator", "true"),
                ("memberCreator_fields", "username"),
                ("organization", "true"),
                ("organization_fields", "displayName"),
            ],
        ),
        (
            &["notifications", "update", "n1", "--unread", "false"],
            Put,
            "/1/notifications/n1",
            &[("unread", "false")],
        ),
        (
            &["notifications", "field", "get", "n1", "unread"],
            Get,
            "/1/notifications/n1/unread",
            &[],
        ),
        (
            &["notifications", "board", "get", "n1", "--fields", "name"],
            Get,
            "/1/notifications/n1/board",
            &[("fields", "name")],
        ),
        (
            &["notifications", "card", "get", "n1", "--fields", "name,due"],
            Get,
            "/1/notifications/n1/card",
            &[("fields", "name,due")],
        ),
        (
            &["notifications", "list", "get", "n1", "--fields", "name"],
            Get,
            "/1/notifications/n1/list",
            &[("fields", "name")],
        ),
        (
            &[
                "notifications",
                "member",
                "get",
                "n1",
                "--fields",
                "username",
            ],
            Get,
            "/1/notifications/n1/member",
            &[("fields", "username")],
        ),
        (
            &[
                "notifications",
                "member-creator",
                "get",
                "n1",
                "--fields",
                "fullName",
            ],
            Get,
            "/1/notifications/n1/memberCreator",
            &[("fields", "fullName")],
        ),
        (
            &[
                "notifications",
                "organization",
                "get",
                "n1",
                "--fields",
                "name",
            ],
            Get,
            "/1/notifications/n1/organization",
            &[("fields", "name")],
        ),
        (
            &[
                "notifications",
                "read-all",
                "--read",
                "true",
                "--ids",
                "n1,n2",
            ],
            Post,
            "/1/notifications/all/read",
            &[("read", "true"), ("ids", "n1,n2")],
        ),
        (
            &["notifications", "unread", "update", "n1", "--value", "true"],
            Put,
            "/1/notifications/n1/unread",
            &[("value", "true")],
        ),
    ];
    let mut covered = BTreeSet::new();
    for (args, method, path, query) in cases {
        let (route, request) = request(args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
        covered.insert(route.command.as_str());
        assert_eq!(request.method(), *method, "{args:?}");
        assert_eq!(request.path(), *path, "{args:?}");
        let expected: Vec<_> = query
            .iter()
            .map(|(name, value)| pair(name, value))
            .collect();
        assert_eq!(pairs(&request), expected, "{args:?}");
        assert!(request.request_body().is_none(), "{args:?}");
    }
    let notifications: BTreeSet<&str> = routes()
        .map(|route| route.command.as_str())
        .filter(|command| command.starts_with("notifications "))
        .collect();
    assert_eq!(
        covered, notifications,
        "every notification command has a case"
    );

    // Marking all as read takes no ID; the others need one, and booleans
    // are checked while parsing.
    let (_, all) = request(&["notifications", "read-all"]).unwrap();
    assert!(pairs(&all).is_empty());
    for invalid in [
        &["notifications", "get"][..],
        &["notifications", "update", "n1", "--unread", "maybe"],
        &["notifications", "read-all", "--read", "yes"],
    ] {
        assert!(parse(invalid).is_err(), "{invalid:?}");
    }
}

/// Every workspace command, with the request Trello documents for it under
/// `/1/organizations`, written out independently of the inventory.
#[test]
fn workspace_commands_map_to_the_documented_requests() {
    use Method::{Delete, Get, Post, Put};
    let cases: &[MappingCase] = &[
        (
            &["workspaces", "actions", "list", "o1"],
            Get,
            "/1/organizations/o1/actions",
            &[],
        ),
        (
            &[
                "workspaces",
                "boards",
                "list",
                "o1",
                "--filter",
                "open",
                "--fields",
                "name,url",
            ],
            Get,
            "/1/organizations/o1/boards",
            &[("filter", "open"), ("fields", "name,url")],
        ),
        (
            &[
                "workspaces",
                "create",
                "--display-name",
                "Acme Team",
                "--desc",
                "Planning",
                "--name",
                "acmeteam",
                "--website",
                "https://example.com",
            ],
            Post,
            "/1/organizations",
            &[
                ("displayName", "Acme Team"),
                ("desc", "Planning"),
                ("name", "acmeteam"),
                ("website", "https://example.com"),
            ],
        ),
        (
            &["workspaces", "delete", "o1"],
            Delete,
            "/1/organizations/o1",
            &[],
        ),
        (
            &[
                "workspaces",
                "exports",
                "create",
                "o1",
                "--attachments",
                "true",
            ],
            Post,
            "/1/organizations/o1/exports",
            &[("attachments", "true")],
        ),
        (
            &["workspaces", "exports", "list", "o1"],
            Get,
            "/1/organizations/o1/exports",
            &[],
        ),
        (
            &["workspaces", "field", "get", "o1", "displayName"],
            Get,
            "/1/organizations/o1/displayName",
            &[],
        ),
        (
            &["workspaces", "get", "o1"],
            Get,
            "/1/organizations/o1",
            &[],
        ),
        (
            &["workspaces", "logo", "delete", "o1"],
            Delete,
            "/1/organizations/o1/logo",
            &[],
        ),
        (
            &[
                "workspaces",
                "members",
                "deactivated",
                "update",
                "o1",
                "m1",
                "--value",
                "true",
            ],
            Put,
            "/1/organizations/o1/members/m1/deactivated",
            &[("value", "true")],
        ),
        (
            &["workspaces", "members", "delete", "o1", "m1"],
            Delete,
            "/1/organizations/o1/members/m1",
            &[],
        ),
        (
            &["workspaces", "members", "delete-all", "o1", "m1"],
            Delete,
            "/1/organizations/o1/members/m1/all",
            &[],
        ),
        (
            &[
                "workspaces",
                "members",
                "invite",
                "o1",
                "--email",
                "ada@example.com",
                "--full-name",
                "Ada Lovelace",
                "--type",
                "normal",
            ],
            Put,
            "/1/organizations/o1/members",
            &[
                ("email", "ada@example.com"),
                ("fullName", "Ada Lovelace"),
                ("type", "normal"),
            ],
        ),
        (
            &["workspaces", "members", "list", "o1"],
            Get,
            "/1/organizations/o1/members",
            &[],
        ),
        (
            &[
                "workspaces",
                "members",
                "update",
                "o1",
                "m1",
                "--type",
                "admin",
            ],
            Put,
            "/1/organizations/o1/members/m1",
            &[("type", "admin")],
        ),
        (
            &[
                "workspaces",
                "memberships",
                "get",
                "o1",
                "ms1",
                "--member",
                "true",
            ],
            Get,
            "/1/organizations/o1/memberships/ms1",
            &[("member", "true")],
        ),
        (
            &[
                "workspaces",
                "memberships",
                "list",
                "o1",
                "--filter",
                "admin",
                "--member",
                "false",
            ],
            Get,
            "/1/organizations/o1/memberships",
            &[("filter", "admin"), ("member", "false")],
        ),
        (
            &["workspaces", "new-billable-guests", "get", "o1", "b1"],
            Get,
            "/1/organizations/o1/newBillableGuests/b1",
            &[],
        ),
        (
            &["workspaces", "plugin-data", "list", "o1"],
            Get,
            "/1/organizations/o1/pluginData",
            &[],
        ),
        (
            &["workspaces", "prefs", "associated-domain", "delete", "o1"],
            Delete,
            "/1/organizations/o1/prefs/associatedDomain",
            &[],
        ),
        (
            &["workspaces", "prefs", "org-invite-restrict", "delete", "o1"],
            Delete,
            "/1/organizations/o1/prefs/orgInviteRestrict",
            &[],
        ),
        (
            &["workspaces", "tags", "delete", "o1", "t1"],
            Delete,
            "/1/organizations/o1/tags/t1",
            &[],
        ),
        (
            &["workspaces", "tags", "list", "o1"],
            Get,
            "/1/organizations/o1/tags",
            &[],
        ),
        (
            &[
                "workspaces",
                "update",
                "o1",
                "--name",
                "acme",
                "--display-name",
                "Acme",
                "--desc",
                "Planning",
                "--website",
                "https://example.com",
                "--prefs-associated-domain",
                "example.com",
                "--prefs-external-members-disabled",
                "true",
                "--prefs-google-apps-version",
                "2",
                "--prefs-board-visibility-restrict-org",
                "admin",
                "--prefs-board-visibility-restrict-private",
                "none",
                "--prefs-board-visibility-restrict-public",
                "org",
                "--prefs-org-invite-restrict",
                "*@example.com",
                "--prefs-permission-level",
                "private",
            ],
            Put,
            "/1/organizations/o1",
            &[
                ("name", "acme"),
                ("displayName", "Acme"),
                ("desc", "Planning"),
                ("website", "https://example.com"),
                ("prefs/associatedDomain", "example.com"),
                ("prefs/externalMembersDisabled", "true"),
                ("prefs/googleAppsVersion", "2"),
                ("prefs/boardVisibilityRestrict/org", "admin"),
                ("prefs/boardVisibilityRestrict/private", "none"),
                ("prefs/boardVisibilityRestrict/public", "org"),
                ("prefs/orgInviteRestrict", "*@example.com"),
                ("prefs/permissionLevel", "private"),
            ],
        ),
    ];
    let mut covered = BTreeSet::new();
    for (args, method, path, query) in cases {
        let (route, request) = request(args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
        covered.insert(route.command.as_str());
        assert_eq!(request.method(), *method, "{args:?}");
        assert_eq!(request.path(), *path, "{args:?}");
        let expected: Vec<_> = query
            .iter()
            .map(|(name, value)| pair(name, value))
            .collect();
        assert_eq!(pairs(&request), expected, "{args:?}");
        assert!(request.request_body().is_none(), "{args:?}");
    }
    // The logo is an upload; see `workspace_logo_uploads_as_multipart`.
    covered.insert("workspaces logo create");

    // A tag is created with a JSON body; the export omits it (see
    // `inventory/overrides.toml`).
    let (route, tag) =
        request(&["workspaces", "tags", "create", "o1", "--name", "Clients"]).unwrap();
    covered.insert(route.command.as_str());
    assert_eq!(
        (tag.method(), tag.path()),
        (Post, "/1/organizations/o1/tags")
    );
    assert!(pairs(&tag).is_empty());
    assert_eq!(body_json(&tag), json!({"name": "Clients"}));
    assert!(parse(&["workspaces", "tags", "create", "o1"]).is_err());
    let workspaces: BTreeSet<&str> = routes()
        .map(|route| route.command.as_str())
        .filter(|command| command.starts_with("workspaces "))
        .collect();
    assert_eq!(covered, workspaces, "every workspace command has a case");

    // Required parameters, documented as such.
    for missing in [
        &["workspaces", "create", "--name", "acme"][..],
        &[
            "workspaces",
            "members",
            "invite",
            "o1",
            "--email",
            "a@example.com",
        ],
        &[
            "workspaces",
            "members",
            "invite",
            "o1",
            "--full-name",
            "Ada",
        ],
        &["workspaces", "members", "update", "o1", "m1"],
        &["workspaces", "members", "deactivated", "update", "o1", "m1"],
    ] {
        assert!(parse(missing).is_err(), "{missing:?}");
    }
    // Booleans are checked while parsing. Listed values, such as
    // `admin` and `normal`, are shown in help but not enforced.
    assert!(
        parse(&[
            "workspaces",
            "members",
            "deactivated",
            "update",
            "o1",
            "m1",
            "--value",
            "yes",
        ])
        .is_err()
    );
}

#[test]
fn workspace_logo_uploads_as_multipart() {
    let dir = tempfile::tempdir().unwrap();
    let file = upload_file(&dir, "logo.png");
    let args = ["workspaces", "logo", "create", "o1"];
    let mut with_file = args.to_vec();
    with_file.extend(["--file", file.as_str()]);
    let (route, upload) = request(&with_file).unwrap();
    assert_eq!(route.command, "workspaces logo create");
    assert_eq!(
        (upload.method(), upload.path()),
        (Method::Post, "/1/organizations/o1/logo")
    );
    assert!(pairs(&upload).is_empty());
    let body = upload.request_body().unwrap();
    assert!(
        body.content_type
            .starts_with("multipart/form-data; boundary=")
    );
    let text = String::from_utf8_lossy(&body.bytes);
    assert!(
        text.contains("name=\"file\"; filename=\"logo.png\""),
        "{text}"
    );
    assert!(upload.is_transfer());
}

/// Every label command, with the request Trello documents for it, written
/// out independently of the inventory.
#[test]
fn label_commands_map_to_the_documented_requests() {
    use Method::{Delete, Get, Post, Put};
    let cases: &[MappingCase] = &[
        (
            &[
                "labels",
                "create",
                "--name",
                "Urgent",
                "--color",
                "red",
                "--id-board",
                "b1",
            ],
            Post,
            "/1/labels",
            &[("name", "Urgent"), ("color", "red"), ("idBoard", "b1")],
        ),
        (
            &["labels", "get", "lb1", "--fields", "name,color"],
            Get,
            "/1/labels/lb1",
            &[("fields", "name,color")],
        ),
        (
            &[
                "labels", "update", "lb1", "--name", "Later", "--color", "sky",
            ],
            Put,
            "/1/labels/lb1",
            &[("name", "Later"), ("color", "sky")],
        ),
        (&["labels", "delete", "lb1"], Delete, "/1/labels/lb1", &[]),
        (
            &[
                "labels", "field", "update", "lb1", "color", "--value", "lime",
            ],
            Put,
            "/1/labels/lb1/color",
            &[("value", "lime")],
        ),
    ];
    let mut covered = BTreeSet::new();
    for (args, method, path, query) in cases {
        let (route, request) = request(args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
        covered.insert(route.command.as_str());
        assert_eq!(request.method(), *method, "{args:?}");
        assert_eq!(request.path(), *path, "{args:?}");
        let expected: Vec<_> = query
            .iter()
            .map(|(name, value)| pair(name, value))
            .collect();
        assert_eq!(pairs(&request), expected, "{args:?}");
        assert!(request.request_body().is_none(), "{args:?}");
    }
    let labels: BTreeSet<&str> = routes()
        .map(|route| route.command.as_str())
        .filter(|command| command.starts_with("labels "))
        .collect();
    assert_eq!(covered, labels, "every label command has a case");

    // Creating a label needs a name, a color, and a board.
    for missing in [
        &["labels", "create", "--color", "red", "--id-board", "b1"][..],
        &["labels", "create", "--name", "x", "--id-board", "b1"],
        &["labels", "create", "--name", "x", "--color", "red"],
    ] {
        assert!(parse(missing).is_err(), "{missing:?}");
    }
}

/// Every checklist command, with the request Trello documents for it,
/// written out independently of the inventory.
#[test]
fn checklist_commands_map_to_the_documented_requests() {
    use Method::{Delete, Get, Post, Put};
    let cases: &[MappingCase] = &[
        (
            &[
                "checklists",
                "create",
                "--id-card",
                "c1",
                "--name",
                "Launch",
                "--pos",
                "top",
                "--id-checklist-source",
                "cl0",
            ],
            Post,
            "/1/checklists",
            &[
                ("idCard", "c1"),
                ("name", "Launch"),
                ("pos", "top"),
                ("idChecklistSource", "cl0"),
            ],
        ),
        (
            &[
                "checklists",
                "get",
                "cl1",
                "--cards",
                "all",
                "--check-items",
                "all",
                "--check-item-fields",
                "name,state",
                "--fields",
                "name",
            ],
            Get,
            "/1/checklists/cl1",
            &[
                ("cards", "all"),
                ("checkItems", "all"),
                ("checkItem_fields", "name,state"),
                ("fields", "name"),
            ],
        ),
        (
            &[
                "checklists",
                "update",
                "cl1",
                "--name",
                "Done",
                "--pos",
                "bottom",
            ],
            Put,
            "/1/checklists/cl1",
            &[("name", "Done"), ("pos", "bottom")],
        ),
        (
            &["checklists", "delete", "cl1"],
            Delete,
            "/1/checklists/cl1",
            &[],
        ),
        (
            &["checklists", "field", "get", "cl1", "name"],
            Get,
            "/1/checklists/cl1/name",
            &[],
        ),
        (
            &[
                "checklists",
                "field",
                "update",
                "cl1",
                "pos",
                "--value",
                "top",
            ],
            Put,
            "/1/checklists/cl1/pos",
            &[("value", "top")],
        ),
        (
            &["checklists", "board", "get", "cl1", "--fields", "name,url"],
            Get,
            "/1/checklists/cl1/board",
            &[("fields", "name,url")],
        ),
        (
            &["checklists", "cards", "list", "cl1"],
            Get,
            "/1/checklists/cl1/cards",
            &[],
        ),
        (
            &[
                "checklists",
                "check-items",
                "list",
                "cl1",
                "--filter",
                "all",
                "--fields",
                "name",
            ],
            Get,
            "/1/checklists/cl1/checkItems",
            &[("filter", "all"), ("fields", "name")],
        ),
        (
            &[
                "checklists",
                "check-items",
                "create",
                "cl1",
                "--name",
                "Write tests",
                "--pos",
                "bottom",
                "--checked",
                "false",
                "--due",
                "2027-01-04T09:00:00Z",
                "--due-reminder",
                "60",
                "--id-member",
                "m1",
            ],
            Post,
            "/1/checklists/cl1/checkItems",
            &[
                ("name", "Write tests"),
                ("pos", "bottom"),
                ("checked", "false"),
                ("due", "2027-01-04T09:00:00Z"),
                ("dueReminder", "60"),
                ("idMember", "m1"),
            ],
        ),
        (
            &[
                "checklists",
                "check-items",
                "get",
                "cl1",
                "ci1",
                "--fields",
                "name",
            ],
            Get,
            "/1/checklists/cl1/checkItems/ci1",
            &[("fields", "name")],
        ),
        (
            &["checklists", "check-items", "delete", "cl1", "ci1"],
            Delete,
            "/1/checklists/cl1/checkItems/ci1",
            &[],
        ),
    ];
    let mut covered = BTreeSet::new();
    for (args, method, path, query) in cases {
        let (route, request) = request(args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
        covered.insert(route.command.as_str());
        assert_eq!(request.method(), *method, "{args:?}");
        assert_eq!(request.path(), *path, "{args:?}");
        let expected: Vec<_> = query
            .iter()
            .map(|(name, value)| pair(name, value))
            .collect();
        assert_eq!(pairs(&request), expected, "{args:?}");
        assert!(request.request_body().is_none(), "{args:?}");
    }
    let checklists: BTreeSet<&str> = routes()
        .map(|route| route.command.as_str())
        .filter(|command| command.starts_with("checklists "))
        .collect();
    assert_eq!(covered, checklists, "every checklist command has a case");

    // A checklist needs a card, and a check item needs a name.
    assert!(parse(&["checklists", "create", "--name", "x"]).is_err());
    assert!(parse(&["checklists", "check-items", "create", "cl1"]).is_err());
}

/// Every search command, with the request Trello documents for it, written
/// out independently of the inventory.
#[test]
fn search_commands_map_to_the_documented_requests() {
    use Method::Get;
    let cases: &[MappingCase] = &[
        (
            &["search", "--api-query", "release notes"],
            Get,
            "/1/search",
            &[("query", "release notes")],
        ),
        (
            &[
                "search",
                "all",
                "--api-query",
                "is:open due:week",
                "--model-types",
                "cards,boards",
                "--id-boards",
                "b1,b2",
                "--card-fields",
                "name,url",
                "--cards-limit",
                "50",
                "--cards-page",
                "2",
                "--partial",
                "true",
            ],
            Get,
            "/1/search",
            &[
                ("query", "is:open due:week"),
                ("idBoards", "b1,b2"),
                ("modelTypes", "cards,boards"),
                ("card_fields", "name,url"),
                ("cards_limit", "50"),
                ("cards_page", "2"),
                ("partial", "true"),
            ],
        ),
        (
            &[
                "search",
                "members",
                "--api-query",
                "ada",
                "--limit",
                "5",
                "--id-board",
                "b1",
                "--only-org-members",
                "false",
            ],
            Get,
            "/1/search/members",
            &[
                ("query", "ada"),
                ("limit", "5"),
                ("idBoard", "b1"),
                ("onlyOrgMembers", "false"),
            ],
        ),
    ];
    let mut covered = BTreeSet::new();
    for (args, method, path, query) in cases {
        let (route, request) = request(args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
        covered.insert(route.command.as_str());
        assert_eq!(request.method(), *method, "{args:?}");
        assert_eq!(request.path(), *path, "{args:?}");
        let expected: Vec<_> = query
            .iter()
            .map(|(name, value)| pair(name, value))
            .collect();
        assert_eq!(pairs(&request), expected, "{args:?}");
        assert!(request.request_body().is_none(), "{args:?}");
    }
    let search: BTreeSet<&str> = routes()
        .map(|route| route.command.as_str())
        .filter(|command| command.starts_with("search "))
        .collect();
    assert_eq!(covered, search, "every search command has a case");

    // The query is required, and --all pages through cards.
    assert!(parse(&["search", "all"]).is_err());
    assert!(parse(&["search", "--api-query", "x", "--all", "--cards-page", "1"]).is_err());
    assert!(parse(&["search", "--api-query", "x", "--all"]).is_ok());
}

/// Every list command, with the request Trello documents for it, written
/// out independently of the inventory.
#[test]
fn list_commands_map_to_the_documented_requests() {
    use Method::{Get, Post, Put};
    let cases: &[MappingCase] = &[
        (
            &["lists", "get", "l1", "--fields", "name,closed"],
            Get,
            "/1/lists/l1",
            &[("fields", "name,closed")],
        ),
        (
            &[
                "lists",
                "create",
                "--name",
                "Doing",
                "--id-board",
                "b1",
                "--pos",
                "top",
            ],
            Post,
            "/1/lists",
            &[("name", "Doing"), ("idBoard", "b1"), ("pos", "top")],
        ),
        (
            &[
                "lists",
                "create",
                "--name",
                "Copy",
                "--id-board",
                "b1",
                "--id-list-source",
                "l0",
            ],
            Post,
            "/1/lists",
            &[("name", "Copy"), ("idBoard", "b1"), ("idListSource", "l0")],
        ),
        (
            &[
                "lists",
                "update",
                "l1",
                "--name",
                "Done",
                "--closed",
                "false",
                "--subscribed",
                "true",
            ],
            Put,
            "/1/lists/l1",
            &[
                ("name", "Done"),
                ("closed", "false"),
                ("subscribed", "true"),
            ],
        ),
        (
            &["lists", "closed", "update", "l1", "--value", "true"],
            Put,
            "/1/lists/l1/closed",
            &[("value", "true")],
        ),
        (
            &[
                "lists", "field", "update", "l1", "name", "--value", "Renamed",
            ],
            Put,
            "/1/lists/l1/name",
            &[("value", "Renamed")],
        ),
        (
            &["lists", "id-board", "update", "l1", "--value", "b2"],
            Put,
            "/1/lists/l1/idBoard",
            &[("value", "b2")],
        ),
        (
            &["lists", "archive-all-cards", "l1"],
            Post,
            "/1/lists/l1/archiveAllCards",
            &[],
        ),
        (
            &[
                "lists",
                "move-all-cards",
                "l1",
                "--id-board",
                "b2",
                "--id-list",
                "l2",
            ],
            Post,
            "/1/lists/l1/moveAllCards",
            &[("idBoard", "b2"), ("idList", "l2")],
        ),
        (
            &[
                "lists",
                "actions",
                "list",
                "l1",
                "--filter",
                "createCard,updateCard",
            ],
            Get,
            "/1/lists/l1/actions",
            &[("filter", "createCard,updateCard")],
        ),
        (
            &["lists", "board", "get", "l1", "--fields", "name"],
            Get,
            "/1/lists/l1/board",
            &[("fields", "name")],
        ),
        (
            &["lists", "cards", "list", "l1"],
            Get,
            "/1/lists/l1/cards",
            &[],
        ),
    ];
    let mut covered = BTreeSet::new();
    for (args, method, path, query) in cases {
        let (route, request) = request(args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
        covered.insert(route.command.as_str());
        assert_eq!(request.method(), *method, "{args:?}");
        assert_eq!(request.path(), *path, "{args:?}");
        let expected: Vec<_> = query
            .iter()
            .map(|(name, value)| pair(name, value))
            .collect();
        assert_eq!(pairs(&request), expected, "{args:?}");
        assert!(request.request_body().is_none(), "{args:?}");
    }
    let lists: BTreeSet<&str> = routes()
        .map(|route| route.command.as_str())
        .filter(|command| command.starts_with("lists "))
        .collect();
    assert_eq!(covered, lists, "every list command has a case");
}

#[test]
fn list_usage_errors_are_rejected_while_parsing() {
    for args in [
        &["lists", "get"][..],
        &["lists", "create", "--name", "x"],
        &["lists", "create", "--id-board", "b1"],
        &["lists", "update", "l1", "--closed", "yes"],
        &["lists", "id-board", "update", "l1"],
        &["lists", "move-all-cards", "l1", "--id-board", "b2"],
        &["lists", "field", "update", "l1"],
        &["lists", "cards", "l1"],
    ] {
        assert!(parse(args).is_err(), "{args:?} must be rejected");
    }
}

#[test]
fn trello_urls_stand_for_card_and_board_ids() {
    let (_, card) = request(&["cards", "get", "https://trello.com/c/AbCd1234/7-report"]).unwrap();
    assert_eq!(card.path(), "/1/cards/AbCd1234");
    let (_, board) = request(&[
        "boards",
        "lists",
        "list",
        "https://trello.com/b/Zz9Yy8Xx/gtd",
    ])
    .unwrap();
    assert_eq!(board.path(), "/1/boards/Zz9Yy8Xx/lists");
    let (_, checklist) = request(&[
        "checklists",
        "create",
        "--id-card",
        "https://trello.com/c/AbCd1234/7-report",
    ])
    .unwrap();
    assert_eq!(pairs(&checklist), [pair("idCard", "AbCd1234")]);
    let (_, search) = request(&[
        "search",
        "--api-query",
        "x",
        "--id-boards",
        "https://trello.com/b/Zz9Yy8Xx/gtd,b2",
    ])
    .unwrap();
    assert_eq!(
        pairs(&search),
        [pair("query", "x"), pair("idBoards", "Zz9Yy8Xx,b2")]
    );
    for args in [
        &[
            "labels",
            "create",
            "--name",
            "x",
            "--color",
            "red",
            "--id-board",
            "https://trello.com/c/AbCd1234",
        ][..],
        &["boards", "get", "https://trello.com/c/AbCd1234"][..],
        &["lists", "get", "https://trello.com/b/Zz9Yy8Xx"],
        &["cards", "get", "https://trello.com/w/team"],
    ] {
        let error = request(args).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Usage, "{args:?}");
    }
    // Member profile URLs stand for usernames.
    let (_, member) = request(&["members", "get", "https://trello.com/u/ada/boards"]).unwrap();
    assert_eq!(member.path(), "/1/members/ada");
    let (_, removal) = request(&[
        "boards",
        "members",
        "delete",
        "https://trello.com/b/Zz9Yy8Xx",
        "https://trello.com/u/ada",
    ])
    .unwrap();
    assert_eq!(removal.path(), "/1/boards/Zz9Yy8Xx/members/ada");
    let (_, card) = request(&[
        "cards",
        "create",
        "--id-list",
        "l1",
        "--id-members",
        "https://trello.com/u/ada,m2",
    ])
    .unwrap();
    assert_eq!(
        pairs(&card),
        [pair("idList", "l1"), pair("idMembers", "ada,m2")]
    );
    let error = request(&["members", "get", "https://trello.com/c/AbCd1234"]).unwrap_err();
    assert_eq!(
        error.to_string(),
        "<ID> takes a member ID or URL, but the URL given is a card URL"
    );
    // Path arguments are named as the usage line shows them.
    let error = request(&["lists", "get", "https://trello.com/b/Zz9Yy8Xx"]).unwrap_err();
    assert_eq!(error.to_string(), "<ID> takes an ID, not a Trello URL");
    let error = request(&["boards", "get", "https://trello.com/c/AbCd1234"]).unwrap_err();
    assert_eq!(
        error.to_string(),
        "<ID> takes a board ID or URL, but the URL given is a card URL"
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
