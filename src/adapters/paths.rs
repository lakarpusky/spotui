//! Where spotui keeps cached credentials and its log.

use std::path::PathBuf;

use anyhow::{anyhow, Result};

/// `~/.config/spotui`, created if missing.
pub fn config_dir() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").ok_or_else(|| anyhow!("HOME not set"))?;
    let mut dir = PathBuf::from(home);
    dir.push(".config");
    dir.push("spotui");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}
