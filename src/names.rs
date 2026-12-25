//! Boards and lists by name, with defaults (README.md, "Boards and lists by
//! name").
//!
//! `cards create` takes `--board <NAME|ID>` and `--list <NAME|ID>`, or the
//! `TRELLO_DEFAULT_BOARD` and `TRELLO_DEFAULT_LIST` variables when the flags
//! are absent. A list ID is used as it is. Otherwise the board's open lists
//! are looked up, and the card goes to the list with that exact name, or to
//! the leftmost open list when no list is named. `--id-list` bypasses all of
//! this.
//!
//! [`prepare`] validates the inputs before any request; [`resolve`] makes
//! the lookups through a caller-supplied `send`, so it can be tested
//! without a network.

use std::ffi::OsString;

use clap::{Arg, ArgMatches, Command};
use serde_json::Value;
use url::Url;

use crate::error::{CliError, ExitStatus, Result};
use crate::http::{API_BASE, ApiRequest, Redactor};
use crate::inventory::{Method, Route};
use crate::links::{self, Kind};
use crate::plan::HttpPlan;

pub const DEFAULT_BOARD_VAR: &str = "TRELLO_DEFAULT_BOARD";
pub const DEFAULT_LIST_VAR: &str = "TRELLO_DEFAULT_LIST";

/// The command that takes `--board` and `--list`.
const COMMAND: &str = "cards create";
const BOARD: &str = "board";
const LIST: &str = "list";
const ID_LIST_FLAG: &str = "id-list";
const ID_LIST: &str = "idList";
/// The `idList` a dry-run shows in place of the ID a lookup would find.
pub const LIST_PLACEHOLDER: &str = "LIST_ID";
const BOARD_PLACEHOLDER: &str = "BOARD_ID";

/// A board or list as given: a Trello ID, or a name to look up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ref {
    Id(String),
    Name(String),
}

impl Ref {
    /// A board: an ID, a board URL (as its short link), or a name.
    fn board(value: &str) -> Result<Self> {
        let id = links::id(value, Some(Kind::Board), "--board")?;
        Ok(if is_id(&id) || id != value {
            Ref::Id(id)
        } else {
            Ref::Name(id)
        })
    }
}

/// The lookups that find the list for a new card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lookup {
    pub board: Ref,
    /// The list's name, or `None` for the board's leftmost open list.
    pub list: Option<String>,
}

/// Whether `value` has the form of a Trello ID: 24 hexadecimal digits.
pub fn is_id(value: &str) -> bool {
    value.len() == 24 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Add `--board` and `--list` to the `cards create` command, and make
/// `--id-list` optional, since a board or list may stand in for it.
pub fn with_card_target_args(command: Command) -> Command {
    command.mut_subcommand("cards", |cards| {
        cards.mut_subcommand("create", |create| {
            create
                .mut_arg(ID_LIST_FLAG, |arg| arg.required(false))
                .arg(
                    Arg::new(BOARD)
                        .long(BOARD)
                        .value_name("NAME|ID")
                        .conflicts_with(ID_LIST_FLAG)
                        .help(format!(
                            "The card's board, by exact name or ID [default: ${DEFAULT_BOARD_VAR}]"
                        )),
                )
                .arg(
                    Arg::new(LIST)
                        .long(LIST)
                        .value_name("NAME|ID")
                        .conflicts_with(ID_LIST_FLAG)
                        .help(format!(
                            "The card's list, by exact name on the board or ID [default: ${DEFAULT_LIST_VAR}, then the board's leftmost list]"
                        )),
                )
        })
    })
}

/// Check where a new card goes, before any request. A list ID is set on
/// `request` directly; a name or default needs the returned lookup.
pub fn prepare(
    route: &Route,
    matches: &ArgMatches,
    env: &dyn Fn(&str) -> Option<OsString>,
    request: &mut ApiRequest,
) -> Result<Option<Lookup>> {
    if route.command != COMMAND || matches.contains_id(ID_LIST_FLAG) {
        return Ok(None);
    }
    let list = given(matches, LIST, env, DEFAULT_LIST_VAR)?
        .map(|list| links::id(&list, None, "--list"))
        .transpose()?;
    if let Some(id) = list.as_deref().filter(|list| is_id(list)) {
        request.set_query(ID_LIST, id);
        return Ok(None);
    }
    let Some(board) = given(matches, BOARD, env, DEFAULT_BOARD_VAR)? else {
        return Err(CliError::usage(format!(
            "`trello {COMMAND}` needs a board or a list ID: use --board, --list, or --id-list"
        ))
        .with_note(format!(
            "set {DEFAULT_BOARD_VAR} (and optionally {DEFAULT_LIST_VAR}) to skip the flags"
        )));
    };
    Ok(Some(Lookup {
        board: Ref::board(&board)?,
        list,
    }))
}

/// A flag's value, or else a non-empty environment variable.
fn given(
    matches: &ArgMatches,
    flag: &str,
    env: &dyn Fn(&str) -> Option<OsString>,
    var: &str,
) -> Result<Option<String>> {
    if let Some(value) = matches.get_one::<String>(flag) {
        return Ok(Some(value.clone()));
    }
    match env(var) {
        None => Ok(None),
        Some(value) if value.is_empty() => Ok(None),
        Some(value) => value
            .into_string()
            .map(Some)
            .map_err(|_| CliError::usage(format!("{var} is not valid UTF-8"))),
    }
}

fn boards_request() -> ApiRequest {
    ApiRequest::new(Method::Get, "/1/members/{id}/boards", &["me"])
        .expect("a fixed path")
        .query("filter", "open")
        .query("fields", "name")
}

fn lists_request(board: &str) -> Result<ApiRequest> {
    Ok(
        ApiRequest::new(Method::Get, "/1/boards/{id}/lists", &[board])?
            .query("filter", "open")
            .query("fields", "name,pos"),
    )
}

fn target(request: &ApiRequest) -> String {
    request
        .url(&Url::parse(API_BASE).expect("API_BASE is a valid URL"))
        .to_string()
}

/// The steps a live run takes to find the list, for a dry-run plan.
pub fn plan_steps(lookup: &Lookup) -> Result<Vec<String>> {
    let mut steps = Vec::new();
    let board = match &lookup.board {
        Ref::Id(id) => id.as_str(),
        Ref::Name(name) => {
            steps.push(format!(
                "Find the open board named {name:?}: GET {}",
                target(&boards_request())
            ));
            BOARD_PLACEHOLDER
        }
    };
    let lists = target(&lists_request(board)?);
    steps.push(match &lookup.list {
        Some(name) => format!("Find the open list named {name:?} on the board: GET {lists}"),
        None => format!("Take the board's leftmost open list: GET {lists}"),
    });
    steps.push(format!(
        "Send the list's ID as {ID_LIST} in place of {LIST_PLACEHOLDER}"
    ));
    Ok(steps)
}

/// Add the lookups to a `cards create` plan, before the request they feed.
pub fn add_plan_steps(plan: &mut HttpPlan, lookup: &Lookup, redactor: &Redactor) -> Result<()> {
    insert_before_send(plan, plan_steps(lookup)?, redactor);
    Ok(())
}

/// Put `steps`, redacted, before the plan's request step.
pub(crate) fn insert_before_send(plan: &mut HttpPlan, steps: Vec<String>, redactor: &Redactor) {
    // The steps hold user input, such as names and IDs, so they are
    // redacted like the rest of the plan.
    let steps = steps.iter().map(|step| redactor.redact(step));
    let send = plan
        .steps
        .iter()
        .position(|step| step.starts_with("Send "))
        .unwrap_or(plan.steps.len());
    plan.steps.splice(send..send, steps);
}

/// One open board or list, as the lookups return it.
pub(crate) struct Named {
    pub id: String,
    pub name: String,
    pub pos: f64,
}

fn named(response: Value, what: &str) -> Result<Vec<Named>> {
    let unexpected = || {
        CliError::new(
            ExitStatus::Api,
            format!("Trello returned an unexpected list of {what}"),
        )
    };
    let Value::Array(items) = response else {
        return Err(unexpected());
    };
    items
        .into_iter()
        .map(|item| {
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(unexpected)?;
            let name = item.get("name").and_then(Value::as_str).unwrap_or_default();
            Ok(Named {
                id: id.to_owned(),
                name: name.to_owned(),
                pos: item.get("pos").and_then(Value::as_f64).unwrap_or(0.0),
            })
        })
        .collect()
}

/// The one item named exactly `name`.
fn only_named(items: Vec<Named>, name: &str, what: &str, place: &str) -> Result<String> {
    let mut matches: Vec<Named> = items.into_iter().filter(|item| item.name == name).collect();
    match matches.len() {
        0 => Err(CliError::new(
            ExitStatus::Api,
            format!("no open {what} named {name:?}{place}"),
        )
        .with_note("names match exactly, including case")),
        1 => Ok(matches.remove(0).id),
        _ => {
            let ids: Vec<String> = matches.into_iter().map(|item| item.id).collect();
            Err(CliError::usage(format!(
                "{} open {what}s are named {name:?}{place}: {}",
                ids.len(),
                ids.join(", ")
            ))
            .with_note(format!("pass the {what} ID instead of its name")))
        }
    }
}

/// Make the lookups and return the ID of the list the card goes to.
/// Resolve the lookup to a list ID. Errors quote names from arguments and
/// responses, so they are redacted.
pub fn resolve(
    lookup: &Lookup,
    redactor: &Redactor,
    send: &mut dyn FnMut(&ApiRequest) -> Result<Value>,
) -> Result<String> {
    find_list(lookup, send).map_err(|error| error.redact(redactor))
}

fn find_list(
    lookup: &Lookup,
    send: &mut dyn FnMut(&ApiRequest) -> Result<Value>,
) -> Result<String> {
    let (board, label) = match &lookup.board {
        Ref::Id(id) => (id.clone(), format!(" on board {id}")),
        Ref::Name(name) => (
            only_named(
                named(send(&boards_request())?, "boards")?,
                name,
                "board",
                "",
            )?,
            format!(" on board {name:?}"),
        ),
    };
    let lists = open_lists(&board, send)?;
    match &lookup.list {
        Some(name) => only_named(lists, name, "list", &label),
        None => {
            lists.into_iter().next().map(|list| list.id).ok_or_else(|| {
                CliError::new(ExitStatus::Api, format!("there is no open list{label}"))
            })
        }
    }
}

/// A board's open lists, left to right.
pub(crate) fn open_lists(
    board: &str,
    send: &mut dyn FnMut(&ApiRequest) -> Result<Value>,
) -> Result<Vec<Named>> {
    let mut lists = named(send(&lists_request(board)?)?, "lists")?;
    // Trello returns lists in board order; sort in case it did not.
    lists.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    Ok(lists)
}

/// The URL of the open-lists lookup for `board`, for a dry-run step.
pub(crate) fn lists_target(board: &str) -> Result<String> {
    Ok(target(&lists_request(board)?))
}

#[cfg(test)]
#[path = "names_tests.rs"]
mod tests;
