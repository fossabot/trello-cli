//! `--all`: fetch every page of a paginated route (SPECIFICATION.md,
//! "Pagination and network defaults").
//!
//! The route's inventory rule says how pages advance:
//!
//! - `before_last_id`: ask for the items before the `id` of the last item
//!   of the previous page.
//! - `page`: count a page number up from `start`.
//! - `offset`: advance an item offset from `start` by the page size.
//!
//! Each request asks for `page_size` items, and a shorter page ends the
//! fetch. A top-level array is concatenated; for an object envelope, the
//! arrays at `array_paths` are appended and every other field comes from the
//! first page, less `cursor_fields`. Server order and duplicates are kept.
//!
//! The fetch fails with exit 4, and nothing is rendered, when a page has the
//! wrong shape, a cursor stops advancing, or the result would exceed
//! [`MAX_PAGES`] pages (or the route's documented maximum) or [`MAX_ITEMS`]
//! items.

use serde_json::Value;

use crate::error::{CliError, ExitStatus, Result};
use crate::http::ApiRequest;
use crate::inventory::{Pagination, PaginationKind};

/// Most pages one `--all` fetch requests.
pub const MAX_PAGES: u32 = 1_000;
/// Most items one `--all` fetch collects, across every paged array.
pub const MAX_ITEMS: usize = 100_000;

/// The first page's request: `request` with the page size and, for `page`
/// and `offset` rules, the starting position set.
pub fn first_page(rule: &Pagination, mut request: ApiRequest) -> ApiRequest {
    if let Some(limit) = &rule.limit_param {
        request.set_query(limit, rule.page_size.to_string());
    }
    match rule.kind {
        PaginationKind::BeforeLastId => {}
        PaginationKind::Page | PaginationKind::Offset => {
            request.set_query(&rule.param, rule.start.unwrap_or(0).to_string());
        }
    }
    request
}

/// A one-line description of how `--all` pages through the route.
pub fn describe(rule: &Pagination) -> String {
    let advance = match rule.kind {
        PaginationKind::BeforeLastId => {
            format!("setting {} to the id of the last item", rule.param)
        }
        PaginationKind::Page => format!("counting {} up by 1", rule.param),
        PaginationKind::Offset => format!("advancing {} by {}", rule.param, rule.page_size),
    };
    let what = if rule.array_paths.is_empty() {
        "items".to_owned()
    } else {
        rule.array_paths.join(", ")
    };
    format!(
        "Fetch every page of {what}, {} per page, {advance}, until a page is short; fail after {} pages or {MAX_ITEMS} items",
        rule.page_size,
        page_cap(rule)
    )
}

fn page_cap(rule: &Pagination) -> u32 {
    rule.max_pages.map_or(MAX_PAGES, |max| max.min(MAX_PAGES))
}

fn failure(message: impl Into<String>) -> CliError {
    CliError::new(ExitStatus::Api, message)
        .with_note("no results were written because not every page could be fetched")
}

/// Fetch every page, starting with `first` (from [`first_page`]), and
/// assemble one result. `fetch` sends one request and decodes the response.
pub fn fetch_all(
    rule: &Pagination,
    first: ApiRequest,
    mut fetch: impl FnMut(&ApiRequest) -> Result<Value>,
) -> Result<Value> {
    let cap = page_cap(rule);
    let page_size = rule.page_size as usize;
    let mut request = first;
    let mut assembled: Option<Value> = None;
    let mut items = 0usize;
    let mut previous: Option<Vec<Vec<Value>>> = None;
    let mut cursor: Option<String> = None;

    for page_number in 1..=cap {
        let page = fetch(&request)?;
        let arrays = page_arrays(rule, &page, page_number)?;
        items += arrays.iter().map(Vec::len).sum::<usize>();
        if items > MAX_ITEMS {
            return Err(failure(format!(
                "--all stopped: the result has more than {MAX_ITEMS} items"
            )));
        }
        let longest = arrays.iter().map(Vec::len).max().unwrap_or(0);
        if longest > 0 && previous.as_ref() == Some(&arrays) {
            return Err(failure(format!(
                "--all stopped: page {page_number} repeated the previous page, so {} is not advancing",
                rule.param
            )));
        }
        let last_id = match rule.kind {
            PaginationKind::BeforeLastId if longest >= page_size => {
                Some(last_id(rule, &arrays, page_number)?)
            }
            _ => None,
        };

        assembled = Some(match assembled {
            None => without_cursor_fields(rule, page),
            Some(mut result) => {
                append(rule, &mut result, arrays.clone());
                result
            }
        });
        if longest < page_size {
            return Ok(assembled.unwrap_or(Value::Null));
        }

        match rule.kind {
            PaginationKind::BeforeLastId => {
                let id = last_id.expect("a full before_last_id page has a last id");
                if cursor.as_deref() == Some(id.as_str()) {
                    return Err(failure(format!(
                        "--all stopped: {} stayed at {id:?} after page {page_number}",
                        rule.param
                    )));
                }
                request.set_query(&rule.param, id.clone());
                cursor = Some(id);
            }
            PaginationKind::Page => {
                let next = u64::from(rule.start.unwrap_or(0)) + u64::from(page_number);
                request.set_query(&rule.param, next.to_string());
            }
            PaginationKind::Offset => {
                let next = u64::from(rule.start.unwrap_or(0))
                    + u64::from(page_number) * u64::from(rule.page_size);
                request.set_query(&rule.param, next.to_string());
            }
        }
        previous = Some(arrays);
    }
    let limit = if rule.max_pages.is_some_and(|max| max < MAX_PAGES) {
        format!("{cap} pages, the most Trello allows for this request")
    } else {
        format!("{cap} pages")
    };
    Err(failure(format!(
        "--all stopped: the result needs more than {limit}"
    )))
}

/// The paged arrays of one page: the page itself, or the arrays at the
/// rule's paths in an object envelope.
fn page_arrays(rule: &Pagination, page: &Value, page_number: u32) -> Result<Vec<Vec<Value>>> {
    if rule.array_paths.is_empty() {
        return match page {
            Value::Array(items) => Ok(vec![items.clone()]),
            other => Err(shape(page_number, format!("an array, not {}", kind(other)))),
        };
    }
    if !page.is_object() {
        return Err(shape(page_number, format!("an object, not {}", kind(page))));
    }
    rule.array_paths
        .iter()
        .map(|path| match lookup(page, path) {
            Some(Value::Array(items)) => Ok(items.clone()),
            Some(other) => Err(shape(
                page_number,
                format!("an array at {path:?}, not {}", kind(other)),
            )),
            None => Err(shape(page_number, format!("an array at {path:?}"))),
        })
        .collect()
}

fn shape(page_number: u32, expected: String) -> CliError {
    failure(format!(
        "--all cannot combine the pages: page {page_number} should be {expected}"
    ))
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

/// The `id` of the last item of the first paged array.
fn last_id(rule: &Pagination, arrays: &[Vec<Value>], page_number: u32) -> Result<String> {
    arrays
        .first()
        .and_then(|items| items.last())
        .and_then(|item| item.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            shape(
                page_number,
                format!("items with string ids, to set {}", rule.param),
            )
        })
}

/// The value at a dotted path such as `cards` or `results.items`.
fn lookup<'v>(value: &'v Value, path: &str) -> Option<&'v Value> {
    path.split('.').try_fold(value, |value, key| value.get(key))
}

fn lookup_mut<'v>(value: &'v mut Value, path: &str) -> Option<&'v mut Value> {
    path.split('.')
        .try_fold(value, |value, key| value.get_mut(key))
}

fn without_cursor_fields(rule: &Pagination, mut page: Value) -> Value {
    if let Value::Object(map) = &mut page {
        for field in &rule.cursor_fields {
            map.remove(field);
        }
    }
    page
}

/// Append a later page's arrays to the assembled result.
fn append(rule: &Pagination, result: &mut Value, arrays: Vec<Vec<Value>>) {
    if rule.array_paths.is_empty() {
        if let (Value::Array(items), Some(more)) = (result, arrays.into_iter().next()) {
            items.extend(more);
        }
        return;
    }
    for (path, more) in rule.array_paths.iter().zip(arrays) {
        // The first page was checked to hold an array at every path.
        if let Some(Value::Array(items)) = lookup_mut(result, path) {
            items.extend(more);
        }
    }
}

#[cfg(test)]
#[path = "pagination_tests.rs"]
mod tests;
