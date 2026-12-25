//! Card actions: parsing, the done-list lookup, requests, and plans, against
//! scripted responses.

use std::cell::RefCell;
use std::collections::HashMap;

use clap::CommandFactory;
use serde_json::json;

use super::*;
use crate::api;
use crate::cli::Cli;
use crate::inventory::Method;
use crate::plan::{Pagination, PlanKind};

fn parse(args: &[&str]) -> std::result::Result<ArgMatches, clap::Error> {
    api::augment(Cli::command())
        .try_get_matches_from(std::iter::once("trello").chain(args.iter().copied()))
}

fn no_env(_: &str) -> Option<OsString> {
    None
}

/// Check `args` (after `cards`) against an environment.
fn checked(args: &[&str], vars: &[(&str, &str)]) -> Result<Option<DoneList>> {
    let mut full = vec!["cards"];
    full.extend_from_slice(args);
    let matches = parse(&full).unwrap();
    let selected = selected(&matches).unwrap();
    let vars: HashMap<String, OsString> = vars
        .iter()
        .map(|(k, v)| ((*k).to_owned(), OsString::from(v)))
        .collect();
    check(&selected, selected.card, &|name| vars.get(name).cloned())
}

/// A board's open lists, deliberately out of order.
fn lists() -> Value {
    json!([
        {"id": "l-doing", "name": "Doing", "pos": 2048},
        {"id": "l-todo", "name": "To Do", "pos": 1024},
        {"id": "l-done", "name": "done", "pos": 4096},
        {"id": "l-shipped", "name": "Shipped", "pos": 8192},
    ])
}

/// Run `selected` against `lists` and return the result and the requests
/// it sent.
fn ran(
    selected: &Selected<'_>,
    done: Option<&DoneList>,
    lists: Value,
) -> (Result<Value>, Vec<String>) {
    let sent = RefCell::new(Vec::new());
    let mut send = |request: &ApiRequest| {
        let url = request.url(&url::Url::parse(API_BASE).unwrap()).to_string();
        sent.borrow_mut()
            .push(format!("{} {url}", request.method()));
        Ok(match (request.method(), request.path()) {
            (Method::Get, "/1/cards/c1") => json!({"id": "c1", "idBoard": "b1"}),
            (Method::Get, "/1/boards/b1/lists") => lists.clone(),
            (Method::Put, "/1/cards/c1") => json!({"id": "c1", "updated": true}),
            other => panic!("unexpected {other:?}"),
        })
    };
    let result = run(selected, "c1", done, &Redactor::default(), &mut send);
    (result, sent.into_inner())
}

fn complete(keep_due: bool) -> Selected<'static> {
    Selected {
        action: Action::Complete,
        card: "c1",
        list: None,
        keep_due,
    }
}

#[test]
fn actions_parse_as_their_own_commands() {
    let matches = parse(&["cards", "archive", "c1"]).unwrap();
    assert_eq!(
        selected(&matches),
        Some(Selected {
            action: Action::Archive,
            card: "c1",
            list: None,
            keep_due: false
        })
    );
    assert!(api::selected(&matches).is_none());
    assert!(moves::selected(&matches).is_none());
    let matches = parse(&["cards", "unarchive", "c1"]).unwrap();
    assert_eq!(selected(&matches).unwrap().action, Action::Unarchive);
    let matches = parse(&["cards", "complete", "c1", "--list", "Shipped", "--keep-due"]).unwrap();
    assert_eq!(
        selected(&matches),
        Some(Selected {
            action: Action::Complete,
            card: "c1",
            list: Some("Shipped"),
            keep_due: true
        })
    );
    // Other cards commands are not actions.
    assert_eq!(selected(&parse(&["cards", "next", "c1"]).unwrap()), None);
    assert_eq!(selected(&parse(&["cards", "delete", "c1"]).unwrap()), None);
    // The card is required; --list and --keep-due belong to complete.
    assert!(parse(&["cards", "archive"]).is_err());
    assert!(parse(&["cards", "archive", "c1", "--keep-due"]).is_err());
    assert!(parse(&["cards", "unarchive", "c1", "--list", "Done"]).is_err());
}

#[test]
fn archive_and_unarchive_send_one_update() {
    for (action, closed) in [(Action::Archive, "true"), (Action::Unarchive, "false")] {
        let selected = Selected {
            action,
            card: "c1",
            list: None,
            keep_due: false,
        };
        let (result, sent) = ran(&selected, None, lists());
        assert_eq!(result.unwrap(), json!({"id": "c1", "updated": true}));
        assert_eq!(
            sent,
            [format!(
                "PUT https://api.trello.com/1/cards/c1?closed={closed}"
            )]
        );
    }
}

#[test]
fn the_done_list_comes_from_the_flag_then_the_variable_then_the_default() {
    let id = "0123456789abcdef01234567";
    assert_eq!(
        checked(
            &["complete", "c1", "--list", "Shipped"],
            &[(DONE_LIST_VAR, "Other")]
        )
        .unwrap(),
        Some(DoneList::Name("Shipped".to_owned()))
    );
    assert_eq!(
        checked(&["complete", "c1"], &[(DONE_LIST_VAR, "Other")]).unwrap(),
        Some(DoneList::Name("Other".to_owned()))
    );
    assert_eq!(
        checked(&["complete", "c1"], &[(DONE_LIST_VAR, id)]).unwrap(),
        Some(DoneList::Id(id.to_owned()))
    );
    // An empty variable counts as unset.
    assert_eq!(
        checked(&["complete", "c1"], &[(DONE_LIST_VAR, "")]).unwrap(),
        Some(DoneList::Default)
    );
    assert_eq!(
        checked(&["complete", "c1"], &[]).unwrap(),
        Some(DoneList::Default)
    );
    // Archive and unarchive have no done list.
    assert_eq!(
        checked(&["archive", "c1"], &[(DONE_LIST_VAR, "x")]).unwrap(),
        None
    );
}

#[test]
fn bad_arguments_fail_before_requests() {
    let error = checked(&["complete", "c1", "--list", ""], &[]).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Usage);
    assert!(error.to_string().contains("--list is empty"), "{error}");
    for card in ["", ".", ".."] {
        let selected = complete(false);
        assert_eq!(
            check(&selected, card, &no_env).unwrap_err().status(),
            ExitStatus::Usage,
            "{card:?}"
        );
    }
    // A Trello URL that is not a list is rejected, without echoing it.
    let error = checked(
        &[
            "complete",
            "c1",
            "--list",
            "https://trello.com/b/AbCd1234/x",
        ],
        &[],
    )
    .unwrap_err();
    assert_eq!(error.status(), ExitStatus::Usage);
    assert!(!error.to_string().contains("AbCd1234"), "{error}");
}

#[test]
fn complete_finds_done_in_any_case_and_ticks_the_due_date() {
    let (result, sent) = ran(&complete(false), Some(&DoneList::Default), lists());
    assert_eq!(result.unwrap(), json!({"id": "c1", "updated": true}));
    assert_eq!(
        sent,
        [
            "GET https://api.trello.com/1/cards/c1?fields=idBoard",
            "GET https://api.trello.com/1/boards/b1/lists?filter=open&fields=name%2Cpos",
            "PUT https://api.trello.com/1/cards/c1?idList=l-done&dueComplete=true",
        ]
    );
    let (_, sent) = ran(&complete(true), Some(&DoneList::Default), lists());
    assert_eq!(
        sent[2],
        "PUT https://api.trello.com/1/cards/c1?idList=l-done"
    );
}

#[test]
fn named_done_lists_match_exactly() {
    let name = |n: &str| DoneList::Name(n.to_owned());
    let (_, sent) = ran(&complete(false), Some(&name("Shipped")), lists());
    assert_eq!(
        sent[2],
        "PUT https://api.trello.com/1/cards/c1?idList=l-shipped&dueComplete=true"
    );
    // A given name keeps its case: "Done" does not match "done".
    let (result, sent) = ran(&complete(false), Some(&name("Done")), lists());
    let error = result.unwrap_err();
    assert_eq!(error.status(), ExitStatus::Api);
    assert!(sent.iter().all(|line| !line.starts_with("PUT")), "{sent:?}");
}

#[test]
fn a_list_id_skips_the_lookups() {
    let id = "0123456789abcdef01234567";
    let (_, sent) = ran(
        &complete(false),
        Some(&DoneList::Id(id.to_owned())),
        lists(),
    );
    assert_eq!(
        sent,
        [format!(
            "PUT https://api.trello.com/1/cards/c1?idList={id}&dueComplete=true"
        )]
    );
}

#[test]
fn no_match_or_several_fail_without_changing_the_card() {
    let without_done = json!([
        {"id": "l-todo", "name": "To Do", "pos": 1},
        {"id": "l-doing", "name": "Doing", "pos": 2},
    ]);
    let (result, sent) = ran(&complete(false), Some(&DoneList::Default), without_done);
    let error = result.unwrap_err();
    assert_eq!(error.status(), ExitStatus::Api);
    let text = error.to_string();
    assert!(text.contains("no open list named \"Done\""), "{text}");
    assert!(text.contains("\"To Do\", \"Doing\""), "{text}");
    assert!(text.contains(DONE_LIST_VAR), "{text}");
    assert_eq!(sent.len(), 2, "{sent:?}");

    let several = json!([
        {"id": "l-a", "name": "Done", "pos": 1},
        {"id": "l-b", "name": "DONE", "pos": 2},
    ]);
    let (result, sent) = ran(&complete(false), Some(&DoneList::Default), several);
    let error = result.unwrap_err();
    assert_eq!(error.status(), ExitStatus::Usage);
    assert!(error.to_string().contains("l-a, l-b"), "{error}");
    assert!(sent.iter().all(|line| !line.starts_with("PUT")), "{sent:?}");

    let (result, _) = ran(&complete(false), Some(&DoneList::Default), json!([]));
    let error = result.unwrap_err();
    assert!(error.to_string().contains("open lists: none"), "{error}");
}

#[test]
fn done_list_errors_are_redacted() {
    // Regression: `--list "$TRELLO_API_TOKEN"` and list names from the
    // response were quoted in the error and its note.
    let secret = "token-0123456789";
    let mut send = |request: &ApiRequest| {
        Ok(match (request.method(), request.path()) {
            (Method::Get, "/1/cards/c1") => json!({"id": "c1", "idBoard": "b1"}),
            (Method::Get, "/1/boards/b1/lists") => {
                json!([{"id": "l1", "name": format!("x {secret}"), "pos": 1}])
            }
            other => panic!("unexpected {other:?}"),
        })
    };
    let done = DoneList::Name(secret.to_owned());
    let error = run(
        &complete(false),
        "c1",
        Some(&done),
        &Redactor::new([secret]),
        &mut send,
    )
    .unwrap_err();
    assert_eq!(error.status(), ExitStatus::Api);
    let text = error.to_string();
    assert!(!text.contains(secret), "{text}");
    assert!(text.contains("open lists: \"x <redacted>\""), "{text}");
}

#[test]
fn a_card_without_a_board_is_an_api_error() {
    let mut send = |request: &ApiRequest| match request.method() {
        Method::Get => Ok(json!({"id": "c1"})),
        _ => panic!("no update"),
    };
    let error = run(
        &complete(false),
        "c1",
        Some(&DoneList::Default),
        &Redactor::default(),
        &mut send,
    )
    .unwrap_err();
    assert_eq!(error.status(), ExitStatus::Api);
}

fn update_plan(path: &str) -> HttpPlan {
    HttpPlan {
        dry_run: true,
        kind: PlanKind::Http,
        command: "cards update".to_owned(),
        steps: vec![
            "Use the API key".to_owned(),
            format!("Send PUT https://api.trello.com{path}"),
            "Decode the response and render it".to_owned(),
        ],
        method: "PUT".to_owned(),
        path: path.to_owned(),
        params: Vec::new(),
        body: None,
        auth_required: true,
        pagination: Pagination::Single,
        download: None,
    }
}

#[test]
fn plans_show_the_lookups_before_the_update() {
    let redactor = Redactor::default();
    let planned = plan(
        Action::Complete,
        "c1",
        Some(&DoneList::Default),
        update_plan("/1/cards/c1"),
        &redactor,
    )
    .unwrap();
    assert_eq!(planned.command, "cards complete");
    assert_eq!(planned.steps.len(), 6, "{:?}", planned.steps);
    assert_eq!(
        planned.steps[1],
        "Read the card's board: GET https://api.trello.com/1/cards/c1?fields=idBoard"
    );
    assert!(planned.steps[2].contains("\"Done\""), "{:?}", planned.steps);
    assert!(
        planned.steps[2].contains("in any case"),
        "{:?}",
        planned.steps
    );
    assert!(
        planned.steps[2].contains("/1/boards/BOARD_ID/lists"),
        "{:?}",
        planned.steps
    );
    assert!(
        planned.steps[4].starts_with("Send PUT"),
        "{:?}",
        planned.steps
    );

    let named = plan(
        Action::Complete,
        "c1",
        Some(&DoneList::Name("Shipped".to_owned())),
        update_plan("/1/cards/c1"),
        &redactor,
    )
    .unwrap();
    assert!(named.steps[2].contains("\"Shipped\""), "{:?}", named.steps);
    assert!(named.steps[2].contains("exactly"), "{:?}", named.steps);

    // Archive, and complete with a list ID, need no lookups.
    for (action, done) in [
        (Action::Archive, None),
        (
            Action::Complete,
            Some(DoneList::Id("0123456789abcdef01234567".to_owned())),
        ),
    ] {
        let planned = plan(
            action,
            "c1",
            done.as_ref(),
            update_plan("/1/cards/c1"),
            &redactor,
        )
        .unwrap();
        assert_eq!(planned.steps.len(), 3, "{:?}", planned.steps);
    }
}

#[test]
fn planned_requests_use_a_placeholder_for_looked_up_lists() {
    let selected = complete(false);
    let request = planned_request(&selected, "c1", Some(&DoneList::Default)).unwrap();
    assert_eq!(
        request.query_pairs(),
        [
            ("idList".to_owned(), "LIST_ID".to_owned()),
            ("dueComplete".to_owned(), "true".to_owned())
        ]
    );
    let id = "0123456789abcdef01234567";
    let request =
        planned_request(&complete(true), "c1", Some(&DoneList::Id(id.to_owned()))).unwrap();
    assert_eq!(
        request.query_pairs(),
        [("idList".to_owned(), id.to_owned())]
    );
}

#[test]
fn plan_steps_redact_secrets() {
    let redactor = Redactor::new(["token-secret-1"]);
    let plan = plan(
        Action::Complete,
        "token-secret-1",
        Some(&DoneList::Name("token-secret-1".to_owned())),
        update_plan("/1/cards/<redacted>"),
        &redactor,
    )
    .unwrap();
    let text = plan.steps.join("\n");
    assert!(!text.contains("token-secret-1"), "{text}");
}

#[test]
fn delete_help_points_to_archive() {
    let mut command = api::augment(Cli::command());
    let help = command
        .find_subcommand_mut("cards")
        .and_then(|cards| cards.find_subcommand_mut("delete"))
        .unwrap()
        .render_help()
        .to_string();
    assert!(help.contains("Request: DELETE /1/cards/{id}"), "{help}");
    assert!(
        help.contains("`trello cards archive` is reversible"),
        "{help}"
    );
}
