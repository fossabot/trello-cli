//! Golden files for every output format.
//!
//! Each `testdata/<case>.json` input is rendered in every format and compared
//! byte for byte with `testdata/<case>.<format>`. Inputs named `plan-*` render
//! as dry-run plans; the rest render as results. `none` must render nothing,
//! so it has no golden file. Set `TRELLO_UPDATE_FIXTURES=1` to rewrite the
//! golden files after an intended change, then review the diff.

use std::fs;
use std::path::{Path, PathBuf};

use clap::ValueEnum;
use serde_json::Value;

use super::{DocumentKind, FormatSource, OutputFormat, OutputSelection, render};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/output/testdata")
}

pub(super) fn check() {
    let update = std::env::var_os("TRELLO_UPDATE_FIXTURES").is_some_and(|value| value == "1");
    let mut inputs: Vec<PathBuf> = fs::read_dir(testdata())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    inputs.sort();
    assert!(
        !inputs.is_empty(),
        "no fixtures in {}",
        testdata().display()
    );

    let mut mismatches = Vec::new();
    for input in &inputs {
        let stem = input.file_stem().unwrap().to_str().unwrap();
        let value: Value = serde_json::from_slice(&fs::read(input).unwrap()).unwrap();
        let kind = if stem.starts_with("plan-") {
            DocumentKind::DryRun
        } else {
            DocumentKind::Result
        };
        for &format in OutputFormat::value_variants() {
            let selection = OutputSelection {
                format,
                source: FormatSource::Explicit,
            };
            let actual = render(&value, kind, selection).unwrap();
            if format == OutputFormat::None {
                assert!(actual.is_empty(), "{stem}: none rendered output");
                continue;
            }
            let golden = input.with_extension(format.name());
            if update {
                fs::write(&golden, &actual).unwrap();
            } else if fs::read(&golden).ok().as_deref() != Some(actual.as_slice()) {
                mismatches.push(format!(
                    "{}:\n{}",
                    golden.display(),
                    String::from_utf8_lossy(&actual)
                ));
            }
        }
    }
    assert!(
        mismatches.is_empty(),
        "rendered output differs from the golden files (TRELLO_UPDATE_FIXTURES=1 rewrites them):\n\n{}",
        mismatches.join("\n")
    );
}
