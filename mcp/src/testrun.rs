use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Map, Value};
use serde_yaml_ng::{Mapping, Value as Yaml};

use crate::bridge::{Pool, Target};
use crate::instances;
use crate::launcher;
use crate::model::Side;
use crate::tools;

pub const DEFAULT_TIMEOUT: u64 = 300;
pub const DEFAULT_WAIT_FOR_TIMEOUT: u64 = 30;
const WORLD_TIMEOUT: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(500);
const FAILURE_LOG_LINES: usize = 30;

const ACTIONS: [&str; 10] = [
    "command",
    "look",
    "key",
    "type",
    "chat",
    "wait",
    "wait_for",
    "expect",
    "screenshot",
    "call",
];

const MATCHERS: [&str; 6] = ["equals", "not_equals", "contains", "gt", "lt", "exists"];

/// Ops that only a client bridge answers; every other op goes to the server bridge.
const CLIENT_OPS: [&str; 10] = [
    "client.",
    "input.",
    "chat.",
    "window.",
    "screen.",
    "audio.",
    "game.",
    "renderdoc.",
    "wait.",
    "log.recent",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    pub name: String,
    pub timeout: Duration,
    pub keep: bool,
    pub instances: Vec<Instance>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Instance {
    pub alias: String,
    pub side: Side,
    pub join: Option<String>,
    pub headless: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub name: Option<String>,
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Command {
        on: String,
        run: String,
        expect_contains: Option<String>,
    },
    Look {
        on: String,
        yaw: Option<f64>,
        pitch: Option<f64>,
        relative: bool,
    },
    Key {
        on: String,
        key: String,
        action: Option<String>,
        hold_ticks: Option<u32>,
    },
    Type {
        on: String,
        text: String,
    },
    Chat {
        on: String,
        message: String,
    },
    Wait {
        on: Option<String>,
        ticks: Option<u32>,
        seconds: Option<f64>,
    },
    WaitFor {
        on: String,
        op: String,
        path: Option<String>,
        matcher: Matcher,
        timeout: Duration,
    },
    Expect {
        on: String,
        op: String,
        path: Option<String>,
        matcher: Matcher,
    },
    Screenshot {
        on: String,
        name: Option<String>,
    },
    Call {
        on: String,
        op: String,
        args: Map<String, Value>,
        target: Target,
        save_as: Option<String>,
    },
}

impl Action {
    pub fn name(&self) -> &'static str {
        match self {
            Action::Command { .. } => "command",
            Action::Look { .. } => "look",
            Action::Key { .. } => "key",
            Action::Type { .. } => "type",
            Action::Chat { .. } => "chat",
            Action::Wait { .. } => "wait",
            Action::WaitFor { .. } => "wait_for",
            Action::Expect { .. } => "expect",
            Action::Screenshot { .. } => "screenshot",
            Action::Call { .. } => "call",
        }
    }

    fn on(&self) -> Option<&str> {
        match self {
            Action::Command { on, .. }
            | Action::Look { on, .. }
            | Action::Key { on, .. }
            | Action::Type { on, .. }
            | Action::Chat { on, .. }
            | Action::WaitFor { on, .. }
            | Action::Expect { on, .. }
            | Action::Screenshot { on, .. }
            | Action::Call { on, .. } => Some(on),
            Action::Wait { on, .. } => on.as_deref(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Matcher {
    Equals(Value),
    NotEquals(Value),
    Contains(Value),
    Gt(Value),
    Lt(Value),
    Exists(bool),
}

impl Matcher {
    pub fn matches(&self, found: Option<&Value>) -> bool {
        match self {
            Matcher::Equals(expected) => found.is_some_and(|actual| equal(actual, expected)),
            Matcher::NotEquals(expected) => !found.is_some_and(|actual| equal(actual, expected)),
            Matcher::Contains(expected) => found.is_some_and(|actual| contains(actual, expected)),
            Matcher::Gt(expected) => compare(found, expected, |left, right| left > right),
            Matcher::Lt(expected) => compare(found, expected, |left, right| left < right),
            Matcher::Exists(expected) => found.is_some() == *expected,
        }
    }

    fn describe(&self) -> String {
        match self {
            Matcher::Equals(expected) => format!("equals {expected}"),
            Matcher::NotEquals(expected) => format!("does not equal {expected}"),
            Matcher::Contains(expected) => format!("contains {expected}"),
            Matcher::Gt(expected) => format!("is greater than {expected}"),
            Matcher::Lt(expected) => format!("is less than {expected}"),
            Matcher::Exists(true) => "exists".to_owned(),
            Matcher::Exists(false) => "is absent".to_owned(),
        }
    }
}

/// The result of one run, as the MCP tool and the CLI report it.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct TestResult {
    pub name: String,
    pub passed: bool,
    pub duration_ms: u64,
    pub steps: Vec<StepResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
}

/// What one step did; `index` counts from 1, as the reports print it.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct StepResult {
    pub index: usize,
    pub name: Option<String>,
    pub action: String,
    pub passed: bool,
    pub duration_ms: u64,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Failure {
    /// Step that failed; 0 when the run never reached the first step.
    pub index: usize,
    pub message: String,
    /// Last lines of the log of the failing instance.
    pub log_tail: String,
}

#[derive(Debug, Clone)]
pub struct Report {
    pub file: String,
    pub result: TestResult,
}

impl TestResult {
    pub fn invalid(name: &str, message: impl Into<String>) -> Self {
        Self {
            name: name.to_owned(),
            passed: false,
            duration_ms: 0,
            steps: Vec::new(),
            failure: Some(Failure {
                index: 0,
                message: message.into(),
                log_tail: String::new(),
            }),
        }
    }
}

impl StepResult {
    pub fn label(&self) -> String {
        match &self.name {
            Some(name) => format!("{} {name}", self.action),
            None => self.action.clone(),
        }
    }

    pub fn line(&self) -> String {
        if self.passed {
            format!("  ok   {} {} ({} ms)", self.index, self.label(), self.duration_ms)
        } else {
            format!("  FAIL {} {}: {}", self.index, self.label(), self.detail)
        }
    }

    pub fn progress(&self, total: usize) -> String {
        let status = if self.passed {
            format!("ok ({} ms)", self.duration_ms)
        } else {
            format!("FAIL {}", self.detail)
        };
        format!("step {}/{} {}: {status}", self.index, total, self.label())
    }
}

/// Parses and validates a whole script; nothing is launched before this succeeds.
pub fn parse(yaml: &str) -> anyhow::Result<Script> {
    let document: Yaml = serde_yaml_ng::from_str(yaml).context("the script is not valid YAML")?;
    let root = mapping(&document, "the script")?;
    check_keys(root, &["name", "timeout", "keep", "instances", "steps"], "the script")?;
    let name = req_string(root, "name", "the script")?;
    let timeout = opt_u64(root, "timeout", "the script")?.unwrap_or(DEFAULT_TIMEOUT);
    let keep = opt_bool(root, "keep", "the script")?.unwrap_or(false);
    let instances = parse_instances(root.get("instances"))?;
    let steps = match root.get("steps") {
        Some(value) => {
            let list = value.as_sequence().ok_or_else(|| anyhow!("`steps` must be a list"))?;
            list.iter()
                .enumerate()
                .map(|(position, step)| parse_step(&instances, position + 1, step))
                .collect::<anyhow::Result<Vec<_>>>()?
        }
        None => bail!("the script has no `steps`"),
    };
    Ok(Script {
        name,
        timeout: Duration::from_secs(timeout),
        keep,
        instances,
        steps,
    })
}

pub fn discover(root: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    collect(&root.join(".mccode").join("e2e"), &mut files)?;
    files.sort();
    Ok(files)
}

/// Replaces each directory in `paths` with the `*.yaml` files under it, sorted.
pub fn expand(paths: Vec<PathBuf>) -> anyhow::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            let mut found = Vec::new();
            collect(&path, &mut found)?;
            found.sort();
            files.extend(found);
        } else {
            files.push(path);
        }
    }
    Ok(files)
}

fn collect(dir: &Path, files: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err).with_context(|| format!("failed to read {}", dir.display())),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, files)?;
        } else if path.extension().is_some_and(|extension| extension == "yaml") {
            files.push(path);
        }
    }
    Ok(())
}

pub async fn run_file(pool: &Pool, file: &Path, keep: bool, report: &mut (dyn FnMut(&StepResult) + Send)) -> TestResult {
    let name = file
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| file.display().to_string());
    let yaml = match fs::read_to_string(file) {
        Ok(yaml) => yaml,
        Err(err) => return TestResult::invalid(&name, format!("failed to read {}: {err}", file.display())),
    };
    match parse(&yaml) {
        Ok(script) => run(&script, pool, keep || script.keep, report).await,
        Err(err) => TestResult::invalid(&name, format!("{}: {err:#}", file.display())),
    }
}

pub async fn run(script: &Script, pool: &Pool, keep: bool, report: &mut (dyn FnMut(&StepResult) + Send)) -> TestResult {
    let started = Instant::now();
    let mut launched: Vec<Launched> = Vec::new();
    let mut steps: Vec<StepResult> = Vec::new();
    let current = AtomicUsize::new(0);
    let failure = match tokio::time::timeout(
        script.timeout,
        execute(script, pool, &mut launched, &mut steps, &current, report),
    )
    .await
    {
        Ok(failure) => failure,
        Err(_) => {
            let index = current.load(Ordering::Relaxed);
            Some(Failure {
                index,
                message: format!("the test timed out after {} s", script.timeout.as_secs()),
                log_tail: log_tail(script, &launched, index),
            })
        }
    };
    if !keep {
        for instance in launched.iter().rev() {
            let _ = tools::stop_instance(&instance.output.id).await;
        }
    }
    TestResult {
        name: script.name.clone(),
        passed: failure.is_none(),
        duration_ms: millis(started),
        steps,
        failure,
    }
}

struct Launched {
    alias: String,
    side: Side,
    joined: bool,
    output: tools::LaunchOutput,
}

struct Done {
    detail: String,
    screenshot: Option<PathBuf>,
}

impl Done {
    fn detail(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            screenshot: None,
        }
    }
}

/// The run without its timeout, so a timeout can still stop the instances.
async fn execute(
    script: &Script,
    pool: &Pool,
    launched: &mut Vec<Launched>,
    steps: &mut Vec<StepResult>,
    current: &AtomicUsize,
    report: &mut (dyn FnMut(&StepResult) + Send),
) -> Option<Failure> {
    for instance in &script.instances {
        let join = match &instance.join {
            Some(alias) => match launched.iter().find(|launched| launched.alias == *alias) {
                Some(target) => Some(target.output.id.clone()),
                None => {
                    return Some(Failure {
                        index: 0,
                        message: format!("instance `{alias}` is not running"),
                        log_tail: String::new(),
                    });
                }
            },
            None => None,
        };
        match tools::launch_instance(instance.side, instance.headless, join.as_deref(), &tools::LaunchExtras::default()).await {
            Ok(output) => launched.push(Launched {
                alias: instance.alias.clone(),
                side: instance.side,
                joined: instance.join.is_some(),
                output,
            }),
            Err(err) => {
                return Some(Failure {
                    index: 0,
                    message: format!("failed to launch `{}`: {err:#}", instance.alias),
                    log_tail: tail(launched.last()),
                });
            }
        }
    }

    for instance in launched.iter().filter(|instance| instance.joined && instance.side == Side::Client) {
        if let Err(message) = wait_for_world(pool, &instance.output.id).await {
            return Some(Failure {
                index: 0,
                message: format!("`{}` {message}", instance.alias),
                log_tail: tail(Some(instance)),
            });
        }
    }

    for (position, step) in script.steps.iter().enumerate() {
        let index = position + 1;
        current.store(index, Ordering::Relaxed);
        let started = Instant::now();
        let (passed, detail, screenshot) = match run_step(pool, launched, script, step, index).await {
            Ok(done) => (true, done.detail, done.screenshot),
            Err(message) => (false, message, None),
        };
        let result = StepResult {
            index,
            name: step.name.clone(),
            action: step.action.name().to_owned(),
            passed,
            duration_ms: millis(started),
            detail,
            screenshot,
        };
        steps.push(result.clone());
        report(&result);
        if !result.passed {
            return Some(Failure {
                index,
                message: result.detail.clone(),
                log_tail: log_tail(script, launched, index),
            });
        }
    }
    None
}

async fn wait_for_world(pool: &Pool, id: &str) -> Result<(), String> {
    let deadline = Instant::now() + WORLD_TIMEOUT;
    loop {
        let loaded = tools::call_op(pool, Some(id), "client.status", Map::new(), Some(Target::Client))
            .await
            .ok()
            .and_then(|status| lookup(&status, Some("world_loaded")).cloned());
        if loaded == Some(Value::Bool(true)) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("did not report world_loaded within {} s", WORLD_TIMEOUT.as_secs()));
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn run_step(pool: &Pool, launched: &[Launched], script: &Script, step: &Step, index: usize) -> Result<Done, String> {
    match &step.action {
        Action::Command { on, run, expect_contains } => {
            let id = id_of(launched, on)?;
            let result = tools::run_command(pool, Some(&id), run).await.map_err(|err| format!("{err:#}"))?;
            if result.get("ok").and_then(Value::as_bool) == Some(false) {
                let reason = result.get("exception").and_then(Value::as_str).unwrap_or("unknown error");
                return Err(format!("`{run}` failed: {reason}"));
            }
            match expect_contains {
                Some(text) if !command_output_contains(&result, text) => {
                    Err(format!("the output of `{run}` does not contain \"{text}\": {}", output_text(&result)))
                }
                Some(text) => Ok(Done::detail(format!("output contains \"{text}\""))),
                None => Ok(Done::detail(format!("ran `{run}`"))),
            }
        }
        Action::Look { on, yaw, pitch, relative } => {
            let id = id_of(launched, on)?;
            let (yaw_key, pitch_key) = if *relative { ("dyaw", "dpitch") } else { ("yaw", "pitch") };
            let mut args = Map::new();
            if let Some(yaw) = yaw {
                args.insert(yaw_key.to_owned(), Value::from(*yaw));
            }
            if let Some(pitch) = pitch {
                args.insert(pitch_key.to_owned(), Value::from(*pitch));
            }
            client_call(pool, &id, "input.look", args).await?;
            Ok(Done::detail(""))
        }
        Action::Key { on, key, action, hold_ticks } => {
            let id = id_of(launched, on)?;
            let mut args = Map::new();
            args.insert("key".to_owned(), Value::from(key.clone()));
            if let Some(action) = action {
                args.insert("action".to_owned(), Value::from(action.clone()));
            }
            if let Some(hold_ticks) = hold_ticks {
                args.insert("hold_ticks".to_owned(), Value::from(*hold_ticks));
            }
            client_call(pool, &id, "input.key", args).await?;
            Ok(Done::detail(""))
        }
        Action::Type { on, text } => {
            let id = id_of(launched, on)?;
            client_call(pool, &id, "input.type", keyed("text", text.clone())).await?;
            Ok(Done::detail(""))
        }
        Action::Chat { on, message } => {
            let id = id_of(launched, on)?;
            client_call(pool, &id, "chat.send", keyed("message", message.clone())).await?;
            Ok(Done::detail(""))
        }
        Action::Wait { on, ticks, seconds } => match (ticks, seconds) {
            (Some(ticks), _) => {
                let Some(on) = on else {
                    return Err("a wait in ticks needs `on`".to_owned());
                };
                let id = id_of(launched, on)?;
                client_call(pool, &id, "wait.ticks", keyed("ticks", *ticks)).await?;
                Ok(Done::detail(format!("waited {ticks} ticks")))
            }
            (None, Some(seconds)) => {
                tokio::time::sleep(Duration::from_secs_f64(*seconds)).await;
                Ok(Done::detail(format!("waited {seconds} s")))
            }
            (None, None) => Err("a wait needs `ticks` or `seconds`".to_owned()),
        },
        Action::WaitFor { on, op, path, matcher, timeout } => {
            let id = id_of(launched, on)?;
            let deadline = Instant::now() + *timeout;
            loop {
                let result = probe(pool, &id, op).await;
                let found = result.as_ref().ok().and_then(|value| lookup(value, path.as_deref()));
                if matcher.matches(found) {
                    return Ok(Done::detail(describe(path.as_deref(), matcher)));
                }
                if Instant::now() >= deadline {
                    return Err(match result {
                        Err(message) => format!("{op} never answered within {} s: {message}", timeout.as_secs()),
                        Ok(_) => mismatch(path.as_deref(), matcher, found),
                    });
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        }
        Action::Expect { on, op, path, matcher } => {
            let id = id_of(launched, on)?;
            let result = probe(pool, &id, op).await?;
            let found = lookup(&result, path.as_deref());
            if matcher.matches(found) {
                Ok(Done::detail(describe(path.as_deref(), matcher)))
            } else {
                Err(mismatch(path.as_deref(), matcher, found))
            }
        }
        Action::Screenshot { on, name } => {
            let id = id_of(launched, on)?;
            let file = screenshot_file(script, step, index, name.as_deref());
            let (shot, _png) = tools::take_screenshot_named(pool, Some(&id), None, &file)
                .await
                .map_err(|err| format!("{err:#}"))?;
            Ok(Done {
                detail: String::new(),
                screenshot: Some(shot.path),
            })
        }
        Action::Call { on, op, args, target, save_as } => {
            let id = id_of(launched, on)?;
            tools::call_op(pool, Some(&id), op, args.clone(), Some(*target))
                .await
                .map_err(|err| format!("{err:#}"))?;
            Ok(Done::detail(match save_as {
                Some(name) => format!("saved {name}"),
                None => String::new(),
            }))
        }
    }
}

async fn client_call(pool: &Pool, id: &str, op: &str, args: Map<String, Value>) -> Result<Value, String> {
    tools::call_op(pool, Some(id), op, args, Some(Target::Client))
        .await
        .map_err(|err| format!("{err:#}"))
}

async fn probe(pool: &Pool, id: &str, op: &str) -> Result<Value, String> {
    tools::call_op(pool, Some(id), op, Map::new(), Some(op_bridge(op)))
        .await
        .map_err(|err| format!("{err:#}"))
}

fn id_of(launched: &[Launched], alias: &str) -> Result<String, String> {
    launched
        .iter()
        .find(|instance| instance.alias == alias)
        .map(|instance| instance.output.id.clone())
        .ok_or_else(|| format!("instance `{alias}` is not running"))
}

fn keyed(name: &str, value: impl Into<Value>) -> Map<String, Value> {
    let mut args = Map::new();
    args.insert(name.to_owned(), value.into());
    args
}

fn command_output_contains(result: &Value, text: &str) -> bool {
    result
        .get("output")
        .and_then(Value::as_array)
        .is_some_and(|lines| lines.iter().filter_map(Value::as_str).any(|line| line.contains(text)))
}

fn output_text(result: &Value) -> String {
    match result.get("output").and_then(Value::as_array) {
        Some(lines) if !lines.is_empty() => lines.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" | "),
        _ => "no output".to_owned(),
    }
}

fn describe(path: Option<&str>, matcher: &Matcher) -> String {
    format!("{} {}", path.unwrap_or("the result"), matcher.describe())
}

fn mismatch(path: Option<&str>, matcher: &Matcher, found: Option<&Value>) -> String {
    let got = found.map_or_else(|| "no value".to_owned(), ToString::to_string);
    format!("{}: got {got}", describe(path, matcher))
}

/// `<test name>-<step name or index>`, safe as a file name.
fn screenshot_file(script: &Script, step: &Step, index: usize, name: Option<&str>) -> String {
    let suffix = step
        .name
        .as_deref()
        .or(name)
        .map(sanitize)
        .filter(|text| text.chars().any(char::is_alphanumeric))
        .unwrap_or_else(|| index.to_string());
    format!("{}-{suffix}", sanitize(&script.name))
}

fn sanitize(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '-' })
        .collect()
}

fn log_tail(script: &Script, launched: &[Launched], index: usize) -> String {
    let alias = index.checked_sub(1).and_then(|position| script.steps.get(position)).and_then(|step| step.action.on());
    let instance = alias
        .and_then(|alias| launched.iter().find(|instance| instance.alias == alias))
        .or_else(|| launched.last());
    tail(instance)
}

fn tail(instance: Option<&Launched>) -> String {
    let Some(instance) = instance else {
        return String::new();
    };
    match tools::project_root().ok().and_then(|root| instances::get(&root, &instance.output.id)) {
        Some(record) => launcher::log_tail(&record, FAILURE_LOG_LINES),
        None => String::new(),
    }
}

fn millis(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn op_bridge(op: &str) -> Target {
    if op == "screenshot" || CLIENT_OPS.iter().any(|prefix| op.starts_with(prefix)) {
        Target::Client
    } else {
        Target::Server
    }
}

pub fn lookup<'a>(result: &'a Value, path: Option<&str>) -> Option<&'a Value> {
    let Some(path) = path.filter(|path| !path.is_empty()) else {
        return Some(result);
    };
    let mut current = result;
    for segment in path.split('.') {
        current = match current {
            Value::Object(map) => map.get(segment)?,
            Value::Array(items) => items.get(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

fn equal(actual: &Value, expected: &Value) -> bool {
    match (actual.as_f64(), expected.as_f64()) {
        (Some(left), Some(right)) => left == right,
        _ => actual == expected,
    }
}

fn contains(actual: &Value, expected: &Value) -> bool {
    match expected {
        Value::String(needle) => match actual {
            Value::String(text) => text.contains(needle.as_str()),
            Value::Array(items) => items.iter().any(|item| text_of(item).contains(needle.as_str())),
            other => text_of(other).contains(needle.as_str()),
        },
        Value::Array(needles) => match actual {
            Value::Array(items) => needles.iter().all(|needle| items.iter().any(|item| equal(item, needle))),
            other => needles.iter().all(|needle| equal(other, needle)),
        },
        _ => false,
    }
}

fn compare(found: Option<&Value>, expected: &Value, ordering: fn(f64, f64) -> bool) -> bool {
    match (found.and_then(Value::as_f64), expected.as_f64()) {
        (Some(left), Some(right)) => ordering(left, right),
        _ => false,
    }
}

fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

pub fn junit(reports: &[Report]) -> String {
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites>\n");
    for report in reports {
        let result = &report.result;
        let cases = cases(result);
        let failures = cases.iter().filter(|case| case.failure.is_some()).count();
        xml.push_str(&format!(
            "  <testsuite name=\"{}\" tests=\"{}\" failures=\"{}\" time=\"{}\">\n",
            escape(&report.file),
            cases.len(),
            failures,
            seconds(result.duration_ms)
        ));
        for case in cases {
            xml.push_str(&format!(
                "    <testcase classname=\"{}\" name=\"{}\" time=\"{}\">\n",
                escape(&result.name),
                escape(&case.name),
                seconds(case.duration_ms)
            ));
            if let Some(failure) = &case.failure {
                xml.push_str(&format!(
                    "      <failure message=\"{}\">{}</failure>\n",
                    escape(&failure.message),
                    escape(&failure.log_tail)
                ));
            }
            xml.push_str("    </testcase>\n");
        }
        xml.push_str("  </testsuite>\n");
    }
    xml.push_str("</testsuites>\n");
    xml
}

struct Case {
    name: String,
    duration_ms: u64,
    failure: Option<Failure>,
}

fn cases(result: &TestResult) -> Vec<Case> {
    let mut cases: Vec<Case> = result
        .steps
        .iter()
        .map(|step| Case {
            name: format!("{} {}", step.index, step.label()),
            duration_ms: step.duration_ms,
            failure: (!step.passed).then(|| Failure {
                index: step.index,
                message: step.detail.clone(),
                log_tail: result.failure.as_ref().map(|failure| failure.log_tail.clone()).unwrap_or_default(),
            }),
        })
        .collect();
    // A failure no step carries: a bad script, a failed launch, a timeout.
    if let Some(failure) = &result.failure
        && !result.steps.iter().any(|step| step.index == failure.index && !step.passed)
    {
        let name = if failure.index == 0 {
            "script".to_owned()
        } else {
            format!("step {}", failure.index)
        };
        cases.push(Case {
            name,
            duration_ms: 0,
            failure: Some(failure.clone()),
        });
    }
    cases
}

fn seconds(millis: u64) -> String {
    format!("{}.{:03}", millis / 1000, millis % 1000)
}

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

fn parse_instances(value: Option<&Yaml>) -> anyhow::Result<Vec<Instance>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let map = mapping(value, "`instances`")?;
    let mut instances: Vec<Instance> = Vec::new();
    for (alias, spec) in map {
        let alias = alias.as_str().ok_or_else(|| anyhow!("`instances`: aliases must be strings"))?;
        let ctx = format!("instance `{alias}`");
        let spec = mapping(spec, &ctx)?;
        check_keys(spec, &["side", "join", "headless"], &ctx)?;
        let side = match req_string(spec, "side", &ctx)?.as_str() {
            "client" => Side::Client,
            "server" => Side::Server,
            other => bail!("{ctx}: `side` must be `client` or `server`, not `{other}`"),
        };
        let join = opt_string(spec, "join", &ctx)?;
        if let Some(join) = &join {
            if side != Side::Client {
                bail!("{ctx}: only a client can join a server");
            }
            match instances.iter().find(|instance| instance.alias == *join) {
                Some(target) if target.side == Side::Server => {}
                Some(_) => bail!("{ctx}: `join` needs a server alias, `{join}` is a client"),
                None => bail!("{ctx}: `join` needs a server alias declared before it, unknown `{join}`"),
            }
        }
        instances.push(Instance {
            alias: alias.to_owned(),
            side,
            join,
            headless: opt_bool(spec, "headless", &ctx)?.unwrap_or(true),
        });
    }
    Ok(instances)
}

fn parse_step(instances: &[Instance], index: usize, value: &Yaml) -> anyhow::Result<Step> {
    let ctx = format!("step {index}");
    let map = mapping(value, &ctx)?;
    let mut name = None;
    let mut action: Option<(&str, &Yaml)> = None;
    for (key, value) in map {
        let key = key.as_str().ok_or_else(|| anyhow!("{ctx}: keys must be strings"))?;
        if key == "name" {
            name = Some(as_string(value, &ctx, "name")?);
        } else if action.is_some() {
            bail!("{ctx}: a step holds exactly one action");
        } else {
            action = Some((key, value));
        }
    }
    let (key, value) = action.ok_or_else(|| anyhow!("{ctx}: has no action"))?;
    Ok(Step {
        name,
        action: parse_action(instances, &ctx, key, value)?,
    })
}

fn parse_action(instances: &[Instance], ctx: &str, key: &str, value: &Yaml) -> anyhow::Result<Action> {
    if !ACTIONS.contains(&key) {
        bail!("{ctx}: unknown action `{key}`; expected one of {}", ACTIONS.join(", "));
    }
    let ctx = format!("{ctx} `{key}`");
    let map = mapping(value, &ctx)?;
    let action = match key {
        "command" => {
            check_keys(map, &["on", "run", "expect_contains"], &ctx)?;
            Action::Command {
                on: resolve_on(instances, &ctx, map, Target::Server)?,
                run: req_string(map, "run", &ctx)?,
                expect_contains: opt_string(map, "expect_contains", &ctx)?,
            }
        }
        "look" => {
            check_keys(map, &["on", "yaw", "pitch", "relative"], &ctx)?;
            let yaw = opt_f64(map, "yaw", &ctx)?;
            let pitch = opt_f64(map, "pitch", &ctx)?;
            if yaw.is_none() && pitch.is_none() {
                bail!("{ctx}: needs `yaw`, `pitch` or both");
            }
            Action::Look {
                on: resolve_on(instances, &ctx, map, Target::Client)?,
                yaw,
                pitch,
                relative: opt_bool(map, "relative", &ctx)?.unwrap_or(false),
            }
        }
        "key" => {
            check_keys(map, &["on", "key", "action", "hold_ticks"], &ctx)?;
            Action::Key {
                on: resolve_on(instances, &ctx, map, Target::Client)?,
                key: req_string(map, "key", &ctx)?,
                action: opt_string(map, "action", &ctx)?,
                hold_ticks: opt_u32(map, "hold_ticks", &ctx)?,
            }
        }
        "type" => {
            check_keys(map, &["on", "text"], &ctx)?;
            Action::Type {
                on: resolve_on(instances, &ctx, map, Target::Client)?,
                text: req_string(map, "text", &ctx)?,
            }
        }
        "chat" => {
            check_keys(map, &["on", "message"], &ctx)?;
            Action::Chat {
                on: resolve_on(instances, &ctx, map, Target::Client)?,
                message: req_string(map, "message", &ctx)?,
            }
        }
        "wait" => {
            check_keys(map, &["on", "ticks", "seconds"], &ctx)?;
            let ticks = opt_u32(map, "ticks", &ctx)?;
            let seconds = opt_f64(map, "seconds", &ctx)?;
            let on = match (ticks, seconds) {
                (Some(_), Some(_)) => bail!("{ctx}: takes `ticks` or `seconds`, not both"),
                (Some(_), None) => Some(resolve_on(instances, &ctx, map, Target::Client)?),
                (None, Some(_)) => match opt_string(map, "on", &ctx)? {
                    Some(alias) => {
                        check_alias(instances, &ctx, &alias)?;
                        Some(alias)
                    }
                    None => None,
                },
                (None, None) => bail!("{ctx}: needs `ticks` or `seconds`"),
            };
            Action::Wait { on, ticks, seconds }
        }
        "wait_for" => {
            let mut allowed = vec!["on", "op", "path", "timeout"];
            allowed.extend(MATCHERS);
            check_keys(map, &allowed, &ctx)?;
            let op = req_string(map, "op", &ctx)?;
            Action::WaitFor {
                on: resolve_on(instances, &ctx, map, op_bridge(&op))?,
                path: opt_string(map, "path", &ctx)?,
                matcher: parse_matcher(map, &ctx)?,
                timeout: Duration::from_secs(opt_u64(map, "timeout", &ctx)?.unwrap_or(DEFAULT_WAIT_FOR_TIMEOUT)),
                op,
            }
        }
        "expect" => {
            let mut allowed = vec!["on", "op", "path"];
            allowed.extend(MATCHERS);
            check_keys(map, &allowed, &ctx)?;
            let op = req_string(map, "op", &ctx)?;
            Action::Expect {
                on: resolve_on(instances, &ctx, map, op_bridge(&op))?,
                path: opt_string(map, "path", &ctx)?,
                matcher: parse_matcher(map, &ctx)?,
                op,
            }
        }
        "screenshot" => {
            check_keys(map, &["on", "name"], &ctx)?;
            Action::Screenshot {
                on: resolve_on(instances, &ctx, map, Target::Client)?,
                name: opt_string(map, "name", &ctx)?,
            }
        }
        _ => {
            check_keys(map, &["on", "op", "args", "target", "save_as"], &ctx)?;
            let op = req_string(map, "op", &ctx)?;
            let target = match opt_string(map, "target", &ctx)?.as_deref() {
                Some("client") => Target::Client,
                Some("server") => Target::Server,
                Some(other) => bail!("{ctx}: `target` must be `client` or `server`, not `{other}`"),
                None => op_bridge(&op),
            };
            Action::Call {
                on: resolve_on(instances, &ctx, map, target)?,
                args: parse_args(map.get("args"), &ctx)?,
                target,
                save_as: opt_string(map, "save_as", &ctx)?,
                op,
            }
        }
    };
    Ok(action)
}

fn parse_matcher(map: &Mapping, ctx: &str) -> anyhow::Result<Matcher> {
    let found: Vec<(&str, &Yaml)> = map
        .iter()
        .filter_map(|(key, value)| key.as_str().filter(|key| MATCHERS.contains(key)).map(|key| (key, value)))
        .collect();
    let [(key, value)] = found.as_slice() else {
        let found: Vec<&str> = found.iter().map(|(key, _)| *key).collect();
        if found.is_empty() {
            bail!("{ctx}: needs one of {}", MATCHERS.join(", "));
        }
        bail!("{ctx}: takes exactly one matcher, found {}", found.join(", "));
    };
    Ok(match *key {
        "equals" => Matcher::Equals(to_json(value, ctx)?),
        "not_equals" => Matcher::NotEquals(to_json(value, ctx)?),
        "contains" => Matcher::Contains(to_json(value, ctx)?),
        "gt" => Matcher::Gt(to_json(value, ctx)?),
        "lt" => Matcher::Lt(to_json(value, ctx)?),
        _ => Matcher::Exists(value.as_bool().ok_or_else(|| anyhow!("{ctx}: `exists` must be true or false"))?),
    })
}

fn parse_args(value: Option<&Yaml>, ctx: &str) -> anyhow::Result<Map<String, Value>> {
    let Some(value) = value else {
        return Ok(Map::new());
    };
    match to_json(value, ctx)? {
        Value::Object(args) => Ok(args),
        _ => bail!("{ctx}: `args` must be a map"),
    }
}

fn resolve_on(instances: &[Instance], ctx: &str, map: &Mapping, target: Target) -> anyhow::Result<String> {
    if let Some(alias) = opt_string(map, "on", ctx)? {
        check_alias(instances, ctx, &alias)?;
        return Ok(alias);
    }
    let candidates: Vec<&Instance> = match target {
        Target::Client => instances.iter().filter(|instance| instance.side == Side::Client).collect(),
        // A dedicated server answers server ops; a lone client answers through its integrated server.
        Target::Server => {
            let dedicated: Vec<&Instance> = instances.iter().filter(|instance| instance.side == Side::Server).collect();
            if dedicated.is_empty() {
                instances.iter().filter(|instance| instance.side == Side::Client).collect()
            } else {
                dedicated
            }
        }
    };
    match candidates.as_slice() {
        [only] => Ok(only.alias.clone()),
        [] => bail!("{ctx}: no instance can serve it; add `on` or declare one (declared: {})", aliases(instances)),
        _ => bail!("{ctx}: several instances can serve it; add `on` (declared: {})", aliases(instances)),
    }
}

fn check_alias(instances: &[Instance], ctx: &str, alias: &str) -> anyhow::Result<()> {
    if instances.iter().any(|instance| instance.alias == alias) {
        return Ok(());
    }
    bail!("{ctx}: unknown instance `{alias}`; declared: {}", aliases(instances))
}

fn aliases(instances: &[Instance]) -> String {
    if instances.is_empty() {
        return "none".to_owned();
    }
    instances.iter().map(|instance| instance.alias.as_str()).collect::<Vec<_>>().join(", ")
}

fn mapping<'a>(value: &'a Yaml, ctx: &str) -> anyhow::Result<&'a Mapping> {
    value.as_mapping().ok_or_else(|| anyhow!("{ctx} must be a map"))
}

fn check_keys(map: &Mapping, allowed: &[&str], ctx: &str) -> anyhow::Result<()> {
    for key in map.keys() {
        let key = key.as_str().ok_or_else(|| anyhow!("{ctx}: keys must be strings"))?;
        if !allowed.contains(&key) {
            bail!("{ctx}: unknown key `{key}`; expected one of {}", allowed.join(", "));
        }
    }
    Ok(())
}

fn req<'a>(map: &'a Mapping, key: &str, ctx: &str) -> anyhow::Result<&'a Yaml> {
    map.get(key).ok_or_else(|| anyhow!("{ctx}: missing `{key}`"))
}

fn req_string(map: &Mapping, key: &str, ctx: &str) -> anyhow::Result<String> {
    as_string(req(map, key, ctx)?, ctx, key)
}

fn opt_string(map: &Mapping, key: &str, ctx: &str) -> anyhow::Result<Option<String>> {
    match map.get(key) {
        Some(value) => Ok(Some(as_string(value, ctx, key)?)),
        None => Ok(None),
    }
}

fn opt_u64(map: &Mapping, key: &str, ctx: &str) -> anyhow::Result<Option<u64>> {
    match map.get(key) {
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| anyhow!("{ctx}: `{key}` must be a non-negative integer")),
        None => Ok(None),
    }
}

fn opt_u32(map: &Mapping, key: &str, ctx: &str) -> anyhow::Result<Option<u32>> {
    match opt_u64(map, key, ctx)? {
        Some(value) => u32::try_from(value)
            .map(Some)
            .map_err(|_| anyhow!("{ctx}: `{key}` must be at most {}", u32::MAX)),
        None => Ok(None),
    }
}

fn opt_f64(map: &Mapping, key: &str, ctx: &str) -> anyhow::Result<Option<f64>> {
    match map.get(key) {
        Some(value) => value.as_f64().map(Some).ok_or_else(|| anyhow!("{ctx}: `{key}` must be a number")),
        None => Ok(None),
    }
}

fn opt_bool(map: &Mapping, key: &str, ctx: &str) -> anyhow::Result<Option<bool>> {
    match map.get(key) {
        Some(value) => value.as_bool().map(Some).ok_or_else(|| anyhow!("{ctx}: `{key}` must be true or false")),
        None => Ok(None),
    }
}

fn as_string(value: &Yaml, ctx: &str, key: &str) -> anyhow::Result<String> {
    value.as_str().map(str::to_owned).ok_or_else(|| anyhow!("{ctx}: `{key}` must be a string"))
}

fn to_json(value: &Yaml, ctx: &str) -> anyhow::Result<Value> {
    Ok(match value {
        Yaml::Null => Value::Null,
        Yaml::Bool(flag) => Value::Bool(*flag),
        Yaml::Number(number) => number_value(number).ok_or_else(|| anyhow!("{ctx}: unsupported number"))?,
        Yaml::String(text) => Value::String(text.clone()),
        Yaml::Sequence(items) => Value::Array(
            items
                .iter()
                .map(|item| to_json(item, ctx))
                .collect::<anyhow::Result<Vec<_>>>()?,
        ),
        Yaml::Mapping(map) => {
            let mut object = Map::new();
            for (key, value) in map {
                let key = key.as_str().ok_or_else(|| anyhow!("{ctx}: only string keys are supported"))?;
                object.insert(key.to_owned(), to_json(value, ctx)?);
            }
            Value::Object(object)
        }
        Yaml::Tagged(_) => bail!("{ctx}: tagged values are not supported"),
    })
}

fn number_value(number: &serde_yaml_ng::Number) -> Option<Value> {
    if let Some(value) = number.as_i64() {
        return Some(Value::from(value));
    }
    if let Some(value) = number.as_u64() {
        return Some(Value::from(value));
    }
    number.as_f64().and_then(serde_json::Number::from_f64).map(Value::Number)
}

#[cfg(test)]
mod tests {
    #[test]
    fn expand_replaces_directories_with_their_yaml_files() {
        let dir = tempfile::tempdir().unwrap();
        let e2e = dir.path().join("e2e");
        fs::create_dir_all(e2e.join("nested")).unwrap();
        fs::write(e2e.join("b.yaml"), "").unwrap();
        fs::write(e2e.join("nested/a.yaml"), "").unwrap();
        fs::write(e2e.join("notes.txt"), "").unwrap();
        let single = dir.path().join("one.yaml");

        let files = expand(vec![single.clone(), e2e.clone()]).unwrap();

        assert_eq!(files, [single, e2e.join("b.yaml"), e2e.join("nested/a.yaml")]);
    }

    use super::*;
    use serde_json::json;

    const SMOKE: &str = r#"
name: smoke
timeout: 300
keep: false
instances:
  server: {side: server}
  player: {side: client, join: server, headless: true}
steps:
  - command: {on: server, run: "time set noon"}
  - name: aim
    look: {on: player, yaw: 90, pitch: 0}
  - key: {on: player, key: forward, action: hold, hold_ticks: 40}
  - type: {on: player, text: "hello"}
  - chat: {on: player, message: "hi"}
  - wait: {on: player, ticks: 45}
  - wait: {seconds: 2}
  - wait_for: {on: player, op: client.status, path: world_loaded, equals: true, timeout: 60}
  - expect: {on: player, op: client.player, path: creative, equals: true}
  - screenshot: {on: player, name: after-walk}
  - call: {on: player, op: some.op, args: {}, target: client, save_as: last}
"#;

    fn error(yaml: &str) -> String {
        format!("{:#}", parse(yaml).expect_err("the script should be rejected"))
    }

    fn instance(alias: &str, side: Side) -> Instance {
        Instance {
            alias: alias.to_owned(),
            side,
            join: None,
            headless: true,
        }
    }

    #[test]
    fn parses_every_action_of_the_format() {
        let script = parse(SMOKE).unwrap();

        assert_eq!(script.name, "smoke");
        assert_eq!(script.timeout, Duration::from_secs(300));
        assert!(!script.keep);
        assert_eq!(script.instances, [instance("server", Side::Server), Instance {
            alias: "player".to_owned(),
            side: Side::Client,
            join: Some("server".to_owned()),
            headless: true,
        }]);
        assert_eq!(script.steps.len(), 11);
        assert_eq!(
            script.steps[0].action,
            Action::Command {
                on: "server".to_owned(),
                run: "time set noon".to_owned(),
                expect_contains: None,
            }
        );
        assert_eq!(script.steps[1].name.as_deref(), Some("aim"));
        assert_eq!(
            script.steps[1].action,
            Action::Look {
                on: "player".to_owned(),
                yaw: Some(90.0),
                pitch: Some(0.0),
                relative: false,
            }
        );
        assert_eq!(
            script.steps[2].action,
            Action::Key {
                on: "player".to_owned(),
                key: "forward".to_owned(),
                action: Some("hold".to_owned()),
                hold_ticks: Some(40),
            }
        );
        assert_eq!(script.steps[3].action, Action::Type { on: "player".to_owned(), text: "hello".to_owned() });
        assert_eq!(script.steps[4].action, Action::Chat { on: "player".to_owned(), message: "hi".to_owned() });
        assert_eq!(script.steps[5].action, Action::Wait { on: Some("player".to_owned()), ticks: Some(45), seconds: None });
        assert_eq!(script.steps[6].action, Action::Wait { on: None, ticks: None, seconds: Some(2.0) });
        assert_eq!(
            script.steps[7].action,
            Action::WaitFor {
                on: "player".to_owned(),
                op: "client.status".to_owned(),
                path: Some("world_loaded".to_owned()),
                matcher: Matcher::Equals(json!(true)),
                timeout: Duration::from_secs(60),
            }
        );
        assert_eq!(
            script.steps[8].action,
            Action::Expect {
                on: "player".to_owned(),
                op: "client.player".to_owned(),
                path: Some("creative".to_owned()),
                matcher: Matcher::Equals(json!(true)),
            }
        );
        assert_eq!(
            script.steps[9].action,
            Action::Screenshot { on: "player".to_owned(), name: Some("after-walk".to_owned()) }
        );
        assert_eq!(
            script.steps[10].action,
            Action::Call {
                on: "player".to_owned(),
                op: "some.op".to_owned(),
                args: Map::new(),
                target: Target::Client,
                save_as: Some("last".to_owned()),
            }
        );
    }

    #[test]
    fn the_timeout_of_the_test_and_of_a_wait_for_have_defaults() {
        let script = parse("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - wait_for: {op: client.status, path: world_loaded, equals: true}\n").unwrap();

        assert_eq!(script.timeout, Duration::from_secs(DEFAULT_TIMEOUT));
        assert!(!script.keep);
        assert_eq!(
            script.steps[0].action,
            Action::WaitFor {
                on: "p".to_owned(),
                op: "client.status".to_owned(),
                path: Some("world_loaded".to_owned()),
                matcher: Matcher::Equals(json!(true)),
                timeout: Duration::from_secs(DEFAULT_WAIT_FOR_TIMEOUT),
            }
        );
    }

    #[test]
    fn an_unknown_action_names_the_step_and_the_known_actions() {
        let message = error("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - look: {on: p, yaw: 1}\n  - jump: {on: p}\n");

        assert!(message.contains("step 2"), "{message}");
        assert!(message.contains("unknown action `jump`"), "{message}");
        assert!(message.contains("command"), "{message}");
    }

    #[test]
    fn an_unknown_alias_names_the_step_and_the_declared_aliases() {
        let message = error("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - look: {on: q, yaw: 1}\n");

        assert!(message.contains("step 1"), "{message}");
        assert!(message.contains("unknown instance `q`"), "{message}");
        assert!(message.contains("declared: p"), "{message}");
    }

    #[test]
    fn a_missing_field_names_the_step() {
        let message = error("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - look: {on: p}\n");
        assert!(message.contains("step 1 `look`"), "{message}");
        assert!(message.contains("needs `yaw`"), "{message}");

        let message = error("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - chat: {on: p}\n");
        assert!(message.contains("step 1 `chat`"), "{message}");
        assert!(message.contains("missing `message`"), "{message}");

        let message = error("steps: []\n");
        assert!(message.contains("missing `name`"), "{message}");

        let message = error("name: t\n");
        assert!(message.contains("no `steps`"), "{message}");
    }

    #[test]
    fn a_step_takes_exactly_one_action() {
        let message = error("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - look: {on: p, yaw: 1}\n    chat: {on: p, message: hi}\n");

        assert!(message.contains("step 1"), "{message}");
        assert!(message.contains("exactly one action"), "{message}");

        let message = error("name: t\nsteps:\n  - name: only a name\n");
        assert!(message.contains("step 1"), "{message}");
        assert!(message.contains("no action"), "{message}");
    }

    #[test]
    fn unknown_keys_and_wrong_types_are_rejected() {
        let message = error("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - look: {on: p, yaw: 1, roll: 2}\n");
        assert!(message.contains("step 1 `look`"), "{message}");
        assert!(message.contains("unknown key `roll`"), "{message}");

        let message = error("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - look: {on: p, yaw: left}\n");
        assert!(message.contains("`yaw` must be a number"), "{message}");

        let message = error("name: t\ninstances:\n  p: {side: boat}\nsteps: []\n");
        assert!(message.contains("instance `p`"), "{message}");
        assert!(message.contains("`side` must be `client` or `server`"), "{message}");

        let message = error("name: t\nsteps: nope\n");
        assert!(message.contains("`steps` must be a list"), "{message}");

        let message = error("name: t\nsteps:\n  - wait: {ticks: 1}\n");
        assert!(message.contains("no instance can serve it"), "{message}");
    }

    #[test]
    fn a_probe_needs_exactly_one_matcher() {
        let message = error("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - expect: {on: p, op: client.player, path: creative}\n");
        assert!(message.contains("step 1 `expect`"), "{message}");
        assert!(message.contains("needs one of equals"), "{message}");

        let message = error("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - expect: {on: p, op: client.player, equals: 1, gt: 2}\n");
        assert!(message.contains("exactly one matcher"), "{message}");

        let message = error("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - expect: {on: p, op: client.player, exists: maybe}\n");
        assert!(message.contains("`exists` must be true or false"), "{message}");
    }

    #[test]
    fn a_wait_takes_ticks_or_seconds_and_only_ticks_need_an_instance() {
        let both = error("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - wait: {on: p, ticks: 1, seconds: 1}\n");
        assert!(both.contains("`ticks` or `seconds`, not both"), "{both}");

        let neither = error("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - wait: {on: p}\n");
        assert!(neither.contains("needs `ticks` or `seconds`"), "{neither}");

        let seconds = parse("name: t\nsteps:\n  - wait: {seconds: 0.5}\n").unwrap();
        assert_eq!(seconds.steps[0].action, Action::Wait { on: None, ticks: None, seconds: Some(0.5) });

        let unknown = error("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - wait: {on: q, seconds: 1}\n");
        assert!(unknown.contains("unknown instance `q`"), "{unknown}");
    }

    #[test]
    fn a_client_joins_a_server_alias_declared_before_it() {
        let script = parse("name: t\ninstances:\n  s: {side: server}\n  p: {side: client, join: s}\nsteps: []\n").unwrap();

        assert_eq!(script.instances[1].join.as_deref(), Some("s"));
        assert!(script.instances[1].headless);

        let unknown = error("name: t\ninstances:\n  p: {side: client, join: s}\nsteps: []\n");
        assert!(unknown.contains("unknown `s`"), "{unknown}");

        let client = error("name: t\ninstances:\n  a: {side: client}\n  p: {side: client, join: a}\nsteps: []\n");
        assert!(client.contains("`a` is a client"), "{client}");

        let server = error("name: t\ninstances:\n  s: {side: server}\n  other: {side: server, join: s}\nsteps: []\n");
        assert!(server.contains("only a client can join a server"), "{server}");
    }

    #[test]
    fn an_omitted_on_is_the_only_instance_that_can_serve_the_action() {
        let only = parse("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - command: {run: \"time set day\"}\n  - look: {yaw: 1}\n").unwrap();
        assert_eq!(only.steps[0].action.on(), Some("p"));
        assert_eq!(only.steps[1].action.on(), Some("p"));

        let both = parse("name: t\ninstances:\n  s: {side: server}\n  p: {side: client}\nsteps:\n  - command: {run: \"time set day\"}\n  - look: {yaw: 1}\n  - expect: {op: client.player, path: creative, equals: true}\n  - expect: {op: server.status, path: dedicated, equals: true}\n  - call: {op: server.status, target: client}\n").unwrap();
        assert_eq!(both.steps[0].action.on(), Some("s"));
        assert_eq!(both.steps[1].action.on(), Some("p"));
        assert_eq!(both.steps[2].action.on(), Some("p"));
        assert_eq!(both.steps[3].action.on(), Some("s"));
        assert_eq!(both.steps[4].action.on(), Some("p"));
    }

    #[test]
    fn an_ambiguous_or_impossible_default_on_is_an_error() {
        let several = error("name: t\ninstances:\n  a: {side: client}\n  b: {side: client}\nsteps:\n  - look: {yaw: 1}\n");
        assert!(several.contains("step 1 `look`"), "{several}");
        assert!(several.contains("several instances"), "{several}");
        assert!(several.contains("declared: a, b"), "{several}");

        let none = error("name: t\ninstances:\n  s: {side: server}\nsteps:\n  - look: {yaw: 1}\n");
        assert!(none.contains("no instance can serve it"), "{none}");
        assert!(none.contains("declared: s"), "{none}");
    }

    #[test]
    fn a_call_takes_its_bridge_from_the_op_unless_it_names_one() {
        let script = parse("name: t\ninstances:\n  s: {side: server}\n  p: {side: client}\nsteps:\n  - call: {op: input.held}\n  - call: {op: players.list}\n  - call: {op: players.list, target: client, args: {limit: 1}}\n").unwrap();

        assert_eq!(script.steps[0].action, Action::Call {
            on: "p".to_owned(),
            op: "input.held".to_owned(),
            args: Map::new(),
            target: Target::Client,
            save_as: None,
        });
        assert_eq!(script.steps[1].action.on(), Some("s"));
        assert_eq!(script.steps[2].action.on(), Some("p"));
        assert_eq!(script.steps[2].action, Action::Call {
            on: "p".to_owned(),
            op: "players.list".to_owned(),
            args: Map::from_iter([("limit".to_owned(), json!(1))]),
            target: Target::Client,
            save_as: None,
        });

        let message = error("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - call: {op: a.b, target: both}\n");
        assert!(message.contains("`target` must be `client` or `server`"), "{message}");

        let message = error("name: t\ninstances:\n  p: {side: client}\nsteps:\n  - call: {op: a.b, args: [1]}\n");
        assert!(message.contains("`args` must be a map"), "{message}");
    }

    #[test]
    fn a_path_walks_objects_and_array_indexes() {
        let result = json!({
            "block_pos": {"x": 12, "y": 64, "z": -3},
            "hotbar": [{"empty": true}, {"empty": false}],
            "name": "player",
            "nothing": null
        });

        assert_eq!(lookup(&result, Some("block_pos.x")), Some(&json!(12)));
        assert_eq!(lookup(&result, Some("hotbar.0.empty")), Some(&json!(true)));
        assert_eq!(lookup(&result, Some("hotbar.1.empty")), Some(&json!(false)));
        assert_eq!(lookup(&result, Some("name")), Some(&json!("player")));
        assert_eq!(lookup(&result, Some("nothing")), Some(&Value::Null));
        assert_eq!(lookup(&result, None), Some(&result));
        assert_eq!(lookup(&result, Some("")), Some(&result));

        assert_eq!(lookup(&result, Some("block_pos.w")), None);
        assert_eq!(lookup(&result, Some("hotbar.9.empty")), None);
        assert_eq!(lookup(&result, Some("hotbar.x")), None);
        assert_eq!(lookup(&result, Some("name.length")), None);
        assert_eq!(lookup(&result, Some("missing")), None);
    }

    #[test]
    fn equals_and_not_equals_compare_numbers_by_value() {
        let equals = Matcher::Equals(json!(true));
        assert!(equals.matches(Some(&json!(true))));
        assert!(!equals.matches(Some(&json!(false))));
        assert!(!equals.matches(None));

        assert!(Matcher::Equals(json!(64)).matches(Some(&json!(64.0))));
        assert!(Matcher::Equals(json!("noon")).matches(Some(&json!("noon"))));
        assert!(!Matcher::Equals(json!("noon")).matches(Some(&json!("day"))));

        let differs = Matcher::NotEquals(json!(1));
        assert!(differs.matches(Some(&json!(2))));
        assert!(!differs.matches(Some(&json!(1))));
        assert!(differs.matches(None));
    }

    #[test]
    fn contains_takes_a_string_or_a_list() {
        assert!(Matcher::Contains(json!("Set the time")).matches(Some(&json!("Set the time to 6000"))));
        assert!(!Matcher::Contains(json!("night")).matches(Some(&json!("Set the time to 6000"))));
        assert!(Matcher::Contains(json!("world")).matches(Some(&json!(["world", "nether"]))));
        assert!(!Matcher::Contains(json!("end")).matches(Some(&json!(["world", "nether"]))));

        assert!(Matcher::Contains(json!(["a", "b"])).matches(Some(&json!(["c", "b", "a"]))));
        assert!(!Matcher::Contains(json!(["a", "b"])).matches(Some(&json!(["a", "c"]))));
        assert!(Matcher::Contains(json!(["a"])).matches(Some(&json!("a"))));

        assert!(!Matcher::Contains(json!("x")).matches(None));
        assert!(!Matcher::Contains(json!(1)).matches(Some(&json!(1))));
    }

    #[test]
    fn gt_and_lt_only_compare_numbers() {
        assert!(Matcher::Gt(json!(5)).matches(Some(&json!(6))));
        assert!(!Matcher::Gt(json!(5)).matches(Some(&json!(5))));
        assert!(Matcher::Lt(json!(5)).matches(Some(&json!(4.5))));
        assert!(!Matcher::Lt(json!(5)).matches(Some(&json!(5))));

        assert!(!Matcher::Gt(json!(5)).matches(Some(&json!("6"))));
        assert!(!Matcher::Lt(json!(5)).matches(None));
    }

    #[test]
    fn exists_looks_at_the_path_not_at_the_value() {
        assert!(Matcher::Exists(true).matches(Some(&Value::Null)));
        assert!(Matcher::Exists(true).matches(Some(&json!(false))));
        assert!(!Matcher::Exists(true).matches(None));

        assert!(Matcher::Exists(false).matches(None));
        assert!(!Matcher::Exists(false).matches(Some(&Value::Null)));
    }

    #[test]
    fn a_command_expectation_reads_the_captured_output() {
        let result = json!({"command": "time set noon", "ok": true, "output": ["Set the time to 6000"], "truncated": false});

        assert!(command_output_contains(&result, "Set the time"));
        assert!(!command_output_contains(&result, "night"));
        assert!(!command_output_contains(&json!({"ok": true}), "anything"));
        assert_eq!(output_text(&result), "Set the time to 6000");
        assert_eq!(output_text(&json!({"ok": true})), "no output");
    }

    #[test]
    fn a_screenshot_file_is_named_after_the_test_and_the_step() {
        let script = parse(SMOKE).unwrap();
        let named = &script.steps[9];
        let unnamed = &script.steps[0];

        assert_eq!(screenshot_file(&script, named, 10, Some("after-walk")), "smoke-after-walk");
        assert_eq!(screenshot_file(&script, unnamed, 1, None), "smoke-1");
        assert_eq!(screenshot_file(&script, &script.steps[1], 2, None), "smoke-aim");
        assert_eq!(screenshot_file(&script, unnamed, 3, Some("a b/c")), "smoke-a-b-c");
        assert_eq!(screenshot_file(&script, unnamed, 4, Some("..")), "smoke-4");
    }

    #[test]
    fn a_step_line_and_its_progress_message_name_the_step() {
        let ok = StepResult {
            index: 3,
            name: None,
            action: "look".to_owned(),
            passed: true,
            duration_ms: 12,
            detail: String::new(),
            screenshot: None,
        };
        let failed = StepResult {
            index: 4,
            name: Some("creative".to_owned()),
            action: "expect".to_owned(),
            passed: false,
            duration_ms: 7,
            detail: "creative equals true: got false".to_owned(),
            screenshot: None,
        };

        assert_eq!(ok.line(), "  ok   3 look (12 ms)");
        assert_eq!(ok.progress(7), "step 3/7 look: ok (12 ms)");
        assert_eq!(failed.line(), "  FAIL 4 expect creative: creative equals true: got false");
        assert_eq!(failed.progress(7), "step 4/7 expect creative: FAIL creative equals true: got false");
    }

    #[test]
    fn a_run_that_never_started_reports_the_message() {
        let result = TestResult::invalid("smoke", ".mccode/e2e/smoke.yaml: step 1: unknown action `jump`");

        assert!(!result.passed);
        assert!(result.steps.is_empty());
        let failure = result.failure.unwrap();
        assert_eq!(failure.index, 0);
        assert!(failure.message.contains("unknown action"));
        assert!(failure.log_tail.is_empty());
    }

    #[test]
    fn junit_escapes_the_five_xml_characters() {
        assert_eq!(escape("a & b < c > d \" e ' f"), "a &amp; b &lt; c &gt; d &quot; e &apos; f");
        assert_eq!(escape("plain"), "plain");
    }

    #[test]
    fn junit_writes_one_suite_per_file_and_one_case_per_step() {
        let result = TestResult {
            name: "smoke".to_owned(),
            passed: false,
            duration_ms: 1500,
            steps: vec![
                StepResult {
                    index: 1,
                    name: None,
                    action: "look".to_owned(),
                    passed: true,
                    duration_ms: 12,
                    detail: String::new(),
                    screenshot: None,
                },
                StepResult {
                    index: 2,
                    name: None,
                    action: "expect".to_owned(),
                    passed: false,
                    duration_ms: 40,
                    detail: "creative equals true: got \"false\" & <none>".to_owned(),
                    screenshot: None,
                },
            ],
            failure: Some(Failure {
                index: 2,
                message: "creative equals true: got \"false\" & <none>".to_owned(),
                log_tail: "[12:00] <crash>".to_owned(),
            }),
        };
        let reports = [Report { file: ".mccode/e2e/smoke.yaml".to_owned(), result }];

        let xml = junit(&reports);

        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites>"), "{xml}");
        assert!(xml.contains("<testsuite name=\".mccode/e2e/smoke.yaml\" tests=\"2\" failures=\"1\" time=\"1.500\">"), "{xml}");
        assert!(xml.contains("<testcase classname=\"smoke\" name=\"1 look\" time=\"0.012\">"), "{xml}");
        assert!(
            xml.contains("<failure message=\"creative equals true: got &quot;false&quot; &amp; &lt;none&gt;\">[12:00] &lt;crash&gt;</failure>"),
            "{xml}"
        );
        assert!(xml.ends_with("</testsuites>\n"), "{xml}");
        assert_eq!(xml.matches("<testcase").count(), 2, "{xml}");
    }

    #[test]
    fn junit_adds_a_case_for_a_failure_no_step_carries() {
        let invalid = TestResult::invalid("smoke", "bad script");
        let timed_out = TestResult {
            name: "smoke".to_owned(),
            passed: false,
            duration_ms: 300_000,
            steps: vec![StepResult {
                index: 1,
                name: None,
                action: "look".to_owned(),
                passed: true,
                duration_ms: 5,
                detail: String::new(),
                screenshot: None,
            }],
            failure: Some(Failure {
                index: 2,
                message: "the test timed out after 300 s".to_owned(),
                log_tail: String::new(),
            }),
        };

        let xml = junit(&[
            Report { file: "a.yaml".to_owned(), result: invalid },
            Report { file: "b.yaml".to_owned(), result: timed_out },
        ]);

        assert!(xml.contains("<testsuite name=\"a.yaml\" tests=\"1\" failures=\"1\" time=\"0.000\">"), "{xml}");
        assert!(xml.contains("<testcase classname=\"smoke\" name=\"script\" time=\"0.000\">"), "{xml}");
        assert!(xml.contains("<testcase classname=\"smoke\" name=\"step 2\" time=\"0.000\">"), "{xml}");
        assert!(xml.contains("the test timed out after 300 s"), "{xml}");
    }

    #[test]
    fn discover_collects_every_yaml_under_e2e() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join(".mccode/e2e/nested")).unwrap();
        fs::write(root.join(".mccode/e2e/smoke.yaml"), "name: smoke\nsteps: []\n").unwrap();
        fs::write(root.join(".mccode/e2e/nested/other.yaml"), "name: other\nsteps: []\n").unwrap();
        fs::write(root.join(".mccode/e2e/notes.md"), "not a script").unwrap();
        fs::write(root.join("outside.yaml"), "name: outside\nsteps: []\n").unwrap();

        assert_eq!(
            discover(root).unwrap(),
            [root.join(".mccode/e2e/nested/other.yaml"), root.join(".mccode/e2e/smoke.yaml")]
        );
        assert!(discover(&root.join("missing")).unwrap().is_empty());
    }

    #[test]
    fn yaml_values_become_the_json_the_bridge_takes() {
        let yaml: Yaml = serde_yaml_ng::from_str("a: 1\nb: -2\nc: 1.5\nd: true\ne: null\nf: [1, two]\ng: {h: i}\n").unwrap();

        assert_eq!(
            to_json(&yaml, "test").unwrap(),
            json!({"a": 1, "b": -2, "c": 1.5, "d": true, "e": null, "f": [1, "two"], "g": {"h": "i"}})
        );
    }
}
