use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::Context;
use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};

use crate::model::{InstanceRecord, Side};
use crate::paths;

fn dir() -> PathBuf {
    paths::cache_dir().join("instances")
}

fn record_path(dir: &Path, project_root: &Path, id: &str) -> PathBuf {
    dir.join(format!("{}-{id}.json", paths::project_key(project_root)))
}

fn side_prefix(side: Side) -> &'static str {
    match side {
        Side::Client => "client",
        Side::Server => "server",
    }
}

pub fn save(rec: &InstanceRecord) -> anyhow::Result<()> {
    save_in(&dir(), rec)
}

fn save_in(dir: &Path, rec: &InstanceRecord) -> anyhow::Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("failed to create {}", dir.display()))?;
    let path = record_path(dir, &rec.project_root, &rec.id);
    let json = serde_json::to_string_pretty(rec).context("failed to serialize the instance record")?;
    fs::write(&path, json).with_context(|| format!("failed to write {}", path.display()))
}

pub fn remove(rec: &InstanceRecord) -> anyhow::Result<()> {
    remove_in(&dir(), rec)
}

fn remove_in(dir: &Path, rec: &InstanceRecord) -> anyhow::Result<()> {
    let path = record_path(dir, &rec.project_root, &rec.id);
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("failed to remove {}", path.display())),
    }
}

pub fn list(project: Option<&Path>) -> Vec<InstanceRecord> {
    list_in(&dir(), project)
}

fn list_in(dir: &Path, project: Option<&Path>) -> Vec<InstanceRecord> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let wanted = project.map(paths::project_key);
    let mut records: Vec<InstanceRecord> = entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|entry| fs::read_to_string(entry.path()).ok())
        .filter_map(|json| serde_json::from_str::<InstanceRecord>(&json).ok())
        .filter(|rec| wanted.as_ref().is_none_or(|key| *key == paths::project_key(&rec.project_root)))
        .collect();
    records.sort_by(|a, b| a.started_at.cmp(&b.started_at).then_with(|| a.id.cmp(&b.id)));

    let pids: Vec<u32> = records.iter().map(|rec| rec.pid).collect();
    let system = probe(&pids);
    records.retain(|rec| {
        let alive = system.as_ref().is_none_or(|system| alive_in(system, rec.pid));
        if !alive {
            let _ = remove_in(dir, rec);
        }
        alive
    });
    records
}

pub fn get(project: &Path, id: &str) -> Option<InstanceRecord> {
    get_in(&dir(), project, id)
}

fn get_in(dir: &Path, project: &Path, id: &str) -> Option<InstanceRecord> {
    let json = fs::read_to_string(record_path(dir, project, id)).ok()?;
    serde_json::from_str(&json).ok()
}

pub fn next_id(project: &Path, side: Side) -> String {
    next_id_in(&dir(), project, side)
}

fn next_id_in(dir: &Path, project: &Path, side: Side) -> String {
    let prefix = side_prefix(side);
    let used: HashSet<u32> = list_in(dir, Some(project))
        .iter()
        .filter(|rec| rec.side == side)
        .filter_map(|rec| rec.id.strip_prefix(prefix)?.strip_prefix('-')?.parse().ok())
        .collect();
    let number = (1u32..).find(|number| !used.contains(number)).unwrap_or(1);
    format!("{prefix}-{number}")
}

/// Whether `pid` is a running process; an exited but unreaped one counts as dead.
#[cfg(unix)]
pub(crate) fn is_alive(pid: u32) -> bool {
    probe(&[pid]).is_none_or(|system| alive_in(&system, pid))
}

fn probe(pids: &[u32]) -> Option<System> {
    let mut system = System::new().ok()?;
    let pids: Vec<Pid> = pids.iter().copied().map(Pid::from_u32).collect();
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&pids), false, ProcessRefreshKind::nothing());
    Some(system)
}

fn alive_in(system: &System, pid: u32) -> bool {
    system
        .process(Pid::from_u32(pid))
        .is_some_and(|process| process.status() != ProcessStatus::Zombie)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEAD_PID: u32 = u32::MAX;

    fn record(project: &Path, id: &str, side: Side, pid: u32) -> InstanceRecord {
        InstanceRecord {
            id: id.to_string(),
            project_root: project.to_path_buf(),
            side,
            pid,
            port: 0,
            server_port: None,
            game_port: None,
            game_dir: PathBuf::new(),
            log_path: PathBuf::new(),
            headless: true,
            token: String::new(),
            started_at: 0,
        }
    }

    #[test]
    fn next_id_starts_at_one_and_skips_live_records() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let live = std::process::id();

        assert_eq!(next_id_in(dir.path(), &project, Side::Client), "client-1");
        assert_eq!(next_id_in(dir.path(), &project, Side::Server), "server-1");

        save_in(dir.path(), &record(&project, "client-1", Side::Client, live)).unwrap();
        save_in(dir.path(), &record(&project, "client-3", Side::Client, live)).unwrap();
        save_in(dir.path(), &record(&project, "server-1", Side::Server, live)).unwrap();

        assert_eq!(next_id_in(dir.path(), &project, Side::Client), "client-2");
        assert_eq!(next_id_in(dir.path(), &project, Side::Server), "server-2");
    }

    #[test]
    fn next_id_reuses_the_number_of_a_dead_record() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        save_in(dir.path(), &record(&project, "client-1", Side::Client, DEAD_PID)).unwrap();
        save_in(dir.path(), &record(&project, "client-2", Side::Client, std::process::id())).unwrap();

        assert_eq!(next_id_in(dir.path(), &project, Side::Client), "client-1");
        assert!(!record_path(dir.path(), &project, "client-1").exists());
    }

    #[test]
    fn list_keeps_live_records_of_the_project_only() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let other = dir.path().join("other");
        save_in(dir.path(), &record(&project, "server-1", Side::Server, std::process::id())).unwrap();
        save_in(dir.path(), &record(&project, "client-1", Side::Client, DEAD_PID)).unwrap();
        save_in(dir.path(), &record(&other, "client-1", Side::Client, std::process::id())).unwrap();

        let all = list_in(dir.path(), None);
        let mut ids: Vec<&str> = all.iter().map(|rec| rec.id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(ids, ["client-1", "server-1"]);
        assert!(all.iter().any(|rec| rec.project_root == other));

        let mine = list_in(dir.path(), Some(&project));
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].id, "server-1");
    }

    #[test]
    fn save_get_and_remove_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let rec = record(&project, "client-1", Side::Client, std::process::id());

        save_in(dir.path(), &rec).unwrap();
        assert_eq!(get_in(dir.path(), &project, "client-1").unwrap().id, "client-1");

        remove_in(dir.path(), &rec).unwrap();
        remove_in(dir.path(), &rec).unwrap();
        assert!(get_in(dir.path(), &project, "client-1").is_none());
    }
}
