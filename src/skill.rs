//! `trello skill install <agent>`: install the bundled Trello skill for one
//! coding agent (SPECIFICATION.md, "Optional agent skills").
//!
//! - The skill is compiled into the binary and written only on explicit
//!   invocation, offline and without credentials.
//! - The destination is under the user's home directory, which tests
//!   override with `HOME` or `USERPROFILE`.
//! - Identical content is left alone. Different content is a conflict: exit
//!   1 and keep the file. A new file is staged in its directory and
//!   published with a rename that never overwrites, so a file that appears
//!   meanwhile is also a conflict.
//! - A dry-run reports `create`, `reuse`, or `conflict` and writes nothing.

use std::io::Write;
use std::path::{Path, PathBuf};

use clap::ValueEnum;
use serde::Serialize;

use crate::error::{CliError, Result};
use crate::plan::PlanKind;

/// The bundled skill.
pub const SKILL: &str = include_str!("../skills/trello/SKILL.md");

/// The agents a skill can be installed for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Agent {
    /// Claude Code: ~/.claude/skills/trello/SKILL.md
    ClaudeCode,
    /// Codex: ~/.agents/skills/trello/SKILL.md
    Codex,
    /// GitHub Copilot: ~/.copilot/skills/trello/SKILL.md
    Copilot,
}

impl Agent {
    pub fn name(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "claude-code",
            Agent::Codex => "codex",
            Agent::Copilot => "copilot",
        }
    }

    /// The agent's personal skills directory, relative to the home directory.
    fn skills_dir(self) -> &'static str {
        match self {
            Agent::ClaudeCode => ".claude",
            Agent::Codex => ".agents",
            Agent::Copilot => ".copilot",
        }
    }

    /// Where the skill goes under `home`.
    pub fn destination(self, home: &Path) -> PathBuf {
        home.join(self.skills_dir())
            .join("skills")
            .join("trello")
            .join("SKILL.md")
    }
}

/// The result of an installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Installed {
    pub agent: String,
    pub destination: String,
    pub status: InstallStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallStatus {
    Installed,
    Unchanged,
}

/// The dry-run plan of an installation.
#[derive(Debug, Serialize)]
pub struct SkillPlan {
    pub dry_run: bool,
    pub kind: PlanKind,
    pub command: String,
    pub steps: Vec<String>,
    pub agent: String,
    pub destination: String,
    pub status: PlanStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanStatus {
    Create,
    Reuse,
    Conflict,
}

/// What is at the destination now.
#[derive(Debug, PartialEq, Eq)]
enum Existing {
    Absent,
    /// A file with the bundled content.
    Same,
    /// Anything else: other content, a directory, or an unreadable entry.
    Different(String),
}

fn inspect(path: &Path) -> Existing {
    if path.symlink_metadata().is_err() {
        return Existing::Absent;
    }
    if path.is_dir() {
        return Existing::Different("it is a directory".to_owned());
    }
    match std::fs::read(path) {
        Ok(bytes) if bytes == SKILL.as_bytes() => Existing::Same,
        Ok(_) => Existing::Different("it has different content".to_owned()),
        Err(error) => Existing::Different(format!("it cannot be read: {error}")),
    }
}

fn conflict(path: &Path, reason: &str) -> CliError {
    CliError::local(format!(
        "cannot install the skill at {}: {reason}",
        path.display()
    ))
    .with_note("the existing file was kept; move or remove it, then run the command again")
}

/// Install the skill for `agent` under `home`.
pub fn install(agent: Agent, home: &Path) -> Result<Installed> {
    let path = agent.destination(home);
    let result = |status| Installed {
        agent: agent.name().to_owned(),
        destination: path.display().to_string(),
        status,
    };
    match inspect(&path) {
        Existing::Same => return Ok(result(InstallStatus::Unchanged)),
        Existing::Different(reason) => return Err(conflict(&path, &reason)),
        Existing::Absent => {}
    }
    let parent = path.parent().expect("the destination has a parent");
    let write_error = |error: std::io::Error| {
        CliError::local(format!("cannot install the skill at {}", path.display()))
            .with_source(error)
    };
    std::fs::create_dir_all(parent).map_err(write_error)?;
    let mut staged = tempfile::Builder::new()
        .prefix(".trello-skill-")
        .tempfile_in(parent)
        .map_err(write_error)?;
    staged
        .write_all(SKILL.as_bytes())
        .and_then(|()| staged.as_file().sync_all())
        .map_err(write_error)?;
    match staged.persist_noclobber(&path) {
        Ok(_) => Ok(result(InstallStatus::Installed)),
        // Something appeared at the destination meanwhile.
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            match inspect(&path) {
                Existing::Same => Ok(result(InstallStatus::Unchanged)),
                Existing::Different(reason) => Err(conflict(&path, &reason)),
                Existing::Absent => Err(write_error(error.error)),
            }
        }
        Err(error) => Err(write_error(error.error)),
    }
}

/// What installing the skill for `agent` under `home` would do. Reads the
/// destination if it exists and writes nothing.
pub fn plan(agent: Agent, home: &Path) -> SkillPlan {
    let path = agent.destination(home);
    let shown = path.display().to_string();
    let mut steps = Vec::new();
    let status = match inspect(&path) {
        Existing::Absent => {
            let parent = path.parent().expect("the destination has a parent");
            if !parent.is_dir() {
                steps.push(format!("Create the directory {}", parent.display()));
            }
            steps.push(format!(
                "Write the bundled Trello skill ({} bytes) to {shown}",
                SKILL.len()
            ));
            PlanStatus::Create
        }
        Existing::Same => {
            steps.push(format!(
                "Leave {shown} unchanged: it already has the bundled skill"
            ));
            PlanStatus::Reuse
        }
        Existing::Different(reason) => {
            steps.push(format!("Stop with exit 1 and keep {shown}: {reason}"));
            PlanStatus::Conflict
        }
    };
    SkillPlan {
        dry_run: true,
        kind: PlanKind::Skill,
        command: "skill install".to_owned(),
        steps,
        agent: agent.name().to_owned(),
        destination: shown,
        status,
    }
}

#[cfg(test)]
#[path = "skill_tests.rs"]
mod tests;
