use std::fs;
use std::path::Path;

use schemars::JsonSchema;
use serde::Serialize;

use crate::bridge_jar::{self, Origin};
use crate::discovery::{self, GradleSource};
use crate::launcher;
use crate::model::Side;
use crate::paths;
use crate::tools::{self, NO_PROJECT};

const NO_GRADLE: &str = "no Gradle found: set MCCODE_GRADLE, add a Gradle wrapper (gradlew), install gradle on PATH, or provide gradle/wrapper/gradle-wrapper.properties";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Fail => "fail",
        }
    }
}

/// One environment check: its name, status and detail.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Check {
    /// Check name, e.g. `gradle`.
    pub name: String,
    pub status: Status,
    pub detail: String,
}

pub async fn run() -> Vec<Check> {
    let root = tools::project_root().ok();
    let mut checks = vec![project_check(root.as_deref())];

    let gradle_dir = root.clone().unwrap_or_else(current_dir);
    let gradle = gradle_check(discovery::find_gradle(&gradle_dir));
    let gradle_ready = gradle.status == Status::Ok;
    checks.push(gradle);

    if let Some(root) = root.as_deref() {
        checks.push(java_check(root, gradle_ready).await);
    }
    checks.push(display_check());
    checks.push(bridge_jar_check());
    checks.push(cache_dir_check());
    checks.push(free_port_check());
    checks
}

pub fn line(check: &Check) -> String {
    format!("[{}] {}: {}", check.status.label(), check.name, check.detail)
}

pub fn worst(checks: &[Check]) -> Status {
    checks.iter().map(|check| check.status).max().unwrap_or(Status::Ok)
}

pub fn has_failure(checks: &[Check]) -> bool {
    worst(checks) == Status::Fail
}

fn ok(name: &str, detail: impl Into<String>) -> Check {
    check(name, Status::Ok, detail)
}

fn warn(name: &str, detail: impl Into<String>) -> Check {
    check(name, Status::Warn, detail)
}

fn fail(name: &str, detail: impl Into<String>) -> Check {
    check(name, Status::Fail, detail)
}

fn check(name: &str, status: Status, detail: impl Into<String>) -> Check {
    Check {
        name: name.to_owned(),
        status,
        detail: detail.into(),
    }
}

fn current_dir() -> std::path::PathBuf {
    std::env::current_dir().unwrap_or_default()
}

fn project_check(root: Option<&Path>) -> Check {
    match root {
        Some(root) if root.is_dir() => ok("project_root", root.display().to_string()),
        Some(root) => fail("project_root", format!("{} is not a directory", root.display())),
        None => fail("project_root", NO_PROJECT),
    }
}

fn gradle_check(source: Option<GradleSource>) -> Check {
    match source {
        Some(GradleSource::Command(path)) if path.is_file() => ok("gradle", path.display().to_string()),
        Some(GradleSource::Command(path)) => fail("gradle", format!("{} does not exist", path.display())),
        Some(GradleSource::Download(url)) => warn("gradle", format!("will download {url}")),
        None => fail("gradle", NO_GRADLE),
    }
}

async fn java_check(root: &Path, gradle_ready: bool) -> Check {
    if !gradle_ready {
        return warn("java", "skipped: Gradle is not available");
    }
    let runs = match discovery::prepare(root, &["runClient", "runServer"]).await {
        Ok(runs) => runs,
        Err(err) => return fail("java", format!("could not read the run configs: {}", first_line(&format!("{err:#}")))),
    };
    let selected = discovery::pick(&runs, Side::Client).or_else(|_| discovery::pick(&runs, Side::Server));
    match selected {
        Ok(run) if Path::new(&run.java).is_file() => ok("java", format!("{} ({})", run.java, run.task)),
        Ok(run) => fail("java", format!("{} of {} does not exist", run.java, run.task)),
        Err(err) => fail("java", first_line(&format!("{err:#}"))),
    }
}

#[cfg(target_os = "linux")]
fn display_check() -> Check {
    display_status(launcher::has_display(), launcher::is_executable_in_path("xvfb-run"))
}

#[cfg(not(target_os = "linux"))]
fn display_check() -> Check {
    ok("display", format!("not required on {}", std::env::consts::OS))
}

#[cfg(target_os = "linux")]
fn display_status(has_display: bool, xvfb_on_path: bool) -> Check {
    if has_display {
        ok("display", "DISPLAY or WAYLAND_DISPLAY is set")
    } else if xvfb_on_path {
        ok("display", "no display, but xvfb-run is on PATH")
    } else {
        fail(
            "display",
            "no display (DISPLAY and WAYLAND_DISPLAY are unset) and xvfb-run was not found: install xvfb, for example with `sudo apt install xvfb`",
        )
    }
}

fn bridge_jar_check() -> Check {
    match bridge_jar::locate() {
        Ok(jar) => ok("bridge_jar", bridge_jar_detail(jar.origin, &jar.path)),
        Err(err) => fail("bridge_jar", first_line(&format!("{err:#}"))),
    }
}

fn bridge_jar_detail(origin: Origin, path: &Path) -> String {
    format!("{} ({})", origin.label(), path.display())
}

fn cache_dir_check() -> Check {
    let dir = paths::cache_dir();
    let probe = dir.join(format!(".doctor-{}", std::process::id()));
    let written = fs::create_dir_all(&dir)
        .and_then(|()| fs::write(&probe, b""))
        .and_then(|()| fs::remove_file(&probe));
    match written {
        Ok(()) => ok("cache_dir", dir.display().to_string()),
        Err(err) => fail("cache_dir", format!("{} is not writable: {err}", dir.display())),
    }
}

fn free_port_check() -> Check {
    match launcher::free_port() {
        Ok(port) => ok("free_port", format!("127.0.0.1:{port} is free")),
        Err(err) => fail("free_port", first_line(&format!("{err:#}"))),
    }
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(name: &str, status: Status) -> Check {
        check(name, status, "detail")
    }

    #[test]
    fn worst_reports_the_most_severe_status() {
        let checks = [with("a", Status::Ok), with("b", Status::Warn), with("c", Status::Ok)];
        assert_eq!(worst(&checks), Status::Warn);

        let failing = [with("a", Status::Warn), with("b", Status::Fail)];
        assert_eq!(worst(&failing), Status::Fail);
        assert_eq!(worst(&[with("a", Status::Ok)]), Status::Ok);
    }

    #[test]
    fn no_checks_aggregate_to_ok() {
        assert_eq!(worst(&[]), Status::Ok);
        assert!(!has_failure(&[]));
    }

    #[test]
    fn only_a_failure_makes_the_run_fail() {
        assert!(!has_failure(&[with("a", Status::Ok), with("b", Status::Warn)]));
        assert!(has_failure(&[with("a", Status::Ok), with("b", Status::Fail)]));
    }

    #[test]
    fn line_prints_status_name_and_detail() {
        assert_eq!(line(&with("gradle", Status::Ok)), "[ok] gradle: detail");
        assert_eq!(line(&with("java", Status::Warn)), "[warn] java: detail");
        assert_eq!(line(&with("cache_dir", Status::Fail)), "[fail] cache_dir: detail");
    }

    #[test]
    fn first_line_keeps_a_check_on_one_line() {
        assert_eq!(first_line("boom\nstack\ntrace"), "boom");
        assert_eq!(first_line(""), "");
    }

    #[test]
    fn gradle_download_is_a_warning() {
        let check = gradle_check(Some(GradleSource::Download("https://example.invalid/gradle.zip".to_owned())));

        assert_eq!(check.name, "gradle");
        assert_eq!(check.status, Status::Warn);
        assert_eq!(check.detail, "will download https://example.invalid/gradle.zip");
    }

    #[test]
    fn missing_gradle_fails() {
        let check = gradle_check(None);

        assert_eq!(check.status, Status::Fail);
        assert!(check.detail.contains("MCCODE_GRADLE"), "{}", check.detail);
    }

    #[test]
    fn missing_project_fails_with_the_shared_message() {
        let check = project_check(None);

        assert_eq!(check.name, "project_root");
        assert_eq!(check.status, Status::Fail);
        assert_eq!(check.detail, NO_PROJECT);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn display_passes_with_a_display_or_xvfb() {
        assert_eq!(display_status(true, false).status, Status::Ok);
        assert_eq!(display_status(false, true).status, Status::Ok);
        assert_eq!(display_status(false, false).status, Status::Fail);
    }

    #[test]
    fn bridge_jar_detail_names_the_origin_and_the_path() {
        assert_eq!(
            bridge_jar_detail(Origin::Embedded, Path::new("/cache/mccode/bridge/bridge-abc.jar")),
            "embedded (/cache/mccode/bridge/bridge-abc.jar)"
        );
        assert_eq!(
            bridge_jar_detail(Origin::Override, Path::new("/mods/bridge.jar")),
            "override (/mods/bridge.jar)"
        );
    }
}
