use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Root of everything mccode writes; nothing is ever written inside the tested project.
pub fn cache_dir() -> PathBuf {
    dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("mccode")
}

/// Stable id of a project root; namespaces its cache entries.
pub fn project_key(root: &Path) -> String {
    let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let digest = Sha256::digest(canonical.to_string_lossy().as_bytes());
    digest.iter().take(6).map(|b| format!("{b:02x}")).collect()
}
