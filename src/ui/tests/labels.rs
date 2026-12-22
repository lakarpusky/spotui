//! What the panes call things: counts, list titles, play modes.

use std::time::Duration;

use unicode_width::UnicodeWidthStr;

use crate::app::AppState;
use crate::ui::labels::{album_info, catalog_label, list_name, play_modes};
use crate::ui::theme;

#[test]
fn shuffle_and_repeat_light_up_when_on() {
    use crate::app::model::{Playback, RepeatMode};
    let lit = |p: &Playback| play_modes(p).iter().map(|s| s.style == theme::green()).collect::<Vec<_>>();
    let mut p = Playback::default();
    assert_eq!(lit(&p), [false, false, false, false]);
    p.shuffle = true;
    p.repeat = RepeatMode::Context;
    assert_eq!(lit(&p), [true, false, true, false]);
}

#[test]
fn album_rows_show_the_count_beside_the_artist_and_the_length_once_opened() {
    let mins = |m: u64| Some(Duration::from_secs(m * 60));
    assert_eq!(album_info("Black Moon", Some(19), None, 40), "Black Moon · 19 tracks");
    assert_eq!(album_info("Black Moon", Some(19), mins(52), 40), "Black Moon · 19 tracks · 52m");
    assert_eq!(album_info("Black Moon", None, None, 40), "Black Moon", "no count known");
    let narrow = album_info("The Kount, Kaelin Ellis", Some(12), None, 22);
    assert!(narrow.ends_with("· 12 tracks") && narrow.width() <= 22, "{narrow}");
}

#[test]
fn search_results_list_names_its_query() {
    let mut s = AppState::new();
    s.active_context = Some("spotui:search".into());
    s.search_query = Some("bring me".into());
    assert_eq!(list_name(&s), "SEARCH RESULTS · “bring me”");
}

#[test]
fn a_release_count_reads_in_words() {
    assert_eq!(catalog_label(None), None, "row shows the placeholder");
    assert_eq!(catalog_label(Some(&21)).as_deref(), Some("21 releases"));
    assert_eq!(catalog_label(Some(&1)).as_deref(), Some("1 release"));
}
