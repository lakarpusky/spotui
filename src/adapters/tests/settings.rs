//! Settings kept between runs, against a temp file.

use std::path::PathBuf;

use crate::adapters::settings::{load, save};
use crate::app::model::RepeatMode;
use crate::app::settings::Settings;

fn file(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("spotui-settings-test-{}-{name}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

#[test]
fn settings_come_back_on_the_next_start() {
    let path = file("round-trip");
    let settings =
        Settings { volume: 35, shuffle: true, repeat: RepeatMode::Track, lib_width: 40, ..Default::default() };
    save(&path, &settings).unwrap();
    assert_eq!(load(&path), settings);
}

#[test]
fn a_missing_damaged_or_out_of_range_file_never_stops_the_app() {
    let path = file("damaged");
    assert_eq!(load(&path), Settings::default());
    std::fs::write(&path, "{\"volume\": 3").unwrap();
    assert_eq!(load(&path), Settings::default());
    std::fs::write(&path, "{\"volume\": 200, \"lib_width\": 0}").unwrap();
    assert_eq!(load(&path), Settings { lib_width: 14, ..Settings::default() });
    // Written before the quality setting was dropped.
    std::fs::write(&path, "{\"quality\": \"160\", \"volume\": 35}").unwrap();
    assert_eq!(load(&path), Settings { volume: 35, ..Settings::default() });
}
