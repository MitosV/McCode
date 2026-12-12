use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, bail};
use sha2::{Digest, Sha256};

use crate::paths;

/// The jar `./gradlew build` copies here, so a checkout needs no jar on disk to launch a game.
const EMBEDDED: &[u8] = include_bytes!("../resources/bridge.jar");

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Embedded,
    Override,
}

impl Origin {
    pub fn label(self) -> &'static str {
        match self {
            Origin::Embedded => "embedded",
            Origin::Override => "override",
        }
    }
}

pub struct BridgeJar {
    pub path: PathBuf,
    pub origin: Origin,
}

pub fn locate() -> anyhow::Result<BridgeJar> {
    if let Some(value) = std::env::var_os("MCCODE_BRIDGE_JAR").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(value);
        if !path.is_file() {
            bail!("MCCODE_BRIDGE_JAR {} does not exist", path.display());
        }
        return Ok(BridgeJar {
            path,
            origin: Origin::Override,
        });
    }
    Ok(BridgeJar {
        path: extract()?,
        origin: Origin::Embedded,
    })
}

pub fn path() -> anyhow::Result<PathBuf> {
    Ok(locate()?.path)
}

/// Cache name of `bytes`: the first 12 hex digits of its sha256 keep every build apart.
fn jar_name(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let hash: String = digest.iter().take(6).map(|byte| format!("{byte:02x}")).collect();
    format!("bridge-{hash}.jar")
}

fn extract() -> anyhow::Result<PathBuf> {
    let dir = paths::cache_dir().join("bridge");
    let name = jar_name(EMBEDDED);
    let path = dir.join(&name);
    if path.is_file() {
        return Ok(path);
    }
    fs::create_dir_all(&dir).with_context(|| format!("failed to create {}", dir.display()))?;
    // Sessions start concurrently: only the rename publishes the jar, so nobody reads a half-written one.
    let temp = dir.join(format!(
        "{name}.{}-{}.tmp",
        std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&temp, EMBEDDED).with_context(|| format!("failed to write {}", temp.display()))?;
    if let Err(err) = fs::rename(&temp, &path) {
        let _ = fs::remove_file(&temp);
        return Err(err).with_context(|| format!("failed to publish {}", path.display()));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jar_name_is_the_first_twelve_hex_digits_of_the_sha256() {
        // sha256("") = e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
        assert_eq!(jar_name(b""), "bridge-e3b0c44298fc.jar");
        // sha256("abc") = ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
        assert_eq!(jar_name(b"abc"), "bridge-ba7816bf8f01.jar");
    }

    #[test]
    fn different_jars_get_different_names() {
        assert_ne!(jar_name(b"one"), jar_name(b"two"));
    }

    #[test]
    fn the_embedded_jar_has_a_well_formed_stable_name() {
        let name = jar_name(EMBEDDED);

        assert!(name.starts_with("bridge-") && name.ends_with(".jar"), "{name}");
        assert_eq!(name.len(), "bridge-.jar".len() + 12);
        assert_eq!(name, jar_name(EMBEDDED));
    }

    #[test]
    fn origins_are_labelled_as_the_doctor_reports_them() {
        assert_eq!(Origin::Embedded.label(), "embedded");
        assert_eq!(Origin::Override.label(), "override");
    }
}
