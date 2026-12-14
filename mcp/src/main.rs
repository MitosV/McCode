mod account;
mod bridge;
mod bridge_jar;
mod discovery;
mod doctor;
mod init;
mod instances;
mod launcher;
mod model;
mod paths;
mod testrun;
mod tools;

use std::fs;
use std::io::{ErrorKind, Write, stdout};
use std::path::{Path, PathBuf};

use anyhow::{Context, Error, anyhow, bail};
use clap::{Parser, Subcommand, ValueEnum};
use rmcp::service::{QuitReason, ServerInitializeError};
use rmcp::ServiceExt;
use serde_json::{Map, Value};

use crate::bridge::{Pool, Target};
use crate::model::Side;
use crate::testrun::{Report, StepResult, TestResult};
use crate::tools::DEFAULT_LOG_LINES;

#[derive(Debug, Parser)]
#[command(name = "mccode", version, about = "MCP server for end-to-end testing of Minecraft mods")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Serve MCP over stdio.
    Serve,
    /// Check this machine and print one line per check.
    Doctor,
    /// Start an instance of the project.
    Launch {
        /// Which game to start.
        side: SideArg,
        /// Show the client window instead of running headless.
        #[arg(long)]
        visible: bool,
        /// Id of a live server instance of this project the client joins right after start.
        #[arg(long)]
        join: Option<String>,
        /// `host:port` of an external server the client joins right after start.
        #[arg(long, conflicts_with = "join")]
        address: Option<String>,
        /// Extra mods to load: a jar or a folder of jars.
        #[arg(long)]
        mods_dir: Option<String>,
        /// Sign in with the Microsoft account stored by `mccode login`.
        #[arg(long)]
        online: bool,
    },
    /// Sign in a Microsoft account for online-mode servers (device code; needs MCCODE_MSA_CLIENT_ID).
    Login,
    /// List the running instances of the project.
    Instances {
        /// List the instances of every project.
        #[arg(long)]
        all: bool,
    },
    /// Stop a running instance.
    Stop {
        /// Instance id, e.g. `client-1`.
        id: String,
    },
    /// Print the end of an instance log.
    Logs {
        /// Instance id, e.g. `client-1`.
        id: String,
        /// How many lines to print, counted from the end of the log.
        #[arg(long, default_value_t = DEFAULT_LOG_LINES)]
        lines: usize,
    },
    /// Call an op on the bridge of a running instance and print its JSON result.
    Call {
        /// Instance id, e.g. `client-1`.
        id: String,
        /// Op name, e.g. `server.status`.
        op: String,
        /// Arguments of the op as a JSON object.
        #[arg(long)]
        args: Option<String>,
        /// Bridge to call.
        #[arg(long, value_enum)]
        target: Option<TargetArg>,
    },
    /// Install the McCode template files into the project.
    Init {
        /// Overwrite the files that exist with other content.
        #[arg(long)]
        force: bool,
    },
    /// Run YAML end-to-end test scripts, one line per step.
    Test {
        /// Script files; every `.mccode/e2e/**/*.yaml` of the project when omitted.
        files: Vec<PathBuf>,
        /// Write a JUnit XML report of the run.
        #[arg(long)]
        junit: Option<PathBuf>,
        /// Keep the instances of every test running.
        #[arg(long)]
        keep: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum SideArg {
    Client,
    Server,
}

impl From<SideArg> for Side {
    fn from(side: SideArg) -> Self {
        match side {
            SideArg::Client => Side::Client,
            SideArg::Server => Side::Server,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum TargetArg {
    Client,
    Server,
}

impl From<TargetArg> for Target {
    fn from(target: TargetArg) -> Self {
        match target {
            TargetArg::Client => Target::Client,
            TargetArg::Server => Target::Server,
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command.unwrap_or(Command::Serve) {
        Command::Serve => serve().await,
        Command::Doctor => {
            let checks = doctor::run().await;
            for check in &checks {
                println!("{}", doctor::line(check));
            }
            if doctor::has_failure(&checks) {
                std::process::exit(1);
            }
            Ok(())
        }
        Command::Launch { side, visible, join, address, mods_dir, online } => {
            let extras = tools::LaunchExtras { address, mods_dir, online };
            print_json(&tools::launch_instance(side.into(), !visible, join.as_deref(), &extras).await?)
        }
        Command::Login => {
            let name = tokio::task::spawn_blocking(account::login).await.context("the sign-in task failed")??;
            println!("signed in as {name}");
            Ok(())
        }
        Command::Instances { all } => print_json(&tools::list_instances(all)?),
        Command::Stop { id } => print_json(&tools::stop_instance(&id).await?),
        Command::Logs { id, lines } => print_json(&tools::read_logs(&id, lines, None)?),
        Command::Call { id, op, args, target } => {
            let args = parse_args(args.as_deref())?;
            let pool = Pool::default();
            print_json(&tools::call_op(&pool, Some(&id), &op, args, target.map(Into::into)).await?)
        }
        Command::Init { force } => init::run(force),
        Command::Test { files, junit, keep } => {
            let root = tools::project_root()?;
            let files = if files.is_empty() { testrun::discover(&root)? } else { testrun::expand(files)? };
            if files.is_empty() {
                bail!("no .mccode/e2e/**/*.yaml script found in {}", root.display());
            }
            let pool = Pool::default();
            let mut reports = Vec::new();
            for file in &files {
                println!("{}", file.display());
                let mut report = |step: &StepResult| println!("{}", step.line());
                let result = testrun::run_file(&pool, file, keep, &mut report).await;
                println!("{}", summary(file, &result));
                print_failure(&result);
                reports.push(Report {
                    file: file.display().to_string(),
                    result,
                });
            }
            if let Some(path) = junit {
                fs::write(&path, testrun::junit(&reports))
                    .with_context(|| format!("failed to write {}", path.display()))?;
            }
            if reports.iter().any(|report| !report.result.passed) {
                std::process::exit(1);
            }
            Ok(())
        }
    }
}

fn summary(file: &Path, result: &TestResult) -> String {
    let passed = result.steps.iter().filter(|step| step.passed).count();
    let status = if result.passed { "PASS" } else { "FAIL" };
    format!(
        "{status} {} ({}): {passed}/{} steps in {} ms",
        file.display(),
        result.name,
        result.steps.len(),
        result.duration_ms
    )
}

/// The message and log of a failure no step line carries.
fn print_failure(result: &TestResult) {
    let Some(failure) = &result.failure else {
        return;
    };
    if failure.index == 0 {
        println!("  {}", failure.message);
    }
    for line in failure.log_tail.lines() {
        println!("    {line}");
    }
}

/// The `--args` JSON of `call`; an op always takes an object.
fn parse_args(args: Option<&str>) -> anyhow::Result<Map<String, Value>> {
    match args {
        None => Ok(Map::new()),
        Some(json) => serde_json::from_str(json).context("--args must be a JSON object"),
    }
}

/// Instances outlive the session: closing the transport stops this process only, never the games.
async fn serve() -> anyhow::Result<()> {
    let service = match tools::McCode::new().serve(rmcp::transport::stdio()).await {
        Ok(service) => service,
        // The client closed stdin before the handshake: there is nothing to report.
        Err(ServerInitializeError::ConnectionClosed(_)) => return Ok(()),
        Err(err) => return Err(Error::new(err)).context("failed to start the MCP server"),
    };
    match service.waiting().await {
        Ok(QuitReason::JoinError(err)) => Err(anyhow!("the MCP server task failed: {err}")),
        // The client closed stdin, or the session was cancelled: neither is a failure.
        Ok(_) => Ok(()),
        Err(err) => Err(anyhow!("the MCP server stopped unexpectedly: {err}")),
    }
}

fn print_json(value: &impl serde::Serialize) -> anyhow::Result<()> {
    let json = serde_json::to_string_pretty(value)?;
    let mut out = stdout().lock();
    match writeln!(out, "{json}").and_then(|()| out.flush()) {
        Ok(()) => Ok(()),
        // The reader went away (`mccode instances | head`): there is nothing left to print.
        Err(err) if err.kind() == ErrorKind::BrokenPipe => std::process::exit(0),
        Err(err) => Err(err).context("failed to print the result"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Command {
        Cli::try_parse_from(args).expect("the command line should parse").command.expect("a subcommand")
    }

    #[test]
    fn without_a_subcommand_the_server_is_the_default() {
        assert!(Cli::try_parse_from(["mccode"]).unwrap().command.is_none());
    }

    #[test]
    fn parses_serve() {
        assert!(matches!(parse(&["mccode", "serve"]), Command::Serve));
    }

    #[test]
    fn parses_doctor() {
        assert!(matches!(parse(&["mccode", "doctor"]), Command::Doctor));
    }

    #[test]
    fn parses_launch_side_visible_and_join() {
        match parse(&["mccode", "launch", "client"]) {
            Command::Launch { side, visible, join, .. } => {
                assert!(matches!(side, SideArg::Client));
                assert!(!visible);
                assert!(join.is_none());
            }
            other => panic!("unexpected command: {other:?}"),
        }

        match parse(&["mccode", "launch", "server", "--visible"]) {
            Command::Launch { side, visible, join, .. } => {
                assert!(matches!(side, SideArg::Server));
                assert!(visible);
                assert!(join.is_none());
            }
            other => panic!("unexpected command: {other:?}"),
        }

        match parse(&["mccode", "launch", "client", "--join", "server-1"]) {
            Command::Launch { side, visible, join, .. } => {
                assert!(matches!(side, SideArg::Client));
                assert!(!visible);
                assert_eq!(join.as_deref(), Some("server-1"));
            }
            other => panic!("unexpected command: {other:?}"),
        }

        assert!(Cli::try_parse_from(["mccode", "launch", "both"]).is_err());
        assert!(Cli::try_parse_from(["mccode", "launch"]).is_err());
        assert!(Cli::try_parse_from(["mccode", "launch", "client", "--join"]).is_err());
    }

    #[test]
    fn parses_instances_all() {
        match parse(&["mccode", "instances"]) {
            Command::Instances { all } => assert!(!all),
            other => panic!("unexpected command: {other:?}"),
        }

        match parse(&["mccode", "instances", "--all"]) {
            Command::Instances { all } => assert!(all),
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parses_stop_id() {
        match parse(&["mccode", "stop", "client-1"]) {
            Command::Stop { id } => assert_eq!(id, "client-1"),
            other => panic!("unexpected command: {other:?}"),
        }

        assert!(Cli::try_parse_from(["mccode", "stop"]).is_err());
    }

    #[test]
    fn parses_logs_id_and_lines() {
        match parse(&["mccode", "logs", "server-2"]) {
            Command::Logs { id, lines } => {
                assert_eq!(id, "server-2");
                assert_eq!(lines, DEFAULT_LOG_LINES);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        match parse(&["mccode", "logs", "server-2", "--lines", "5"]) {
            Command::Logs { id, lines } => {
                assert_eq!(id, "server-2");
                assert_eq!(lines, 5);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn side_arg_maps_to_the_model_side() {
        assert_eq!(Side::from(SideArg::Client), Side::Client);
        assert_eq!(Side::from(SideArg::Server), Side::Server);
    }

    #[test]
    fn parses_call_id_op_args_and_target() {
        match parse(&["mccode", "call", "client-1", "input.key", "--args", r#"{"key":"w"}"#, "--target", "client"]) {
            Command::Call { id, op, args, target } => {
                assert_eq!(id, "client-1");
                assert_eq!(op, "input.key");
                assert_eq!(args.as_deref(), Some(r#"{"key":"w"}"#));
                assert!(matches!(target, Some(TargetArg::Client)));
            }
            other => panic!("unexpected command: {other:?}"),
        }

        match parse(&["mccode", "call", "server-1", "server.status"]) {
            Command::Call { id, op, args, target } => {
                assert_eq!(id, "server-1");
                assert_eq!(op, "server.status");
                assert!(args.is_none());
                assert!(target.is_none());
            }
            other => panic!("unexpected command: {other:?}"),
        }

        assert!(Cli::try_parse_from(["mccode", "call", "client-1"]).is_err());
        assert!(Cli::try_parse_from(["mccode", "call", "client-1", "input.key", "--target", "both"]).is_err());
    }

    #[test]
    fn call_args_must_be_a_json_object() {
        assert_eq!(parse_args(None).unwrap(), Map::new());
        assert_eq!(parse_args(Some(r#"{"key":"w"}"#)).unwrap()["key"], Value::from("w"));
        assert!(parse_args(Some("[]")).is_err());
        assert!(parse_args(Some("not json")).is_err());
    }

    #[test]
    fn target_arg_maps_to_the_bridge_target() {
        assert_eq!(Target::from(TargetArg::Client), Target::Client);
        assert_eq!(Target::from(TargetArg::Server), Target::Server);
    }

    #[test]
    fn parses_init_force() {
        match parse(&["mccode", "init"]) {
            Command::Init { force } => assert!(!force),
            other => panic!("unexpected command: {other:?}"),
        }

        match parse(&["mccode", "init", "--force"]) {
            Command::Init { force } => assert!(force),
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parses_test_files_junit_and_keep() {
        match parse(&["mccode", "test"]) {
            Command::Test { files, junit, keep } => {
                assert!(files.is_empty());
                assert!(junit.is_none());
                assert!(!keep);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        match parse(&["mccode", "test", ".mccode/e2e/smoke.yaml", ".mccode/e2e/other.yaml", "--junit", "out/report.xml", "--keep"]) {
            Command::Test { files, junit, keep } => {
                assert_eq!(files, [PathBuf::from(".mccode/e2e/smoke.yaml"), PathBuf::from(".mccode/e2e/other.yaml")]);
                assert_eq!(junit, Some(PathBuf::from("out/report.xml")));
                assert!(keep);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        assert!(Cli::try_parse_from(["mccode", "test", "--junit"]).is_err());
    }

    #[test]
    fn a_summary_line_counts_the_passed_steps() {
        let result = TestResult {
            name: "smoke".to_owned(),
            passed: false,
            duration_ms: 1234,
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
                    duration_ms: 8,
                    detail: "creative equals true: got false".to_owned(),
                    screenshot: None,
                },
            ],
            failure: None,
        };

        assert_eq!(
            summary(Path::new(".mccode/e2e/smoke.yaml"), &result),
            "FAIL .mccode/e2e/smoke.yaml (smoke): 1/2 steps in 1234 ms"
        );
    }
}
