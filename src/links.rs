//! Trello URLs as IDs (README.md, "Trello URLs as IDs").
//!
//! A card URL (`https://trello.com/c/<shortLink>/...`) or board URL
//! (`https://trello.com/b/<shortLink>/...`) stands for its short link, and a
//! member profile URL (`https://trello.com/u/<username>/...`) for its
//! username. Trello accepts both wherever it accepts the card's, board's, or
//! member's ID. A Trello URL where it does not fit, such as a board URL for a
//! card, is a usage error.
//! Values that are not trello.com URLs are left as they are.

use url::Url;

use crate::error::{CliError, Result};
use crate::inventory::Route;

/// What a URL, or an ID position, names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Card,
    Board,
    Member,
}

impl Kind {
    fn noun(self) -> &'static str {
        match self {
            Kind::Card => "card",
            Kind::Board => "board",
            Kind::Member => "member",
        }
    }
}

/// A Trello card, board, or member URL, split into its kind and its short
/// link or username.
/// `Ok(None)` means `value` is not a trello.com URL. Errors name the
/// argument by `label` and never repeat the URL, which may carry secrets
/// in its query, fragment, or user info.
fn parse(value: &str, label: &str) -> Result<Option<(Kind, String)>> {
    let lower = value.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Ok(None);
    }
    let Ok(url) = Url::parse(value) else {
        return Ok(None);
    };
    if !matches!(url.host_str(), Some("trello.com" | "www.trello.com")) {
        return Ok(None);
    }
    let mut segments = url.path_segments().into_iter().flatten();
    let kind = match segments.next() {
        Some("c") => Some(Kind::Card),
        Some("b") => Some(Kind::Board),
        Some("u") => Some(Kind::Member),
        _ => None,
    };
    let id = segments.next().filter(|id| match kind {
        // Usernames are lowercase letters, digits, and underscores.
        Some(Kind::Member) => {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        }
        _ => !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()),
    });
    match (kind, id) {
        (Some(kind), Some(id)) => Ok(Some((kind, id.to_owned()))),
        _ => Err(CliError::usage(format!(
            "the Trello URL given for {label} is not a card, board, or member URL"
        ))
        .with_note(
            "card URLs start with https://trello.com/c/, board URLs with https://trello.com/b/, and member URLs with https://trello.com/u/",
        )),
    }
}

/// `value` with a Trello URL replaced by its short link or username. `expected` is what
/// the position names; `None` means it takes no Trello URL.
pub fn id(value: &str, expected: Option<Kind>, label: &str) -> Result<String> {
    match (parse(value, label)?, expected) {
        (None, _) => Ok(value.to_owned()),
        (Some((kind, link)), Some(wanted)) if kind == wanted => Ok(link),
        (Some((kind, _)), Some(wanted)) => Err(CliError::usage(format!(
            "{label} takes a {} ID or URL, but the URL given is a {} URL",
            wanted.noun(),
            kind.noun()
        ))),
        (Some(_), None) => Err(CliError::usage(format!(
            "{label} takes an ID, not a Trello URL"
        ))),
    }
}

/// What the path parameter `name` of `route` names, judged by the path
/// segment before it: `/1/cards/{id}` names a card, and
/// `/1/boards/{id}/members/{idMember}` a member.
pub fn path_kind(route: &Route, name: &str) -> Option<Kind> {
    let placeholder = format!("{{{name}}}");
    let segments: Vec<&str> = route.path.split('/').collect();
    let index = segments
        .iter()
        .position(|segment| *segment == placeholder)?;
    match index.checked_sub(1).map(|i| segments[i]) {
        Some("cards") => Some(Kind::Card),
        Some("boards") => Some(Kind::Board),
        Some("members") => Some(Kind::Member),
        _ => None,
    }
}

/// What a query parameter names, by Trello's naming: `idCard`, `idCards`,
/// and `idCardSource` name cards; `idBoard`, `idBoards`, and
/// `idBoardSource` name boards; `idMember` and `idMembers` name members.
pub fn param_kind(name: &str) -> Option<Kind> {
    if name.starts_with("idCard") {
        Some(Kind::Card)
    } else if name.starts_with("idBoard") {
        Some(Kind::Board)
    } else if name.starts_with("idMember") {
        Some(Kind::Member)
    } else {
        None
    }
}

/// A parameter value with Trello URLs replaced by short links or usernames. A
/// comma-separated value is converted item by item.
pub fn param_value(value: &str, kind: Kind, csv: bool, label: &str) -> Result<String> {
    if !csv {
        return id(value, Some(kind), label);
    }
    let items = value
        .split(',')
        .map(|item| id(item, Some(kind), label))
        .collect::<Result<Vec<_>>>()?;
    Ok(items.join(","))
}

#[cfg(test)]
#[path = "links_tests.rs"]
mod tests;
