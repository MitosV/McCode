use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One Gradle `run*` JavaExec task as printed by `resources/dump-runs.gradle`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunConfig {
    /// Gradle project path, e.g. `:` or `:client`.
    pub project: String,
    pub task: String,
    /// Absolute path of the java executable the task would use.
    pub java: String,
    pub main: String,
    pub jvm_args: Vec<String>,
    pub args: Vec<String>,
    pub working_dir: PathBuf,
    pub classpath: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Client,
    Server,
}

/// Persisted per running game so any mccode session can find, inspect and stop it.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct InstanceRecord {
    /// Unique per project, e.g. `client-1`.
    pub id: String,
    pub project_root: PathBuf,
    pub side: Side,
    pub pid: u32,
    /// Bridge port on 127.0.0.1.
    pub port: u16,
    /// Bridge port of the integrated server a client also hosts; `None` for a dedicated server.
    #[serde(default)]
    pub server_port: Option<u16>,
    /// Port a dedicated server listens on for players; `None` for a client.
    #[serde(default)]
    pub game_port: Option<u16>,
    pub game_dir: PathBuf,
    pub log_path: PathBuf,
    pub headless: bool,
    /// Handshake token of the bridge; kept in the record file and never shown in tool or CLI output.
    #[serde(default)]
    pub token: String,
    /// Unix seconds.
    pub started_at: u64,
}
