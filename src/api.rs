//! Grouped REST commands built from the route inventory.
//!
//! Every route in [`inventory::IMPLEMENTED`] becomes a clap subcommand named
//! by its command words, such as `trello boards cards list <ID>`. Arguments
//! map to the request as README.md ("Arguments and flags") describes:
//!
//! - Path parameters without a fixed value are positional arguments.
//! - Query parameters and JSON body fields are kebab-case flags. Booleans
//!   take explicit `true` or `false`; CSV parameters take one
//!   comma-separated value; repeated parameters repeat the flag; a scalar
//!   given twice is rejected.
//! - Routes with a JSON body also accept `--body` or `--body-file`, which
//!   exclude the body-field flags; `--content-type` requires `--body-file`.
//! - Routes with a multipart body take a file flag per file field, such as
//!   `--file <PATH>`, and `--form name=value` entries; see [`transfer`].
//! - Routes with a binary response require `--download <PATH|->`.
//! - A group's default operation runs when no operation is named, so
//!   `trello boards --fields name,url` is `trello boards list`.

use std::collections::BTreeMap;
use std::io::Read;

use clap::builder::{PossibleValuesParser, ValueParser};
use clap::{Arg, ArgAction, ArgGroup, ArgMatches, Command};
use serde_json::{Map, Number, Value};

use crate::error::{CliError, Result};
use crate::http::{ApiRequest, Credentials, HttpClient, RequestBody};
use crate::inventory::{
    self, BodyMode, Encoding, Param, ParamLocation, ResponseKind, Route, ValueType,
};
use crate::transfer::{self, Destination, Part};

const BODY: &str = "body";
const BODY_FILE: &str = "body-file";
const CONTENT_TYPE: &str = "content-type";
const BODY_FIELDS: &str = "body-fields";
const BODY_SOURCES: &str = "body-sources";
const ALL: &str = "all";
const FORM: &str = "form";
const DOWNLOAD: &str = "download";

/// Routes with a runnable command, in inventory order.
pub fn routes() -> impl Iterator<Item = &'static Route> {
    let implemented: std::collections::BTreeSet<&str> =
        inventory::IMPLEMENTED.iter().copied().collect();
    inventory::embedded()
        .routes
        .iter()
        .filter(move |route| implemented.contains(route.command.as_str()))
}

/// One level of the command tree.
#[derive(Default)]
pub(crate) struct Node {
    children: BTreeMap<&'static str, Node>,
    /// The route this exact word sequence names.
    route: Option<&'static Route>,
}

impl Node {
    /// The route to run when no further word is given: this node's own
    /// route, or a child marked as the default operation.
    fn default_route(&self) -> Option<&'static Route> {
        self.route.or_else(|| {
            self.children
                .values()
                .filter_map(|child| child.route)
                .find(|route| route.default_operation)
        })
    }
}

pub(crate) fn tree(routes: impl Iterator<Item = &'static Route>) -> Node {
    let mut root = Node::default();
    for route in routes {
        let mut node = &mut root;
        for word in route.words() {
            node = node.children.entry(word).or_default();
        }
        node.route = Some(route);
    }
    root
}

/// Add the grouped REST commands to the root command.
pub fn augment(root: Command) -> Command {
    crate::card_actions::with_card_actions(crate::moves::with_move_commands(
        crate::names::with_card_target_args(augment_with(root, routes())),
    ))
}

pub(crate) fn augment_with(root: Command, routes: impl Iterator<Item = &'static Route>) -> Command {
    tree(routes)
        .children
        .iter()
        .fold(root, |root, (word, node)| {
            root.subcommand(group(word, node, &format!("Work with Trello {word}")))
        })
}

/// The clap command for a group or an intermediate word.
fn group(word: &'static str, node: &Node, about: &str) -> Command {
    if node.children.is_empty() {
        // A leaf: one operation.
        return node
            .route
            .map_or_else(|| Command::new(word), |route| operation(word, route));
    }
    let mut command = Command::new(word)
        .subcommand_value_name("OPERATION")
        .subcommand_help_heading("Operations");
    for (child_word, child) in &node.children {
        let operations: Vec<&str> = child.children.keys().copied().collect();
        let child_about = format!("Operations: {}", operations.join(", "));
        command = command.subcommand(group(child_word, child, &child_about));
    }
    match node.default_route() {
        Some(route) => {
            // Arguments of the default operation are accepted here too, and
            // using them rules out naming another operation.
            let about = format!(
                "{about} (default operation: {})",
                route.words().last().unwrap_or_default()
            );
            with_route_args(command, route)
                .about(about)
                .args_conflicts_with_subcommands(true)
        }
        None => command
            .about(about.to_owned())
            .subcommand_required(true)
            .arg_required_else_help(true),
    }
}

/// Reference text for a terminal: Markdown links `[text](url)` keep their
/// text, since the URLs are relative to Atlassian's site.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.trim();
    while let Some(start) = rest.find('[') {
        let link = rest[start..].find("](").and_then(|mid| {
            let after = start + mid + 2;
            rest[after..]
                .find(')')
                .map(|end| (start + mid, after + end))
        });
        match link {
            Some((label_end, close)) => {
                out.push_str(&rest[..start]);
                out.push_str(&rest[start + 1..label_end]);
                rest = &rest[close + 1..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out
}

/// The clap command for one route.
fn operation(word: &'static str, route: &'static Route) -> Command {
    let about = if route.deprecated {
        format!("[deprecated] {}", plain(&route.summary))
    } else {
        plain(&route.summary)
    };
    let mut after = format!("Request: {} {}", route.method, route.path);
    if route.deprecated {
        after.push_str("\nTrello marks this operation as deprecated.");
    }
    with_route_args(Command::new(word), route)
        .about(about)
        .after_help(after)
}

/// Add a route's positional arguments, parameter flags, and body options.
fn with_route_args(mut command: Command, route: &'static Route) -> Command {
    for param in route.positionals() {
        let mut arg = Arg::new(positional_id(&param.name))
            .value_name(screaming(&param.name))
            .required(true);
        if !param.description.is_empty() {
            arg = arg.help(plain(&param.description));
        }
        command = command.arg(arg);
    }
    if let Some(rule) = &route.pagination {
        // Flags of the parameters `--all` sets or that move the page window.
        let controls: Vec<&str> = rule
            .page_controls()
            .filter_map(|name| route.params.iter().find(|p| p.name == name))
            .map(|param| param.flag.as_str())
            .collect();
        command = command.arg(
            Arg::new(ALL)
                .long(ALL)
                .action(ArgAction::SetTrue)
                .conflicts_with_all(controls.clone())
                .help(format!(
                    "Fetch every page and combine them; cannot be used with --{}",
                    controls.join(", --")
                )),
        );
    }
    let json_body = route
        .body
        .as_ref()
        .is_some_and(|body| body.modes.contains(&BodyMode::Json));
    let multipart = route
        .body
        .as_ref()
        .is_some_and(|body| body.modes.contains(&BodyMode::Multipart));
    for param in &route.params {
        command = command.arg(if param.location == ParamLocation::MultipartFile {
            file_arg(param, multipart)
        } else {
            param_arg(param, json_body)
        });
    }
    if multipart {
        command = command.arg(
            Arg::new(FORM)
                .long(FORM)
                .value_name("NAME=VALUE")
                .action(ArgAction::Append)
                .value_parser(|entry: &str| {
                    transfer::parse_form(entry)
                        .map(|_| entry.to_owned())
                        .map_err(|error| error.to_string())
                })
                .help("A multipart form field; repeat for each. @PATH sends a file, @@ a literal leading @")
                .help_heading("Body"),
        );
    }
    if route.response.kind == ResponseKind::Binary {
        command = command.arg(
            Arg::new(DOWNLOAD)
                .long(DOWNLOAD)
                .value_name("PATH|-")
                .required(true)
                .value_parser(|value: &str| {
                    Destination::parse(value)
                        .map(|_| value.to_owned())
                        .map_err(|error| error.to_string())
                })
                .help("Save the response to a new file, or stream it to stdout with -"),
        );
    }
    if json_body {
        let fields: Vec<&str> = route
            .params
            .iter()
            .filter(|p| p.location == ParamLocation::Body)
            .map(|p| p.flag.as_str())
            .collect();
        command = command
            .arg(
                Arg::new(BODY)
                    .long(BODY)
                    .value_name("JSON")
                    .help("Request body as JSON, instead of the body-field flags")
                    .help_heading("Body"),
            )
            .arg(
                Arg::new(BODY_FILE)
                    .long(BODY_FILE)
                    .value_name("PATH|-")
                    .help("Read the request body from a file, or stdin with -; JSON unless --content-type says otherwise")
                    .help_heading("Body"),
            )
            .arg(
                Arg::new(CONTENT_TYPE)
                    .long(CONTENT_TYPE)
                    .value_name("MEDIA_TYPE")
                    .requires(BODY_FILE)
                    .help("Media type of --body-file")
                    .help_heading("Body"),
            )
            .group(ArgGroup::new(BODY_SOURCES).args([BODY, BODY_FILE]));
        if !fields.is_empty() {
            // Body-field flags cannot accompany --body or --body-file.
            command = command
                .group(ArgGroup::new(BODY_FIELDS).args(fields).multiple(true))
                .mut_group(BODY_SOURCES, |group| group.conflicts_with(BODY_FIELDS));
        }
    }
    command
}

/// The flag naming a file to upload as one multipart field.
fn file_arg(param: &Param, multipart: bool) -> Arg {
    let flag = param.flag.clone();
    let mut help = plain(&param.description);
    help = if help.is_empty() {
        "[file to upload]".to_owned()
    } else {
        format!("{help} [file to upload]")
    };
    let mut arg = Arg::new(param.flag.clone())
        .long(param.flag.clone())
        .value_name("PATH")
        .value_parser(move |path: &str| {
            transfer::file_part("", &flag, path)
                .map(|_| path.to_owned())
                .map_err(|error| error.to_string())
        })
        .help(help)
        .help_heading("Body");
    // `--form name=@path` may supply a required file instead.
    if param.required {
        arg = if multipart {
            arg.required_unless_present(FORM)
        } else {
            arg.required(true)
        };
    }
    arg
}

/// The flag for one request parameter.
fn param_arg(param: &Param, json_body: bool) -> Arg {
    let mut help = plain(&param.description);
    let hint = match (param.value_type, param.encoding) {
        (_, Encoding::Csv) => Some("comma-separated"),
        (_, Encoding::Repeated) => Some("repeat the flag for each value"),
        (ValueType::Boolean, _) => Some("true or false"),
        (ValueType::Integer, _) => Some("integer"),
        (ValueType::Number, _) => Some("number"),
        (ValueType::Json, _) => Some("JSON"),
        (ValueType::String, _) => None,
    };
    if let Some(hint) = hint {
        help = if help.is_empty() {
            format!("[{hint}]")
        } else {
            format!("{help} [{hint}]")
        };
    }
    if !param.values.is_empty() && param.value_type != ValueType::Boolean {
        help.push_str(&format!(" [values: {}]", param.values.join(", ")));
    }
    let mut arg = Arg::new(param.flag.clone())
        .long(param.flag.clone())
        .value_name(value_name(param))
        .value_parser(value_parser(param.value_type))
        .action(match param.encoding {
            Encoding::Repeated => ArgAction::Append,
            Encoding::Scalar | Encoding::Csv => ArgAction::Set,
        })
        .help(help);
    for alias in &param.aliases {
        arg = arg.visible_alias(alias.clone());
    }
    if param.location == ParamLocation::Body {
        arg = arg.help_heading("Body fields");
    }
    // A required body field may instead come from --body or --body-file.
    if param.required {
        arg = if param.location == ParamLocation::Body && json_body {
            arg.required_unless_present_any([BODY, BODY_FILE])
        } else {
            arg.required(true)
        };
    }
    arg
}

fn value_name(param: &Param) -> String {
    match (param.value_type, param.encoding) {
        (_, Encoding::Csv) => "CSV".to_owned(),
        (ValueType::Boolean, _) => "BOOL".to_owned(),
        (ValueType::Integer, _) => "INT".to_owned(),
        (ValueType::Number, _) => "NUMBER".to_owned(),
        (ValueType::Json, _) => "JSON".to_owned(),
        (ValueType::String, _) => screaming(&param.flag),
    }
}

fn value_parser(value_type: ValueType) -> ValueParser {
    match value_type {
        ValueType::Boolean => PossibleValuesParser::new(["true", "false"]).into(),
        ValueType::Integer => ValueParser::new(|value: &str| {
            value
                .parse::<i64>()
                .map(|_| value.to_owned())
                .map_err(|_| format!("{value:?} is not an integer"))
        }),
        ValueType::Number => ValueParser::new(|value: &str| match value.parse::<f64>() {
            Ok(number) if number.is_finite() => Ok(value.to_owned()),
            _ => Err(format!("{value:?} is not a number")),
        }),
        ValueType::Json => ValueParser::new(|value: &str| {
            serde_json::from_str::<Value>(value)
                .map(|_| value.to_owned())
                .map_err(|error| format!("invalid JSON: {error}"))
        }),
        ValueType::String => ValueParser::string(),
    }
}

fn positional_id(name: &str) -> String {
    format!("path:{name}")
}

/// `idExport` -> `ID_EXPORT`, `full-name` -> `FULL_NAME`.
fn screaming(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut previous: Option<char> = None;
    for c in name.chars() {
        if c == '-' || c == '_' {
            out.push('_');
        } else {
            if c.is_ascii_uppercase()
                && previous.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
            {
                out.push('_');
            }
            out.push(c.to_ascii_uppercase());
        }
        previous = Some(c);
    }
    out
}

/// The route a parse selected and the matches holding its arguments.
pub fn selected(matches: &ArgMatches) -> Option<(&'static Route, &ArgMatches)> {
    selected_in(&tree(routes()), matches)
}

pub(crate) fn selected_in<'m>(
    root: &Node,
    matches: &'m ArgMatches,
) -> Option<(&'static Route, &'m ArgMatches)> {
    let (word, mut current) = matches.subcommand()?;
    let mut node = root.children.get(word)?;
    while let Some((word, sub)) = current.subcommand() {
        node = node.children.get(word)?;
        current = sub;
    }
    Some((node.default_route()?, current))
}

/// Where `--body-file -` reads from; replaceable in tests.
pub trait BodyInput {
    fn read_stdin(&mut self) -> std::io::Result<Vec<u8>>;
}

/// The process's stdin.
pub struct Stdin;

impl BodyInput for Stdin {
    fn read_stdin(&mut self) -> std::io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        std::io::stdin().read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

/// Build the request for `route` from its parsed arguments.
pub fn build_request(
    route: &Route,
    matches: &ArgMatches,
    input: &mut dyn BodyInput,
) -> Result<ApiRequest> {
    let args: Vec<String> = route
        .positionals()
        .map(|param| {
            let value = matches
                .get_one::<String>(&positional_id(&param.name))
                .map_or("", String::as_str);
            crate::links::id(
                value,
                crate::links::path_kind(route, &param.name),
                // Named as the usage line shows it, such as `<ID>`.
                &format!("<{}>", screaming(&param.name)),
            )
        })
        .collect::<Result<_>>()?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut request = ApiRequest::for_route(route, &args)?;

    let mut fields = Map::new();
    let mut parts = Vec::new();
    for param in &route.params {
        let Some(values) = matches.get_many::<String>(&param.flag) else {
            continue;
        };
        let values: Vec<&String> = values.collect();
        match param.location {
            ParamLocation::Query => {
                let kind = crate::links::param_kind(&param.name);
                for value in values {
                    let value = match kind {
                        Some(kind) => crate::links::param_value(
                            value,
                            kind,
                            param.encoding == Encoding::Csv,
                            &format!("--{}", param.flag),
                        )?,
                        None => value.clone(),
                    };
                    request = request.query(param.name.clone(), value);
                }
            }
            ParamLocation::Body => {
                let typed = values
                    .iter()
                    .map(|value| typed_value(param, value))
                    .collect::<Result<Vec<Value>>>()?;
                let value = match param.encoding {
                    Encoding::Repeated => Value::Array(typed),
                    Encoding::Scalar | Encoding::Csv => {
                        typed.into_iter().next().unwrap_or(Value::Null)
                    }
                };
                fields.insert(param.name.clone(), value);
            }
            ParamLocation::MultipartFile => {
                for value in values {
                    parts.push(transfer::file_part(&param.name, &param.flag, value)?);
                }
            }
        }
    }
    parts.extend(form_parts(matches)?);

    if let Some(body) = &route.body {
        if body.modes.contains(&BodyMode::Multipart) {
            check_parts(route, &parts)?;
        }
        if !parts.is_empty() {
            let uploads = parts.iter().any(|part| matches!(part, Part::File { .. }));
            request = request.body(transfer::encode(&parts)?);
            if uploads {
                request = request.transfer();
            }
            return Ok(request);
        }
        let explicit = explicit_body(route, matches, input)?;
        match explicit {
            Some(body) => request = request.body(body),
            None if !fields.is_empty() => {
                request = request.body(RequestBody::json(&Value::Object(fields)));
            }
            None if body.required => {
                let options = if body.modes.contains(&BodyMode::Multipart) {
                    "the file flags or --form"
                } else {
                    "the body-field flags, --body, or --body-file"
                };
                return Err(CliError::usage(format!(
                    "`trello {}` requires a request body: use {options}",
                    route.command
                )));
            }
            None => {}
        }
    }
    Ok(request)
}

/// The `--form` entries, in order.
fn form_parts(matches: &ArgMatches) -> Result<Vec<Part>> {
    matches
        .try_get_many::<String>(FORM)
        .ok()
        .flatten()
        .into_iter()
        .flatten()
        .map(|entry| transfer::parse_form(entry))
        .collect()
}

/// A file field may come from its flag or from `--form`, but not both, and
/// a required one must come from one of them.
fn check_parts(route: &Route, parts: &[Part]) -> Result<()> {
    for param in &route.params {
        if param.location != ParamLocation::MultipartFile {
            continue;
        }
        let given = parts
            .iter()
            .filter(|part| part.name() == param.name)
            .count();
        if given > 1 {
            return Err(CliError::usage(format!(
                "the {:?} field is given by both --{} and --form; give it once",
                param.name, param.flag
            )));
        }
        if given == 0 && param.required {
            return Err(CliError::usage(format!(
                "`trello {}` requires --{} or --form {}=@PATH",
                route.command, param.flag, param.name
            )));
        }
    }
    Ok(())
}

/// A body from `--body` or `--body-file`, validated against the route.
fn explicit_body(
    route: &Route,
    matches: &ArgMatches,
    input: &mut dyn BodyInput,
) -> Result<Option<RequestBody>> {
    if let Some(text) = matches.try_get_one::<String>(BODY).ok().flatten() {
        let value: Value = serde_json::from_str(text)
            .map_err(|error| CliError::usage(format!("--body is not valid JSON: {error}")))?;
        return Ok(Some(RequestBody::json(&value)));
    }
    let Some(path) = matches.try_get_one::<String>(BODY_FILE).ok().flatten() else {
        return Ok(None);
    };
    let media_types = route
        .body
        .as_ref()
        .map(|body| body.media_types.as_slice())
        .unwrap_or_default();
    let content_type = matches
        .try_get_one::<String>(CONTENT_TYPE)
        .ok()
        .flatten()
        .cloned()
        .unwrap_or_else(|| "application/json".to_owned());
    if !media_types
        .iter()
        .any(|t| t.eq_ignore_ascii_case(&content_type))
    {
        return Err(CliError::usage(format!(
            "`trello {}` does not accept {content_type:?}; documented media types: {}",
            route.command,
            media_types.join(", ")
        )));
    }
    let bytes = if path == "-" {
        input.read_stdin().map_err(|error| {
            CliError::local("cannot read the body from stdin").with_source(error)
        })?
    } else {
        std::fs::read(path).map_err(|error| {
            CliError::local(format!("cannot read body file {path}")).with_source(error)
        })?
    };
    if content_type.eq_ignore_ascii_case("application/json") {
        let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
            CliError::usage(format!("--body-file {path} is not valid JSON: {error}"))
        })?;
        return Ok(Some(RequestBody::json(&value)));
    }
    Ok(Some(RequestBody::raw(content_type, bytes)))
}

/// Whether `--all` was given. Only paginated routes accept it.
pub fn wants_all(matches: &ArgMatches) -> bool {
    matches.try_get_one::<bool>(ALL).ok().flatten() == Some(&true)
}

/// Local files the request body is read from: the `--body-file` path, or
/// `-` for stdin, then the files of a multipart body in field order.
pub fn body_files(route: &Route, matches: &ArgMatches) -> Vec<String> {
    let mut files: Vec<String> = matches
        .try_get_one::<String>(BODY_FILE)
        .ok()
        .flatten()
        .cloned()
        .into_iter()
        .collect();
    for param in &route.params {
        if param.location == ParamLocation::MultipartFile
            && let Some(path) = matches.try_get_one::<String>(&param.flag).ok().flatten()
        {
            files.push(path.clone());
        }
    }
    for part in form_parts(matches).unwrap_or_default() {
        if let Part::File { path, .. } = part {
            files.push(path.display().to_string());
        }
    }
    files
}

/// Where `--download` sends the response. Only binary routes accept it,
/// and they require it.
pub fn download(matches: &ArgMatches) -> Option<Destination> {
    matches
        .try_get_one::<String>(DOWNLOAD)
        .ok()
        .flatten()
        .and_then(|value| Destination::parse(value).ok())
}

/// A body-field value as JSON, by the parameter's declared type.
fn typed_value(param: &Param, value: &str) -> Result<Value> {
    let invalid =
        |what: &str| CliError::usage(format!("--{}: {value:?} is not {what}", param.flag));
    Ok(match param.value_type {
        ValueType::String => Value::String(value.to_owned()),
        ValueType::Boolean => Value::Bool(value == "true"),
        ValueType::Integer => Value::Number(
            value
                .parse::<i64>()
                .map_err(|_| invalid("an integer"))?
                .into(),
        ),
        ValueType::Number => value
            .parse::<f64>()
            .ok()
            .and_then(Number::from_f64)
            .map(Value::Number)
            .ok_or_else(|| invalid("a number"))?,
        ValueType::Json => serde_json::from_str(value).map_err(|_| invalid("JSON"))?,
    })
}

/// Send `request` and decode Trello's response.
pub fn call(
    client: &HttpClient,
    request: &ApiRequest,
    credentials: Option<&Credentials>,
) -> Result<Value> {
    client.send(request, credentials)?.decode()
}

#[cfg(test)]
#[path = "api_tests.rs"]
mod tests;
