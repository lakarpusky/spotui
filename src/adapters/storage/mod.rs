//! What spotui keeps on this Mac, under `~/.config/spotui`. The logins are in the
//! system keychain (`vault`).

use crate::app::session::Session;
use crate::app::settings::Settings;
use anyhow::{anyhow, Result};
use std::fs::{File, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

pub mod cache;
pub mod vault;

/// Held while spotui runs: a second copy would have its own call budget and
/// write over this one's login and settings. The system lets go of it however
/// the process ends.
pub fn lock(dir: &Path) -> Result<File> {
    let file = File::options().create(true).truncate(false).write(true).open(dir.join("lock"))?;
    match file.try_lock() {
        Err(TryLockError::WouldBlock) => return Err(anyhow!("spotui is already running.")),
        // A folder that can't be locked mustn't keep spotui from starting.
        Err(TryLockError::Error(e)) => tracing::warn!(%e, "couldn't lock the config folder"),
        Ok(()) => {}
    }
    Ok(file)
}

/// Written aside, then renamed, so a crash never leaves half a file. Each write
/// has its own aside file: two of one file at once would mix in a shared one.
pub fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut aside = NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    aside.write_all(bytes)?;
    aside.persist(path)?;
    Ok(())
}

/// `~/.config/spotui`, created if missing.
pub fn config_dir() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").ok_or_else(|| anyhow!("HOME not set"))?;
    let mut dir = PathBuf::from(home);
    dir.push(".config");
    dir.push("spotui");
    std::fs::create_dir_all(&dir)?;
    // Yours only: it holds what you listen to.
    let _ = std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    Ok(dir)
}

/// `~/.config/spotui/settings.json`: what's remembered between runs.
pub fn settings_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("settings.json"))
}

/// The defaults when there's no file yet, or it can't be read.
pub fn load_settings(path: &Path) -> Settings {
    let Ok(json) = std::fs::read(path) else { return Settings::default() };
    match serde_json::from_slice::<Settings>(&json) {
        Ok(settings) => settings.in_range(),
        Err(e) => {
            tracing::warn!(%e, "settings file unreadable, using the defaults");
            Settings::default()
        }
    }
}

pub fn save_settings(path: &Path, settings: &Settings) -> Result<()> {
    write_whole(path, &serde_json::to_vec_pretty(settings)?)?;
    Ok(())
}

/// `~/.config/spotui/session.json`: where spotui was left.
pub const SESSION_FILE: &str = "session.json";

pub fn session_path() -> Result<PathBuf> {
    Ok(config_dir()?.join(SESSION_FILE))
}

/// A fresh start when there's no file yet, or it can't be read.
pub fn load_session(path: &Path) -> Session {
    let Ok(json) = std::fs::read(path) else { return Session::default() };
    serde_json::from_slice(&json).unwrap_or_else(|e| {
        tracing::warn!(%e, "session file unreadable, starting fresh");
        Session::default()
    })
}

pub fn save_session(path: &Path, session: &Session) -> Result<()> {
    write_whole(path, &serde_json::to_vec(session)?)?;
    Ok(())
}
