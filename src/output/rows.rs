//! The `table` and `tsv` formats (README.md, "Output").
//!
//! Both formats share one row model: an object is one row, an array of objects
//! is one row per object over the union of their keys, and anything else is
//! one `value` row per item. Columns are in lexical order. A table shows a
//! single object as `key` and `value` rows instead, so it reads down the page.

use std::collections::BTreeSet;

use serde_json::Value;
use unicode_width::UnicodeWidthStr;

/// The column used when values are not spread over object keys.
const VALUE_COLUMN: &str = "value";
/// The key column of a single object in a table.
const KEY_COLUMN: &str = "key";

/// Headers and cells; a `None` cell is a key the row's object lacks.
struct Rows<'a> {
    headers: Vec<&'a str>,
    rows: Vec<Vec<Option<&'a Value>>>,
}

impl<'a> Rows<'a> {
    fn of(value: &'a Value) -> Self {
        match value {
            Value::Object(map) if !map.is_empty() => {
                let headers: Vec<&str> = sorted_keys([value]);
                let row = headers.iter().map(|key| map.get(*key)).collect();
                Self {
                    headers,
                    rows: vec![row],
                }
            }
            Value::Array(items) if items.is_empty() => Self {
                headers: Vec::new(),
                rows: Vec::new(),
            },
            Value::Array(items) if items.iter().all(Value::is_object) => {
                let headers = sorted_keys(items);
                if headers.is_empty() {
                    return Self::values(items);
                }
                let rows = items
                    .iter()
                    .map(|item| headers.iter().map(|key| item.get(*key)).collect())
                    .collect();
                Self { headers, rows }
            }
            Value::Array(items) => Self::values(items),
            // Scalars, null, and a standalone empty object.
            single => Self::values(std::slice::from_ref(single)),
        }
    }

    fn values(items: &'a [Value]) -> Self {
        Self {
            headers: vec![VALUE_COLUMN],
            rows: items.iter().map(|item| vec![Some(item)]).collect(),
        }
    }
}

fn sorted_keys<'a>(objects: impl IntoIterator<Item = &'a Value>) -> Vec<&'a str> {
    let keys: BTreeSet<&str> = objects
        .into_iter()
        .filter_map(Value::as_object)
        .flat_map(|map| map.keys().map(String::as_str))
        .collect();
    keys.into_iter().collect()
}

/// Aligned columns separated by two spaces, with no trailing spaces. A
/// single non-empty object reads down the page: one `key`/`value` row per
/// key, in lexical order.
pub(super) fn table(value: &Value) -> String {
    if let Value::Object(map) = value
        && !map.is_empty()
    {
        let mut lines = vec![vec![KEY_COLUMN.to_owned(), VALUE_COLUMN.to_owned()]];
        for key in sorted_keys([value]) {
            lines.push(vec![table_text(key), table_cell(&map[key])]);
        }
        return aligned(lines);
    }
    let rows = Rows::of(value);
    if rows.headers.is_empty() {
        return String::new();
    }
    let mut lines: Vec<Vec<String>> = Vec::with_capacity(rows.rows.len() + 1);
    lines.push(rows.headers.iter().map(|key| table_text(key)).collect());
    for row in &rows.rows {
        lines.push(
            row.iter()
                .map(|cell| cell.map(table_cell).unwrap_or_default())
                .collect(),
        );
    }
    aligned(lines)
}

fn aligned(lines: Vec<Vec<String>>) -> String {
    let mut widths = vec![0; lines.first().map_or(0, Vec::len)];
    for line in &lines {
        for (width, cell) in widths.iter_mut().zip(line) {
            *width = (*width).max(cell.width());
        }
    }
    let mut out = String::new();
    for line in lines {
        let mut text = String::new();
        for (index, (cell, width)) in line.iter().zip(&widths).enumerate() {
            if index > 0 {
                text.push_str("  ");
            }
            text.push_str(cell);
            text.extend(std::iter::repeat_n(' ', width - cell.width()));
        }
        out.push_str(text.trim_end_matches(' '));
        out.push('\n');
    }
    out
}

/// Tab-separated rows. Present cells are compact JSON and headers escape
/// backslash, tab, CR, and LF.
pub(super) fn tsv(value: &Value) -> String {
    let rows = Rows::of(value);
    if rows.headers.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    let headers: Vec<String> = rows.headers.iter().map(|key| tsv_header(key)).collect();
    out.push_str(&headers.join("\t"));
    out.push('\n');
    for row in &rows.rows {
        let cells: Vec<String> = row
            .iter()
            .map(|cell| cell.map(compact).unwrap_or_default())
            .collect();
        out.push_str(&cells.join("\t"));
        out.push('\n');
    }
    out
}

fn table_cell(value: &Value) -> String {
    match value {
        Value::String(text) => table_text(text),
        other => compact(other),
    }
}

/// A string as plain text with control characters escaped. Strings that would
/// then read as empty, `null`, or `""` are shown as JSON strings instead.
fn table_text(text: &str) -> String {
    let plain = escape_controls(text);
    if plain.is_empty() || plain == "null" || plain == "\"\"" {
        compact(&Value::String(text.to_owned()))
    } else {
        plain
    }
}

fn escape_controls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn tsv_header(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for c in key.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
}

fn compact(value: &Value) -> String {
    // Serializing a `Value` to a string cannot fail.
    serde_json::to_string(value).expect("JSON values always serialize")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn object_is_key_value_rows_in_a_table_and_one_tsv_row() {
        let value = json!({"name": "Board", "id": "b1", "closed": false, "tags": ["a"]});
        assert_eq!(
            table(&value),
            "key     value\nclosed  false\nid      b1\nname    Board\ntags    [\"a\"]\n"
        );
        assert_eq!(
            tsv(&value),
            "closed\tid\tname\ttags\nfalse\t\"b1\"\t\"Board\"\t[\"a\"]\n"
        );
    }

    #[test]
    fn object_array_uses_the_union_of_keys_with_blank_missing_cells() {
        let value = json!([{"b": 1, "a": "x"}, {}, {"c": [1, 2]}]);
        assert_eq!(table(&value), "a  b  c\nx  1\n\n      [1,2]\n");
        assert_eq!(tsv(&value), "a\tb\tc\n\"x\"\t1\t\n\t\t\n\t\t[1,2]\n");
    }

    #[test]
    fn all_empty_objects_render_in_a_value_column() {
        let value = json!([{}, {}]);
        assert_eq!(table(&value), "value\n{}\n{}\n");
        assert_eq!(tsv(&value), "value\n{}\n{}\n");
    }

    #[test]
    fn scalars_and_a_standalone_empty_object_are_one_value_row() {
        for (value, table_row, tsv_row) in [
            (json!(null), "null", "null"),
            (json!(true), "true", "true"),
            (json!(1.5), "1.5", "1.5"),
            (json!("text"), "text", "\"text\""),
            (json!({}), "{}", "{}"),
        ] {
            assert_eq!(table(&value), format!("value\n{table_row}\n"), "{value}");
            assert_eq!(tsv(&value), format!("value\n{tsv_row}\n"), "{value}");
        }
    }

    #[test]
    fn mixed_arrays_and_arrays_of_arrays_have_one_value_row_per_item() {
        let value = json!([{"a": 1}, 2, [3]]);
        assert_eq!(table(&value), "value\n{\"a\":1}\n2\n[3]\n");
        let value = json!([[1], []]);
        assert_eq!(tsv(&value), "value\n[1]\n[]\n");
    }

    #[test]
    fn empty_array_has_no_rows_or_headers() {
        assert_eq!(table(&json!([])), "");
        assert_eq!(tsv(&json!([])), "");
    }

    #[test]
    fn table_strings_are_plain_with_visible_control_escapes() {
        let value = json!(["line\nbreak\ttab\r\u{1b}\u{7f}", "back\\slash", "ünï"]);
        assert_eq!(
            table(&value),
            "value\nline\\nbreak\\ttab\\r\\u001b\\u007f\nback\\slash\nünï\n"
        );
    }

    #[test]
    fn table_quotes_strings_that_would_look_empty_or_null() {
        let value = json!([{"s": ""}, {"s": "null"}, {"s": "\"\""}, {"s": null}, {}]);
        assert_eq!(table(&value), "s\n\"\"\n\"null\"\n\"\\\"\\\"\"\nnull\n\n");
    }

    #[test]
    fn tsv_cells_are_json_encoded_once() {
        let value = json!({"text": "a\nb\tc\\d"});
        assert_eq!(tsv(&value), "text\n\"a\\nb\\tc\\\\d\"\n");
    }

    #[test]
    fn tsv_headers_escape_backslash_tab_cr_and_lf() {
        let value = json!({"a\\b\tc\rd\ne": 1});
        assert_eq!(tsv(&value), "a\\\\b\\tc\\rd\\ne\n1\n");
    }

    #[test]
    fn table_aligns_by_display_width() {
        let value = json!([{"name": "日本", "id": 1}, {"name": "ab", "id": 22}]);
        assert_eq!(table(&value), "id  name\n1   日本\n22  ab\n");
        let value = json!([{"a": "日本", "b": 1}, {"a": "x", "b": 2}]);
        assert_eq!(table(&value), "a     b\n日本  1\nx     2\n");
    }

    #[test]
    fn table_headers_escape_controls_and_quote_empty_keys() {
        let value = json!([{"": 1, "a\nb": 2}]);
        assert_eq!(table(&value), "\"\"  a\\nb\n1   2\n");
        let value = json!({"": 1, "a\nb": 2});
        assert_eq!(table(&value), "key   value\n\"\"    1\na\\nb  2\n");
    }
}
