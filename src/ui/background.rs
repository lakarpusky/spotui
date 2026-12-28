//! Whether the terminal's background is light, asked once at start.

use std::io::{stdin, stdout, Read, Write};
use std::sync::mpsc;
use std::time::Duration;

/// The background colour (OSC 11), then a status report: every terminal answers
/// that one, so the wait ends even where the first isn't understood.
const QUERY: &[u8] = b"\x1b]11;?\x07\x1b[5n";
const STATUS: &[u8] = b"\x1b[0n";

/// False (dark) when the terminal doesn't say. Call in raw mode, before any
/// event is read: it takes the terminal's answer from stdin itself.
pub fn is_light() -> bool {
    let mut out = stdout();
    if out.write_all(QUERY).and_then(|()| out.flush()).is_err() {
        return false;
    }
    let (tx, rx) = mpsc::channel();
    // On its own thread, as the read itself can't time out.
    std::thread::spawn(move || {
        let (mut reply, mut chunk) = (Vec::new(), [0; 64]);
        while !reply.windows(STATUS.len()).any(|w| w == STATUS) {
            match stdin().read(&mut chunk) {
                Ok(n) if n > 0 => reply.extend_from_slice(&chunk[..n]),
                _ => break,
            }
        }
        let _ = tx.send(reply);
    });
    let light = rx.recv_timeout(Duration::from_secs(1)).ok().and_then(|reply| read(&reply));
    tracing::info!(?light, "terminal background");
    light.unwrap_or(false)
}

/// From `ESC ] 11 ; rgb:RRRR/GGGG/BBBB`, 1 to 4 hex digits a part.
pub(super) fn read(reply: &[u8]) -> Option<bool> {
    let reply = std::str::from_utf8(reply).ok()?;
    let colour = reply.split_once("]11;rgb")?.1.split_once(':')?.1;
    let mut parts = colour.split(['/', '\x07', '\x1b']);
    let mut part = || {
        let hex = parts.next()?;
        let max = 16u32.checked_pow(hex.len() as u32)?.checked_sub(1)?;
        Some(f64::from(u32::from_str_radix(hex, 16).ok()?) / f64::from(max))
    };
    let (r, g, b) = (part()?, part()?, part()?);
    Some(0.2126 * r + 0.7152 * g + 0.0722 * b > 0.5)
}
