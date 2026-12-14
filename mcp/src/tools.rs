use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, anyhow};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rmcp::handler::server::tool::ToolRouter;
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::model::{
    CallToolResult, ContentBlock, Implementation, ProgressNotificationParam, ProgressToken, ServerCapabilities, ServerConfig,
};
#[allow(deprecated)]
use rmcp::model::{LoggingLevel, LoggingMessageNotificationParam};
use rmcp::service::RequestContext;
use rmcp::{Peer, RoleServer, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::bridge::{self, Endpoint, Pool, Target};
use crate::account;
use crate::bridge_jar;
use crate::discovery;
use crate::doctor::Check;
use crate::instances;
use crate::launcher::{self, LaunchOptions};
use crate::model::{InstanceRecord, Side};
use crate::testrun::{self, StepResult, TestResult};

pub const DEFAULT_LOG_LINES: usize = 60;
pub const MAX_LOG_LINES: usize = 500;
pub const NO_PROJECT: &str = "not inside a Gradle project; start the agent in the mod folder or set MCCODE_PROJECT";

const INSTRUCTIONS: &str = "End-to-end testing of the Minecraft mod project in the current directory: launch headless clients and servers, then list, stop and read the logs of the instances. Instances outlive this session, so stop the ones you started. The in-game tools drive a running instance through its bridge: run server commands, read the client and player state, press keys, look around, type, chat, wait for ticks and take screenshots. Call `ops` to see every op a bridge answers, `call` for anything without a tool of its own. `run_test` runs a YAML end-to-end script from a file or from a string and reports every step as it finishes.";

pub struct McCode {
    tool_router: ToolRouter<Self>,
    bridge: Pool,
}

impl McCode {
    pub fn new() -> Self {
        Self {
            tool_router: Self::tool_router(),
            bridge: Pool::default(),
        }
    }
}

impl Default for McCode {
    fn default() -> Self {
        Self::new()
    }
}

#[tool_router]
impl McCode {
    /// List the Gradle run tasks of the project: project path, task name and main class, without classpaths.
    #[tool(name = "runs")]
    async fn runs(&self) -> Result<Json<RunsOutput>, CallToolResult> {
        list_runs().await.map(Json).map_err(tool_error)
    }

    /// Start a Minecraft client or server of the project and wait until its bridge answers.
    #[tool(name = "launch")]
    async fn launch(&self, Parameters(args): Parameters<LaunchArgs>) -> Result<Json<LaunchOutput>, CallToolResult> {
        let extras = LaunchExtras { address: args.address, mods_dir: args.mods_dir, online: args.online };
        launch_instance(args.side, args.headless, args.join.as_deref(), &extras)
            .await
            .map(Json)
            .map_err(tool_error)
    }

    /// List the running instances of this project, or of every project with all=true.
    #[tool(name = "instances")]
    async fn instances(&self, Parameters(args): Parameters<InstancesArgs>) -> Result<Json<InstancesOutput>, CallToolResult> {
        list_instances(args.all).map(Json).map_err(tool_error)
    }

    /// Stop a running instance of this project by id.
    #[tool(name = "stop")]
    async fn stop(&self, Parameters(args): Parameters<StopArgs>) -> Result<Json<StopOutput>, CallToolResult> {
        stop_instance(&args.id).await.map(Json).map_err(tool_error)
    }

    /// Read the end of an instance log, optionally keeping only the lines that contain a text.
    #[tool(name = "logs")]
    async fn logs(&self, Parameters(args): Parameters<LogsArgs>) -> Result<Json<LogsOutput>, CallToolResult> {
        read_logs(&args.id, args.lines, args.contains.as_deref())
            .map(Json)
            .map_err(tool_error)
    }

    /// Check that this machine can launch the project: Gradle, Java, display, bridge jar, cache and ports.
    #[tool(name = "doctor")]
    async fn doctor(&self) -> Result<Json<DoctorOutput>, CallToolResult> {
        let checks = crate::doctor::run().await;
        Ok(Json(DoctorOutput { checks }))
    }

    /// Call any bridge op by name and return its raw result; `ops` lists them, mods included.
    #[tool(name = "call")]
    async fn call(&self, Parameters(args): Parameters<CallArgs>) -> Result<Json<OpOutput>, CallToolResult> {
        call_op(&self.bridge, args.instance.as_deref(), &args.op, args.args, args.target)
            .await
            .map(op_output)
            .map_err(tool_error)
    }

    /// List the ops the bridge of an instance answers, including the ones registered by mods.
    #[tool(name = "ops")]
    async fn ops(&self, Parameters(args): Parameters<OpsArgs>) -> Result<Json<OpsOutput>, CallToolResult> {
        bridge_ops(&self.bridge, args.instance.as_deref(), args.target)
            .await
            .map(Json)
            .map_err(tool_error)
    }

    /// Run a command on the server of an instance: its dedicated server, or the integrated one of a client.
    #[tool(name = "command")]
    async fn command(&self, Parameters(args): Parameters<CommandArgs>) -> Result<Json<OpOutput>, CallToolResult> {
        run_command(&self.bridge, args.instance.as_deref(), &args.command)
            .await
            .map(op_output)
            .map_err(tool_error)
    }

    /// Capture the client window into a PNG file under the game directory; `inline` also returns the image.
    #[tool(name = "screenshot", output_schema = rmcp::handler::server::tool::schema_for_output::<ScreenshotOutput>())]
    async fn screenshot(&self, Parameters(args): Parameters<ScreenshotArgs>) -> Result<CallToolResult, CallToolResult> {
        let (shot, png) = take_screenshot(&self.bridge, args.instance.as_deref(), args.max_width)
            .await
            .map_err(tool_error)?;
        let mut result = CallToolResult::structured(serde_json::to_value(&shot).map_err(anyhow::Error::from).map_err(tool_error)?);
        if args.inline {
            result.content.push(ContentBlock::image(png, "image/png"));
        }
        Ok(result)
    }

    /// Client state: window size, frame rate and whether the client is in a world.
    #[tool(name = "client_status")]
    async fn client_status(&self, Parameters(args): Parameters<InstanceArgs>) -> Result<Json<OpOutput>, CallToolResult> {
        client_op(&self.bridge, args.instance.as_deref(), "client.status", Map::new())
            .await
            .map(op_output)
            .map_err(tool_error)
    }

    /// Player state of the client: position, rotation, health, hunger, gamemode and held keys.
    #[tool(name = "player_state")]
    async fn player_state(&self, Parameters(args): Parameters<InstanceArgs>) -> Result<Json<OpOutput>, CallToolResult> {
        client_op(&self.bridge, args.instance.as_deref(), "client.player", Map::new())
            .await
            .map(op_output)
            .map_err(tool_error)
    }

    /// World state as the client sees it: dimension, time, weather and the loaded chunks around the player.
    #[tool(name = "world_state")]
    async fn world_state(&self, Parameters(args): Parameters<InstanceArgs>) -> Result<Json<OpOutput>, CallToolResult> {
        client_op(&self.bridge, args.instance.as_deref(), "client.world", Map::new())
            .await
            .map(op_output)
            .map_err(tool_error)
    }

    /// The screen the client has open: its class, title and the widgets it shows, or null in the world.
    #[tool(name = "screen_info")]
    async fn screen_info(&self, Parameters(args): Parameters<InstanceArgs>) -> Result<Json<OpOutput>, CallToolResult> {
        client_op(&self.bridge, args.instance.as_deref(), "client.screen", Map::new())
            .await
            .map(op_output)
            .map_err(tool_error)
    }

    /// Press, release, tap or hold a key or a key combination (`f3+b`) of the client; a hold needs `hold_ticks`.
    #[tool(name = "press_key")]
    async fn press_key(&self, Parameters(args): Parameters<PressKeyArgs>) -> Result<Json<OpOutput>, CallToolResult> {
        let mut op_args = Map::new();
        op_args.insert("key".to_owned(), Value::from(args.key));
        if let Some(action) = args.action {
            op_args.insert("action".to_owned(), Value::from(action));
        }
        if let Some(hold_ticks) = args.hold_ticks {
            op_args.insert("hold_ticks".to_owned(), Value::from(hold_ticks));
        }
        client_op(&self.bridge, args.instance.as_deref(), "input.key", op_args)
            .await
            .map(op_output)
            .map_err(tool_error)
    }

    /// Aim the camera: `yaw` and `pitch` are absolute, or shifts of the current view with `relative`.
    #[tool(name = "look")]
    async fn look(&self, Parameters(args): Parameters<LookArgs>) -> Result<Json<OpOutput>, CallToolResult> {
        let mut op_args = Map::new();
        let (yaw, pitch) = if args.relative { ("dyaw", "dpitch") } else { ("yaw", "pitch") };
        if let Some(value) = args.yaw {
            op_args.insert(yaw.to_owned(), Value::from(value));
        }
        if let Some(value) = args.pitch {
            op_args.insert(pitch.to_owned(), Value::from(value));
        }
        client_op(&self.bridge, args.instance.as_deref(), "input.look", op_args)
            .await
            .map(op_output)
            .map_err(tool_error)
    }

    /// Type text into the open screen of the client, character by character.
    #[tool(name = "type_text")]
    async fn type_text(&self, Parameters(args): Parameters<TypeTextArgs>) -> Result<Json<OpOutput>, CallToolResult> {
        client_op(&self.bridge, args.instance.as_deref(), "input.type", keyed("text", args.text))
            .await
            .map(op_output)
            .map_err(tool_error)
    }

    /// Send a chat message as the player; a message starting with `/` is sent as a command.
    #[tool(name = "send_chat")]
    async fn send_chat(&self, Parameters(args): Parameters<SendChatArgs>) -> Result<Json<OpOutput>, CallToolResult> {
        client_op(&self.bridge, args.instance.as_deref(), "chat.send", keyed("message", args.message))
            .await
            .map(op_output)
            .map_err(tool_error)
    }

    /// Let the client simulation advance by `ticks` ticks (20 per second, 400 at most).
    #[tool(name = "wait_ticks")]
    async fn wait_ticks(&self, Parameters(args): Parameters<WaitTicksArgs>) -> Result<Json<OpOutput>, CallToolResult> {
        client_op(&self.bridge, args.instance.as_deref(), "wait.ticks", keyed("ticks", args.ticks))
            .await
            .map(op_output)
            .map_err(tool_error)
    }

    /// Run a YAML end-to-end test script from a file of the project or from a string; every step is reported as it finishes.
    #[tool(name = "run_test")]
    async fn run_test(
        &self,
        Parameters(args): Parameters<RunTestArgs>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<TestResult>, CallToolResult> {
        let yaml = match (args.path, args.yaml) {
            (Some(_), Some(_)) => return Err(tool_error(anyhow!("pass `path` or `yaml`, not both"))),
            (None, None) => return Err(tool_error(anyhow!("pass `path` or `yaml`"))),
            (Some(path), None) => {
                let file = project_root().map_err(tool_error)?.join(path);
                fs::read_to_string(&file)
                    .with_context(|| format!("failed to read {}", file.display()))
                    .map_err(tool_error)?
            }
            (None, Some(yaml)) => yaml,
        };
        let script = testrun::parse(&yaml).map_err(tool_error)?;
        let peer = context.peer.clone();
        let token = context.meta.get_progress_token();
        let total = script.steps.len();
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<StepResult>();
        let notifier = tokio::spawn(async move {
            while let Some(step) = receiver.recv().await {
                notify_step(&peer, token.as_ref(), &step, total).await;
            }
        });
        let mut report = move |step: &StepResult| {
            let _ = sender.send(step.clone());
        };
        let result = testrun::run(&script, &self.bridge, script.keep, &mut report).await;
        drop(report);
        let _ = notifier.await;
        Ok(Json(result))
    }
}

#[allow(deprecated)]
async fn notify_step(peer: &Peer<RoleServer>, token: Option<&ProgressToken>, step: &StepResult, total: usize) {
    let message = step.progress(total);
    if let Some(token) = token {
        let params = ProgressNotificationParam::new(token.clone(), step.index as f64)
            .with_total(total as f64)
            .with_message(message.clone());
        let _ = peer.notify_progress(params).await;
    }
    let data = json!({
        "step": step.index,
        "total": total,
        "action": step.action,
        "name": step.name,
        "passed": step.passed,
        "duration_ms": step.duration_ms,
        "detail": step.detail,
        "message": message,
    });
    let params = LoggingMessageNotificationParam::new(LoggingLevel::Info, data).with_logger("mccode.test");
    let _ = peer.notify_logging_message(params).await;
}

#[tool_handler(router = self.tool_router.clone())]
impl ServerHandler for McCode {
    #[allow(deprecated)]
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().enable_logging().build())
            .with_server_info(Implementation::new("mccode", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

/// Arguments of the `launch` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct LaunchArgs {
    /// Which game to start: `client` or `server`.
    pub side: Side,
    /// Run the client with a hidden window (default true); a server is always headless.
    #[serde(default = "default_headless")]
    pub headless: bool,
    /// Id of a live server instance of this project the client joins right after start, e.g. `server-1`.
    #[serde(default)]
    pub join: Option<String>,
    /// `host:port` of an external server the client joins right after start; excludes `join`.
    #[serde(default)]
    pub address: Option<String>,
    /// Extra mods to load: a jar or a folder of jars, relative to the project root or absolute.
    #[serde(default)]
    pub mods_dir: Option<String>,
    /// Sign the client in with the Microsoft account stored by `mccode login`, for online-mode servers.
    #[serde(default)]
    pub online: bool,
}

/// Launch settings beyond the project's own run configuration.
#[derive(Debug, Default)]
pub struct LaunchExtras {
    pub address: Option<String>,
    pub mods_dir: Option<String>,
    pub online: bool,
}

/// Arguments of the `instances` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct InstancesArgs {
    /// List the instances of every project instead of this one (default false).
    #[serde(default)]
    pub all: bool,
}

/// Arguments of the `stop` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct StopArgs {
    /// Instance id to stop, e.g. `client-1`.
    pub id: String,
}

/// Arguments of the `logs` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct LogsArgs {
    /// Instance id to read, e.g. `client-1`.
    pub id: String,
    /// How many lines to return, counted from the end of the log (default 60, max 500).
    #[serde(default = "default_lines")]
    pub lines: usize,
    /// Keep only the lines containing this text, case-insensitively, before taking the last ones.
    #[serde(default)]
    pub contains: Option<String>,
}

/// Arguments of the `call` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct CallArgs {
    /// Instance id, e.g. `client-1`; the only live instance that can serve the target when omitted.
    #[serde(default)]
    pub instance: Option<String>,
    /// Op name, e.g. `input.key`; `ops` lists every op the bridge answers.
    pub op: String,
    /// Arguments of the op, with the names the bridge expects (default none).
    #[serde(default)]
    pub args: Map<String, Value>,
    /// Bridge to call: `client` or `server`; the own bridge of the instance when omitted.
    #[serde(default)]
    pub target: Option<Target>,
}

/// Arguments of the `ops` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct OpsArgs {
    /// Instance id, e.g. `client-1`; the only live instance that can serve the target when omitted.
    #[serde(default)]
    pub instance: Option<String>,
    /// Bridge to ask: `client` or `server`; the own bridge of the instance when omitted.
    #[serde(default)]
    pub target: Option<Target>,
}

/// Arguments of the `command` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct CommandArgs {
    /// Instance id, e.g. `server-1`; the only live instance of this project when omitted.
    #[serde(default)]
    pub instance: Option<String>,
    /// Command to run, without the leading slash, e.g. `time set day`.
    pub command: String,
}

/// Arguments of the `screenshot` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct ScreenshotArgs {
    /// Instance id, e.g. `client-1`; the only live client of this project when omitted.
    #[serde(default)]
    pub instance: Option<String>,
    /// Maximum width of the capture in pixels; a wider capture is scaled down, and 0 means the 1280 of the bridge.
    #[serde(default)]
    pub max_width: Option<u32>,
    /// Also attach the PNG to the answer as image content (default false); the file is always saved.
    #[serde(default)]
    pub inline: bool,
}

/// Arguments of the tools that only pick a client.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct InstanceArgs {
    /// Instance id, e.g. `client-1`; the only live client of this project when omitted.
    #[serde(default)]
    pub instance: Option<String>,
}

/// Arguments of the `press_key` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct PressKeyArgs {
    /// Instance id, e.g. `client-1`; the only live client of this project when omitted.
    #[serde(default)]
    pub instance: Option<String>,
    /// Key name as Minecraft knows it, e.g. `w`, `space`, `key.mouse.left`, `escape`, or a combination joined with `+`, e.g. `f3+b`, `left.control+a`.
    pub key: String,
    /// `tap` (default), `press`, `release` or `hold`.
    #[serde(default)]
    pub action: Option<String>,
    /// How many ticks to keep the key down; only for `hold`.
    #[serde(default)]
    pub hold_ticks: Option<u32>,
}

/// Arguments of the `look` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct LookArgs {
    /// Instance id, e.g. `client-1`; the only live client of this project when omitted.
    #[serde(default)]
    pub instance: Option<String>,
    /// Yaw in degrees: 0 faces south, positive turns right.
    #[serde(default)]
    pub yaw: Option<f64>,
    /// Pitch in degrees: -90 looks straight up, 90 straight down.
    #[serde(default)]
    pub pitch: Option<f64>,
    /// Treat `yaw` and `pitch` as shifts of the current view instead of absolute angles (default false).
    #[serde(default)]
    pub relative: bool,
}

/// Arguments of the `type_text` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct TypeTextArgs {
    /// Instance id, e.g. `client-1`; the only live client of this project when omitted.
    #[serde(default)]
    pub instance: Option<String>,
    /// Text to type into the open screen.
    pub text: String,
}

/// Arguments of the `send_chat` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct SendChatArgs {
    /// Instance id, e.g. `client-1`; the only live client of this project when omitted.
    #[serde(default)]
    pub instance: Option<String>,
    /// Message to send; a leading `/` sends it as a command instead.
    pub message: String,
}

/// Arguments of the `wait_ticks` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct WaitTicksArgs {
    /// Instance id, e.g. `client-1`; the only live client of this project when omitted.
    #[serde(default)]
    pub instance: Option<String>,
    /// Ticks to wait, 20 per second; the bridge allows 400 at most.
    pub ticks: u32,
}

/// Arguments of the `run_test` tool: exactly one of the two.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct RunTestArgs {
    /// Path of the script, relative to the project root or absolute.
    #[serde(default)]
    pub path: Option<String>,
    /// The script itself.
    #[serde(default)]
    pub yaml: Option<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct RunSummary {
    /// Gradle project path, e.g. `:` or `:client`.
    pub project: String,
    /// Gradle task name, `runClient` or `runServer`.
    pub task: String,
    /// Main class the task starts.
    pub main: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct RunsOutput {
    pub runs: Vec<RunSummary>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct LaunchOutput {
    /// Unique per project, e.g. `client-1`.
    pub id: String,
    pub side: Side,
    pub pid: u32,
    /// Bridge port of the client or of the dedicated server.
    pub port: u16,
    /// Bridge port of the integrated server a client also hosts; null for a dedicated server.
    pub server_port: Option<u16>,
    /// Port a dedicated server listens on for players; null for a client.
    pub game_port: Option<u16>,
    pub game_dir: PathBuf,
    pub log_path: PathBuf,
}

impl From<&InstanceRecord> for LaunchOutput {
    fn from(rec: &InstanceRecord) -> Self {
        Self {
            id: rec.id.clone(),
            side: rec.side,
            pid: rec.pid,
            port: rec.port,
            server_port: rec.server_port,
            game_port: rec.game_port,
            game_dir: rec.game_dir.clone(),
            log_path: rec.log_path.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct InstancesOutput {
    pub instances: Vec<InstanceSummary>,
}

/// An instance as the tools and the CLI show it: the record without its bridge token.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct InstanceSummary {
    /// Unique per project, e.g. `client-1`.
    pub id: String,
    pub project_root: PathBuf,
    pub side: Side,
    pub pid: u32,
    /// Bridge port on 127.0.0.1.
    pub port: u16,
    /// Bridge port of the integrated server a client also hosts; null for a dedicated server.
    pub server_port: Option<u16>,
    /// Port a dedicated server listens on for players; null for a client.
    pub game_port: Option<u16>,
    pub game_dir: PathBuf,
    pub log_path: PathBuf,
    pub headless: bool,
    /// Unix seconds.
    pub started_at: u64,
}

impl From<&InstanceRecord> for InstanceSummary {
    fn from(rec: &InstanceRecord) -> Self {
        Self {
            id: rec.id.clone(),
            project_root: rec.project_root.clone(),
            side: rec.side,
            pid: rec.pid,
            port: rec.port,
            server_port: rec.server_port,
            game_port: rec.game_port,
            game_dir: rec.game_dir.clone(),
            log_path: rec.log_path.clone(),
            headless: rec.headless,
            started_at: rec.started_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct StopOutput {
    pub id: String,
    pub pid: u32,
    pub stopped: bool,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct LogsOutput {
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct DoctorOutput {
    pub checks: Vec<Check>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct OpsOutput {
    /// Op names the bridge answers, including the ones registered by mods.
    pub ops: Vec<String>,
}

/// The raw result of an op, wrapped in an object: rmcp keeps the output schema and structured content only for a JSON object answer.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct OpOutput {
    /// Result of the op as the bridge returned it.
    pub result: Value,
}

fn op_output(value: Value) -> Json<OpOutput> {
    Json(OpOutput { result: value })
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ScreenshotOutput {
    /// Where the PNG was saved.
    pub path: PathBuf,
    /// Width of the saved image in pixels.
    pub width: u32,
    /// Height of the saved image in pixels.
    pub height: u32,
}

pub fn project_root() -> anyhow::Result<PathBuf> {
    if let Some(dir) = std::env::var_os("MCCODE_PROJECT").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let cwd = std::env::current_dir().context("failed to read the current directory")?;
    discovery::find_project_root(&cwd).ok_or_else(|| anyhow!(NO_PROJECT))
}

pub async fn list_runs() -> anyhow::Result<RunsOutput> {
    let root = project_root()?;
    let runs = discovery::prepare(&root, &["runClient", "runServer"]).await?;
    Ok(RunsOutput {
        runs: runs
            .iter()
            .map(|run| RunSummary {
                project: run.project.clone(),
                task: run.task.clone(),
                main: run.main.clone(),
            })
            .collect(),
    })
}

pub async fn launch_instance(side: Side, headless: bool, join: Option<&str>, extras: &LaunchExtras) -> anyhow::Result<LaunchOutput> {
    let root = project_root()?;
    if side != Side::Client && (join.is_some() || extras.address.is_some() || extras.online) {
        return Err(anyhow!("join, address and online need a client launch, not a server"));
    }
    let join_address = match (join, &extras.address) {
        (Some(_), Some(_)) => return Err(anyhow!("give either join (a server instance id) or address (host:port), not both")),
        (Some(id), None) => Some(format!("127.0.0.1:{}", join_game_port(&instances::list(Some(&root)), id)?)),
        (None, address) => address.clone(),
    };
    let mods_dir = match &extras.mods_dir {
        Some(dir) => {
            let path = root.join(dir);
            if !path.exists() {
                return Err(anyhow!("mods_dir {} does not exist", path.display()));
            }
            Some(path)
        }
        None => None,
    };
    let session = if extras.online {
        Some(tokio::task::spawn_blocking(account::session).await.context("the sign-in task failed")??)
    } else {
        None
    };
    let bridge_jar = bridge_jar::path()?;
    let task = match side {
        Side::Client => "runClient",
        Side::Server => "runServer",
    };
    let runs = discovery::prepare(&root, &[task]).await?;
    let run = discovery::pick(&runs, side)?;
    let id = instances::next_id(&root, side);
    let rec = launcher::launch(
        &root,
        run,
        LaunchOptions {
            id,
            side,
            headless,
            bridge_jar,
            extra_jvm_args: Vec::new(),
            username: None,
            join_address,
            mods_dir,
            session,
        },
    )
    .await?;
    Ok(LaunchOutput::from(&rec))
}

fn join_game_port(live: &[InstanceRecord], id: &str) -> anyhow::Result<u16> {
    let rec = live
        .iter()
        .find(|rec| rec.id == id)
        .ok_or_else(|| unknown_id(id, live))?;
    if rec.side != Side::Server {
        return Err(anyhow!("{id} is not a dedicated server of this project; join takes the id of a server instance"));
    }
    rec.game_port.ok_or_else(|| anyhow!("{id} has no game port: launch the server again"))
}

pub fn list_instances(all: bool) -> anyhow::Result<InstancesOutput> {
    let root = project_root()?;
    let project = if all { None } else { Some(root.as_path()) };
    Ok(InstancesOutput {
        instances: instances::list(project).iter().map(InstanceSummary::from).collect(),
    })
}

pub async fn stop_instance(id: &str) -> anyhow::Result<StopOutput> {
    let root = project_root()?;
    let rec = record_of(&root, id)?;
    let to_kill = rec.clone();
    tokio::task::spawn_blocking(move || launcher::kill(&to_kill))
        .await
        .context("the stop task failed")??;
    Ok(StopOutput {
        id: rec.id,
        pid: rec.pid,
        stopped: true,
    })
}

pub fn read_logs(id: &str, lines: usize, contains: Option<&str>) -> anyhow::Result<LogsOutput> {
    let root = project_root()?;
    let rec = record_of(&root, id)?;
    let bytes = fs::read(&rec.log_path).with_context(|| format!("failed to read {}", rec.log_path.display()))?;
    Ok(LogsOutput {
        lines: select_lines(&String::from_utf8_lossy(&bytes), contains, lines.min(MAX_LOG_LINES)),
    })
}

pub async fn call_op(pool: &Pool, instance: Option<&str>, op: &str, args: Map<String, Value>, target: Option<Target>) -> anyhow::Result<Value> {
    let route = resolve(instance, target).await?;
    pool.call(&route.endpoint(), op, &args).await
}

pub async fn bridge_ops(pool: &Pool, instance: Option<&str>, target: Option<Target>) -> anyhow::Result<OpsOutput> {
    let route = resolve(instance, target).await?;
    Ok(OpsOutput {
        ops: pool.ops(&route.endpoint()).await?,
    })
}

pub async fn run_command(pool: &Pool, instance: Option<&str>, command: &str) -> anyhow::Result<Value> {
    call_op(pool, instance, "command.run", keyed("command", command), Some(Target::Server)).await
}

pub async fn take_screenshot(pool: &Pool, instance: Option<&str>, max_width: Option<u32>) -> anyhow::Result<(ScreenshotOutput, String)> {
    capture(pool, instance, max_width, &unix_millis().to_string()).await
}

pub async fn take_screenshot_named(pool: &Pool, instance: Option<&str>, max_width: Option<u32>, name: &str) -> anyhow::Result<(ScreenshotOutput, String)> {
    capture(pool, instance, max_width, name).await
}

async fn capture(pool: &Pool, instance: Option<&str>, max_width: Option<u32>, name: &str) -> anyhow::Result<(ScreenshotOutput, String)> {
    let route = resolve(instance, Some(Target::Client)).await?;
    let mut args = Map::new();
    if let Some(max_width) = max_width {
        args.insert("max_width".to_owned(), Value::from(max_width));
    }
    let result = pool.call(&route.endpoint(), "screenshot", &args).await?;
    let data = result
        .get("data")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("the screenshot op returned no image data"))?;
    let path = screenshot_path(&route.record.game_dir, name);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("failed to create {}", dir.display()))?;
    }
    let png = STANDARD.decode(data).context("the screenshot data is not base64")?;
    fs::write(&path, png).with_context(|| format!("failed to write {}", path.display()))?;
    Ok((
        ScreenshotOutput {
            path,
            width: dimension(&result, "width")?,
            height: dimension(&result, "height")?,
        },
        data.to_owned(),
    ))
}

async fn client_op(pool: &Pool, instance: Option<&str>, op: &str, args: Map<String, Value>) -> anyhow::Result<Value> {
    call_op(pool, instance, op, args, Some(Target::Client)).await
}

#[derive(Debug)]
pub struct Route {
    pub record: InstanceRecord,
    pub target: Target,
    pub port: u16,
}

impl Route {
    fn endpoint(&self) -> Endpoint {
        Endpoint::new(self.record.id.clone(), self.port, self.record.token.clone())
    }
}

fn route(live: &[InstanceRecord], instance: Option<&str>, target: Option<Target>) -> anyhow::Result<Route> {
    let record = match instance {
        Some(id) => live
            .iter()
            .find(|rec| rec.id == id)
            .ok_or_else(|| unknown_id(id, live))?
            .clone(),
        None => {
            let candidates: Vec<&InstanceRecord> = live.iter().filter(|rec| serves(rec, target)).collect();
            match candidates.as_slice() {
                [only] => (*only).clone(),
                [] => {
                    return Err(anyhow!(
                        "no live instance of this project can serve {}; live ids: {}",
                        what(target),
                        live_ids(live)
                    ));
                }
                _ => {
                    return Err(anyhow!(
                        "several live instances of this project can serve {}; pass instance, live ids: {}",
                        what(target),
                        live_ids(live)
                    ));
                }
            }
        }
    };
    let target = target.unwrap_or(own_target(record.side));
    let port = match (record.side, target) {
        (Side::Server, Target::Client) => return Err(anyhow!("{} is a dedicated server and has no client bridge", record.id)),
        (Side::Client, Target::Server) => record
            .server_port
            .ok_or_else(|| anyhow!("{} hosts no integrated server bridge", record.id))?,
        _ => record.port,
    };
    Ok(Route { record, target, port })
}

/// A server bridge is served by any instance; a client bridge only by a client.
fn serves(rec: &InstanceRecord, target: Option<Target>) -> bool {
    target != Some(Target::Client) || rec.side == Side::Client
}

fn own_target(side: Side) -> Target {
    match side {
        Side::Client => Target::Client,
        Side::Server => Target::Server,
    }
}

fn what(target: Option<Target>) -> &'static str {
    match target {
        Some(Target::Client) => "the client bridge",
        Some(Target::Server) => "the server bridge",
        None => "the bridge",
    }
}

async fn resolve(instance: Option<&str>, target: Option<Target>) -> anyhow::Result<Route> {
    let root = project_root()?;
    let route = route(&instances::list(Some(&root)), instance, target)?;
    // The integrated server opens its bridge only while the client is in a world.
    if route.target == Target::Server && route.record.side == Side::Client && !bridge::is_listening(route.port).await {
        return Err(anyhow!(
            "the integrated server of {} is not listening on port {}: open a singleplayer world first",
            route.record.id,
            route.port
        ));
    }
    Ok(route)
}

fn keyed(name: &str, value: impl Into<Value>) -> Map<String, Value> {
    let mut args = Map::new();
    args.insert(name.to_owned(), value.into());
    args
}

fn dimension(result: &Value, name: &str) -> anyhow::Result<u32> {
    result
        .get(name)
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| anyhow!("the screenshot op returned no {name}"))
}

fn screenshot_path(game_dir: &Path, name: &str) -> PathBuf {
    game_dir.join("screenshots").join(format!("{name}.png"))
}

fn unix_millis() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()
}

fn select_lines(text: &str, contains: Option<&str>, limit: usize) -> Vec<String> {
    let needle = contains.map(str::to_lowercase);
    let mut lines: Vec<String> = text
        .lines()
        .filter(|line| {
            needle
                .as_ref()
                .is_none_or(|needle| line.to_lowercase().contains(needle.as_str()))
        })
        .map(str::to_owned)
        .collect();
    let start = lines.len().saturating_sub(limit);
    lines.drain(..start);
    lines
}

fn record_of(root: &Path, id: &str) -> anyhow::Result<InstanceRecord> {
    match instances::get(root, id) {
        Some(rec) => Ok(rec),
        None => Err(unknown_id(id, &instances::list(Some(root)))),
    }
}

fn unknown_id(id: &str, live: &[InstanceRecord]) -> anyhow::Error {
    anyhow!("unknown instance id {id}; live ids: {}", live_ids(live))
}

fn live_ids(live: &[InstanceRecord]) -> String {
    if live.is_empty() {
        return "none".to_owned();
    }
    live.iter().map(|rec| rec.id.as_str()).collect::<Vec<_>>().join(", ")
}

fn tool_error(err: anyhow::Error) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(format!("{err:#}"))])
}

fn default_headless() -> bool {
    true
}

fn default_lines() -> usize {
    DEFAULT_LOG_LINES
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "one\nTwo\nthree\nTWO again\nfour\n";

    fn record(id: &str) -> InstanceRecord {
        InstanceRecord {
            id: id.to_owned(),
            project_root: PathBuf::new(),
            side: Side::Client,
            pid: 1,
            port: 1,
            server_port: None,
            game_port: None,
            game_dir: PathBuf::new(),
            log_path: PathBuf::new(),
            headless: true,
            token: "0123456789abcdef0123456789abcdef".to_string(),
            started_at: 0,
        }
    }

    #[test]
    fn keeps_the_last_lines_without_a_filter() {
        assert_eq!(select_lines(LOG, None, 2), ["TWO again", "four"]);
        assert_eq!(select_lines(LOG, None, 10), ["one", "Two", "three", "TWO again", "four"]);
        assert_eq!(select_lines(LOG, None, 0), Vec::<String>::new());
        assert_eq!(select_lines("", None, 5), Vec::<String>::new());
    }

    #[test]
    fn filters_case_insensitively_before_taking_the_last_lines() {
        assert_eq!(select_lines(LOG, Some("two"), 10), ["Two", "TWO again"]);
        assert_eq!(select_lines(LOG, Some("TWO"), 1), ["TWO again"]);
        assert_eq!(select_lines(LOG, Some("missing"), 10), Vec::<String>::new());
        assert_eq!(select_lines(LOG, Some(""), 1), ["four"]);
    }

    #[test]
    fn limits_a_long_log_to_the_last_matching_lines() {
        let log = (1..=100).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n");

        let lines = select_lines(&log, None, 3);

        assert_eq!(lines, ["line 98", "line 99", "line 100"]);
    }

    #[test]
    fn unknown_id_lists_the_live_ids() {
        let empty = unknown_id("client-9", &[]).to_string();
        assert!(empty.contains("client-9"), "{empty}");
        assert!(empty.contains("live ids: none"), "{empty}");

        let listed = unknown_id("client-9", &[record("client-1"), record("server-1")]).to_string();
        assert!(listed.contains("live ids: client-1, server-1"), "{listed}");
    }

    #[test]
    fn no_tool_output_carries_the_bridge_token() {
        let rec = record("client-1");
        let listing = InstancesOutput {
            instances: vec![InstanceSummary::from(&rec)],
        };
        let launch = LaunchOutput::from(&rec);

        for json in [serde_json::to_string(&listing).unwrap(), serde_json::to_string(&launch).unwrap()] {
            assert!(!json.contains("token"), "{json}");
            assert!(!json.contains(&rec.token), "{json}");
        }
    }

    fn live(id: &str, side: Side, port: u16, server_port: Option<u16>) -> InstanceRecord {
        InstanceRecord {
            id: id.to_owned(),
            side,
            port,
            server_port,
            ..record(id)
        }
    }

    #[test]
    fn a_join_needs_a_live_server_of_this_project_with_a_game_port() {
        let server = InstanceRecord {
            side: Side::Server,
            game_port: Some(25565),
            ..record("server-1")
        };

        assert_eq!(join_game_port(std::slice::from_ref(&server), "server-1").unwrap(), 25565);

        let unknown = join_game_port(std::slice::from_ref(&server), "server-9").unwrap_err().to_string();
        assert!(unknown.contains("unknown instance id server-9"), "{unknown}");

        let client = live("client-1", Side::Client, 100, Some(101));
        let not_a_server = join_game_port(std::slice::from_ref(&client), "client-1").unwrap_err().to_string();
        assert!(not_a_server.contains("client-1 is not a dedicated server"), "{not_a_server}");

        let without = InstanceRecord { game_port: None, ..server };
        let no_port = join_game_port(std::slice::from_ref(&without), "server-1").unwrap_err().to_string();
        assert!(no_port.contains("server-1 has no game port"), "{no_port}");
    }

    #[test]
    fn an_op_result_is_wrapped_in_an_object() {
        for value in [serde_json::json!({"waited_ticks": 20}), serde_json::json!([1, 2]), Value::Null] {
            let output = serde_json::to_value(op_output(value.clone()).0).unwrap();

            assert!(output.is_object(), "{output}");
            assert_eq!(output["result"], value);
        }

        let schema = rmcp::handler::server::tool::schema_for_output::<OpOutput>();
        assert_eq!(schema.get("type").and_then(Value::as_str), Some("object"));
    }

    #[test]
    fn an_omitted_instance_is_the_only_live_one_that_can_serve_the_target() {
        let client = live("client-1", Side::Client, 100, Some(101));
        let server = live("server-1", Side::Server, 200, None);

        let picked = route(std::slice::from_ref(&client), None, Some(Target::Client)).unwrap();
        assert_eq!(picked.record.id, "client-1");
        assert_eq!((picked.target, picked.port), (Target::Client, 100));

        let integrated = route(std::slice::from_ref(&client), None, Some(Target::Server)).unwrap();
        assert_eq!(integrated.record.id, "client-1");
        assert_eq!((integrated.target, integrated.port), (Target::Server, 101));

        let dedicated = route(std::slice::from_ref(&server), None, Some(Target::Server)).unwrap();
        assert_eq!(dedicated.record.id, "server-1");
        assert_eq!(dedicated.port, 200);
    }

    #[test]
    fn without_a_target_an_instance_answers_on_its_own_bridge() {
        let client = live("client-1", Side::Client, 100, Some(101));
        let server = live("server-1", Side::Server, 200, None);

        assert_eq!(route(std::slice::from_ref(&client), None, None).unwrap().port, 100);
        assert_eq!(route(std::slice::from_ref(&server), None, None).unwrap().port, 200);
    }

    #[test]
    fn zero_or_several_candidates_list_the_live_ids() {
        let client = live("client-1", Side::Client, 100, Some(101));
        let other = live("client-2", Side::Client, 102, Some(103));
        let server = live("server-1", Side::Server, 200, None);

        let none = route(std::slice::from_ref(&server), None, Some(Target::Client)).unwrap_err().to_string();
        assert!(none.contains("no live instance"), "{none}");
        assert!(none.contains("live ids: server-1"), "{none}");

        let several = route(&[client, other, server], None, Some(Target::Client)).unwrap_err().to_string();
        assert!(several.contains("several live instances"), "{several}");
        assert!(several.contains("live ids: client-1, client-2, server-1"), "{several}");

        let empty = route(&[], None, None).unwrap_err().to_string();
        assert!(empty.contains("live ids: none"), "{empty}");
    }

    #[test]
    fn an_explicit_instance_must_be_live() {
        let client = live("client-1", Side::Client, 100, Some(101));

        assert_eq!(route(std::slice::from_ref(&client), Some("client-1"), None).unwrap().port, 100);
        let unknown = route(&[client], Some("client-9"), None).unwrap_err().to_string();
        assert!(unknown.contains("unknown instance id client-9"), "{unknown}");
    }

    #[test]
    fn a_dedicated_server_has_no_client_bridge() {
        let server = live("server-1", Side::Server, 200, None);

        let err = route(&[server], Some("server-1"), Some(Target::Client)).unwrap_err().to_string();

        assert!(err.contains("server-1 is a dedicated server"), "{err}");
    }

    #[test]
    fn a_client_without_an_integrated_port_cannot_serve_the_server_target() {
        let client = live("client-1", Side::Client, 100, None);

        let err = route(&[client], Some("client-1"), Some(Target::Server)).unwrap_err().to_string();

        assert!(err.contains("client-1 hosts no integrated server bridge"), "{err}");
    }

    #[test]
    fn a_screenshot_is_saved_under_the_game_directory_named_after_the_time() {
        let path = screenshot_path(Path::new("/game"), "1763000000123");

        assert_eq!(path, PathBuf::from("/game/screenshots/1763000000123.png"));
        assert!(screenshot_path(Path::new("/game"), "smoke-after-walk").ends_with("screenshots/smoke-after-walk.png"));
        assert!(unix_millis() > 1_700_000_000_000);
    }
}
