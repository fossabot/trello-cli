//! Build the inventory from the pinned OpenAPI export and the overrides.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use sha2::{Digest, Sha256};
use trello_wrapper::inventory::{
    Auth, Body, BodyMode, Encoding, Inventory, Method, Param, ParamLocation, PathParam, Response,
    ResponseKind, Route, Source, ValueType, path_template_params,
};

use crate::naming::{ResponseShape, derive_command, kebab};
use crate::overrides::Overrides;

/// The inventory plus problems found while applying the overrides.
pub struct Generated {
    pub inventory: Inventory,
    /// Operation IDs in the source export.
    pub source_operations: BTreeSet<String>,
    pub problems: Vec<String>,
}

/// Generate from the raw bytes of the pinned export.
pub fn generate(source_bytes: &[u8], overrides: &Overrides) -> Result<Generated, String> {
    let doc: Value = serde_json::from_slice(source_bytes)
        .map_err(|error| format!("cannot parse {}: {error}", overrides.source.file))?;
    let sha256 = hex(&Sha256::digest(source_bytes));
    let mut problems = Vec::new();
    if sha256 != overrides.source.sha256 {
        problems.push(format!(
            "{} has sha256 {sha256}, but overrides.toml pins {}; review the new export and update the pin",
            overrides.source.file, overrides.source.sha256
        ));
    }

    let mut builder = Builder {
        doc: &doc,
        overrides,
        problems: &mut problems,
        used: Used::default(),
    };
    let operations = builder.operations();
    let source_operations: BTreeSet<String> = operations.iter().map(|op| op.id.clone()).collect();
    if source_operations.len() != operations.len() {
        builder.problem("the export repeats an operationId".into());
    }

    let mut routes: Vec<Route> = operations.iter().map(|op| builder.route(op)).collect();
    routes.extend(builder.reference_routes());
    builder.extra_commands(&mut routes);
    builder.apply_defaults(&mut routes);
    builder.report_unused(&source_operations);
    routes.sort_by(|a, b| a.command.cmp(&b.command));

    let inventory = Inventory {
        source: Source {
            url: overrides.source.url.clone(),
            file: overrides.source.file.clone(),
            sha256,
            retrieved: overrides.source.retrieved.clone(),
            openapi: string_at(&doc, "/openapi"),
            api_version: string_at(&doc, "/info/version"),
            operations: operations.len(),
        },
        routes,
    };
    problems.sort();
    problems.dedup();
    Ok(Generated {
        inventory,
        source_operations,
        problems,
    })
}

/// Render the inventory as committed: pretty JSON with a trailing newline.
pub fn render(inventory: &Inventory) -> String {
    let mut text = serde_json::to_string_pretty(inventory).unwrap_or_default();
    text.push('\n');
    text
}

struct Operation<'a> {
    id: String,
    method: Method,
    source_path: String,
    path: String,
    path_item: &'a Value,
    op: &'a Value,
}

/// Override keys that were applied, to report stale entries.
#[derive(Default)]
struct Used {
    keys: BTreeSet<(String, String)>,
}

struct Builder<'a> {
    doc: &'a Value,
    overrides: &'a Overrides,
    problems: &'a mut Vec<String>,
    used: Used,
}

impl<'a> Builder<'a> {
    fn problem(&mut self, message: String) {
        self.problems.push(message);
    }

    fn mark(&mut self, table: &str, key: &str) {
        self.used.keys.insert((table.to_owned(), key.to_owned()));
    }

    fn operations(&mut self) -> Vec<Operation<'a>> {
        let mut operations = Vec::new();
        let Some(paths) = self.doc.get("paths").and_then(Value::as_object) else {
            self.problem("the export has no paths".into());
            return operations;
        };
        for (source_path, path_item) in paths {
            let Some(item) = path_item.as_object() else {
                continue;
            };
            for (key, op) in item {
                let method = match key.as_str() {
                    "get" => Method::Get,
                    "post" => Method::Post,
                    "put" => Method::Put,
                    "delete" => Method::Delete,
                    "parameters" | "summary" | "description" | "servers" => continue,
                    other => {
                        self.problem(format!("{other} {source_path}: unsupported method"));
                        continue;
                    }
                };
                let Some(id) = op.get("operationId").and_then(Value::as_str) else {
                    self.problem(format!("{method} {source_path}: missing operationId"));
                    continue;
                };
                let path = match self.overrides.path_fixes.get(id) {
                    Some(fix) => {
                        self.mark("path_fixes", id);
                        fix.path.clone()
                    }
                    None => normalize_path(source_path),
                };
                operations.push(Operation {
                    id: id.to_owned(),
                    method,
                    source_path: source_path.clone(),
                    path,
                    path_item,
                    op,
                });
            }
        }
        operations
    }

    fn route(&mut self, operation: &Operation<'a>) -> Route {
        let id = operation.id.as_str();
        let mut notes = Vec::new();
        if let Some(fix) = self.overrides.path_fixes.get(id) {
            notes.push(format!(
                "source path {:?} corrected: {}",
                operation.source_path, fix.reason
            ));
        } else if operation.path != operation.source_path {
            notes.push(format!(
                "source path {:?} normalized",
                operation.source_path
            ));
        }

        let declared = self.declared_params(operation);
        let path_params = self.path_params(operation, &declared, &mut notes);
        let mut params = Vec::new();
        let mut multipart = false;
        for param in declared.iter().filter(|p| str_at(p, "in") == Some("query")) {
            let built = self.query_param(param);
            multipart |= built.location == ParamLocation::MultipartFile;
            params.push(built);
        }

        let mut body = None;
        if let Some(request) = operation.op.get("requestBody") {
            let (body_params, json_body) = self.body(request);
            params.extend(body_params);
            body = Some(json_body);
        }
        if let Some(reviewed) = self.overrides.bodies.get(id) {
            self.mark("bodies", id);
            if body.is_some() {
                self.problem(format!(
                    "bodies.{id}: the export now declares a request body; remove the override"
                ));
            }
            params.extend(reviewed.fields.iter().map(|field| Param {
                flag: kebab(&field.name),
                name: field.name.clone(),
                aliases: Vec::new(),
                location: ParamLocation::Body,
                required: field.required,
                value_type: field.value_type,
                encoding: Encoding::Scalar,
                values: Vec::new(),
                description: field.description.clone(),
            }));
            body = Some(Body {
                modes: vec![BodyMode::Json],
                media_types: vec!["application/json".into()],
                required: reviewed.fields.iter().any(|field| field.required),
            });
            notes.push(format!(
                "request body from overrides: {}; reviewed against {}",
                reviewed.note, reviewed.reference
            ));
        }
        if multipart {
            let required = params
                .iter()
                .any(|p| p.location == ParamLocation::MultipartFile && p.required);
            body = Some(Body {
                modes: vec![BodyMode::Multipart],
                media_types: vec!["multipart/form-data".into()],
                required,
            });
            notes.push("file parameters are sent as multipart/form-data parts".into());
        }

        let shape = response_shape(self.doc, operation.op);
        let command = match self.overrides.commands.get(id) {
            Some(command) => {
                self.mark("commands", id);
                command.clone()
            }
            None => derive_command(
                operation.method,
                &operation.path,
                shape,
                &self.overrides.groups,
                &self.overrides.action_segments,
            ),
        };

        let response = match self.overrides.downloads.get(id) {
            Some(download) => {
                self.mark("downloads", id);
                notes.push(download.note.clone());
                Response {
                    kind: ResponseKind::Binary,
                    cross_origin_redirect: download.cross_origin_redirect,
                }
            }
            None => Response {
                kind: ResponseKind::Json,
                cross_origin_redirect: false,
            },
        };
        let pagination = self.overrides.pagination.get(id).cloned();
        if pagination.is_some() {
            self.mark("pagination", id);
        }

        let mut route = Route {
            command,
            operation_id: id.to_owned(),
            origin: trello_wrapper::inventory::Origin::Openapi,
            method: operation.method,
            path: format!("/1{}", operation.path),
            summary: str_at(operation.op, "summary")
                .unwrap_or_default()
                .trim()
                .to_owned(),
            deprecated: operation
                .op
                .get("deprecated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            default_operation: false,
            path_params,
            params,
            body,
            response,
            pagination,
            auth: self.auth(operation.op),
            notes,
        };
        self.apply_param_overrides(&mut route);
        route
    }

    /// Path-level parameters overridden by operation-level ones with the same name and location.
    fn declared_params(&mut self, operation: &Operation<'a>) -> Vec<&'a Value> {
        let mut merged: Vec<&'a Value> = Vec::new();
        let lists = [
            operation.path_item.get("parameters"),
            operation.op.get("parameters"),
        ];
        for list in lists.into_iter().flatten() {
            for param in list.as_array().into_iter().flatten() {
                let key = (str_at(param, "name"), str_at(param, "in"));
                merged.retain(|p| (str_at(p, "name"), str_at(p, "in")) != key);
                merged.push(param);
            }
        }
        merged
    }

    fn path_params(
        &mut self,
        operation: &Operation<'a>,
        declared: &[&Value],
        notes: &mut Vec<String>,
    ) -> Vec<PathParam> {
        path_template_params(&operation.path)
            .map(|name| {
                let found = declared
                    .iter()
                    .find(|p| str_at(p, "in") == Some("path") && str_at(p, "name") == Some(name));
                if found.is_none() {
                    notes.push(format!(
                        "path parameter {name:?} is not declared in the source"
                    ));
                }
                PathParam {
                    name: name.to_owned(),
                    value: None,
                    description: found
                        .and_then(|p| str_at(p, "description"))
                        .unwrap_or_default()
                        .trim()
                        .to_owned(),
                }
            })
            .collect()
    }

    fn query_param(&mut self, param: &Value) -> Param {
        let name = str_at(param, "name").unwrap_or_default().to_owned();
        let schema = param.get("schema").unwrap_or(&Value::Null);
        let description = str_at(param, "description")
            .unwrap_or_default()
            .trim()
            .to_owned();
        let binary = str_at(schema, "format") == Some("binary");
        let (value_type, mut encoding, values) = self.classify(schema, &description, true);
        if let Some(explode) = param.get("explode").and_then(Value::as_bool)
            && self.resolve(schema).get("type").and_then(Value::as_str) == Some("array")
        {
            encoding = if explode {
                Encoding::Repeated
            } else {
                Encoding::Csv
            };
        }
        Param {
            flag: kebab(&name),
            name,
            aliases: Vec::new(),
            location: if binary {
                ParamLocation::MultipartFile
            } else {
                ParamLocation::Query
            },
            required: param
                .get("required")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            value_type: if binary {
                ValueType::String
            } else {
                value_type
            },
            encoding: if binary { Encoding::Scalar } else { encoding },
            values,
            description,
        }
    }

    fn body(&mut self, request: &Value) -> (Vec<Param>, Body) {
        let content = request.get("content").and_then(Value::as_object);
        let media_types: Vec<String> = content
            .map(|content| content.keys().cloned().collect())
            .unwrap_or_default();
        let schema = content
            .and_then(|content| content.get("application/json"))
            .and_then(|media| media.get("schema"))
            .map(|schema| self.resolve(schema))
            .unwrap_or(&Value::Null);
        let required_fields: BTreeSet<&str> = schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();

        let mut params = Vec::new();
        if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
            for (name, property) in properties {
                let description = str_at(property, "description")
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                let (value_type, encoding, values) = self.classify(property, &description, false);
                params.push(Param {
                    flag: kebab(name),
                    name: name.clone(),
                    aliases: Vec::new(),
                    location: ParamLocation::Body,
                    required: required_fields.contains(name.as_str()),
                    value_type,
                    encoding,
                    values,
                    description,
                });
            }
        }
        let required = request
            .get("required")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || !required_fields.is_empty();
        (
            params,
            Body {
                modes: vec![BodyMode::Json],
                media_types,
                required,
            },
        )
    }

    /// Value type, encoding, and allowed values for a schema.
    fn classify(
        &self,
        schema: &Value,
        description: &str,
        query: bool,
    ) -> (ValueType, Encoding, Vec<String>) {
        let reference = str_at(schema, "$ref").unwrap_or_default();
        let resolved = self.resolve(schema);
        let mut values = enum_values(resolved);
        let kind = str_at(resolved, "type");
        let lower = description.to_ascii_lowercase();
        let csv_text = lower.contains("comma-separated")
            || lower.contains("comma separated")
            || lower.contains("comma-delimited")
            || reference.ends_with("Fields");
        match kind {
            Some("boolean") => (ValueType::Boolean, Encoding::Scalar, values),
            Some("integer") => (ValueType::Integer, Encoding::Scalar, values),
            Some("number") => (ValueType::Number, Encoding::Scalar, values),
            Some("array") if query => {
                let items = resolved
                    .get("items")
                    .map(|i| self.resolve(i))
                    .unwrap_or(&Value::Null);
                values = enum_values(items);
                // The documentation decides: "comma-separated" wins over the
                // OpenAPI default of repeated keys for arrays.
                let encoding = if csv_text {
                    Encoding::Csv
                } else {
                    Encoding::Repeated
                };
                (ValueType::String, encoding, values)
            }
            Some("array") | Some("object") => (ValueType::Json, Encoding::Scalar, values),
            None if !query => match self.alternatives(resolved) {
                // A choice between scalars, such as `pos` ("top", "bottom", or
                // a number), is given as text.
                Some(alternatives) if alternatives.iter().all(|alt| is_scalar(alt)) => {
                    // Allowed values only constrain the flag when every
                    // alternative is an enumeration.
                    let values = if alternatives.iter().all(|alt| alt.get("enum").is_some()) {
                        alternatives
                            .iter()
                            .flat_map(|alt| enum_values(alt))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    (ValueType::String, Encoding::Scalar, values)
                }
                Some(_) => (ValueType::Json, Encoding::Scalar, values),
                None => (ValueType::String, Encoding::Scalar, values),
            },
            _ if query && csv_text => (ValueType::String, Encoding::Csv, values),
            _ => (ValueType::String, Encoding::Scalar, values),
        }
    }

    /// The resolved alternatives of a `oneOf` or `anyOf` schema.
    fn alternatives<'v>(&self, schema: &'v Value) -> Option<Vec<&'v Value>>
    where
        'a: 'v,
    {
        let list = schema
            .get("oneOf")
            .or_else(|| schema.get("anyOf"))?
            .as_array()?;
        Some(list.iter().map(|alt| self.resolve(alt)).collect())
    }

    /// Follow local `$ref`s into `components`.
    fn resolve<'v>(&self, schema: &'v Value) -> &'v Value
    where
        'a: 'v,
    {
        let mut current = schema;
        for _ in 0..8 {
            let Some(reference) = str_at(current, "$ref") else {
                return current;
            };
            let Some(pointer) = reference.strip_prefix('#') else {
                return current;
            };
            match self.doc.pointer(pointer) {
                Some(target) => current = target,
                None => return current,
            }
        }
        current
    }

    fn auth(&self, op: &Value) -> Auth {
        // Operation-level security replaces the document's `key`/`token`
        // requirement in the export, but Trello documents key and token
        // authentication for every route, so both are recorded.
        let oauth2_scopes = op
            .get("security")
            .and_then(Value::as_array)
            .and_then(|reqs| {
                let mut scopes: Option<Vec<String>> = None;
                for requirement in reqs {
                    if let Some(list) = requirement.get("OAuth2").and_then(Value::as_array) {
                        let entry = scopes.get_or_insert_with(Vec::new);
                        entry.extend(list.iter().filter_map(Value::as_str).map(str::to_owned));
                    }
                }
                scopes.map(|mut scopes| {
                    scopes.sort();
                    scopes.dedup();
                    scopes
                })
            });
        Auth {
            required: true,
            api_key_token: true,
            oauth2_scopes,
        }
    }

    fn apply_param_overrides(&mut self, route: &mut Route) {
        let id = route.operation_id.clone();
        if let Some(flags) = self.overrides.flags.get(&id) {
            self.mark("flags", &id);
            for (name, flag) in flags {
                match route.params.iter_mut().find(|p| &p.name == name) {
                    Some(param) => param.flag = flag.clone(),
                    None => self.problem(format!("flags.{id}: no parameter {name:?}")),
                }
            }
        }
        if let Some(aliases) = self.overrides.aliases.get(&id) {
            self.mark("aliases", &id);
            for (name, list) in aliases {
                match route.params.iter_mut().find(|p| &p.name == name) {
                    Some(param) => param.aliases = list.clone(),
                    None => self.problem(format!("aliases.{id}: no parameter {name:?}")),
                }
            }
        }
        if let Some(encodings) = self.overrides.encodings.get(&id) {
            self.mark("encodings", &id);
            for (name, encoding) in encodings {
                match route.params.iter_mut().find(|p| &p.name == name) {
                    Some(param) => param.encoding = *encoding,
                    None => self.problem(format!("encodings.{id}: no parameter {name:?}")),
                }
            }
        }
    }

    fn reference_routes(&mut self) -> Vec<Route> {
        self.overrides
            .reference
            .iter()
            .map(|entry| Route {
                command: entry.command.clone(),
                operation_id: entry.operation_id.clone(),
                origin: trello_wrapper::inventory::Origin::Reference,
                method: entry.method,
                path: format!("/1{}", entry.path),
                summary: entry.summary.clone(),
                deprecated: entry.deprecated,
                default_operation: false,
                path_params: path_template_params(&entry.path)
                    .map(|name| PathParam {
                        name: name.to_owned(),
                        value: None,
                        description: String::new(),
                    })
                    .collect(),
                params: Vec::new(),
                body: None,
                response: Response {
                    kind: ResponseKind::Json,
                    cross_origin_redirect: false,
                },
                pagination: None,
                auth: Auth {
                    required: true,
                    api_key_token: true,
                    oauth2_scopes: entry.oauth2_scopes.clone(),
                },
                notes: vec![format!(
                    "reference-only entry, reviewed against {}",
                    entry.reference
                )],
            })
            .collect()
    }

    fn extra_commands(&mut self, routes: &mut Vec<Route>) {
        for extra in &self.overrides.extra_commands {
            let Some(base) = routes.iter().find(|r| r.operation_id == extra.operation) else {
                self.problems.push(format!(
                    "extra command {:?}: unknown operation {:?}",
                    extra.command, extra.operation
                ));
                continue;
            };
            let mut route = base.clone();
            route.command = extra.command.clone();
            route.notes.push(extra.note.clone());
            for (name, value) in &extra.fixed {
                match route.path_params.iter_mut().find(|p| &p.name == name) {
                    Some(param) => param.value = Some(value.clone()),
                    None => self.problems.push(format!(
                        "extra command {:?}: no path parameter {name:?}",
                        extra.command
                    )),
                }
            }
            routes.push(route);
        }
    }

    fn apply_defaults(&mut self, routes: &mut [Route]) {
        for (parent, command) in &self.overrides.defaults {
            let expected_parent = command.rsplit_once(' ').map(|(p, _)| p);
            if expected_parent != Some(parent.as_str()) {
                self.problems.push(format!(
                    "defaults.{parent}: {command:?} is not an operation of {parent:?}"
                ));
                continue;
            }
            match routes.iter_mut().find(|r| &r.command == command) {
                Some(route) => route.default_operation = true,
                None => self
                    .problems
                    .push(format!("defaults.{parent}: no command {command:?}")),
            }
        }
    }

    /// Report override entries keyed by operation IDs that are not in the source.
    fn report_unused(&mut self, operations: &BTreeSet<String>) {
        let tables: [(&str, Vec<&String>); 8] = [
            ("path_fixes", self.overrides.path_fixes.keys().collect()),
            ("commands", self.overrides.commands.keys().collect()),
            ("flags", self.overrides.flags.keys().collect()),
            ("aliases", self.overrides.aliases.keys().collect()),
            ("encodings", self.overrides.encodings.keys().collect()),
            ("pagination", self.overrides.pagination.keys().collect()),
            ("downloads", self.overrides.downloads.keys().collect()),
            ("bodies", self.overrides.bodies.keys().collect()),
        ];
        let mut stale = Vec::new();
        for (table, keys) in tables {
            for key in keys {
                let applied = self.used.keys.contains(&(table.to_owned(), key.clone()));
                if !applied || !operations.contains(key) {
                    stale.push(format!(
                        "{table}.{key}: operation is not in the source export"
                    ));
                }
            }
        }
        for entry in &self.overrides.reference {
            if operations.contains(&entry.operation_id) {
                stale.push(format!(
                    "reference entry {:?} is now in the source export; remove it",
                    entry.operation_id
                ));
            }
        }
        self.problems.extend(stale);
    }
}

/// Remove a trailing slash; Trello serves both forms.
fn normalize_path(path: &str) -> String {
    match path.strip_suffix('/') {
        Some(stripped) if !stripped.is_empty() => stripped.to_owned(),
        _ => path.to_owned(),
    }
}

fn response_shape(doc: &Value, op: &Value) -> ResponseShape {
    let Some(schema) = op.pointer("/responses/200/content/application~1json/schema") else {
        return ResponseShape::Unknown;
    };
    let mut current = schema;
    for _ in 0..8 {
        match str_at(current, "$ref").and_then(|r| r.strip_prefix('#')) {
            Some(pointer) => match doc.pointer(pointer) {
                Some(target) => current = target,
                None => break,
            },
            None => break,
        }
    }
    match str_at(current, "type") {
        Some("array") => ResponseShape::Array,
        Some("object") => ResponseShape::Object,
        _ if current.get("properties").is_some() => ResponseShape::Object,
        _ => ResponseShape::Unknown,
    }
}

fn is_scalar(schema: &Value) -> bool {
    matches!(
        str_at(schema, "type"),
        Some("string" | "number" | "integer" | "boolean")
    )
}

fn enum_values(schema: &Value) -> Vec<String> {
    schema
        .get("enum")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        })
        .collect()
}

fn str_at<'v>(value: &'v Value, key: &str) -> Option<&'v str> {
    value.get(key).and_then(Value::as_str)
}

fn string_at(doc: &Value, pointer: &str) -> String {
    doc.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Summary counts of a generated inventory, keyed by group.
pub fn group_counts(inventory: &Inventory) -> BTreeMap<String, (usize, usize)> {
    let implemented: BTreeSet<&str> = trello_wrapper::inventory::IMPLEMENTED
        .iter()
        .copied()
        .collect();
    let mut counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for route in &inventory.routes {
        let entry = counts.entry(route.group().to_owned()).or_default();
        entry.0 += 1;
        if implemented.contains(route.command.as_str()) {
            entry.1 += 1;
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailing_slashes_are_removed() {
        assert_eq!(normalize_path("/boards/"), "/boards");
        assert_eq!(normalize_path("/plugins/{id}/"), "/plugins/{id}");
        assert_eq!(normalize_path("/emoji"), "/emoji");
        assert_eq!(normalize_path("/"), "/");
    }
}
