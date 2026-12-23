//! Repository tasks.
//!
//! ```sh
//! cargo xtask inventory generate          # rewrite inventory/routes.json
//! cargo xtask inventory check             # fail on drift, gaps, or collisions
//! cargo xtask inventory coverage [--json] [--require-implemented]
//! ```

mod generate;
mod naming;
mod overrides;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde::Serialize;
use trello_wrapper::inventory::{self, Inventory, Origin};

use crate::generate::{Generated, generate, group_counts, render};
use crate::overrides::Overrides;

const OVERRIDES: &str = "inventory/overrides.toml";
const ROUTES: &str = "inventory/routes.json";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["inventory", "generate"] => generate_command(),
        ["inventory", "check"] => check_command(),
        ["inventory", "coverage", options @ ..] => coverage_command(options),
        _ => Err(format!(
            "usage: cargo xtask inventory <generate|check|coverage [--json] [--require-implemented]>\ngot: {args:?}"
        )),
    };
    match result {
        Ok(code) => code,
        Err(message) => {
            eprintln!("xtask: {message}");
            ExitCode::FAILURE
        }
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default()
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|error| format!("cannot read {}: {error}", path.display()))
}

/// Read the overrides and the pinned source they name.
fn load_inputs(root: &Path) -> Result<(Overrides, Vec<u8>), String> {
    let overrides_text = String::from_utf8(read(&root.join(OVERRIDES))?)
        .map_err(|_| format!("{OVERRIDES} is not UTF-8"))?;
    let overrides: Overrides =
        toml::from_str(&overrides_text).map_err(|error| format!("{OVERRIDES}: {error}"))?;
    let source = read(&root.join(&overrides.source.file))?;
    Ok((overrides, source))
}

/// Generate the inventory from the files in `root`.
fn load(root: &Path) -> Result<Generated, String> {
    let (overrides, source) = load_inputs(root)?;
    generate(&source, &overrides)
}

fn generate_command() -> Result<ExitCode, String> {
    let root = root();
    let generated = load(&root)?;
    let path = root.join(ROUTES);
    fs::write(&path, render(&generated.inventory))
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    println!(
        "wrote {ROUTES}: {} commands from {} operations",
        generated.inventory.routes.len(),
        generated.inventory.source.operations
    );
    let problems = all_problems(&generated);
    print_problems(&problems);
    Ok(if problems.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn check_command() -> Result<ExitCode, String> {
    let root = root();
    let generated = load(&root)?;
    let mut problems = all_problems(&generated);
    let committed = String::from_utf8(read(&root.join(ROUTES))?).unwrap_or_default();
    if committed != render(&generated.inventory) {
        problems.push(format!(
            "{ROUTES} is out of date; run `cargo xtask inventory generate` and review the diff"
        ));
    }
    print_problems(&problems);
    if problems.is_empty() {
        println!(
            "inventory ok: {} commands, {} source operations, no gaps or collisions",
            generated.inventory.routes.len(),
            generated.inventory.source.operations
        );
        Ok(ExitCode::SUCCESS)
    } else {
        Ok(ExitCode::FAILURE)
    }
}

/// Generation problems, unmapped operations, validation problems, and stale
/// entries in the implemented list.
fn all_problems(generated: &Generated) -> Vec<String> {
    let mut problems = generated.problems.clone();
    for operation in unmapped(generated) {
        problems.push(format!("operation {operation:?} has no command"));
    }
    problems.extend(
        inventory::validate(&generated.inventory)
            .iter()
            .map(ToString::to_string),
    );
    let commands: BTreeSet<&str> = generated
        .inventory
        .routes
        .iter()
        .map(|r| r.command.as_str())
        .collect();
    for command in inventory::IMPLEMENTED {
        if !commands.contains(command) {
            problems.push(format!("IMPLEMENTED lists unknown command {command:?}"));
        }
    }
    problems
}

fn unmapped(generated: &Generated) -> Vec<&str> {
    let mapped: BTreeSet<&str> = generated
        .inventory
        .routes
        .iter()
        .map(|r| r.operation_id.as_str())
        .collect();
    generated
        .source_operations
        .iter()
        .map(String::as_str)
        .filter(|op| !mapped.contains(op))
        .collect()
}

fn print_problems(problems: &[String]) {
    for problem in problems {
        eprintln!("problem: {problem}");
    }
}

#[derive(Debug, Serialize)]
struct Coverage {
    source_sha256: String,
    source_operations: usize,
    reference_operations: usize,
    mapped_operations: usize,
    unmapped_operations: Vec<String>,
    commands: usize,
    implemented_commands: usize,
    unimplemented_commands: usize,
    deprecated_commands: usize,
    paginated_commands: usize,
    download_commands: usize,
    oauth2_documented_commands: usize,
    problems: Vec<String>,
    groups: BTreeMap<String, GroupCoverage>,
}

#[derive(Debug, Serialize)]
struct GroupCoverage {
    commands: usize,
    implemented: usize,
}

fn coverage(generated: &Generated) -> Coverage {
    let inventory: &Inventory = &generated.inventory;
    let implemented: BTreeSet<&str> = inventory::IMPLEMENTED.iter().copied().collect();
    let count = |predicate: &dyn Fn(&inventory::Route) -> bool| {
        inventory.routes.iter().filter(|r| predicate(r)).count()
    };
    let mapped: BTreeSet<&str> = inventory
        .routes
        .iter()
        .filter(|r| r.origin == Origin::Openapi)
        .map(|r| r.operation_id.as_str())
        .collect();
    let reference: BTreeSet<&str> = inventory
        .routes
        .iter()
        .filter(|r| r.origin == Origin::Reference)
        .map(|r| r.operation_id.as_str())
        .collect();
    let implemented_commands = count(&|r| implemented.contains(r.command.as_str()));
    Coverage {
        source_sha256: inventory.source.sha256.clone(),
        source_operations: inventory.source.operations,
        reference_operations: reference.len(),
        mapped_operations: mapped.len(),
        unmapped_operations: unmapped(generated).into_iter().map(str::to_owned).collect(),
        commands: inventory.routes.len(),
        implemented_commands,
        unimplemented_commands: inventory.routes.len() - implemented_commands,
        deprecated_commands: count(&|r| r.deprecated),
        paginated_commands: count(&|r| r.pagination.is_some()),
        download_commands: count(&|r| r.response.kind == inventory::ResponseKind::Binary),
        oauth2_documented_commands: count(&|r| r.auth.oauth2_scopes.is_some()),
        problems: all_problems(generated),
        groups: group_counts(inventory)
            .into_iter()
            .map(|(group, (commands, implemented))| {
                (
                    group,
                    GroupCoverage {
                        commands,
                        implemented,
                    },
                )
            })
            .collect(),
    }
}

fn coverage_command(options: &[&str]) -> Result<ExitCode, String> {
    let mut json = false;
    let mut require_implemented = false;
    for option in options {
        match *option {
            "--json" => json = true,
            "--require-implemented" => require_implemented = true,
            other => return Err(format!("unknown coverage option {other:?}")),
        }
    }
    let report = coverage(&load(&root())?);
    if json {
        let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        println!("{text}");
    } else {
        print_coverage(&report);
    }
    let gaps = !report.problems.is_empty() || !report.unmapped_operations.is_empty();
    let incomplete = require_implemented && report.unimplemented_commands > 0;
    Ok(if gaps || incomplete {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

fn print_coverage(report: &Coverage) {
    println!("REST inventory coverage");
    println!("  source sha256            {}", report.source_sha256);
    println!("  source operations        {}", report.source_operations);
    println!("  reference-only entries   {}", report.reference_operations);
    println!(
        "  mapped operations        {} / {}",
        report.mapped_operations, report.source_operations
    );
    println!(
        "  unmapped operations      {}",
        report.unmapped_operations.len()
    );
    println!("  commands                 {}", report.commands);
    println!(
        "  implemented commands     {} / {}",
        report.implemented_commands, report.commands
    );
    println!("  deprecated commands      {}", report.deprecated_commands);
    println!("  paginated commands       {}", report.paginated_commands);
    println!("  download commands        {}", report.download_commands);
    println!(
        "  OAuth 2.0 documented     {} (API key + token documented on all)",
        report.oauth2_documented_commands
    );
    println!("  collisions and problems  {}", report.problems.len());
    println!();
    println!("  {:<16} {:>8} {:>12}", "group", "commands", "implemented");
    for (group, counts) in &report.groups {
        println!(
            "  {:<16} {:>8} {:>12}",
            group, counts.commands, counts.implemented
        );
    }
    for operation in &report.unmapped_operations {
        println!("unmapped: {operation}");
    }
    for problem in &report.problems {
        println!("problem: {problem}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committed_inventory_is_current_and_complete() {
        let generated = load(&root()).unwrap();
        let problems = all_problems(&generated);
        assert!(problems.is_empty(), "{problems:#?}");
        let committed = fs::read_to_string(root().join(ROUTES)).unwrap();
        assert!(
            committed == render(&generated.inventory),
            "{ROUTES} is out of date; run `cargo xtask inventory generate`"
        );
    }

    fn problems_with(change: impl FnOnce(&mut Overrides, &mut Vec<u8>)) -> Vec<String> {
        let (mut overrides, mut source) = load_inputs(&root()).unwrap();
        change(&mut overrides, &mut source);
        all_problems(&generate(&source, &overrides).unwrap())
    }

    fn assert_reports(problems: &[String], needle: &str) {
        assert!(
            problems.iter().any(|p| p.contains(needle)),
            "expected a problem containing {needle:?}, got {problems:#?}"
        );
    }

    #[test]
    fn stale_overrides_are_reported() {
        let problems = problems_with(|overrides, _| {
            overrides
                .commands
                .insert("no-such-operation".into(), "boards nothing".into());
        });
        assert_reports(&problems, "commands.no-such-operation");
    }

    #[test]
    fn changed_source_is_reported() {
        let problems = problems_with(|_, source| source.push(b'\n'));
        assert_reports(&problems, "review the new export and update the pin");
    }

    #[test]
    fn unresolved_flag_collision_is_reported() {
        let problems = problems_with(|overrides, _| {
            overrides.flags.remove("get-search");
        });
        assert_reports(&problems, "search all: flag --query");
    }

    #[test]
    fn command_collision_is_reported() {
        let problems = problems_with(|overrides, _| {
            overrides.commands.remove("put-boards-id-members");
            overrides.commands.remove("put-boards-id-members-idmember");
        });
        assert_reports(
            &problems,
            "boards members update: command is assigned to 2 routes",
        );
    }

    #[test]
    fn alias_for_unknown_parameter_is_reported() {
        let problems = problems_with(|overrides, _| {
            overrides
                .aliases
                .entry("post-cards".into())
                .or_default()
                .insert("noSuchParam".into(), vec!["x".into()]);
        });
        assert_reports(
            &problems,
            "aliases.post-cards: no parameter \"noSuchParam\"",
        );
    }

    #[test]
    fn every_source_operation_is_mapped() {
        let generated = load(&root()).unwrap();
        assert!(unmapped(&generated).is_empty());
        let report = coverage(&generated);
        assert_eq!(report.mapped_operations, report.source_operations);
    }
}
