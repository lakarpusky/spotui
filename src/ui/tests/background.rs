//! The terminal's answer about its background.

use crate::ui::background::read;

#[test]
fn a_light_background_is_told_from_a_dark_one() {
    assert_eq!(read(b"\x1b]11;rgb:ffff/ffff/ffff\x07\x1b[0n"), Some(true));
    assert_eq!(read(b"\x1b]11;rgb:1e/1e/2e\x1b\\\x1b[0n"), Some(false));
    // Not understood: only the status report comes back.
    assert_eq!(read(b"\x1b[0n"), None);
}
