use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf, absolute};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, anyhow};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};

#[cfg(target_os = "linux")]
use std::env;
#[cfg(target_os = "linux")]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::io;
#[cfg(unix)]
use libc::{ESRCH, SIGKILL, SIGTERM, killpg, pid_t};
#[cfg(windows)]
use std::process::Command as StdCommand;

use crate::account::Session;
use crate::instances;
use crate::model::{InstanceRecord, RunConfig, Side};
use crate::paths;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(180);
const POLL_INTERVAL: Duration = Duration::from_millis(500);
#[cfg(unix)]
const KILL_GRACE: Duration = Duration::from_secs(15);
#[cfg(unix)]
const KILL_POLL_INTERVAL: Duration = Duration::from_millis(200);
const LOG_TAIL_LINES: usize = 40;
const LOG_TAIL_BYTES: u64 = 256 * 1024;

/// What a new client would otherwise stop on: onboarding, multiplayer warning, tutorial.
const CLIENT_OPTIONS: &str = "onboardAccessibility:false\nskipMultiplayerWarning:true\njoinedFirstServer:true\ntutorialStep:none\nnarrator:0\npauseOnLostFocus:false\n";

#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct LaunchOptions {
    pub id: String,
    pub side: Side,
    pub headless: bool,
    pub bridge_jar: PathBuf,
    pub extra_jvm_args: Vec<String>,
    pub username: Option<String>,
    /// `host:port` the client joins right after start.
    pub join_address: Option<String>,
    /// Extra mods (a jar or a folder of jars) loaded next to the bridge.
    pub mods_dir: Option<PathBuf>,
    /// Online-mode account; its token goes on the command line, never into the argfile on disk.
    pub session: Option<Session>,
}

pub fn free_port() -> anyhow::Result<u16> {
    let listener = bind_free()?;
    let port = bound_port(&listener)?;
    drop(listener);
    Ok(port)
}

/// Two distinct free ports; the first listener is held while the second binds so they cannot collide.
fn free_port_pair() -> anyhow::Result<(u16, u16)> {
    let first = bind_free()?;
    let second = bind_free()?;
    let pair = (bound_port(&first)?, bound_port(&second)?);
    drop((first, second));
    Ok(pair)
}

// shortcut: the ports are free again once the listeners are dropped, so another process can take them before the game binds.
fn bind_free() -> anyhow::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).context("failed to bind a bridge port on 127.0.0.1")
}

fn bound_port(listener: &TcpListener) -> anyhow::Result<u16> {
    let port = listener.local_addr().context("failed to read the bound bridge port")?.port();
    Ok(port)
}

pub async fn launch(project_root: &Path, run: &RunConfig, opts: LaunchOptions) -> anyhow::Result<InstanceRecord> {
    let wrapper = display_wrapper(opts.side, &run.java)?;

    let game_dir = paths::cache_dir().join("runs").join(paths::project_key(project_root)).join(&opts.id);
    fs::create_dir_all(&game_dir).with_context(|| format!("failed to create {}", game_dir.display()))?;
    let game_dir = absolute(&game_dir).unwrap_or(game_dir);

    if opts.side == Side::Server {
        let eula = game_dir.join("eula.txt");
        if !eula.exists() {
            fs::write(&eula, "eula=true\n").with_context(|| format!("failed to write {}", eula.display()))?;
        }
    }

    let (port, server_port, game_port) = match opts.side {
        Side::Client => {
            let (client, integrated) = free_port_pair()?;
            (client, Some(integrated), None)
        }
        Side::Server => {
            let (bridge, game) = free_port_pair()?;
            (bridge, None, Some(game))
        }
    };
    if let Some(game_port) = game_port {
        write_server_properties(&game_dir, game_port)?;
    }
    if opts.side == Side::Client {
        write_client_options(&game_dir)?;
    }
    let argfile = game_dir.join("mccode.args");
    let token = random_token()?;
    let tokens = argfile_tokens(run, &opts, port, server_port, &game_dir, &token);
    fs::write(&argfile, argfile_content(&tokens)).with_context(|| format!("failed to write {}", argfile.display()))?;

    let log_path = game_dir.join("mccode.log");
    File::create(&log_path).with_context(|| format!("failed to create {}", log_path.display()))?;
    let log = OpenOptions::new()
        .append(true)
        .open(&log_path)
        .with_context(|| format!("failed to open {}", log_path.display()))?;
    let log_err = log.try_clone().context("failed to duplicate the log file handle")?;

    let (program, leading): (&str, &[String]) = match &wrapper {
        Some(argv) => (&argv[0], &argv[1..]),
        None => (run.java.as_str(), &[]),
    };
    let mut cmd = Command::new(program);
    cmd.args(leading)
        .arg(format!("@{}", argfile.display()))
        .args(opts.session.as_ref().map(session_args).into_iter().flatten())
        .current_dir(&game_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err));
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);

    let mut child = cmd.spawn().with_context(|| format!("failed to start {program}"))?;
    let pid = child.id().context("the game process has no pid")?;
    let rec = InstanceRecord {
        id: opts.id.clone(),
        project_root: project_root.to_path_buf(),
        side: opts.side,
        pid,
        port,
        server_port,
        game_port,
        game_dir,
        log_path,
        headless: opts.headless,
        token,
        started_at: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
    };
    if let Err(err) = instances::save(&rec) {
        force_kill(pid);
        let _ = child.wait().await;
        return Err(err);
    }

    wait_for_bridge(&mut child, &rec).await?;
    Ok(rec)
}

async fn wait_for_bridge(child: &mut Child, rec: &InstanceRecord) -> anyhow::Result<()> {
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    loop {
        if TcpStream::connect((Ipv4Addr::LOCALHOST, rec.port)).await.is_ok() {
            return Ok(());
        }
        if let Some(status) = child.try_wait().context("failed to query the game process")? {
            let reason = format!("{} exited during startup ({status})", rec.id);
            return Err(startup_failure(child, rec, &reason).await);
        }
        if Instant::now() >= deadline {
            let reason = format!(
                "{} did not open its bridge port {} within {} s",
                rec.id,
                rec.port,
                STARTUP_TIMEOUT.as_secs()
            );
            return Err(startup_failure(child, rec, &reason).await);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn startup_failure(child: &mut Child, rec: &InstanceRecord, reason: &str) -> anyhow::Error {
    force_kill(rec.pid);
    let _ = child.wait().await;
    let _ = instances::remove(rec);
    anyhow!("{reason}\n{}", log_tail(rec, LOG_TAIL_LINES))
}

pub fn kill(rec: &InstanceRecord) -> anyhow::Result<()> {
    stop(rec.pid);
    instances::remove(rec)
}

pub fn log_tail(rec: &InstanceRecord, lines: usize) -> String {
    if lines == 0 {
        return String::new();
    }
    let Ok(mut file) = File::open(&rec.log_path) else {
        return String::new();
    };
    let Ok(len) = file.metadata().map(|meta| meta.len()) else {
        return String::new();
    };
    let from = len.saturating_sub(LOG_TAIL_BYTES);
    if file.seek(SeekFrom::Start(from)).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let mut tail: Vec<&str> = text.lines().collect();
    if from > 0 && tail.len() > 1 {
        tail.remove(0);
    }
    let start = tail.len().saturating_sub(lines);
    tail[start..].join("\n")
}

fn argfile_tokens(run: &RunConfig, opts: &LaunchOptions, port: u16, server_port: Option<u16>, game_dir: &Path, token: &str) -> Vec<String> {
    let mut tokens = Vec::with_capacity(run.jvm_args.len() + run.args.len() + opts.extra_jvm_args.len() + 10);
    tokens.extend(run.jvm_args.iter().cloned());
    tokens.push(add_mods(&opts.bridge_jar, opts.mods_dir.as_deref()));
    tokens.push(format!("-Dmccode.headless={}", opts.headless));
    tokens.push(match opts.side {
        Side::Client => format!("-Dmccode.client.port={port}"),
        Side::Server => format!("-Dmccode.server.port={port}"),
    });
    if let Some(server_port) = server_port {
        tokens.push(format!("-Dmccode.server.port={server_port}"));
    }
    tokens.push(format!("-Dmccode.token={token}"));
    tokens.extend(opts.extra_jvm_args.iter().cloned());
    tokens.push("-cp".to_string());
    tokens.push(join_classpath(&run.classpath));
    tokens.push(run.main.clone());
    tokens.extend(run.args.iter().cloned());
    match opts.side {
        Side::Client => {
            tokens.push("--gameDir".to_string());
            tokens.push(game_dir.display().to_string());
            tokens.push("--username".to_string());
            tokens.push(match &opts.session {
                Some(session) => session.name.clone(),
                None => opts.username.clone().unwrap_or_else(|| opts.id.replace('-', "")),
            });
            if let Some(address) = &opts.join_address {
                tokens.extend(quick_play_args(address));
            }
        }
        Side::Server => tokens.push("--nogui".to_string()),
    }
    tokens
}

fn quick_play_args(address: &str) -> [String; 2] {
    ["--quickPlayMultiplayer".to_string(), address.to_string()]
}

fn add_mods(bridge_jar: &Path, mods_dir: Option<&Path>) -> String {
    match mods_dir {
        Some(dir) => format!("-Dfabric.addMods={}{}{}", bridge_jar.display(), PATH_LIST_SEPARATOR, dir.display()),
        None => format!("-Dfabric.addMods={}", bridge_jar.display()),
    }
}

fn session_args(session: &Session) -> [String; 6] {
    ["--uuid".to_string(), session.uuid.clone(), "--accessToken".to_string(), session.access_token.clone(), "--userType".to_string(), "msa".to_string()]
}

#[cfg(windows)]
const PATH_LIST_SEPARATOR: char = ';';
#[cfg(not(windows))]
const PATH_LIST_SEPARATOR: char = ':';

fn write_server_properties(game_dir: &Path, port: u16) -> anyhow::Result<()> {
    let path = game_dir.join("server.properties");
    let existing = if path.exists() {
        Some(fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))?)
    } else {
        None
    };
    let content = server_properties(existing.as_deref(), port);
    fs::write(&path, content).with_context(|| format!("failed to write {}", path.display()))
}

/// `server.properties` with what an offline dev client needs to join on `port`; other lines are kept.
fn server_properties(existing: Option<&str>, port: u16) -> String {
    let Some(text) = existing else {
        return format!("server-port={port}\nonline-mode=false\nenforce-secure-profile=false\nspawn-protection=0\nmotd=mccode\n");
    };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let port = port.to_string();
    for (key, value) in [("server-port", port.as_str()), ("online-mode", "false"), ("enforce-secure-profile", "false")] {
        let line = format!("{key}={value}");
        match lines.iter_mut().find(|existing| is_key_line(existing, key)) {
            Some(existing) => *existing = line,
            None => lines.push(line),
        }
    }
    let mut content = lines.join("\n");
    content.push('\n');
    content
}

fn is_key_line(line: &str, key: &str) -> bool {
    line.split_once('=').is_some_and(|(name, _)| name.trim() == key)
}

fn write_client_options(game_dir: &Path) -> anyhow::Result<()> {
    let path = game_dir.join("options.txt");
    if path.exists() {
        return Ok(());
    }
    fs::write(&path, CLIENT_OPTIONS).with_context(|| format!("failed to write {}", path.display()))
}

fn argfile_content(tokens: &[String]) -> String {
    let mut content = tokens.iter().map(|token| argfile_token(token)).collect::<Vec<_>>().join("\n");
    content.push('\n');
    content
}

fn argfile_token(token: &str) -> String {
    let needs_quotes = token.is_empty() || token.chars().any(|c| c.is_whitespace() || c == '"');
    if !needs_quotes {
        return token.to_string();
    }
    let escaped = token.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn classpath_separator() -> char {
    if cfg!(windows) { ';' } else { ':' }
}

fn join_classpath(entries: &[PathBuf]) -> String {
    let separator = classpath_separator().to_string();
    entries.iter().map(|entry| entry.display().to_string()).collect::<Vec<_>>().join(&separator)
}

/// 32 hex characters, fresh per launch: only the game started with it may talk to its bridge.
fn random_token() -> anyhow::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|err| anyhow!("failed to generate the bridge token: {err}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(target_os = "linux")]
fn display_wrapper(side: Side, java: &str) -> anyhow::Result<Option<Vec<String>>> {
    if side != Side::Client || has_display() {
        return Ok(None);
    }
    if !is_executable_in_path("xvfb-run") {
        return Err(anyhow!(
            "no display available (DISPLAY and WAYLAND_DISPLAY are unset) and xvfb-run was not found: install xvfb, for example with `sudo apt install xvfb`"
        ));
    }
    let argv = ["xvfb-run", "-a", "-s", "-screen 0 1920x1080x24", java].map(str::to_string).to_vec();
    Ok(Some(argv))
}

#[cfg(not(target_os = "linux"))]
fn display_wrapper(_side: Side, _java: &str) -> anyhow::Result<Option<Vec<String>>> {
    Ok(None)
}

#[cfg(target_os = "linux")]
pub(crate) fn has_display() -> bool {
    ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|name| env::var_os(name).is_some_and(|value| !value.is_empty()))
}

#[cfg(target_os = "linux")]
pub(crate) fn is_executable_in_path(name: &str) -> bool {
    let Some(path) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path).any(|dir| {
        let candidate = dir.join(name);
        candidate.is_file() && candidate.metadata().is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
    })
}

#[cfg(unix)]
fn signal_group(pid: u32, signal: i32) -> bool {
    // SAFETY: killpg only reads its two integer arguments.
    let sent = unsafe { killpg(pid as pid_t, signal) } == 0;
    sent || io::Error::last_os_error().raw_os_error() != Some(ESRCH)
}

#[cfg(unix)]
fn stop(pid: u32) {
    if !signal_group(pid, SIGTERM) {
        return;
    }
    let deadline = Instant::now() + KILL_GRACE;
    while Instant::now() < deadline && instances::is_alive(pid) {
        std::thread::sleep(KILL_POLL_INTERVAL);
    }
    signal_group(pid, SIGKILL);
}

#[cfg(windows)]
fn stop(pid: u32) {
    let _ = StdCommand::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(unix)]
fn force_kill(pid: u32) {
    signal_group(pid, SIGKILL);
}

#[cfg(windows)]
fn force_kill(pid: u32) {
    stop(pid);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_config() -> RunConfig {
        RunConfig {
            project: ":".to_string(),
            task: "runClient".to_string(),
            java: "/jdk/bin/java".to_string(),
            main: "net.fabricmc.loader.impl.launch.knot.KnotClient".to_string(),
            jvm_args: vec!["-Xmx2G".to_string()],
            args: vec!["--assetsDir".to_string(), "/project/run/assets".to_string()],
            working_dir: PathBuf::from("/project/run"),
            classpath: vec![PathBuf::from("/a/one.jar"), PathBuf::from("/b/two.jar")],
        }
    }

    fn options(side: Side) -> LaunchOptions {
        LaunchOptions {
            id: format!("{}-1", if side == Side::Client { "client" } else { "server" }),
            side,
            headless: true,
            bridge_jar: PathBuf::from("/cache/mccode/bridge.jar"),
            extra_jvm_args: vec!["-Dfoo=bar".to_string()],
            username: None,
            join_address: None,
            mods_dir: None,
            session: None,
        }
    }

    fn record(log_path: PathBuf) -> InstanceRecord {
        InstanceRecord {
            id: "client-1".to_string(),
            project_root: PathBuf::from("/project"),
            side: Side::Client,
            pid: std::process::id(),
            port: 1,
            server_port: None,
            game_port: None,
            game_dir: PathBuf::from("/game"),
            log_path,
            headless: true,
            token: "0123456789abcdef0123456789abcdef".to_string(),
            started_at: 0,
        }
    }

    #[test]
    fn argfile_quotes_only_tokens_that_need_it() {
        assert_eq!(argfile_token("-Xmx2G"), "-Xmx2G");
        assert_eq!(argfile_token(r"C:\cache\mccode\bridge.jar"), r"C:\cache\mccode\bridge.jar");
        assert_eq!(argfile_token(""), "\"\"");
        assert_eq!(argfile_token("C:\\Program Files\\Java"), r#""C:\\Program Files\\Java""#);
        assert_eq!(argfile_token("say \"hi\""), r#""say \"hi\"""#);
        assert_eq!(argfile_token("tab\there"), "\"tab\there\"");
    }

    #[test]
    fn argfile_writes_one_token_per_line() {
        let tokens = ["-cp".to_string(), "/a b/one.jar".to_string(), "Main".to_string()];
        assert_eq!(argfile_content(&tokens), "-cp\n\"/a b/one.jar\"\nMain\n");
    }

    #[test]
    fn classpath_uses_the_platform_separator() {
        let entries = [PathBuf::from("/a/one.jar"), PathBuf::from("/b/two.jar")];
        let separator = if cfg!(windows) { ';' } else { ':' };
        assert_eq!(classpath_separator(), separator);
        assert_eq!(join_classpath(&entries), format!("/a/one.jar{separator}/b/two.jar"));
    }

    #[test]
    fn client_argfile_follows_the_launch_order() {
        let run = run_config();
        let opts = options(Side::Client);
        let tokens = argfile_tokens(&run, &opts, 25565, Some(25566), Path::new("/game dir"), "abc123");
        let classpath = join_classpath(&run.classpath);

        assert_eq!(
            tokens,
            [
                "-Xmx2G",
                "-Dfabric.addMods=/cache/mccode/bridge.jar",
                "-Dmccode.headless=true",
                "-Dmccode.client.port=25565",
                "-Dmccode.server.port=25566",
                "-Dmccode.token=abc123",
                "-Dfoo=bar",
                "-cp",
                classpath.as_str(),
                "net.fabricmc.loader.impl.launch.knot.KnotClient",
                "--assetsDir",
                "/project/run/assets",
                "--gameDir",
                "/game dir",
                "--username",
                "client1",
            ]
        );
    }

    #[test]
    fn server_argfile_uses_the_server_port_and_nogui() {
        let run = run_config();
        let mut opts = options(Side::Server);
        opts.username = Some("tester".to_string());
        let tokens = argfile_tokens(&run, &opts, 25566, None, Path::new("/game"), "abc123");

        assert!(tokens.contains(&"-Dmccode.server.port=25566".to_string()));
        assert!(tokens.contains(&"-Dmccode.token=abc123".to_string()));
        assert!(!tokens.iter().any(|token| token.starts_with("-Dmccode.client.port")));
        assert_eq!(tokens.last().map(String::as_str), Some("--nogui"));
        assert!(!tokens.iter().any(|token| token == "--gameDir" || token == "--username"));
    }

    #[test]
    fn a_client_with_a_join_port_gets_the_quick_play_args() {
        let run = run_config();
        let mut opts = options(Side::Client);
        opts.join_address = Some("127.0.0.1:25565".to_string());
        let joined = argfile_tokens(&run, &opts, 25566, Some(25567), Path::new("/game"), "abc123");

        assert_eq!(joined[joined.len() - 2..], ["--quickPlayMultiplayer", "127.0.0.1:25565"]);

        opts.join_address = None;
        let alone = argfile_tokens(&run, &opts, 25566, Some(25567), Path::new("/game"), "abc123");

        assert!(!alone.iter().any(|token| token == "--quickPlayMultiplayer"));
    }

    #[test]
    fn an_online_client_uses_its_account_name_and_extra_mods_but_keeps_the_token_off_disk() {
        let run = run_config();
        let mut opts = options(Side::Client);
        opts.mods_dir = Some(PathBuf::from("/pack/mods"));
        opts.session = Some(Session { name: "Player".to_string(), uuid: "u".to_string(), access_token: "secret".to_string() });
        let tokens = argfile_tokens(&run, &opts, 25566, Some(25567), Path::new("/game"), "abc123");

        assert!(tokens.contains(&format!("-Dfabric.addMods=/cache/mccode/bridge.jar{PATH_LIST_SEPARATOR}/pack/mods")));
        assert!(tokens.windows(2).any(|pair| pair == ["--username", "Player"]));
        assert!(!tokens.iter().any(|token| token.contains("secret")));
    }

    #[test]
    fn new_server_properties_carry_the_port_and_what_testing_needs() {
        let content = server_properties(None, 25565);

        assert_eq!(content, "server-port=25565\nonline-mode=false\nenforce-secure-profile=false\nspawn-protection=0\nmotd=mccode\n");
        assert_eq!(
            server_properties(Some(""), 25565),
            "server-port=25565\nonline-mode=false\nenforce-secure-profile=false\n"
        );
    }

    #[test]
    fn server_properties_force_join_keys_and_keep_the_rest() {
        let existing = "motd=mine\nserver-port=25565\nonline-mode=true\ndifficulty=normal\n";

        assert_eq!(
            server_properties(Some(existing), 30000),
            "motd=mine\nserver-port=30000\nonline-mode=false\ndifficulty=normal\nenforce-secure-profile=false\n"
        );
        assert_eq!(
            server_properties(Some("#server-port=25565\nserver-port = 1\n"), 30000),
            "#server-port=25565\nserver-port=30000\nonline-mode=false\nenforce-secure-profile=false\n"
        );
    }

    #[test]
    fn client_options_are_written_only_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("options.txt");

        write_client_options(dir.path()).unwrap();

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "onboardAccessibility:false\nskipMultiplayerWarning:true\njoinedFirstServer:true\ntutorialStep:none\nnarrator:0\npauseOnLostFocus:false\n"
        );

        fs::write(&path, "fov:0.5\n").unwrap();
        write_client_options(dir.path()).unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "fov:0.5\n");
    }

    #[test]
    fn every_launch_gets_a_fresh_lowercase_hex_token() {
        let token = random_token().unwrap();

        assert_eq!(token.len(), 32);
        assert!(token.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')), "{token}");
        assert_ne!(token, random_token().unwrap());
    }

    #[test]
    fn free_port_pair_returns_two_distinct_ports() {
        let (client, integrated) = free_port_pair().unwrap();

        assert_ne!(client, integrated);
        assert_ne!(client, 0);
        assert_ne!(integrated, 0);
    }

    #[test]
    fn log_tail_returns_the_last_lines() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("mccode.log");
        fs::write(&log_path, "one\ntwo\nthree\n").unwrap();
        let rec = record(log_path);

        assert_eq!(log_tail(&rec, 2), "two\nthree");
        assert_eq!(log_tail(&rec, 10), "one\ntwo\nthree");
        assert_eq!(log_tail(&rec, 0), "");
        assert_eq!(log_tail(&record(dir.path().join("missing.log")), 5), "");
    }

    #[test]
    fn log_tail_drops_the_partial_first_line_of_a_long_log() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("mccode.log");
        let content = "0123456789\n".repeat(40_000);
        fs::write(&log_path, &content).unwrap();
        let rec = record(log_path);

        assert_eq!(log_tail(&rec, 2), "0123456789\n0123456789");
    }
}
