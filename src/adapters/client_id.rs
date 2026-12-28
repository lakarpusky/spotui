//! The id of the user's own Spotify app: `SPOTUI_CLIENT_ID`, else the one saved
//! in the config folder, else asked for in the terminal. spotui ships none.

use std::io::{self, Write};
use std::path::Path;

use anyhow::{anyhow, Result};

use super::auth::WEB_REDIRECT;

const FILE: &str = "client_id";

pub struct ClientId {
    pub id: String,
    /// Typed just now: to be saved once a login with it works.
    pub new: bool,
}

/// Spotify's ids are 32 hex digits.
fn valid(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `set` is `SPOTUI_CLIENT_ID`. `read` takes a line without showing it, `None`
/// when there's no more.
pub fn find(
    dir: &Path,
    set: Option<String>,
    read: impl FnMut() -> io::Result<Option<String>>,
    out: &mut impl Write,
) -> Result<ClientId> {
    let saved = || std::fs::read_to_string(dir.join(FILE)).ok().map(|s| s.trim().to_string()).filter(|s| valid(s));
    if let Some(id) = set.filter(|id| !id.is_empty()).or_else(saved) {
        return Ok(ClientId { id, new: false });
    }
    ask(read, out)
}

/// Asked in the terminal until it looks like one.
pub fn ask(mut read: impl FnMut() -> io::Result<Option<String>>, out: &mut impl Write) -> Result<ClientId> {
    write!(
        out,
        "spotui needs your own Spotify app (free, set up once):\n\n\
         \x20 1. Create one at https://developer.spotify.com/dashboard, for the Web API.\n\
         \x20 2. Add this redirect URI, exactly: {WEB_REDIRECT}\n\
         \x20 3. Paste its Client ID here (it stays hidden) and press Enter.\n\nClient ID: "
    )?;
    loop {
        out.flush()?;
        let line = read()?;
        // Enter wasn't shown either.
        writeln!(out)?;
        let Some(line) = line else {
            return Err(anyhow!("No Client ID given. Start spotui again, or set SPOTUI_CLIENT_ID."));
        };
        let id = line.trim();
        if valid(id) {
            return Ok(ClientId { id: id.to_string(), new: true });
        }
        write!(out, "That isn't a Client ID (32 letters and numbers).\nClient ID: ")?;
    }
}

pub fn save(dir: &Path, id: &str) -> std::io::Result<()> {
    std::fs::write(dir.join(FILE), format!("{id}\n"))
}
