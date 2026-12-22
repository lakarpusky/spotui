//! `~/.config/spotui/settings.json`: what's remembered between runs.

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::app::settings::Settings;

use super::paths::config_dir;

pub fn path() -> Result<PathBuf> {
    Ok(config_dir()?.join("settings.json"))
}

/// The defaults when there's no file yet, or it can't be read.
pub fn load(path: &Path) -> Settings {
    let Ok(json) = std::fs::read(path) else { return Settings::default() };
    match serde_json::from_slice::<Settings>(&json) {
        Ok(settings) => settings.in_range(),
        Err(e) => {
            tracing::warn!(%e, "settings file unreadable, using the defaults");
            Settings::default()
        }
    }
}

pub fn save(path: &Path, settings: &Settings) -> Result<()> {
    // Write then rename, so a crash never leaves half a file.
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(settings)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}
