//! Card actions (README.md, "Card actions").
//!
//! `cards archive CARD` and `cards unarchive CARD` set the card's `closed`
//! flag. `cards complete CARD` moves the card to its board's done list and
//! ticks its due date. The done list is `--list`, then `TRELLO_DONE_LIST`,
//! then an open list named `Done` in any case.
//!
//! [`check`] validates the arguments before any request. [`plan`] and
//! [`run`] share the same requests; `run` sends them through a
//! caller-supplied `send`, so tests need no network.

use std::ffi::OsString;

use clap::{Arg, ArgAction, ArgMatches, Command};
use serde_json::Value;

use crate::error::{CliError, ExitStatus, Result};
use crate::http::{API_BASE, ApiRequest, Redactor};
use crate::links;
use crate::moves;
use crate::names::{self, LIST_PLACEHOLDER, Named};
use crate::plan::HttpPlan;

/// The variable that names the done list when `--list` is absent.
pub const DONE_LIST_VAR: &str = "TRELLO_DONE_LIST";
/// The done list's name when neither `--list` nor the variable is set.
pub const DEFAULT_DONE_LIST: &str = "Done";

const CARD: &str = "card";
const LIST: &str = "list";
const KEEP_DUE: &str = "keep-due";
const BOARD_PLACEHOLDER: &str = "BOARD_ID";

/// What a card action does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Archive,
    Unarchive,
    Complete,
}

impl Action {
    const ALL: [Action; 3] = [Action::Archive, Action::Unarchive, Action::Complete];

    fn word(self) -> &'static str {
        match self {
            Action::Archive => "archive",
            Action::Unarchive => "unarchive",
            Action::Complete => "complete",
        }
    }

    fn command(self) -> String {
        format!("cards {}", self.word())
    }

    fn subcommand(self) -> Command {
        let card = Arg::new(CARD)
            .value_name("CARD")
            .required(true)
            .help("The card's ID, short link, or URL");
        let command = Command::new(self.word()).arg(card);
        match self {
            Action::Archive => command
                .about("Archive a card; `cards unarchive` restores it")
                .after_help("Request: PUT /1/cards/{id}?closed=true"),
            Action::Unarchive => command
                .about("Restore an archived card")
                .after_help("Request: PUT /1/cards/{id}?closed=false"),
            Action::Complete => command
                .about("Move a card to its board's done list and mark its due date complete")
                .arg(
                    Arg::new(LIST)
                        .long(LIST)
                        .value_name("NAME|ID")
                        .help(format!(
                            "The done list, by exact name on the card's board or ID [default: ${DONE_LIST_VAR}, then an open list named {DEFAULT_DONE_LIST:?} in any case]"
                        )),
                )
                .arg(
                    Arg::new(KEEP_DUE)
                        .long(KEEP_DUE)
                        .action(ArgAction::SetTrue)
                        .help("Only move the card; leave its due date as it is"),
                )
                .after_help(
                    "Requests: GET /1/cards/{id}, GET /1/boards/{id}/lists (unless the list is an ID), PUT /1/cards/{id}",
                ),
        }
    }
}

/// An action a parse selected, with its arguments as given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selected<'a> {
    pub action: Action,
    pub card: &'a str,
    /// `--list`, for `complete`.
    pub list: Option<&'a str>,
    /// `--keep-due`, for `complete`.
    pub keep_due: bool,
}

/// Add `cards archive`, `cards unarchive`, and `cards complete`, and point
/// `cards delete` at the reversible `cards archive`.
pub fn with_card_actions(command: Command) -> Command {
    command.mut_subcommand("cards", |cards| {
        let cards = cards.mut_subcommand("delete", |delete| {
            let request = delete
                .get_after_help()
                .map(ToString::to_string)
                .unwrap_or_default();
            delete.after_help(format!(
                "{request}\nDeleting a card cannot be undone; `trello cards archive` is reversible."
            ))
        });
        Action::ALL
            .into_iter()
            .fold(cards, |cards, action| cards.subcommand(action.subcommand()))
    })
}

/// The card action a parse selected.
pub fn selected(matches: &ArgMatches) -> Option<Selected<'_>> {
    let ("cards", cards) = matches.subcommand()? else {
        return None;
    };
    let (word, sub) = cards.subcommand()?;
    let action = Action::ALL
        .into_iter()
        .find(|action| action.word() == word)?;
    let complete = action == Action::Complete;
    Some(Selected {
        action,
        card: sub.get_one::<String>(CARD)?.as_str(),
        list: complete
            .then(|| sub.get_one::<String>(LIST).map(String::as_str))
            .flatten(),
        keep_due: complete && sub.get_flag(KEEP_DUE),
    })
}

/// Where `cards complete` moves a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DoneList {
    /// A list ID, used without reading the board's lists.
    Id(String),
    /// A list name from `--list` or the variable, matched exactly.
    Name(String),
    /// No list given: an open list named `Done`, ignoring case.
    Default,
}

/// Check an action's arguments before any request, and find which done
/// list `complete` uses. `card` is the card ID, after URL conversion.
pub fn check(
    selected: &Selected<'_>,
    card: &str,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Option<DoneList>> {
    moves::check(card)?;
    if selected.action != Action::Complete {
        return Ok(None);
    }
    let (value, source) = match selected.list {
        Some(list) => (Some(list.to_owned()), "--list"),
        None => (variable(env)?, DONE_LIST_VAR),
    };
    let Some(value) = value else {
        return Ok(Some(DoneList::Default));
    };
    if value.is_empty() {
        return Err(CliError::usage(format!("{source} is empty"))
            .with_note("name the done list, or pass its ID"));
    }
    let value = links::id(&value, None, source)?;
    Ok(Some(if names::is_id(&value) {
        DoneList::Id(value)
    } else {
        DoneList::Name(value)
    }))
}

/// `TRELLO_DONE_LIST`, when set and not empty.
fn variable(env: &dyn Fn(&str) -> Option<OsString>) -> Result<Option<String>> {
    match env(DONE_LIST_VAR) {
        None => Ok(None),
        Some(value) if value.is_empty() => Ok(None),
        Some(value) => value
            .into_string()
            .map(Some)
            .map_err(|_| CliError::usage(format!("{DONE_LIST_VAR} is not valid UTF-8"))),
    }
}

/// The update an action ends with. `list` is the done list, for
/// `complete`; `keep_due` leaves `dueComplete` out.
pub fn request(
    action: Action,
    card: &str,
    list: Option<&str>,
    keep_due: bool,
) -> Result<ApiRequest> {
    let update = ApiRequest::for_route(moves::update_route(), &[card])?;
    Ok(match action {
        Action::Archive => update.query("closed", "true"),
        Action::Unarchive => update.query("closed", "false"),
        Action::Complete => {
            let update = update.query("idList", list.unwrap_or(LIST_PLACEHOLDER));
            if keep_due {
                update
            } else {
                update.query("dueComplete", "true")
            }
        }
    })
}

/// The update a dry-run shows: for `complete` with a list to look up, a
/// placeholder in place of the list's ID.
pub fn planned_request(
    selected: &Selected<'_>,
    card: &str,
    done: Option<&DoneList>,
) -> Result<ApiRequest> {
    let list = match done {
        Some(DoneList::Id(id)) => Some(id.as_str()),
        _ => None,
    };
    request(selected.action, card, list, selected.keep_due)
}

fn card_request(card: &str) -> Result<ApiRequest> {
    Ok(
        ApiRequest::new(crate::inventory::Method::Get, "/1/cards/{id}", &[card])?
            .query("fields", "idBoard"),
    )
}

fn target(request: &ApiRequest) -> String {
    request
        .url(&url::Url::parse(API_BASE).expect("API_BASE is a valid URL"))
        .to_string()
}

/// The plan for an action. `update` is the plan `plan::http` built for
/// [`planned_request`]; `complete` adds the lookups before it.
pub fn plan(
    action: Action,
    card: &str,
    done: Option<&DoneList>,
    mut update: HttpPlan,
    redactor: &Redactor,
) -> Result<HttpPlan> {
    update.command = action.command();
    let steps = match done {
        None | Some(DoneList::Id(_)) => return Ok(update),
        Some(DoneList::Name(name)) => {
            format!("Find the open list named {name:?} on the card's board, matched exactly")
        }
        Some(DoneList::Default) => format!(
            "Find the open list named {DEFAULT_DONE_LIST:?} on the card's board, in any case"
        ),
    };
    names::insert_before_send(
        &mut update,
        vec![
            format!(
                "Read the card's board: GET {}",
                target(&card_request(card)?)
            ),
            format!("{steps}: GET {}", names::lists_target(BOARD_PLACEHOLDER)?),
            format!(
                "Fail without changing the card unless exactly one list matches; otherwise send its ID as idList in place of {LIST_PLACEHOLDER}"
            ),
        ],
        redactor,
    );
    Ok(update)
}

/// Run the action and return Trello's response to the update.
pub fn run(
    selected: &Selected<'_>,
    card: &str,
    done: Option<&DoneList>,
    redactor: &Redactor,
    send: &mut dyn FnMut(&ApiRequest) -> Result<Value>,
) -> Result<Value> {
    let list = match done {
        None => None,
        Some(DoneList::Id(id)) => Some(id.clone()),
        // The lookup's errors quote `--list` and the board's list names.
        Some(lookup) => {
            Some(find_done_list(card, lookup, send).map_err(|error| error.redact(redactor))?)
        }
    };
    send(&request(
        selected.action,
        card,
        list.as_deref(),
        selected.keep_due,
    )?)
}

/// Read the card's board and pick its done list.
fn find_done_list(
    card: &str,
    done: &DoneList,
    send: &mut dyn FnMut(&ApiRequest) -> Result<Value>,
) -> Result<String> {
    let found = send(&card_request(card)?)?;
    let board = found
        .get("idBoard")
        .and_then(Value::as_str)
        .ok_or_else(|| CliError::new(ExitStatus::Api, "Trello returned a card without idBoard"))?
        .to_owned();
    let lists = names::open_lists(&board, send)?;
    let (name, matching): (&str, Vec<&Named>) = match done {
        DoneList::Name(name) => (name, lists.iter().filter(|l| l.name == *name).collect()),
        _ => (
            DEFAULT_DONE_LIST,
            lists
                .iter()
                .filter(|l| l.name.eq_ignore_ascii_case(DEFAULT_DONE_LIST))
                .collect(),
        ),
    };
    match matching.as_slice() {
        [only] => Ok(only.id.clone()),
        [] => {
            let open: Vec<String> = lists.iter().map(|l| format!("{:?}", l.name)).collect();
            let open = if open.is_empty() {
                "none".to_owned()
            } else {
                open.join(", ")
            };
            Err(CliError::new(
                ExitStatus::Api,
                format!(
                    "no open list named {name:?} on the card's board; the card was not changed"
                ),
            )
            .with_note(format!(
                "open lists: {open}; pass --list <NAME|ID> or set {DONE_LIST_VAR}"
            )))
        }
        several => {
            let ids: Vec<&str> = several.iter().map(|l| l.id.as_str()).collect();
            Err(CliError::usage(format!(
                "{} open lists match {name:?} on the card's board: {}; the card was not changed",
                ids.len(),
                ids.join(", ")
            ))
            .with_note("pass --list with the list's ID"))
        }
    }
}

#[cfg(test)]
#[path = "card_actions_tests.rs"]
mod tests;
