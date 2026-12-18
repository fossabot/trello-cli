use super::*;
use crate::error::ExitStatus;

const AGENTS: [Agent; 3] = [Agent::ClaudeCode, Agent::Codex, Agent::Copilot];

#[test]
fn destinations_follow_each_agents_personal_skills_directory() {
    let home = Path::new("/home/u");
    assert_eq!(
        Agent::ClaudeCode.destination(home),
        Path::new("/home/u/.claude/skills/trello/SKILL.md")
    );
    assert_eq!(
        Agent::Codex.destination(home),
        Path::new("/home/u/.agents/skills/trello/SKILL.md")
    );
    assert_eq!(
        Agent::Copilot.destination(home),
        Path::new("/home/u/.copilot/skills/trello/SKILL.md")
    );
    let names: Vec<&str> = AGENTS.iter().map(|agent| agent.name()).collect();
    assert_eq!(names, ["claude-code", "codex", "copilot"]);
    for agent in AGENTS {
        let value = agent.to_possible_value().unwrap();
        assert_eq!(value.get_name(), agent.name());
    }
}

#[test]
fn the_bundled_skill_has_frontmatter_and_covers_the_workflows() {
    let frontmatter = SKILL
        .strip_prefix("---\n")
        .and_then(|rest| rest.split_once("\n---\n"))
        .map(|(front, _)| front)
        .expect("YAML frontmatter");
    assert!(frontmatter.lines().any(|line| line == "name: trello"));
    assert!(
        frontmatter
            .lines()
            .any(|line| line.starts_with("description: "))
    );
    for topic in ["--help", "-o json", "--query", "--dry-run"] {
        assert!(SKILL.contains(topic), "the skill covers {topic}");
    }
}

#[test]
fn installs_then_reports_unchanged_without_rewriting() {
    for agent in AGENTS {
        let home = tempfile::tempdir().unwrap();
        let first = install(agent, home.path()).unwrap();
        let path = agent.destination(home.path());
        assert_eq!(
            first,
            Installed {
                agent: agent.name().to_owned(),
                destination: path.display().to_string(),
                status: InstallStatus::Installed,
            }
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), SKILL);
        let written = std::fs::metadata(&path).unwrap().modified().unwrap();

        let again = install(agent, home.path()).unwrap();
        assert_eq!(again.status, InstallStatus::Unchanged);
        let after = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(written, after, "{agent:?} was rewritten");
        // Only the skill file, with no staging files left behind.
        let entries: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, ["SKILL.md"]);
    }
}

#[test]
fn different_content_is_a_conflict_that_keeps_the_file() {
    for agent in AGENTS {
        let home = tempfile::tempdir().unwrap();
        let path = agent.destination(home.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "my own skill").unwrap();

        let error = install(agent, home.path()).unwrap_err();
        assert_eq!(error.status(), ExitStatus::Local);
        assert!(error.to_string().contains("different content"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "my own skill");
        assert_eq!(plan(agent, home.path()).status, PlanStatus::Conflict);
    }
}

#[test]
fn a_directory_at_the_destination_is_a_conflict() {
    let home = tempfile::tempdir().unwrap();
    let path = Agent::Codex.destination(home.path());
    std::fs::create_dir_all(&path).unwrap();
    let error = install(Agent::Codex, home.path()).unwrap_err();
    assert_eq!(error.status(), ExitStatus::Local);
    assert!(path.is_dir());
    assert_eq!(plan(Agent::Codex, home.path()).status, PlanStatus::Conflict);
}

#[test]
fn plans_report_create_reuse_and_conflict_without_writing() {
    let home = tempfile::tempdir().unwrap();
    let agent = Agent::ClaudeCode;
    let path = agent.destination(home.path());

    let create = plan(agent, home.path());
    assert_eq!(create.status, PlanStatus::Create);
    assert_eq!(create.kind, PlanKind::Skill);
    assert_eq!(create.command, "skill install");
    assert_eq!(create.agent, "claude-code");
    assert_eq!(create.destination, path.display().to_string());
    assert!(
        create.steps[0].starts_with("Create the directory"),
        "{:?}",
        create.steps
    );
    assert!(std::fs::read_dir(home.path()).unwrap().next().is_none());

    install(agent, home.path()).unwrap();
    assert_eq!(plan(agent, home.path()).status, PlanStatus::Reuse);

    std::fs::write(&path, "changed").unwrap();
    let conflict = plan(agent, home.path());
    assert_eq!(conflict.status, PlanStatus::Conflict);
    assert!(conflict.steps[0].contains("exit 1"), "{:?}", conflict.steps);
}

#[test]
fn plans_serialize_with_the_skill_schema() {
    let home = tempfile::tempdir().unwrap();
    let value = serde_json::to_value(plan(Agent::Copilot, home.path())).unwrap();
    let keys: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "agent",
            "command",
            "destination",
            "dry_run",
            "kind",
            "status",
            "steps"
        ]
    );
    assert_eq!(value["kind"], "skill");
    assert_eq!(value["status"], "create");
    assert_eq!(value["dry_run"], true);
}
