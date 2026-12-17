//! Compiling and evaluating jq-style filters with jaq, inside one process.
//!
//! Filters see only the value they are given. Module imports are refused by
//! the loader, `input` and `inputs` are not registered, and natives that
//! reach outside the value (`env`) or control the process (`halt`) are
//! removed, so a filter that names them fails to compile.

use jaq_core::load::{Arena, File, Loader};
use jaq_core::{Compiler, Ctx, Vars, data, unwrap_valr};
use jaq_json::Val;
use serde_json::{Map, Number, Value};

/// Natives a filter must not reach.
const DENIED: &[&str] = &["env", "halt", "input", "inputs"];

type Data = data::JustLut<Val>;
type Filter = jaq_core::Filter<Data>;

/// Definitions the CLI adds: `@csv` and `@tsv`.
fn prelude() -> impl Iterator<Item = jaq_core::load::parse::Def<&'static str>> {
    jaq_core::load::parse(include_str!("prelude.jq"), |p| p.defs())
        .expect("the query prelude parses")
        .into_iter()
}

/// Compile `source`, describing syntax errors and unknown names.
pub fn compile(source: &str) -> Result<Filter, String> {
    let defs = jaq_core::defs()
        .chain(jaq_std::defs())
        .chain(jaq_json::defs())
        .chain(prelude())
        // Definitions that only wrap a denied native.
        .filter(|def| !matches!(def.name, "halt" | "halt_error"));
    let funs = jaq_core::funs::<Data>()
        .chain(jaq_std::funs())
        .chain(jaq_json::funs())
        .filter(|(name, _, _)| !DENIED.contains(name));
    let arena = Arena::default();
    let modules = Loader::new(defs)
        .load(
            &arena,
            File {
                code: source,
                path: (),
            },
        )
        .map_err(|errors| {
            let messages: Vec<String> = errors
                .into_iter()
                .flat_map(|(_, error)| load_messages(error))
                .collect();
            messages.join("; ")
        })?;
    Compiler::default()
        .with_funs(funs)
        .compile(modules)
        .map_err(|errors| {
            let messages: Vec<String> = errors
                .into_iter()
                .flat_map(|(_, undefined)| undefined)
                .map(|(name, kind)| format!("undefined {} {name}", kind.as_str()))
                .collect();
            messages.join("; ")
        })
}

fn load_messages(error: jaq_core::load::Error<&str>) -> Vec<String> {
    use jaq_core::load::Error;
    match error {
        Error::Io(errors) => errors
            .into_iter()
            .map(|(path, error)| format!("cannot import {path:?}: {error}"))
            .collect(),
        Error::Lex(errors) => errors
            .into_iter()
            .map(|(expected, rest)| format!("expected {} {}", expected.as_str(), near(rest)))
            .collect(),
        Error::Parse(errors) => errors
            .into_iter()
            .map(|(expected, found)| {
                if found.is_empty() {
                    format!("expected {} at the end of the query", expected.as_str())
                } else {
                    format!("expected {}, found {found:?}", expected.as_str())
                }
            })
            .collect(),
    }
}

/// Where a lex error occurred, as the start of the remaining text.
fn near(rest: &str) -> String {
    let snippet: String = rest.chars().take(12).collect();
    if snippet.is_empty() {
        "at the end of the query".to_owned()
    } else {
        format!("near {snippet:?}")
    }
}

/// Run `filter` on `input` and collect every output, stopping at the first
/// error.
pub fn run(filter: &Filter, input: Val) -> Result<Vec<Value>, String> {
    let ctx = Ctx::<Data>::new(&filter.lut, Vars::new([]));
    filter
        .id
        .run((ctx, input))
        .map(unwrap_valr)
        .map(|output| output.map(|value| to_json(&value)).map_err(error_text))
        .collect()
}

/// An evaluation error as text. `error("message")` reads as `message`,
/// as in jq, rather than as a quoted JSON string.
fn error_text(error: jaq_core::Error<Val>) -> String {
    let text = error.to_string();
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::String(message)) => message,
        _ => text,
    }
}

/// Compile and run `source` on a JSON value.
pub fn evaluate(source: &str, input: &Value) -> Result<Vec<Value>, String> {
    let filter = compile(source)?;
    let input: Val = serde_json::from_value(input.clone()).map_err(|error| error.to_string())?;
    run(&filter, input)
}

/// A jaq value as JSON, as jq writes it: NaN becomes null, infinities the
/// largest finite numbers, and byte strings and non-string keys text.
pub fn to_json(value: &Val) -> Value {
    match value {
        Val::Null => Value::Null,
        Val::Bool(flag) => Value::Bool(*flag),
        Val::Num(number) => number_json(&number.to_string()),
        Val::TStr(bytes) | Val::BStr(bytes) => {
            Value::String(String::from_utf8_lossy(bytes).into_owned())
        }
        Val::Arr(items) => Value::Array(items.iter().map(to_json).collect()),
        Val::Obj(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key_text(key), to_json(value)))
                .collect::<Map<_, _>>(),
        ),
    }
}

fn number_json(text: &str) -> Value {
    if let Ok(number) = serde_json::from_str::<Number>(text) {
        return Value::Number(number);
    }
    let number = match text.parse::<f64>() {
        Ok(number) if number.is_finite() => number,
        Ok(number) if number.is_nan() => return Value::Null,
        Ok(number) => f64::MAX.copysign(number),
        Err(_) if text.contains("nan") || text.contains("NaN") => return Value::Null,
        Err(_) if text.starts_with('-') => f64::MIN,
        Err(_) => f64::MAX,
    };
    Number::from_f64(number).map_or(Value::Null, Value::Number)
}

fn key_text(key: &Val) -> String {
    match key {
        Val::TStr(bytes) | Val::BStr(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        other => to_json(other).to_string(),
    }
}
