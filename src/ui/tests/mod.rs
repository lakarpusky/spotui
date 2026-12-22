//! UI tests: key bindings, text helpers, labels, and a few whole-screen
//! checks drawn into ratatui's in-memory `TestBackend`.

use crate::app::AppState;
use crate::ui::render::{draw, Viewports};

mod keymap;
mod labels;
mod screen;
mod text;

fn screen(state: &AppState) -> String {
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 30)).unwrap();
    term.draw(|f| draw(f, state, &mut Viewports::default())).unwrap();
    let buf = term.backend().buffer().clone();
    (0..buf.area.height)
        .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn track(n: u32) -> crate::app::model::Track {
    crate::app::model::Track {
        uri: format!("spotify:track:{n}"),
        title: format!("Song {n}"),
        artists: vec!["Band".into()],
        artist_uri: None,
        album: "Record".into(),
        cover_url: None,
        duration: std::time::Duration::from_secs(200),
    }
}
