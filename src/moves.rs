//! Move cards between lists (README.md, "Move cards between lists").
//!
//! `cards next CARD` and `cards previous CARD` move a card one list to the
//! right or left. Lists are taken in board order, skipping closed lists. At
//! the edge the command fails and the card is not changed.
//!
//! A move reads the card, then its board's open lists, then updates the
//! card's `idList`. [`plan`] and [`run`] share the same requests; `run`
//! sends them through a caller-supplied `send`, so tests need no network.

use clap::{Arg, ArgMatches, Command};
use serde_json::Value;

use crate::error::{CliError, ExitStatus, Result};
use crate::http::{API_BASE, ApiRequest, Redactor};
use crate::inventory::{self, Method, Route};
use crate::names;
use crate::plan::HttpPlan;

const CARD: &str = "card";
const UPDATE: &str = "cards update";
const LIST_PLACEHOLDER: &str = "LIST_ID";
const BOARD_PLACEHOLDER: &str = "BOARD_ID";

/// Which way a card moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Next,
    Previous,
}

impl Direction {
    fn word(self) -> &'static str {
        match self {
            Direction::Next => "next",
            Direction::Previous => "previous",
        }
    }

    fn side(self) -> &'static str {
        match self {
            Direction::Next => "right",
            Direction::Previous => "left",
        }
    }

    fn command(self) -> String {
        format!("cards {}", self.word())
    }
}

/// Add `cards next` and `cards previous` to the `cards` group.
pub fn with_move_commands(command: Command) -> Command {
    command.mut_subcommand("cards", |cards| {
        [Direction::Next, Direction::Previous]
            .into_iter()
            .fold(cards, |cards, direction| {
                cards.subcommand(
                    Command::new(direction.word())
                        .about(format!(
                            "Move a card to the open list on its {}",
                            direction.side()
                        ))
                        .arg(
                            Arg::new(CARD)
                                .value_name("CARD")
                                .required(true)
                                .help("The card's ID"),
                        )
                        .after_help(
                            "Requests: GET /1/cards/{id}, GET /1/boards/{id}/lists, PUT /1/cards/{id}",
                        ),
                )
            })
    })
}

/// The move a parse selected, and the card it names.
pub fn selected(matches: &ArgMatches) -> Option<(Direction, &str)> {
    let ("cards", cards) = matches.subcommand()? else {
        return None;
    };
    let (word, sub) = cards.subcommand()?;
    let direction = match word {
        "next" => Direction::Next,
        "previous" => Direction::Previous,
        _ => return None,
    };
    Some((direction, sub.get_one::<String>(CARD)?.as_str()))
}

/// The route whose request a move ends with.
pub fn update_route() -> &'static Route {
    inventory::embedded()
        .routes
        .iter()
        .find(|route| route.command == UPDATE)
        .expect("the inventory has `cards update`")
}

fn card_request(card: &str) -> Result<ApiRequest> {
    Ok(ApiRequest::new(Method::Get, "/1/cards/{id}", &[card])?.query("fields", "idList,idBoard"))
}

/// The update that moves `card` to `list`.
pub fn move_request(card: &str, list: &str) -> Result<ApiRequest> {
    Ok(ApiRequest::for_route(update_route(), &[card])?.query("idList", list))
}

/// Check the card argument before any request.
pub fn check(card: &str) -> Result<()> {
    card_request(card).map(|_| ())
}

/// The plan for a move: the lookups, then the update with a placeholder
/// list. `update` is the plan `plan::http` built for [`move_request`].
pub fn plan(
    direction: Direction,
    card: &str,
    mut update: HttpPlan,
    redactor: &Redactor,
) -> Result<HttpPlan> {
    let card_target =
        card_request(card)?.url(&url::Url::parse(API_BASE).expect("API_BASE is a valid URL"));
    update.command = direction.command();
    names::insert_before_send(
        &mut update,
        vec![
            format!("Read the card's list and board: GET {card_target}"),
            format!(
                "Read the board's open lists, left to right: GET {}",
                names::lists_target(BOARD_PLACEHOLDER)?
            ),
            format!(
                "Fail without changing the card if no open list is on its {}; otherwise send that list's ID as idList in place of {LIST_PLACEHOLDER}",
                direction.side()
            ),
        ],
        redactor,
    );
    Ok(update)
}

/// A dry-run's update request, with a placeholder for the list.
pub fn planned_request(card: &str) -> Result<ApiRequest> {
    move_request(card, LIST_PLACEHOLDER)
}

fn text<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value.get(field).and_then(Value::as_str).ok_or_else(|| {
        CliError::new(
            ExitStatus::Api,
            format!("Trello returned a card without {field}"),
        )
    })
}

/// Move the card and return Trello's response to the update.
pub fn run(
    direction: Direction,
    card: &str,
    send: &mut dyn FnMut(&ApiRequest) -> Result<Value>,
) -> Result<Value> {
    let found = send(&card_request(card)?)?;
    let list = text(&found, "idList")?.to_owned();
    let board = text(&found, "idBoard")?.to_owned();
    let lists = names::open_lists(&board, send)?;
    let Some(index) = lists.iter().position(|open| open.id == list) else {
        return Err(CliError::new(
            ExitStatus::Api,
            format!("card {card} is in list {list}, which is not an open list of its board"),
        ));
    };
    let target = match direction {
        Direction::Next => lists.get(index + 1),
        Direction::Previous => index.checked_sub(1).and_then(|i| lists.get(i)),
    };
    let Some(target) = target else {
        return Err(CliError::new(
            ExitStatus::Api,
            format!(
                "there is no {} list: {:?} is the {}most open list; the card was not changed",
                direction.word(),
                lists[index].name,
                direction.side()
            ),
        ));
    };
    send(&move_request(card, &target.id)?)
}

#[cfg(test)]
#[path = "moves_tests.rs"]
mod tests;
