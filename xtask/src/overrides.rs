//! Reviewed decisions in `inventory/overrides.toml`.

use std::collections::BTreeMap;

use serde::Deserialize;
use trello_wrapper::inventory::{Encoding, Method, Pagination, ValueType};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overrides {
    pub source: SourceInfo,
    /// First path segment -> group word, where kebab-case is not the name.
    #[serde(default)]
    pub groups: BTreeMap<String, String>,
    /// Final literal path segments that name an action and become the verb.
    #[serde(default)]
    pub action_segments: Vec<String>,
    /// Corrected source paths, by operation ID.
    #[serde(default)]
    pub path_fixes: BTreeMap<String, PathFix>,
    /// Command names that replace the generated name, by operation ID.
    #[serde(default)]
    pub commands: BTreeMap<String, String>,
    /// Flag names that replace the generated name: operation ID -> parameter -> flag.
    #[serde(default)]
    pub flags: BTreeMap<String, BTreeMap<String, String>>,
    /// Extra flags for a parameter: operation ID -> parameter -> aliases.
    #[serde(default)]
    pub aliases: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    /// Encodings that replace the derived one: operation ID -> parameter -> encoding.
    #[serde(default)]
    pub encodings: BTreeMap<String, BTreeMap<String, Encoding>>,
    /// Additional commands bound to an operation with fixed path values.
    #[serde(default)]
    pub extra_commands: Vec<ExtraCommand>,
    /// Group or nested group -> command run when no operation is given.
    #[serde(default)]
    pub defaults: BTreeMap<String, String>,
    /// Pagination rules, by operation ID.
    #[serde(default)]
    pub pagination: BTreeMap<String, Pagination>,
    /// Binary download routes, by operation ID.
    #[serde(default)]
    pub downloads: BTreeMap<String, Download>,
    /// Reviewed JSON request bodies for operations the export lists with
    /// none, by operation ID.
    #[serde(default)]
    pub bodies: BTreeMap<String, BodyOverride>,
    /// Reviewed operations documented in the REST reference but missing from
    /// the OpenAPI export.
    #[serde(default)]
    pub reference: Vec<ReferenceRoute>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceInfo {
    pub url: String,
    pub file: String,
    pub sha256: String,
    pub retrieved: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathFix {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtraCommand {
    pub command: String,
    pub operation: String,
    #[serde(default)]
    pub fixed: BTreeMap<String, String>,
    pub note: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyOverride {
    /// Link to the documentation that was reviewed.
    pub reference: String,
    pub note: String,
    pub fields: Vec<BodyField>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyField {
    pub name: String,
    pub value_type: ValueType,
    #[serde(default)]
    pub required: bool,
    pub description: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Download {
    #[serde(default)]
    pub cross_origin_redirect: bool,
    pub note: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceRoute {
    pub operation_id: String,
    pub command: String,
    pub method: Method,
    /// Source-style path without the `/1` prefix.
    pub path: String,
    pub summary: String,
    /// Link to the documentation that was reviewed.
    pub reference: String,
    #[serde(default)]
    pub deprecated: bool,
    #[serde(default)]
    pub oauth2_scopes: Option<Vec<String>>,
}
