use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context, anyhow, bail};
use serde_json::{Map, Value};

use crate::discovery;

const BOOTSTRAP: &str = include_str!("../../template/.mccode/Bootstrap.java");
const LOCK: &str = include_str!("../../template/.mccode/mccode.lock");
const MCP_JSON: &str = include_str!("../../template/.mcp.json");
const SKILL_E2E: &str = include_str!("../../template/.claude/skills/mccode-e2e/SKILL.md");
const SKILL_SCRIPT: &str = include_str!("../../template/.claude/skills/mccode-script/SKILL.md");
const SKILL_DEBUG: &str = include_str!("../../template/.claude/skills/mccode-debug/SKILL.md");
const SMOKE: &str = include_str!("../../.mccode/e2e/smoke.yaml");
const AGENTS_SECTION: &str = include_str!("../../template/AGENTS.e2e.md");

const BOOTSTRAP_PATH: &str = ".mccode/Bootstrap.java";
const LOCK_PATH: &str = ".mccode/mccode.lock";
const SKILL_E2E_PATH: &str = ".claude/skills/mccode-e2e/SKILL.md";
const SKILL_SCRIPT_PATH: &str = ".claude/skills/mccode-script/SKILL.md";
const SKILL_DEBUG_PATH: &str = ".claude/skills/mccode-debug/SKILL.md";
const SMOKE_PATH: &str = ".mccode/e2e/smoke.yaml";
const MCP_JSON_PATH: &str = ".mcp.json";
const AGENTS_PATH: &str = "AGENTS.md";
const MCP_SERVER: &str = "mccode";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Created,
    Updated,
    Skipped,
}

impl Outcome {
    fn label(self) -> &'static str {
        match self {
            Outcome::Created => "created",
            Outcome::Updated => "updated",
            Outcome::Skipped => "skipped",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Done {
    outcome: Outcome,
    path: &'static str,
    note: Option<&'static str>,
}

impl Done {
    fn new(outcome: Outcome, path: &'static str) -> Self {
        Self { outcome, path, note: None }
    }

    fn skipped(path: &'static str, note: &'static str) -> Self {
        Self {
            outcome: Outcome::Skipped,
            path,
            note: Some(note),
        }
    }

    fn line(&self) -> String {
        match self.note {
            Some(note) => format!("{} {} ({note})", self.outcome.label(), self.path),
            None => format!("{} {}", self.outcome.label(), self.path),
        }
    }
}

pub fn run(force: bool) -> anyhow::Result<()> {
    let cwd = std::env::current_dir().context("failed to read the current directory")?;
    let root = discovery::find_project_root(&cwd).unwrap_or(cwd);
    let lock = release_lock().unwrap_or_else(|err| {
        eprintln!("warning: {err:#}; writing a lock without hashes, fill it from the release page");
        LOCK.to_owned()
    });
    for done in install(&root, &lock, force)? {
        println!("{}", done.line());
    }
    Ok(())
}

/// A binary cannot embed its own hash, so the lock with hashes comes from its release.
fn release_lock() -> anyhow::Result<String> {
    let version = env!("CARGO_PKG_VERSION");
    let repo = LOCK
        .lines()
        .find_map(|line| line.strip_prefix("repo="))
        .context("the embedded lock has no repo")?;
    let url = format!("https://github.com/{repo}/releases/download/v{version}/mccode.lock");
    let lock = ureq::get(&url)
        .call()
        .with_context(|| format!("failed to download {url}"))?
        .body_mut()
        .read_to_string()
        .with_context(|| format!("failed to read {url}"))?;
    check_lock(&lock, version)?;
    Ok(lock)
}

fn check_lock(lock: &str, version: &str) -> anyhow::Result<()> {
    if !lock.lines().any(|line| line.trim() == format!("version={version}")) {
        bail!("the release lock does not pin version {version}");
    }
    if !lock.lines().any(|line| line.starts_with("sha256.")) {
        bail!("the release lock has no sha256 lines");
    }
    Ok(())
}

fn install(root: &Path, lock: &str, force: bool) -> anyhow::Result<Vec<Done>> {
    let mut done = Vec::new();
    for (path, content) in [
        (BOOTSTRAP_PATH, BOOTSTRAP),
        (LOCK_PATH, lock),
        (SKILL_E2E_PATH, SKILL_E2E),
        (SKILL_SCRIPT_PATH, SKILL_SCRIPT),
        (SKILL_DEBUG_PATH, SKILL_DEBUG),
    ] {
        done.push(install_file(root, path, content, force)?);
    }
    done.push(install_smoke(root, force)?);
    done.push(install_mcp_json(root, force)?);
    done.push(install_agents(root)?);
    Ok(done)
}

fn install_file(root: &Path, rel: &'static str, content: &str, force: bool) -> anyhow::Result<Done> {
    let path = root.join(rel);
    match fs::read_to_string(&path) {
        Ok(existing) if existing == content => Ok(Done::skipped(rel, "identical")),
        Ok(_) if !force => Ok(Done::skipped(rel, "exists; pass --force to overwrite")),
        Ok(_) => {
            write(&path, content)?;
            Ok(Done::new(Outcome::Updated, rel))
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            write(&path, content)?;
            Ok(Done::new(Outcome::Created, rel))
        }
        Err(err) => Err(err).with_context(|| format!("failed to read {}", path.display())),
    }
}

fn install_smoke(root: &Path, force: bool) -> anyhow::Result<Done> {
    if holds_yaml(&root.join(".mccode").join("e2e")) {
        return Ok(Done::skipped(SMOKE_PATH, ".mccode/e2e/ already holds YAML scripts"));
    }
    install_file(root, SMOKE_PATH, SMOKE, force)
}

fn holds_yaml(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        if path.is_dir() {
            holds_yaml(&path)
        } else {
            path.extension().is_some_and(|extension| extension == "yaml")
        }
    })
}

fn mcp_entry() -> anyhow::Result<Value> {
    let template: Value = serde_json::from_str(MCP_JSON).context("the template .mcp.json is not valid JSON")?;
    template
        .get("mcpServers")
        .and_then(|servers| servers.get(MCP_SERVER))
        .cloned()
        .ok_or_else(|| anyhow!("the template .mcp.json has no mcpServers.{MCP_SERVER} entry"))
}

fn install_mcp_json(root: &Path, force: bool) -> anyhow::Result<Done> {
    let entry = mcp_entry()?;
    let path = root.join(MCP_JSON_PATH);
    let existing = match fs::read_to_string(&path) {
        Ok(existing) => existing,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            write(&path, MCP_JSON)?;
            return Ok(Done::new(Outcome::Created, MCP_JSON_PATH));
        }
        Err(err) => return Err(err).with_context(|| format!("failed to read {}", path.display())),
    };
    let mut json: Value = serde_json::from_str(&existing)
        .with_context(|| format!("{} is not valid JSON; fix it and run init again", path.display()))?;
    let object = json
        .as_object_mut()
        .ok_or_else(|| anyhow!("{} must hold a JSON object", path.display()))?;
    let servers = object
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| anyhow!("`mcpServers` in {} must be a JSON object", path.display()))?;
    match servers.get(MCP_SERVER) {
        Some(current) if *current == entry => return Ok(Done::skipped(MCP_JSON_PATH, "identical")),
        Some(_) if !force => return Ok(Done::skipped(MCP_JSON_PATH, "exists; pass --force to overwrite")),
        _ => {}
    }
    servers.insert(MCP_SERVER.to_owned(), entry);
    let mut content = serde_json::to_string_pretty(&json).context("failed to serialize .mcp.json")?;
    content.push('\n');
    write(&path, &content)?;
    Ok(Done::new(Outcome::Updated, MCP_JSON_PATH))
}

fn install_agents(root: &Path) -> anyhow::Result<Done> {
    let path = root.join(AGENTS_PATH);
    match fs::read_to_string(&path) {
        Ok(existing) if existing.contains(agents_heading()) => Ok(Done::skipped(AGENTS_PATH, "already has the section")),
        Ok(mut existing) => {
            if !existing.ends_with('\n') {
                existing.push('\n');
            }
            existing.push('\n');
            existing.push_str(AGENTS_SECTION);
            write(&path, &existing)?;
            Ok(Done::new(Outcome::Updated, AGENTS_PATH))
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            write(&path, AGENTS_SECTION)?;
            Ok(Done::new(Outcome::Created, AGENTS_PATH))
        }
        Err(err) => Err(err).with_context(|| format!("failed to read {}", path.display())),
    }
}

fn agents_heading() -> &'static str {
    AGENTS_SECTION.lines().find(|line| !line.trim().is_empty()).unwrap_or_default()
}

fn write(path: &Path, content: &str) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("failed to create {}", parent.display()))?;
    }
    fs::write(path, content).with_context(|| format!("failed to write {}", path.display()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_release_lock_must_pin_this_version_and_carry_hashes() {
        let good = "version=1.2.3\nrepo=a/b\nsha256.mccode-x=00\n";
        assert!(check_lock(good, "1.2.3").is_ok());
        assert!(check_lock(good, "1.2.4").is_err());
        assert!(check_lock("version=1.2.3\n# sha256.mccode-x=\n", "1.2.3").is_err());
        assert!(check_lock("<html>Not Found</html>", "1.2.3").is_err());
    }

    use super::*;
    use tempfile::TempDir;

    fn project() -> TempDir {
        tempfile::tempdir().expect("a temporary project")
    }

    fn read(root: &Path, rel: &str) -> String {
        fs::read_to_string(root.join(rel)).expect("the file should be readable")
    }

    #[test]
    fn a_fresh_project_gets_every_file() {
        let dir = project();

        let done = install(dir.path(), LOCK, false).unwrap();

        assert_eq!(
            done.iter().map(Done::line).collect::<Vec<_>>(),
            [
                format!("created {BOOTSTRAP_PATH}"),
                format!("created {LOCK_PATH}"),
                format!("created {SKILL_E2E_PATH}"),
                format!("created {SKILL_SCRIPT_PATH}"),
                format!("created {SKILL_DEBUG_PATH}"),
                format!("created {SMOKE_PATH}"),
                format!("created {MCP_JSON_PATH}"),
                format!("created {AGENTS_PATH}"),
            ]
        );
        assert_eq!(read(dir.path(), BOOTSTRAP_PATH), BOOTSTRAP);
        assert_eq!(read(dir.path(), LOCK_PATH), LOCK);
        assert_eq!(read(dir.path(), SKILL_E2E_PATH), SKILL_E2E);
        assert_eq!(read(dir.path(), SKILL_SCRIPT_PATH), SKILL_SCRIPT);
        assert_eq!(read(dir.path(), SKILL_DEBUG_PATH), SKILL_DEBUG);
        assert_eq!(read(dir.path(), SMOKE_PATH), SMOKE);
        assert_eq!(read(dir.path(), MCP_JSON_PATH), MCP_JSON);
        assert_eq!(read(dir.path(), AGENTS_PATH), AGENTS_SECTION);
    }

    #[test]
    fn a_second_run_changes_nothing() {
        let dir = project();
        install(dir.path(), LOCK, false).unwrap();

        let done = install(dir.path(), LOCK, false).unwrap();

        assert!(done.iter().all(|entry| entry.outcome == Outcome::Skipped), "{done:?}");
        assert_eq!(read(dir.path(), MCP_JSON_PATH), MCP_JSON);
        assert_eq!(read(dir.path(), AGENTS_PATH), AGENTS_SECTION);
    }

    #[test]
    fn an_existing_file_with_other_content_is_skipped_until_forced() {
        let dir = project();
        fs::create_dir_all(dir.path().join(".mccode")).unwrap();
        fs::write(dir.path().join(LOCK_PATH), "version=9.9.9\n").unwrap();

        let skipped = install_file(dir.path(), LOCK_PATH, LOCK, false).unwrap();

        assert_eq!(skipped.outcome, Outcome::Skipped);
        assert_eq!(read(dir.path(), LOCK_PATH), "version=9.9.9\n");

        let forced = install_file(dir.path(), LOCK_PATH, LOCK, true).unwrap();

        assert_eq!(forced.outcome, Outcome::Updated);
        assert_eq!(read(dir.path(), LOCK_PATH), LOCK);
    }

    #[test]
    fn a_merge_keeps_the_other_servers_and_keys() {
        let dir = project();
        fs::write(
            dir.path().join(MCP_JSON_PATH),
            r#"{
  "mcpServers": {
    "other": {"command": "other-server", "args": ["--flag"]}
  },
  "otherKey": {"kept": true}
}"#,
        )
        .unwrap();

        let done = install_mcp_json(dir.path(), false).unwrap();

        assert_eq!(done.outcome, Outcome::Updated);
        let json: Value = serde_json::from_str(&read(dir.path(), MCP_JSON_PATH)).unwrap();
        assert_eq!(json["mcpServers"]["other"]["command"], "other-server");
        assert_eq!(json["mcpServers"]["other"]["args"][0], "--flag");
        assert_eq!(json["otherKey"]["kept"], true);
        assert_eq!(json["mcpServers"][MCP_SERVER], mcp_entry().unwrap());
    }

    #[test]
    fn an_mcp_entry_of_the_project_is_kept_until_forced() {
        let dir = project();
        let own = r#"{"mcpServers":{"mccode":{"command":"java","args":["my/Bootstrap.java"]}}}"#;
        fs::write(dir.path().join(MCP_JSON_PATH), own).unwrap();

        let skipped = install_mcp_json(dir.path(), false).unwrap();

        assert_eq!(skipped.outcome, Outcome::Skipped);
        assert_eq!(read(dir.path(), MCP_JSON_PATH), own);

        let forced = install_mcp_json(dir.path(), true).unwrap();

        assert_eq!(forced.outcome, Outcome::Updated);
        let json: Value = serde_json::from_str(&read(dir.path(), MCP_JSON_PATH)).unwrap();
        assert_eq!(json["mcpServers"][MCP_SERVER], mcp_entry().unwrap());
    }

    #[test]
    fn an_invalid_mcp_json_is_an_error_and_is_left_alone() {
        let dir = project();
        fs::write(dir.path().join(MCP_JSON_PATH), "{ not json").unwrap();

        let err = install_mcp_json(dir.path(), false).unwrap_err().to_string();

        assert!(err.contains("is not valid JSON"), "{err}");
        assert_eq!(read(dir.path(), MCP_JSON_PATH), "{ not json");
    }

    #[test]
    fn the_agents_section_is_appended_once() {
        let dir = project();
        fs::write(dir.path().join(AGENTS_PATH), "# My mod\n\nBuild with `./gradlew build`.").unwrap();

        let first = install_agents(dir.path()).unwrap();

        assert_eq!(first.outcome, Outcome::Updated);
        let content = read(dir.path(), AGENTS_PATH);
        assert!(content.starts_with("# My mod\n\nBuild with `./gradlew build`.\n\n"), "{content}");
        assert!(content.ends_with(AGENTS_SECTION), "{content}");

        let second = install_agents(dir.path()).unwrap();

        assert_eq!(second.outcome, Outcome::Skipped);
        assert_eq!(read(dir.path(), AGENTS_PATH), content);
    }

    #[test]
    fn the_smoke_script_spares_a_project_with_scripts_of_its_own() {
        let dir = project();
        fs::create_dir_all(dir.path().join(".mccode/e2e/blocks")).unwrap();
        fs::write(dir.path().join(".mccode/e2e/blocks/portal.yaml"), "name: portal\n").unwrap();

        let done = install_smoke(dir.path(), true).unwrap();

        assert_eq!(done.outcome, Outcome::Skipped);
        assert!(!dir.path().join(SMOKE_PATH).exists());
    }

    #[test]
    fn the_embedded_templates_are_what_the_template_directory_holds() {
        assert_eq!(mcp_entry().unwrap()["command"], "java");
        assert!(agents_heading().starts_with("## "), "{}", agents_heading());
        assert!(AGENTS_SECTION.ends_with('\n'));
        assert!(SMOKE.starts_with("name: smoke\n"));
    }
}
