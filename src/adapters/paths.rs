//! Where spotui keeps its cache, settings and log. The logins are in the
//! system keychain (`vault`).

use std::path::PathBuf;

use anyhow::{anyhow, Result};

/// `~/.config/spotui`, created if missing.
pub fn config_dir() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").ok_or_else(|| anyhow!("HOME not set"))?;
    let mut dir = PathBuf::from(home);
    dir.push(".config");
    dir.push("spotui");
    std::fs::create_dir_all(&dir)?;
    // Yours only: it holds what you listen to.
    #[cfg(unix)]
    let _ = std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    Ok(dir)
}
