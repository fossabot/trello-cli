//! A YAML emitter for JSON values (SPECIFICATION.md, "Output formats").
//!
//! Values are JSON-compatible, so the emitter only needs block mappings,
//! block sequences, and scalars, with no tags or anchors. Strings are written
//! plain only when no YAML 1.1 or 1.2 reader could take them for anything else;
//! every other string is double-quoted.

use serde_json::Value;

/// One YAML document for `value`, ending with LF.
pub(super) fn to_string(value: &Value) -> String {
    let mut out = String::new();
    for line in lines(value) {
        out.push_str(&line);
        out.push('\n');
    }
    out
}

fn lines(value: &Value) -> Vec<String> {
    match value {
        Value::Object(map) if !map.is_empty() => {
            let mut out = Vec::new();
            for (key, value) in map {
                let key = string(key);
                if is_block(value) {
                    out.push(format!("{key}:"));
                    out.extend(lines(value).into_iter().map(|line| format!("  {line}")));
                } else {
                    out.push(format!("{key}: {}", inline(value)));
                }
            }
            out
        }
        Value::Array(items) if !items.is_empty() => {
            let mut out = Vec::new();
            for item in items {
                if is_block(item) {
                    for (index, line) in lines(item).into_iter().enumerate() {
                        let marker = if index == 0 { "- " } else { "  " };
                        out.push(format!("{marker}{line}"));
                    }
                } else {
                    out.push(format!("- {}", inline(item)));
                }
            }
            out
        }
        scalar => vec![inline(scalar)],
    }
}

/// Nonempty collections take block style; everything else fits on one line.
fn is_block(value: &Value) -> bool {
    match value {
        Value::Object(map) => !map.is_empty(),
        Value::Array(items) => !items.is_empty(),
        _ => false,
    }
}

fn inline(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        // JSON numbers match the YAML 1.2 core schema's int and float forms.
        Value::Number(number) => number.to_string(),
        Value::String(text) => string(text),
        Value::Object(_) => "{}".to_owned(),
        Value::Array(_) => "[]".to_owned(),
    }
}

fn string(text: &str) -> String {
    if is_plain_safe(text) {
        text.to_owned()
    } else {
        quoted(text)
    }
}

/// Words that YAML 1.1 or 1.2 readers resolve to booleans or null.
const RESERVED: [&str; 11] = [
    "null", "true", "false", "yes", "no", "on", "off", "y", "n", "~", "",
];

/// A conservative test for strings that read back as the same string when
/// unquoted: they start with a letter, `_`, or `/` (never a digit, sign, or
/// indicator), use only letters, digits, spaces, and `_./-`, have no edge
/// spaces, and are not a reserved word in any case.
fn is_plain_safe(text: &str) -> bool {
    let Some(first) = text.chars().next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_' || first == '/')
        && !text.ends_with(' ')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '.' | '/' | '-'))
        && !RESERVED.contains(&text.to_ascii_lowercase().as_str())
}

/// A double-quoted scalar. Characters outside YAML's printable set, and line
/// breaks that YAML 1.1 treats specially, are escaped.
fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{85}' => out.push_str("\\N"),
            '\u{2028}' => out.push_str("\\L"),
            '\u{2029}' => out.push_str("\\P"),
            c if is_printable(c) => out.push(c),
            c if (c as u32) <= 0xFF => out.push_str(&format!("\\x{:02X}", c as u32)),
            c => out.push_str(&format!("\\u{:04X}", c as u32)),
        }
    }
    out.push('"');
    out
}

/// YAML 1.2's printable set, less the byte order mark.
fn is_printable(c: char) -> bool {
    matches!(c as u32,
        0x20..=0x7E | 0xA0..=0xD7FF | 0xE000..=0xFEFE | 0xFF00..=0xFFFD | 0x10000..=0x10FFFF)
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, Number, json};
    use yaml_rust2::{Yaml, YamlLoader};

    use super::*;

    /// Parse `text` as YAML 1.2 and convert it back to JSON.
    fn parse(text: &str) -> Value {
        let mut documents = YamlLoader::load_from_str(text).unwrap();
        assert_eq!(documents.len(), 1, "{text}");
        to_json(documents.remove(0))
    }

    fn to_json(yaml: Yaml) -> Value {
        match yaml {
            Yaml::Null => Value::Null,
            Yaml::Boolean(flag) => Value::Bool(flag),
            Yaml::Integer(number) => Value::Number(number.into()),
            Yaml::Real(text) => Value::Number(Number::from_f64(text.parse().unwrap()).unwrap()),
            Yaml::String(text) => Value::String(text),
            Yaml::Array(items) => Value::Array(items.into_iter().map(to_json).collect()),
            Yaml::Hash(hash) => Value::Object(
                hash.into_iter()
                    .map(|(key, value)| (key.into_string().unwrap(), to_json(value)))
                    .collect::<Map<_, _>>(),
            ),
            other => panic!("unexpected YAML node {other:?}"),
        }
    }

    fn round_trips(value: Value) {
        let text = to_string(&value);
        assert!(text.ends_with('\n'), "{text}");
        assert_eq!(parse(&text), value, "{text}");
    }

    #[test]
    fn nested_documents_round_trip() {
        round_trips(json!({
            "id": "5f8a1b2c3d4e5f6a7b8c9d0e",
            "name": "Release notes",
            "closed": false,
            "pos": 16384.5,
            "count": -3,
            "labels": [],
            "prefs": {},
            "badges": {"votes": 0, "checkItems": [1, [2, 3], {"a": null}]},
            "members": [{"id": "a", "roles": ["admin", "normal"]}, {}, [], [[]]],
        }));
    }

    #[test]
    fn top_level_scalars_and_empty_collections() {
        for value in [
            json!(null),
            json!(true),
            json!(0),
            json!(1.5e300),
            json!("text"),
            json!(""),
            json!({}),
            json!([]),
        ] {
            round_trips(value);
        }
        assert_eq!(to_string(&json!({})), "{}\n");
        assert_eq!(to_string(&json!([])), "[]\n");
        assert_eq!(to_string(&json!(null)), "null\n");
    }

    #[test]
    fn ambiguous_strings_are_quoted() {
        for text in [
            "",
            "null",
            "Null",
            "~",
            "true",
            "False",
            "yes",
            "NO",
            "on",
            "Off",
            "y",
            "N",
            "0",
            "1.5",
            "-1",
            "+1",
            "1e3",
            "0x1F",
            "0o7",
            ".inf",
            "-.inf",
            ".NaN",
            "2024-01-01",
            "12:30",
            "a: b",
            "a #b",
            "#x",
            "- x",
            "? x",
            "[x]",
            "{x}",
            "&a",
            "*a",
            "!tag",
            "|",
            ">",
            "%x",
            "@x",
            "`x",
            "'x'",
            "\"x\"",
            " lead",
            "trail ",
            "multi\nline",
            "tab\there",
            "nul\u{0}",
            "del\u{7f}",
            "nel\u{85}",
            "ls\u{2028}",
            "bom\u{feff}",
            "back\\slash",
            "https://trello.com/b/abc",
            "ünï",
            "日本語",
        ] {
            round_trips(json!(text));
            round_trips(json!({ text: text }));
            assert!(to_string(&json!(text)).starts_with('"'), "{text:?}");
        }
    }

    #[test]
    fn simple_strings_stay_plain() {
        for text in [
            "Draft release notes",
            "a_b-c.d/e",
            "/1/boards",
            "_x",
            "Board 2",
        ] {
            assert_eq!(to_string(&json!(text)), format!("{text}\n"));
            round_trips(json!(text));
        }
    }

    #[test]
    fn layout_uses_two_space_block_indentation() {
        let value = json!({"a": {"b": [1, {"c": "d", "e": []}]}, "f": [[1, 2]]});
        assert_eq!(
            to_string(&value),
            "a:\n  b:\n    - 1\n    - c: d\n      e: []\nf:\n  - - 1\n    - 2\n"
        );
    }
}
