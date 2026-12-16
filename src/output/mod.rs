//! Output format selection and the shared renderer for results and plans
//! (SPECIFICATION.md, "Output formats"). Every format is plain text without
//! ANSI escapes.

use std::io::Write;

use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{CliError, Result};

mod rows;
mod yaml;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    Json,
    Jsonc,
    Table,
    Tsv,
    Yaml,
    Yamlc,
    None,
}

impl OutputFormat {
    pub fn name(self) -> &'static str {
        match self {
            OutputFormat::Json => "json",
            OutputFormat::Jsonc => "jsonc",
            OutputFormat::Table => "table",
            OutputFormat::Tsv => "tsv",
            OutputFormat::Yaml => "yaml",
            OutputFormat::Yamlc => "yamlc",
            OutputFormat::None => "none",
        }
    }
}

/// Where an output format setting came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatSource {
    /// `--output` or `TRELLO_OUTPUT`.
    Explicit,
    /// The selected profile's `output` setting.
    Profile,
    /// Built-in default: table on a TTY, JSON otherwise.
    Default,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputSelection {
    pub format: OutputFormat,
    pub source: FormatSource,
}

/// Resolve the output format: flag or environment (clap merges these), then
/// the profile setting, then table on a TTY and JSON otherwise.
pub fn select(
    explicit: Option<OutputFormat>,
    profile: Option<OutputFormat>,
    stdout_is_tty: bool,
) -> OutputSelection {
    if let Some(format) = explicit {
        return OutputSelection {
            format,
            source: FormatSource::Explicit,
        };
    }
    if let Some(format) = profile {
        return OutputSelection {
            format,
            source: FormatSource::Profile,
        };
    }
    let format = if stdout_is_tty {
        OutputFormat::Table
    } else {
        OutputFormat::Json
    };
    OutputSelection {
        format,
        source: FormatSource::Default,
    }
}

/// What a rendered document represents; the commented formats label it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentKind {
    Result,
    DryRun,
}

impl DocumentKind {
    fn label(self) -> &'static str {
        match self {
            DocumentKind::Result => "trello result",
            DocumentKind::DryRun => "trello dry-run",
        }
    }
}

/// Render `value` into a complete byte buffer, so a rendering failure leaves
/// stdout untouched.
pub fn render(value: &Value, kind: DocumentKind, selection: OutputSelection) -> Result<Vec<u8>> {
    let mut buffer = Vec::new();
    match selection.format {
        OutputFormat::None => {}
        OutputFormat::Json => write_json(&mut buffer, value)?,
        OutputFormat::Jsonc => {
            writeln!(buffer, "// {}", kind.label()).map_err(render_error)?;
            write_json(&mut buffer, value)?;
        }
        OutputFormat::Yaml => buffer.extend(yaml::to_string(value).into_bytes()),
        OutputFormat::Yamlc => {
            writeln!(buffer, "# {}", kind.label()).map_err(render_error)?;
            buffer.extend(yaml::to_string(value).into_bytes());
        }
        OutputFormat::Table => buffer.extend(rows::table(value).into_bytes()),
        OutputFormat::Tsv => buffer.extend(rows::tsv(value).into_bytes()),
    }
    Ok(buffer)
}

fn write_json(buffer: &mut Vec<u8>, value: &Value) -> Result<()> {
    serde_json::to_writer_pretty(&mut *buffer, value)
        .map_err(|error| CliError::local("cannot render JSON output").with_source(error))?;
    buffer.push(b'\n');
    Ok(())
}

fn render_error(error: std::io::Error) -> CliError {
    CliError::local("cannot render output").with_source(error)
}

#[cfg(test)]
mod fixtures;

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn explicit(format: OutputFormat) -> OutputSelection {
        OutputSelection {
            format,
            source: FormatSource::Explicit,
        }
    }

    fn rendered(value: &Value, kind: DocumentKind, selection: OutputSelection) -> String {
        String::from_utf8(render(value, kind, selection).unwrap()).unwrap()
    }

    #[test]
    fn explicit_format_wins_over_profile_and_default() {
        let selection = select(Some(OutputFormat::Jsonc), Some(OutputFormat::Yaml), true);
        assert_eq!(selection, explicit(OutputFormat::Jsonc));
    }

    #[test]
    fn profile_format_wins_over_default() {
        let selection = select(None, Some(OutputFormat::Tsv), true);
        assert_eq!(selection.format, OutputFormat::Tsv);
        assert_eq!(selection.source, FormatSource::Profile);
    }

    #[test]
    fn default_depends_on_tty() {
        assert_eq!(select(None, None, true).format, OutputFormat::Table);
        assert_eq!(select(None, None, false).format, OutputFormat::Json);
    }

    #[test]
    fn json_is_one_document_with_trailing_lf() {
        let text = rendered(
            &json!({"b": 1, "a": "x"}),
            DocumentKind::Result,
            explicit(OutputFormat::Json),
        );
        assert_eq!(text, "{\n  \"a\": \"x\",\n  \"b\": 1\n}\n");
        let _: Value = serde_json::from_str(&text).unwrap();
    }

    #[test]
    fn jsonc_is_prefixed_by_document_kind() {
        let result = rendered(
            &json!(null),
            DocumentKind::Result,
            explicit(OutputFormat::Jsonc),
        );
        assert_eq!(result, "// trello result\nnull\n");
        let plan = rendered(
            &json!([]),
            DocumentKind::DryRun,
            explicit(OutputFormat::Jsonc),
        );
        assert_eq!(plan, "// trello dry-run\n[]\n");
    }

    #[test]
    fn none_writes_nothing() {
        let text = rendered(
            &json!({"a": 1}),
            DocumentKind::Result,
            explicit(OutputFormat::None),
        );
        assert!(text.is_empty());
    }

    #[test]
    fn yamlc_is_prefixed_by_document_kind() {
        let plan = rendered(
            &json!({"dry_run": true}),
            DocumentKind::DryRun,
            explicit(OutputFormat::Yamlc),
        );
        assert_eq!(plan, "# trello dry-run\ndry_run: true\n");
    }

    #[test]
    fn implicit_tty_default_renders_a_table() {
        let selection = select(None, None, true);
        let text = rendered(&json!([{"id": 1}]), DocumentKind::Result, selection);
        assert_eq!(text, "id\n1\n");
    }

    #[test]
    fn fixtures_match_every_format() {
        fixtures::check();
    }

    #[test]
    fn format_names_round_trip_through_serde() {
        for format in OutputFormat::value_variants() {
            let encoded = serde_json::to_value(format).unwrap();
            assert_eq!(encoded, json!(format.name()));
            assert_eq!(
                serde_json::from_value::<OutputFormat>(encoded).unwrap(),
                *format
            );
        }
    }
}
