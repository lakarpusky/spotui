//! Row text that has to fit its column.

use std::time::Duration;

use unicode_width::UnicodeWidthStr;

use crate::ui::labels::album_info;

#[test]
fn album_rows_show_the_count_beside_the_artist_and_the_length_once_opened() {
    let mins = |m: u64| Some(Duration::from_secs(m * 60));
    assert_eq!(album_info("Black Moon", Some(19), None, 40), "Black Moon · 19 tracks");
    assert_eq!(album_info("Black Moon", Some(19), mins(52), 40), "Black Moon · 19 tracks · 52m");
    assert_eq!(album_info("Black Moon", None, None, 40), "Black Moon", "no count known");
    let narrow = album_info("The Kount, Kaelin Ellis", Some(12), None, 22);
    assert!(narrow.ends_with("· 12 tracks") && narrow.width() <= 22, "{narrow}");
}
