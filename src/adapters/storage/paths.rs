//! Where spotui keeps its cache, settings and log. The logins are in the
//! system keychain (`vault`).

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};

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

/// Written aside, then renamed, so a crash never leaves half a file.
pub fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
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
