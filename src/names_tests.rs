//! Card targets by name: input precedence, validation before requests, and
//! lookups against scripted responses.

use std::collections::HashMap;

use clap::CommandFactory;
use serde_json::json;

use super::*;
use crate::api;
use crate::cli::Cli;
use crate::plan::{Pagination, PlanKind};

const BOARD_ID: &str = "5f0c1a2b3c4d5e6f7a8b9c0d";
const LIST_ID: &str = "60aa11bb22cc33dd44ee55ff";

/// Parse `cards create` with `args`, then prepare it under `vars`.
fn prepared(args: &[&str], vars: &[(&str, &str)]) -> Result<(Option<Lookup>, ApiRequest)> {
    let matches = api::augment(Cli::command())
        .try_get_matches_from(["trello", "cards", "create"].iter().chain(args))
        .unwrap_or_else(|error| panic!("{args:?}: {error}"));
    let (route, sub) = api::selected(&matches).unwrap();
    let mut request = api::build_request(route, sub, &mut api::Stdin)?;
    let vars: HashMap<String, OsString> = vars
        .iter()
        .map(|(name, value)| ((*name).to_owned(), OsString::from(value)))
        .collect();
    let env = move |name: &str| vars.get(name).cloned();
    let lookup = prepare(route, sub, &env, &mut request)?;
    Ok((lookup, request))
}

fn id_list(request: &ApiRequest) -> Option<&str> {
    request
        .query_pairs()
        .iter()
        .find(|(name, _)| name == "idList")
        .map(|(_, value)| value.as_str())
}

fn name(value: &str) -> Ref {
    Ref::Name(value.to_owned())
}

#[test]
fn ids_are_24_hex_digits() {
    assert!(is_id(BOARD_ID));
    assert!(is_id(&BOARD_ID.to_uppercase()));
    for value in [
        "",
        "l1",
        "Inbox",
        &BOARD_ID[1..],
        "5f0c1a2b3c4d5e6f7a8b9c0g",
    ] {
        assert!(!is_id(value), "{value}");
    }
}

#[test]
fn id_list_and_list_ids_need_no_lookup() {
    let (lookup, request) = prepared(&["--id-list", "l1"], &[(DEFAULT_BOARD_VAR, "GTD")]).unwrap();
    assert_eq!((lookup, id_list(&request)), (None, Some("l1")));

    let (lookup, request) = prepared(&["--list", LIST_ID], &[]).unwrap();
    assert_eq!((lookup, id_list(&request)), (None, Some(LIST_ID)));

    let (lookup, request) = prepared(&[], &[(DEFAULT_LIST_VAR, LIST_ID)]).unwrap();
    assert_eq!((lookup, id_list(&request)), (None, Some(LIST_ID)));
}

#[test]
fn flags_take_precedence_over_defaults() {
    let defaults = [(DEFAULT_BOARD_VAR, "GTD"), (DEFAULT_LIST_VAR, "Inbox")];
    let cases: [(&[&str], Lookup); 4] = [
        (
            &[],
            Lookup {
                board: name("GTD"),
                list: Some("Inbox".to_owned()),
            },
        ),
        (
            &["--board", "Home"],
            Lookup {
                board: name("Home"),
                list: Some("Inbox".to_owned()),
            },
        ),
        (
            &["--list", "Waiting"],
            Lookup {
                board: name("GTD"),
                list: Some("Waiting".to_owned()),
            },
        ),
        (
            &["--board", BOARD_ID, "--list", "Waiting"],
            Lookup {
                board: Ref::Id(BOARD_ID.to_owned()),
                list: Some("Waiting".to_owned()),
            },
        ),
    ];
    for (args, expected) in cases {
        let (lookup, request) = prepared(args, &defaults).unwrap();
        assert_eq!(lookup, Some(expected), "{args:?}");
        assert_eq!(id_list(&request), None, "{args:?}");
    }
    // Without a list, the board's leftmost list is used; empty variables
    // count as unset.
    let (lookup, _) = prepared(&["--board", "GTD"], &[(DEFAULT_LIST_VAR, "")]).unwrap();
    assert_eq!(
        lookup,
        Some(Lookup {
            board: name("GTD"),
            list: None
        })
    );
}

#[test]
fn board_urls_are_ids_and_list_urls_are_rejected() {
    let (lookup, _) = prepared(&["--board", "https://trello.com/b/Zz9Yy8Xx/gtd"], &[]).unwrap();
    assert_eq!(
        lookup,
        Some(Lookup {
            board: Ref::Id("Zz9Yy8Xx".to_owned()),
            list: None
        })
    );
    for args in [
        &["--board", "https://trello.com/c/AbCd1234"][..],
        &["--board", "GTD", "--list", "https://trello.com/c/AbCd1234"],
    ] {
        let error = prepared(args, &[]).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Usage, "{args:?}");
    }
}

#[test]
fn a_list_name_without_a_board_is_a_usage_error() {
    for (args, vars) in [
        (&[][..], &[][..]),
        (&["--list", "Inbox"], &[]),
        (&[], &[(DEFAULT_LIST_VAR, "Inbox")]),
        (&[], &[(DEFAULT_BOARD_VAR, "")]),
    ] {
        let error = prepared(args, vars).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Usage, "{args:?} {vars:?}");
        assert!(error.to_string().contains("--board"), "{error}");
    }
}

#[test]
fn id_list_conflicts_with_board_and_list() {
    for flag in ["--board", "--list"] {
        let parsed = api::augment(Cli::command()).try_get_matches_from([
            "trello",
            "cards",
            "create",
            "--id-list",
            "l1",
            flag,
            "x",
        ]);
        assert!(parsed.is_err(), "{flag}");
    }
}

/// The request targets a scripted `send` saw, in order.
type Seen = std::rc::Rc<std::cell::RefCell<Vec<String>>>;

/// A `send` that answers each path from `replies` and records the targets.
fn scripted(replies: Vec<(String, Value)>) -> (impl FnMut(&ApiRequest) -> Result<Value>, Seen) {
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = std::rc::Rc::clone(&seen);
    let send = move |request: &ApiRequest| {
        log.borrow_mut().push(target(request));
        let (_, reply) = replies
            .iter()
            .find(|(path, _)| *path == request.path())
            .unwrap_or_else(|| panic!("unexpected {}", request.path()));
        Ok(reply.clone())
    };
    (send, seen)
}

fn boards() -> Value {
    json!([
        {"id": BOARD_ID, "name": "GTD"},
        {"id": "b-home", "name": "Home"},
        {"id": "b-dup-1", "name": "Twin"},
        {"id": "b-dup-2", "name": "Twin"},
    ])
}

fn lists() -> Value {
    json!([
        {"id": "l-waiting", "name": "Waiting", "pos": 2048},
        {"id": "l-inbox", "name": "Inbox", "pos": 1024.5},
        {"id": "l-done", "name": "Done", "pos": 4096},
    ])
}

#[test]
fn lookup_errors_are_redacted() {
    // Regression: `--list "$TRELLO_API_TOKEN"` was quoted in the error.
    let secret = "token-0123456789";
    let (mut send, _) = scripted(vec![
        ("/1/members/me/boards".to_owned(), boards()),
        (format!("/1/boards/{BOARD_ID}/lists"), lists()),
    ]);
    let lookup = Lookup {
        board: name("GTD"),
        list: Some(secret.to_owned()),
    };
    let error = resolve(&lookup, &Redactor::new([secret]), &mut send).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Api);
    let text = error.to_string();
    assert!(!text.contains(secret), "{text}");
    assert!(text.contains("<redacted>"), "{text}");
}

#[test]
fn names_resolve_to_exact_matches() {
    let (mut send, seen) = scripted(vec![
        ("/1/members/me/boards".to_owned(), boards()),
        (format!("/1/boards/{BOARD_ID}/lists"), lists()),
    ]);
    let lookup = Lookup {
        board: name("GTD"),
        list: Some("Waiting".to_owned()),
    };
    assert_eq!(
        resolve(&lookup, &Redactor::default(), &mut send).unwrap(),
        "l-waiting"
    );
    assert_eq!(
        *seen.borrow(),
        [
            "https://api.trello.com/1/members/me/boards?filter=open&fields=name".to_owned(),
            format!(
                "https://api.trello.com/1/boards/{BOARD_ID}/lists?filter=open&fields=name%2Cpos"
            ),
        ]
    );

    // No list: the leftmost by position. A board ID skips the board lookup.
    let lookup = Lookup {
        board: Ref::Id(BOARD_ID.to_owned()),
        list: None,
    };
    seen.borrow_mut().clear();
    assert_eq!(
        resolve(&lookup, &Redactor::default(), &mut send).unwrap(),
        "l-inbox"
    );
    assert_eq!(seen.borrow().len(), 1);
}

#[test]
fn missing_and_ambiguous_names_fail_without_guessing() {
    let (mut send, _) = scripted(vec![
        ("/1/members/me/boards".to_owned(), boards()),
        ("/1/boards/b-home/lists".to_owned(), lists()),
        ("/1/boards/b-empty/lists".to_owned(), json!([])),
    ]);
    let cases = [
        (
            name("gtd"),
            None,
            ExitStatus::Api,
            "no open board named \"gtd\"",
        ),
        (
            name("Twin"),
            None,
            ExitStatus::Usage,
            "2 open boards are named \"Twin\": b-dup-1, b-dup-2",
        ),
        (
            name("Home"),
            Some("inbox"),
            ExitStatus::Api,
            "no open list named \"inbox\" on board \"Home\"",
        ),
        (
            Ref::Id("b-empty".to_owned()),
            None,
            ExitStatus::Api,
            "there is no open list on board b-empty",
        ),
    ];
    for (board, list, status, message) in cases {
        let lookup = Lookup {
            board,
            list: list.map(str::to_owned),
        };
        let error = resolve(&lookup, &Redactor::default(), &mut send).unwrap_err();
        assert_eq!(error.status(), status, "{lookup:?}");
        assert!(error.to_string().contains(message), "{error}");
    }
}

#[test]
fn unexpected_responses_are_api_errors() {
    let (mut send, _) = scripted(vec![(
        "/1/members/me/boards".to_owned(),
        json!({"id": "x"}),
    )]);
    let error = resolve(
        &Lookup {
            board: name("GTD"),
            list: None,
        },
        &Redactor::default(),
        &mut send,
    )
    .unwrap_err();
    assert_eq!(error.status(), ExitStatus::Api);
}

#[test]
fn plans_show_the_lookups_before_the_request() {
    let mut plan = HttpPlan {
        dry_run: true,
        kind: PlanKind::Http,
        command: "cards create".to_owned(),
        steps: vec![
            "Use the API key".to_owned(),
            "Send POST https://api.trello.com/1/cards?idList=LIST_ID".to_owned(),
            "Decode the response and render it".to_owned(),
        ],
        method: "POST".to_owned(),
        path: "/1/cards".to_owned(),
        params: Vec::new(),
        body: None,
        auth_required: true,
        pagination: Pagination::Single,
        download: None,
    };
    let lookup = Lookup {
        board: name("GTD"),
        list: Some("Inbox".to_owned()),
    };
    add_plan_steps(&mut plan, &lookup, &Redactor::default()).unwrap();
    assert_eq!(
        plan.steps,
        [
            "Use the API key",
            "Find the open board named \"GTD\": GET https://api.trello.com/1/members/me/boards?filter=open&fields=name",
            "Find the open list named \"Inbox\" on the board: GET https://api.trello.com/1/boards/BOARD_ID/lists?filter=open&fields=name%2Cpos",
            "Send the list's ID as idList in place of LIST_ID",
            "Send POST https://api.trello.com/1/cards?idList=LIST_ID",
            "Decode the response and render it",
        ]
    );

    let leftmost = plan_steps(&Lookup {
        board: Ref::Id(BOARD_ID.to_owned()),
        list: None,
    })
    .unwrap();
    assert_eq!(
        leftmost[0],
        format!(
            "Take the board's leftmost open list: GET https://api.trello.com/1/boards/{BOARD_ID}/lists?filter=open&fields=name%2Cpos"
        )
    );
}

#[test]
fn plan_steps_redact_secrets() {
    let mut plan = HttpPlan {
        dry_run: true,
        kind: PlanKind::Http,
        command: "cards create".to_owned(),
        steps: vec!["Send POST https://api.trello.com/1/cards".to_owned()],
        method: "POST".to_owned(),
        path: "/1/cards".to_owned(),
        params: Vec::new(),
        body: None,
        auth_required: true,
        pagination: Pagination::Single,
        download: None,
    };
    let lookup = Lookup {
        board: name("token-secret-1"),
        list: Some("key-secret-1".to_owned()),
    };
    let redactor = Redactor::new(["token-secret-1", "key-secret-1"]);
    add_plan_steps(&mut plan, &lookup, &redactor).unwrap();
    let text = plan.steps.join("\n");
    assert!(!text.contains("secret-1"), "{text}");
    assert!(text.contains(crate::http::REDACTED), "{text}");
}
