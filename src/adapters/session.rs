//! `~/.config/spotui/session.json`: where spotui was left.

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::app::session::Session;

use super::paths::config_dir;

pub const FILE: &str = "session.json";

pub fn path() -> Result<PathBuf> {
    Ok(config_dir()?.join(FILE))
}

/// A fresh start when there's no file yet, or it can't be read.
pub fn load(path: &Path) -> Session {
    let Ok(json) = std::fs::read(path) else { return Session::default() };
    serde_json::from_slice(&json).unwrap_or_else(|e| {
        tracing::warn!(%e, "session file unreadable, starting fresh");
        Session::default()
    })
}

pub fn save(path: &Path, session: &Session) -> Result<()> {
    // Write then rename, so a crash never leaves half a file.
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(session)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}
