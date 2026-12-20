//! Moving cards: command parsing, list order, edges, and plans, against
//! scripted responses.

use std::cell::RefCell;

use clap::CommandFactory;
use serde_json::json;

use super::*;
use crate::api;
use crate::cli::Cli;
use crate::plan::{Pagination, PlanKind};

fn parse(args: &[&str]) -> std::result::Result<ArgMatches, clap::Error> {
    api::augment(Cli::command())
        .try_get_matches_from(std::iter::once("trello").chain(args.iter().copied()))
}

/// A board's open lists, deliberately out of order.
fn lists() -> Value {
    json!([
        {"id": "l-doing", "name": "Doing", "pos": 2048},
        {"id": "l-todo", "name": "To Do", "pos": 1024},
        {"id": "l-done", "name": "Done", "pos": 4096},
    ])
}

/// Run a move for a card in `list` and return the result and the targets
/// of the requests it sent.
fn moved(direction: Direction, list: &str) -> (Result<Value>, Vec<String>) {
    let sent = RefCell::new(Vec::new());
    let mut send = |request: &ApiRequest| {
        let url = request.url(&url::Url::parse(API_BASE).unwrap()).to_string();
        sent.borrow_mut()
            .push(format!("{} {url}", request.method()));
        Ok(match (request.method(), request.path()) {
            (Method::Get, "/1/cards/c1") => json!({"id": "c1", "idList": list, "idBoard": "b1"}),
            (Method::Get, "/1/boards/b1/lists") => lists(),
            (Method::Put, "/1/cards/c1") => json!({"id": "c1", "moved": true}),
            other => panic!("unexpected {other:?}"),
        })
    };
    let result = run(direction, "c1", &mut send);
    (result, sent.into_inner())
}

#[test]
fn moves_parse_as_their_own_commands() {
    let matches = parse(&["cards", "next", "c1"]).unwrap();
    assert_eq!(selected(&matches), Some((Direction::Next, "c1")));
    let matches = parse(&["cards", "previous", "c2"]).unwrap();
    assert_eq!(selected(&matches), Some((Direction::Previous, "c2")));
    assert!(api::selected(&matches).is_none());
    // Other cards commands are not moves.
    let matches = parse(&["cards", "get", "c1"]).unwrap();
    assert_eq!(selected(&matches), None);
    // The card is required.
    assert!(parse(&["cards", "next"]).is_err());
}

#[test]
fn next_and_previous_follow_board_order() {
    let (result, sent) = moved(Direction::Next, "l-todo");
    assert_eq!(result.unwrap(), json!({"id": "c1", "moved": true}));
    assert_eq!(
        sent,
        [
            "GET https://api.trello.com/1/cards/c1?fields=idList%2CidBoard",
            "GET https://api.trello.com/1/boards/b1/lists?filter=open&fields=name%2Cpos",
            "PUT https://api.trello.com/1/cards/c1?idList=l-doing",
        ]
    );
    let (result, sent) = moved(Direction::Previous, "l-done");
    assert!(result.is_ok());
    assert_eq!(
        sent[2],
        "PUT https://api.trello.com/1/cards/c1?idList=l-doing"
    );
}

#[test]
fn edges_fail_without_changing_the_card() {
    for (direction, list, message) in [
        (
            Direction::Next,
            "l-done",
            "there is no next list: \"Done\" is the rightmost open list",
        ),
        (
            Direction::Previous,
            "l-todo",
            "there is no previous list: \"To Do\" is the leftmost open list",
        ),
        (Direction::Next, "l-closed", "not an open list"),
    ] {
        let (result, sent) = moved(direction, list);
        let error = result.unwrap_err();
        assert_eq!(error.status(), ExitStatus::Api);
        assert!(error.to_string().contains(message), "{error}");
        assert!(sent.iter().all(|line| !line.starts_with("PUT")), "{sent:?}");
    }
}

#[test]
fn bad_card_arguments_fail_before_requests() {
    for card in ["", ".", ".."] {
        assert_eq!(
            check(card).unwrap_err().status(),
            ExitStatus::Usage,
            "{card:?}"
        );
    }
    assert!(check("c1").is_ok());
}

#[test]
fn plans_show_the_reads_before_the_update() {
    let update = HttpPlan {
        dry_run: true,
        kind: PlanKind::Http,
        command: "cards update".to_owned(),
        steps: vec![
            "Use the API key".to_owned(),
            "Send PUT https://api.trello.com/1/cards/c1?idList=LIST_ID".to_owned(),
            "Decode the response and render it".to_owned(),
        ],
        method: "PUT".to_owned(),
        path: "/1/cards/c1".to_owned(),
        params: Vec::new(),
        body: None,
        auth_required: true,
        pagination: Pagination::Single,
        download: None,
    };
    let plan = plan(Direction::Previous, "c1", update, &Redactor::default()).unwrap();
    assert_eq!(plan.command, "cards previous");
    assert_eq!(plan.steps.len(), 6);
    assert_eq!(
        plan.steps[1],
        "Read the card's list and board: GET https://api.trello.com/1/cards/c1?fields=idList%2CidBoard"
    );
    assert!(
        plan.steps[2].contains("/1/boards/BOARD_ID/lists"),
        "{:?}",
        plan.steps
    );
    assert!(plan.steps[3].contains("on its left"), "{:?}", plan.steps);
    assert!(plan.steps[4].starts_with("Send PUT"), "{:?}", plan.steps);

    let request = planned_request("c1").unwrap();
    assert_eq!(
        (request.method(), request.path()),
        (Method::Put, "/1/cards/c1")
    );
    assert_eq!(
        request.query_pairs(),
        [("idList".to_owned(), "LIST_ID".to_owned())]
    );
}

#[test]
fn plan_steps_redact_secrets() {
    let update = HttpPlan {
        dry_run: true,
        kind: PlanKind::Http,
        command: "cards update".to_owned(),
        steps: vec!["Send PUT https://api.trello.com/1/cards/<redacted>".to_owned()],
        method: "PUT".to_owned(),
        path: "/1/cards/<redacted>".to_owned(),
        params: Vec::new(),
        body: None,
        auth_required: true,
        pagination: Pagination::Single,
        download: None,
    };
    let redactor = Redactor::new(["token-secret-1"]);
    let plan = plan(Direction::Next, "token-secret-1", update, &redactor).unwrap();
    let text = plan.steps.join("\n");
    assert!(!text.contains("token-secret-1"), "{text}");
}
