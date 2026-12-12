use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, PoisonError};

use anyhow::{Context, anyhow, bail};
use tokio::process::Command;
use tokio::sync::Mutex;

use crate::model::{RunConfig, Side};
use crate::paths;

const INIT_SCRIPT: &str = include_str!("../resources/dump-runs.gradle");
const RUN_LINE_PREFIX: &str = "MCCODE_RUN ";
const SETTINGS_FILES: [&str; 2] = ["settings.gradle", "settings.gradle.kts"];
const BUILD_FILES: [&str; 2] = ["build.gradle", "build.gradle.kts"];
const RUN_DIR: &str = "run";
const ERROR_TAIL_LINES: usize = 40;

type LockMap = std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>;

pub fn find_project_root(start: &Path) -> Option<PathBuf> {
    let mut nearest_build = None;
    let mut topmost_settings = None;
    for dir in start.ancestors().filter(|dir| !dir.as_os_str().is_empty()) {
        if contains_any(dir, &SETTINGS_FILES) {
            topmost_settings = Some(dir.to_path_buf());
        }
        if nearest_build.is_none() && contains_any(dir, &BUILD_FILES) {
            nearest_build = Some(dir.to_path_buf());
        }
    }
    topmost_settings.or(nearest_build)
}

pub async fn prepare(root: &Path, tasks: &[&str]) -> anyhow::Result<Vec<RunConfig>> {
    let _guard = lock_for(paths::project_key(root)).lock_owned().await;
    let init_script = write_init_script()?;
    let gradle = resolve_gradle(root).await?;
    let absent = absent_run_dirs(root);
    let output = Command::new(&gradle)
        .current_dir(root)
        .arg("--init-script")
        .arg(&init_script)
        .args(["--no-configuration-cache", "--console=plain", "-q"])
        .arg(format!("-Pmccode.tasks={}", tasks.join(",")))
        .arg("mccodePrepare")
        .output()
        .await;
    remove_empty_run_dirs(&absent);
    let output = output
        .with_context(|| format!("failed to run {} in {}", gradle.display(), root.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        bail!(
            "gradle mccodePrepare failed in {} ({}):\n{}",
            root.display(),
            output.status,
            tail(&combined(&stdout, &stderr))
        );
    }
    parse_runs(&stdout)
}

#[allow(clippy::needless_lifetimes)]
pub fn pick<'a>(runs: &'a [RunConfig], side: Side) -> anyhow::Result<&'a RunConfig> {
    let (task, preferred) = match side {
        Side::Client => ("runClient", ":client"),
        Side::Server => ("runServer", ":server"),
    };
    runs.iter()
        .filter(|run| run.task == task)
        .min_by_key(|run| rank(&run.project, preferred))
        .ok_or_else(|| anyhow!("no {task} task found; available tasks: {}", available(runs)))
}

fn contains_any(dir: &Path, names: &[&str]) -> bool {
    names.iter().any(|name| dir.join(name).is_file())
}

/// The `run` directories Loom's `configureClientLaunch` may create: the project's own and its modules'.
fn run_dir_candidates(root: &Path) -> Vec<PathBuf> {
    let mut candidates = vec![root.join(RUN_DIR)];
    let Ok(entries) = std::fs::read_dir(root) else {
        return candidates;
    };
    candidates.extend(
        entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir() && contains_any(path, &BUILD_FILES))
            .map(|path| path.join(RUN_DIR)),
    );
    candidates
}

/// The candidates Gradle may still create, so that a later cleanup cannot touch a pre-existing directory.
fn absent_run_dirs(root: &Path) -> Vec<PathBuf> {
    run_dir_candidates(root)
        .into_iter()
        .filter(|dir| !dir.exists())
        .collect()
}

fn remove_empty_run_dirs(dirs: &[PathBuf]) {
    for dir in dirs {
        if holds_only_directories(dir) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

fn holds_only_directories(dir: &Path) -> bool {
    let Ok(metadata) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    if !metadata.file_type().is_dir() {
        return false;
    }
    let Ok(mut entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.all(|entry| entry.is_ok_and(|entry| holds_only_directories(&entry.path())))
}

fn lock_for(key: String) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<LockMap> = OnceLock::new();
    LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(key)
        .or_default()
        .clone()
}

fn write_init_script() -> anyhow::Result<PathBuf> {
    let path = paths::cache_dir().join("dump-runs.gradle");
    if std::fs::read_to_string(&path).ok().as_deref() != Some(INIT_SCRIPT) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        std::fs::write(&path, INIT_SCRIPT)
            .with_context(|| format!("failed to write {}", path.display()))?;
    }
    Ok(path)
}

fn parse_runs(stdout: &str) -> anyhow::Result<Vec<RunConfig>> {
    stdout
        .lines()
        .filter_map(|line| line.strip_prefix(RUN_LINE_PREFIX))
        .map(|json| {
            serde_json::from_str::<RunConfig>(json)
                .with_context(|| format!("invalid {RUN_LINE_PREFIX}line: {json}"))
        })
        .collect()
}

fn rank(project: &str, preferred: &str) -> u8 {
    match project {
        ":" => 0,
        ":fabric" => 1,
        other if other == preferred => 2,
        _ => 3,
    }
}

fn available(runs: &[RunConfig]) -> String {
    if runs.is_empty() {
        return "none".to_owned();
    }
    runs.iter()
        .map(|run| format!("{} {}", run.project, run.task))
        .collect::<Vec<_>>()
        .join(", ")
}

fn combined(stdout: &str, stderr: &str) -> String {
    if stdout.is_empty() || stdout.ends_with('\n') {
        format!("{stdout}{stderr}")
    } else {
        format!("{stdout}\n{stderr}")
    }
}

fn tail(output: &str) -> String {
    let lines: Vec<&str> = output.lines().collect();
    lines[lines.len().saturating_sub(ERROR_TAIL_LINES)..].join("\n")
}

/// How `prepare` would obtain Gradle for `root`, without downloading anything.
pub enum GradleSource {
    Command(PathBuf),
    Download(String),
}

/// Looks Gradle up the way `prepare` does, but never downloads a distribution.
pub fn find_gradle(root: &Path) -> Option<GradleSource> {
    if let Some(command) = std::env::var_os("MCCODE_GRADLE").filter(|value| !value.is_empty()) {
        return Some(GradleSource::Command(PathBuf::from(command)));
    }
    let wrapper = root.join(if cfg!(windows) {
        "gradlew.bat"
    } else {
        "gradlew"
    });
    if wrapper.is_file() {
        return Some(GradleSource::Command(wrapper));
    }
    if let Some(on_path) = find_on_path("gradle") {
        return Some(GradleSource::Command(on_path));
    }
    wrapper_distribution_url(root)
        .ok()
        .flatten()
        .map(GradleSource::Download)
}

async fn resolve_gradle(root: &Path) -> anyhow::Result<PathBuf> {
    match find_gradle(root) {
        Some(GradleSource::Command(command)) => Ok(command),
        Some(GradleSource::Download(url)) => install_gradle(&url).await,
        None => bail!(
            "no Gradle found for {}: set MCCODE_GRADLE, add a Gradle wrapper (gradlew), install gradle on PATH, or provide gradle/wrapper/gradle-wrapper.properties with a distributionUrl to download",
            root.display()
        ),
    }
}

fn find_on_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let names = if cfg!(windows) {
        vec![
            format!("{program}.bat"),
            format!("{program}.cmd"),
            format!("{program}.exe"),
            program.to_owned(),
        ]
    } else {
        vec![program.to_owned()]
    };
    for dir in std::env::split_paths(&path).filter(|dir| !dir.as_os_str().is_empty()) {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn wrapper_distribution_url(root: &Path) -> anyhow::Result<Option<String>> {
    let properties = root
        .join("gradle")
        .join("wrapper")
        .join("gradle-wrapper.properties");
    let Ok(content) = std::fs::read_to_string(&properties) else {
        return Ok(None);
    };
    Ok(parse_distribution_url(&content))
}

fn parse_distribution_url(properties: &str) -> Option<String> {
    properties.lines().find_map(|line| {
        let value = line
            .trim()
            .strip_prefix("distributionUrl")?
            .trim_start()
            .strip_prefix('=')?;
        Some(value.trim().replace("\\:", ":"))
    })
}

async fn install_gradle(url: &str) -> anyhow::Result<PathBuf> {
    let file_name = url
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .with_context(|| format!("no distribution file name in {url}"))?;
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .with_context(|| format!("no distribution file stem in {url}"))?
        .to_owned();
    let dir = paths::cache_dir().join("gradle").join(&stem);
    if let Some(bin) = gradle_bin(&dir) {
        return Ok(bin);
    }
    let _guard = lock_for(format!("gradle:{stem}")).lock_owned().await;
    if let Some(bin) = gradle_bin(&dir) {
        return Ok(bin);
    }
    let zip_path = dir.with_file_name(format!("{stem}.zip"));
    let task_url = url.to_owned();
    let task_zip = zip_path.clone();
    let task_dir = dir.clone();
    tokio::task::spawn_blocking(move || download_and_extract(&task_url, &task_zip, &task_dir))
        .await
        .context("Gradle install task failed")?
        .with_context(|| format!("failed to install Gradle from {url}"))?;
    let bin = gradle_bin(&dir)
        .with_context(|| format!("{} has no bin/{}", dir.display(), gradle_bin_name()))?;
    make_executable(&bin)?;
    Ok(bin)
}

fn download_and_extract(url: &str, zip_path: &Path, dir: &Path) -> anyhow::Result<()> {
    let parent = zip_path
        .parent()
        .with_context(|| format!("{} has no parent directory", zip_path.display()))?;
    std::fs::create_dir_all(parent)
        .with_context(|| format!("failed to create {}", parent.display()))?;
    let mut temp_name = zip_path
        .file_name()
        .with_context(|| format!("{} has no file name", zip_path.display()))?
        .to_os_string();
    temp_name.push(".part");
    let temp = zip_path.with_file_name(temp_name);
    {
        let mut response = ureq::get(url)
            .call()
            .with_context(|| format!("failed to download {url}"))?;
        let mut file = std::fs::File::create(&temp)
            .with_context(|| format!("failed to create {}", temp.display()))?;
        std::io::copy(&mut response.body_mut().as_reader(), &mut file)
            .with_context(|| format!("failed to write {}", temp.display()))?;
        file.sync_all()
            .with_context(|| format!("failed to flush {}", temp.display()))?;
    }
    std::fs::rename(&temp, zip_path).with_context(|| {
        format!(
            "failed to move {} to {}",
            temp.display(),
            zip_path.display()
        )
    })?;
    let file = std::fs::File::open(zip_path)
        .with_context(|| format!("failed to open {}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .with_context(|| format!("{} is not a valid zip archive", zip_path.display()))?;
    std::fs::create_dir_all(dir).with_context(|| format!("failed to create {}", dir.display()))?;
    archive.extract(dir).with_context(|| {
        format!(
            "failed to extract {} into {}",
            zip_path.display(),
            dir.display()
        )
    })
}

fn gradle_bin_name() -> &'static str {
    if cfg!(windows) {
        "gradle.bat"
    } else {
        "gradle"
    }
}

fn gradle_bin(dir: &Path) -> Option<PathBuf> {
    let direct = dir.join("bin").join(gradle_bin_name());
    if direct.is_file() {
        return Some(direct);
    }
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .map(|path| path.join("bin").join(gradle_bin_name()))
        .find(|bin| bin.is_file())
}

#[cfg(unix)]
fn make_executable(path: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = std::fs::metadata(path)
        .with_context(|| format!("failed to read permissions of {}", path.display()))?
        .permissions();
    permissions.set_mode(permissions.mode() | 0o755);
    std::fs::set_permissions(path, permissions)
        .with_context(|| format!("failed to make {} executable", path.display()))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> anyhow::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(project: &str, task: &str) -> RunConfig {
        RunConfig {
            project: project.to_owned(),
            task: task.to_owned(),
            java: "/jdk/bin/java".to_owned(),
            main: "net.fabricmc.loader.impl.launch.knot.KnotClient".to_owned(),
            jvm_args: vec!["-Xmx2G".to_owned()],
            args: vec!["--username".to_owned(), "Dev".to_owned()],
            working_dir: PathBuf::from("/project/run"),
            classpath: vec![PathBuf::from("/project/build/classes")],
        }
    }

    #[test]
    fn finds_topmost_settings_dir_in_multi_module_project() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("fabric/src/main")).unwrap();
        std::fs::write(root.join("settings.gradle.kts"), "").unwrap();
        std::fs::write(root.join("build.gradle.kts"), "").unwrap();
        std::fs::write(root.join("fabric/settings.gradle"), "").unwrap();
        std::fs::write(root.join("fabric/build.gradle"), "").unwrap();

        assert_eq!(
            find_project_root(&root.join("fabric/src/main")).unwrap(),
            root
        );
    }

    #[test]
    fn finds_nearest_build_dir_without_settings() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::write(root.join("build.gradle"), "").unwrap();
        std::fs::write(root.join("nested/build.gradle.kts"), "").unwrap();

        assert_eq!(
            find_project_root(&root.join("nested")).unwrap(),
            root.join("nested")
        );
        assert_eq!(find_project_root(root).unwrap(), root);
    }

    #[test]
    fn returns_none_without_gradle_files() {
        let temp = tempfile::tempdir().unwrap();
        assert!(find_project_root(temp.path()).is_none());
    }

    #[test]
    fn parses_mccode_run_lines() {
        let stdout = concat!(
            "> Task :mccodePrepare\n",
            r#"MCCODE_RUN {"project":":","task":"runClient","java":"/jdk/bin/java","main":"KnotClient","jvmArgs":["-Xmx2G"],"args":["--username","Dev"],"workingDir":"/project/run","classpath":["/project/build/classes"]}"#,
            "\n",
            r#"MCCODE_RUN {"project":":server","task":"runServer","java":"/jdk/bin/java","main":"KnotServer","jvmArgs":[],"args":[],"workingDir":"/project/run/server","classpath":[]}"#,
            "\n",
            "BUILD SUCCESSFUL\n",
        );

        let runs = parse_runs(stdout).unwrap();

        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].project, ":");
        assert_eq!(runs[0].task, "runClient");
        assert_eq!(runs[0].java, "/jdk/bin/java");
        assert_eq!(runs[0].main, "KnotClient");
        assert_eq!(runs[0].jvm_args, ["-Xmx2G"]);
        assert_eq!(runs[0].args, ["--username", "Dev"]);
        assert_eq!(runs[0].working_dir, PathBuf::from("/project/run"));
        assert_eq!(runs[0].classpath, [PathBuf::from("/project/build/classes")]);
        assert_eq!(runs[1].task, "runServer");
        assert_eq!(runs[1].project, ":server");
    }

    #[test]
    fn rejects_malformed_mccode_run_line() {
        assert!(parse_runs("MCCODE_RUN {not json}\n").is_err());
        assert!(parse_runs("MCCODE_RUNX {}\n").unwrap().is_empty());
    }

    #[test]
    fn pick_prefers_root_then_fabric_then_side() {
        let all = vec![
            run(":client", "runClient"),
            run(":fabric", "runClient"),
            run(":", "runClient"),
        ];
        assert_eq!(pick(&all, Side::Client).unwrap().project, ":");

        let fabric = vec![run(":client", "runClient"), run(":fabric", "runClient")];
        assert_eq!(pick(&fabric, Side::Client).unwrap().project, ":fabric");

        let sides = vec![run(":client", "runClient"), run(":server", "runServer")];
        assert_eq!(pick(&sides, Side::Client).unwrap().project, ":client");
        assert_eq!(pick(&sides, Side::Server).unwrap().project, ":server");
    }

    #[test]
    fn pick_errors_with_available_tasks() {
        let runs = vec![run(":client", "runClient")];
        let error = pick(&runs, Side::Server).err().unwrap().to_string();
        assert!(error.contains("runServer"), "{error}");
        assert!(error.contains(":client runClient"), "{error}");
    }

    #[test]
    fn parses_distribution_url() {
        let properties = concat!(
            "distributionBase=GRADLE_USER_HOME\n",
            "distributionPath=wrapper/dists\n",
            "distributionUrl=https\\://services.gradle.org/distributions/gradle-8.10.2-bin.zip\n",
            "networkTimeout=10000\n",
        );

        assert_eq!(
            parse_distribution_url(properties).as_deref(),
            Some("https://services.gradle.org/distributions/gradle-8.10.2-bin.zip")
        );
        assert_eq!(
            parse_distribution_url("distributionBase=GRADLE_USER_HOME\n"),
            None
        );
        assert_eq!(parse_distribution_url(""), None);
    }

    #[test]
    fn records_the_absent_run_dirs_of_the_project_and_its_modules() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("fabric")).unwrap();
        std::fs::write(root.join("fabric/build.gradle"), "").unwrap();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::create_dir_all(root.join("run")).unwrap();

        assert_eq!(absent_run_dirs(root), [root.join("fabric/run")]);
        assert_eq!(
            absent_run_dirs(&root.join("missing")),
            [root.join("missing/run")]
        );
    }

    #[test]
    fn removes_a_created_run_dir_that_holds_only_directories() {
        let temp = tempfile::tempdir().unwrap();
        let run = temp.path().join("run");
        std::fs::create_dir_all(run.join("resources/nested")).unwrap();

        remove_empty_run_dirs(std::slice::from_ref(&run));

        assert!(!run.exists());
    }

    #[test]
    fn keeps_a_run_dir_with_a_file_at_any_depth() {
        let temp = tempfile::tempdir().unwrap();
        let run = temp.path().join("run");
        std::fs::create_dir_all(run.join("resources")).unwrap();
        std::fs::write(run.join("resources/options.txt"), "").unwrap();

        remove_empty_run_dirs(std::slice::from_ref(&run));

        assert!(run.join("resources/options.txt").is_file());
    }

    #[test]
    fn keeps_a_run_dir_that_existed_before_gradle_or_was_never_created() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("run")).unwrap();
        let absent = absent_run_dirs(root);
        let never_created = root.join("fabric/run");

        remove_empty_run_dirs(&absent);
        remove_empty_run_dirs(std::slice::from_ref(&never_created));

        assert!(root.join("run").is_dir());
        assert!(!never_created.exists());
    }
}
