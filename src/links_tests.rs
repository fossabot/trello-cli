//! Trello URLs as IDs: parsing, kind checks, and where paths take them.

use super::*;
use crate::error::ExitStatus;
use crate::inventory;

fn route(command: &str) -> &'static Route {
    inventory::embedded()
        .routes
        .iter()
        .find(|route| route.command == command)
        .unwrap()
}

#[test]
fn card_and_board_urls_become_short_links() {
    for (value, kind, expected) in [
        (
            "https://trello.com/c/AbCd1234/42-write-report",
            Kind::Card,
            "AbCd1234",
        ),
        ("https://trello.com/c/AbCd1234", Kind::Card, "AbCd1234"),
        (
            "http://www.trello.com/c/AbCd1234/?x=1#y",
            Kind::Card,
            "AbCd1234",
        ),
        ("HTTPS://TRELLO.COM/b/Zz9Yy8Xx/gtd", Kind::Board, "Zz9Yy8Xx"),
    ] {
        assert_eq!(id(value, Some(kind), "CARD").unwrap(), expected, "{value}");
    }
}

#[test]
fn other_values_are_left_alone() {
    for value in [
        "5f0c1a2b3c4d5e6f7a8b9c0d",
        "AbCd1234",
        "GTD",
        "https://example.com/c/AbCd1234",
        "trello.com/c/AbCd1234",
    ] {
        assert_eq!(id(value, Some(Kind::Card), "CARD").unwrap(), value);
        assert_eq!(id(value, None, "ID").unwrap(), value);
    }
}

#[test]
fn misplaced_or_unknown_trello_urls_are_usage_errors() {
    for (value, expected, message) in [
        (
            "https://trello.com/b/Zz9Yy8Xx/gtd",
            Some(Kind::Card),
            "CARD takes a card ID or URL, but the URL given is a board URL",
        ),
        (
            "https://trello.com/c/AbCd1234",
            None,
            "ID takes an ID, not a Trello URL",
        ),
        (
            "https://trello.com/w/team",
            Some(Kind::Board),
            "the Trello URL given for",
        ),
        (
            "https://trello.com/c/",
            Some(Kind::Card),
            "the Trello URL given for",
        ),
    ] {
        let label = if expected.is_some() { "CARD" } else { "ID" };
        let error = id(value, expected, label).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Usage, "{value}");
        assert!(error.to_string().contains(message), "{error}");
    }
}

#[test]
fn path_kinds_follow_the_segment_before_the_id() {
    assert_eq!(path_kind(route("cards get"), "id"), Some(Kind::Card));
    assert_eq!(path_kind(route("boards get"), "id"), Some(Kind::Board));
    assert_eq!(path_kind(route("lists get"), "id"), None);
    assert_eq!(path_kind(route("cards update"), "nope"), None);
}

#[test]
fn errors_never_repeat_the_url() {
    for (value, expected) in [
        (
            "https://user:hunter2@trello.com/b/Zz9Yy8Xx?token=secret#frag",
            Some(Kind::Card),
        ),
        (
            "https://trello.com/1/authorize?key=secret&token=secret",
            Some(Kind::Board),
        ),
        ("https://trello.com/c/AbCd1234?token=secret", None),
    ] {
        let error = id(value, expected, "ID").unwrap_err().to_string();
        for part in ["hunter2", "secret", "frag", "Zz9Yy8Xx", "AbCd1234"] {
            assert!(!error.contains(part), "{part}: {error}");
        }
    }
}

#[test]
fn card_and_board_parameters_take_urls() {
    assert_eq!(param_kind("idCard"), Some(Kind::Card));
    assert_eq!(param_kind("idCardSource"), Some(Kind::Card));
    assert_eq!(param_kind("idBoards"), Some(Kind::Board));
    assert_eq!(param_kind("idList"), None);
    assert_eq!(
        param_value(
            "https://trello.com/b/Zz9Yy8Xx/gtd,b2",
            Kind::Board,
            true,
            "--id-boards"
        )
        .unwrap(),
        "Zz9Yy8Xx,b2"
    );
    assert_eq!(
        param_value(
            "https://trello.com/c/AbCd1234/x",
            Kind::Card,
            false,
            "--id-card"
        )
        .unwrap(),
        "AbCd1234"
    );
    let error = param_value(
        "https://trello.com/c/AbCd1234",
        Kind::Board,
        false,
        "--id-board",
    )
    .unwrap_err();
    assert!(
        error.to_string().starts_with("--id-board takes a board ID"),
        "{error}"
    );
}

#[test]
fn member_urls_become_usernames() {
    for (value, expected) in [
        ("https://trello.com/u/ada", "ada"),
        ("https://trello.com/u/ada_lovelace1/boards", "ada_lovelace1"),
        ("https://www.trello.com/u/ada/activity?filter=x", "ada"),
    ] {
        assert_eq!(
            id(value, Some(Kind::Member), "<ID>").unwrap(),
            expected,
            "{value}"
        );
    }
    for (value, expected, message) in [
        (
            "https://trello.com/u/Ada",
            Some(Kind::Member),
            "is not a card, board, or member URL",
        ),
        (
            "https://trello.com/u/",
            Some(Kind::Member),
            "is not a card, board, or member URL",
        ),
        (
            "https://trello.com/ada",
            Some(Kind::Member),
            "is not a card, board, or member URL",
        ),
        (
            "https://trello.com/u/ada",
            Some(Kind::Card),
            "takes a card ID or URL, but the URL given is a member URL",
        ),
        (
            "https://trello.com/b/Zz9Yy8Xx",
            Some(Kind::Member),
            "takes a member ID or URL, but the URL given is a board URL",
        ),
    ] {
        let error = id(value, expected, "<ID>").unwrap_err();
        assert_eq!(error.status(), ExitStatus::Usage, "{value}");
        assert!(error.to_string().contains(message), "{value}: {error}");
    }
    assert_eq!(param_kind("idMember"), Some(Kind::Member));
    assert_eq!(param_kind("idMembers"), Some(Kind::Member));
    assert_eq!(
        param_value(
            "https://trello.com/u/ada,m2",
            Kind::Member,
            true,
            "--id-members"
        )
        .unwrap(),
        "ada,m2"
    );
    assert_eq!(path_kind(route("members get"), "id"), Some(Kind::Member));
}
