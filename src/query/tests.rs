use std::io::Cursor;

use serde_json::json;

use super::*;

/// Numbers compare by value, since jq writes `3.0` where serde reads `3`.
fn same(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| same(v, w)))
        }
        (a, b) => a == b,
    }
}

/// Fixture cases where the CLI knowingly differs from jq, with the output it
/// gives instead. docs/query.md lists the same differences.
const KNOWN_DIFFERENCES: &[(&str, &str)] = &[
    // Results reach the filter with object keys in sorted order.
    (
        ".[0] | to_entries | map(.key)",
        r#"[["closed","id","name","pos","prefs","starred"]]"#,
    ),
    (
        "[paths(type == \"number\")]",
        r#"[[["badges","checkItems"],["badges","checkItemsChecked"],["badges","comments"],["pos"]]]"#,
    ),
    // jaq indexes an object with a number as null; jq fails.
    ("{} | .[0]", "[null]"),
];

#[test]
fn engine_matches_the_pinned_jq_fixtures() {
    let suite: Value = serde_json::from_str(include_str!("testdata/jq-cases.json")).unwrap();
    assert_eq!(suite["jq"], "jq-1.8.2");
    let cases = suite["cases"].as_array().unwrap();
    assert!(cases.len() >= 70);
    let mut failures = Vec::new();
    for case in cases {
        let filter = case["filter"].as_str().unwrap();
        let input = &suite["inputs"][case["input"].as_str().unwrap()];
        let actual = engine::evaluate(filter, input);
        if let Some((_, expected)) = KNOWN_DIFFERENCES.iter().find(|(f, _)| *f == filter) {
            let expected: Value = serde_json::from_str(expected).unwrap();
            assert_eq!(actual, Ok(expected.as_array().unwrap().clone()), "{filter}");
            continue;
        }
        let matches = match (&actual, case.get("outputs")) {
            (Ok(outputs), Some(Value::Array(expected))) => same(
                &Value::Array(outputs.clone()),
                &Value::Array(expected.clone()),
            ),
            (Err(_), None) => case["error"] == true,
            _ => false,
        };
        if !matches {
            failures.push(format!("{filter}: jq {case}, jaq {actual:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn one_output_is_unwrapped_and_others_are_arrays() {
    assert_eq!(collect(vec![json!({"a": 1})]), json!({"a": 1}));
    assert_eq!(collect(vec![json!([1])]), json!([1]));
    assert_eq!(collect(vec![json!(1), json!(2)]), json!([1, 2]));
    assert_eq!(collect(vec![]), json!([]));
    assert_eq!(collect(vec![json!(null)]), json!(null));
}

#[test]
fn syntax_errors_and_unknown_names_exit_2() {
    for filter in [".[", "{a:}", "map(", "nosuchfilter", "$undefined", "1 +"] {
        let error = Query::compile(filter).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Usage, "{filter}");
        assert!(error.to_string().starts_with("invalid query: "), "{error}");
    }
}

#[test]
fn filters_cannot_reach_outside_the_result() {
    for filter in [
        "env",
        "env.HOME",
        "$ENV",
        "$ENV.PATH",
        "input",
        "inputs",
        "[inputs]",
        "input_filename",
        "halt",
        "halt_error",
        "halt_error(1)",
        "import \"mod\" as m; .",
        "include \"mod\"; .",
        "$__prog_args",
    ] {
        let error = Query::compile(filter).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Usage, "{filter}");
    }
}

#[test]
fn evaluation_errors_are_reported_as_text() {
    let error = engine::evaluate("error(\"stop here\")", &json!(null)).unwrap_err();
    assert_eq!(error, "stop here");
    let error = engine::evaluate(".a.b", &json!({"a": "x"})).unwrap_err();
    assert!(error.contains("cannot index"), "{error}");
}

#[test]
fn special_numbers_are_written_as_jq_writes_them() {
    let outputs = engine::evaluate("nan, infinite, -infinite, 1e1000", &json!(null)).unwrap();
    assert_eq!(outputs[0], json!(null));
    assert_eq!(outputs[1], json!(f64::MAX));
    assert_eq!(outputs[2], json!(f64::MIN));
    assert_eq!(outputs[3], json!(f64::MAX));
}

#[test]
fn options_select_inline_file_or_stdin_filters() {
    let mut no_stdin = Cursor::new(Vec::new());
    assert!(
        Query::from_options(None, None, &mut no_stdin)
            .unwrap()
            .is_none()
    );

    let inline = Query::from_options(Some(".a"), None, &mut no_stdin).unwrap();
    assert_eq!(inline.unwrap().source(), ".a");

    let mut stdin = Cursor::new(b".b | length\n".to_vec());
    let from_stdin = Query::from_options(None, Some("-"), &mut stdin).unwrap();
    assert_eq!(from_stdin.unwrap().source(), ".b | length\n");

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("filter.jq");
    std::fs::write(&path, "map(.id)").unwrap();
    let from_file = Query::from_options(None, Some(path.to_str().unwrap()), &mut no_stdin).unwrap();
    assert_eq!(from_file.unwrap().source(), "map(.id)");

    let missing = dir.path().join("missing.jq");
    let error =
        Query::from_options(None, Some(missing.to_str().unwrap()), &mut no_stdin).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Local);

    std::fs::write(&path, "map(").unwrap();
    let error = Query::from_options(None, Some(path.to_str().unwrap()), &mut no_stdin).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Usage);
}

#[test]
fn only_a_real_worker_invocation_is_recognized() {
    let args = |list: &[&str]| -> Vec<std::ffi::OsString> {
        list.iter().map(std::ffi::OsString::from).collect()
    };
    // The test process does not have the worker environment variable.
    assert!(!is_worker(&args(&["trello", WORKER_ARG])));
    assert!(!is_worker(&args(&["trello"])));
    assert!(!is_worker(&args(&["trello", WORKER_ARG, "extra"])));
}
