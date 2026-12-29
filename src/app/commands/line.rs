//! The `:` line: what its words ask for.

use crate::app::app::fail;
use crate::app::commands::changes::{change_refused, CHANGES};
use crate::app::commands::{perform, GoTo, Intent};
use crate::app::model::Uri;
use crate::app::nav::filter::Sort;
use crate::app::nav::{filter, Overlay, Typing};
use crate::app::settings::{Row, ViewMode};
use crate::app::{App, Effect};

/// Enter on the `:` line.
pub(in crate::app) fn submit(state: &mut App) -> Vec<Effect> {
    let Overlay::Command { input } = &state.nav.overlay else {
        return vec![];
    };
    let line = input.trim().to_string();
    state.nav.overlay = Overlay::None;
    let confirmed = state.nav.confirm.take().map(|(uri, _)| uri);
    let Some(first) = line.split_whitespace().next() else {
        return vec![];
    };
    // A change is judged before its words: refused, it says why whatever its form.
    if CHANGES.contains(&first) {
        if let Some(why) = change_refused(state) {
            return fail(state, why);
        }
    }
    let fx = match parse(&line, confirmed) {
        Ok(intent) => perform(state, intent),
        Err(usage) => fail(state, &usage),
    };
    if state.nav.confirm.is_some() {
        // Enter is judged alone, so confirming a pasted name works.
        state.nav.typing = Typing::default();
        state.nav.overlay = Overlay::Command { input: line };
    }
    fx
}

/// `line` is trimmed and not empty. `Err`: its usage.
fn parse(line: &str, confirmed: Option<Uri>) -> Result<Intent, String> {
    if let Some(cmd) = filter::parse(line) {
        return cmd.map(Intent::Filter);
    }
    let mut words = line.split_whitespace();
    let cmd = words.next().unwrap_or_default();
    let rest: Vec<&str> = words.collect();
    let alone = |intent| match rest.is_empty() {
        true => Ok(intent),
        false => Err(format!("Usage: :{cmd} (no arguments)")),
    };
    match cmd {
        "new" if rest.is_empty() => Err("Usage: :new <playlist name>".into()),
        "new" => Ok(Intent::New(rest.join(" "))),
        "vol" | "volume" => {
            rest.first().and_then(|v| v.parse().ok()).map(Intent::Volume).ok_or_else(|| "Usage: :vol <0-100>".into())
        }
        "play" => Ok(Intent::SetPlaying(true)),
        "pause" => Ok(Intent::SetPlaying(false)),
        "shuffle" => Ok(Intent::ToggleShuffle),
        "repeat" => Ok(Intent::CycleRepeat),
        "quit" | "q" => Ok(Intent::Quit),
        "logout" => alone(Intent::Logout),
        "remove" => Ok(Intent::Remove { words: rest.join(" "), confirmed }),
        "settings" => alone(Intent::Settings),
        "refresh" => alone(Intent::Refresh),
        "add" => Ok(Intent::Add(rest.join(" "))),
        "like" => alone(Intent::Like),
        "save" => alone(Intent::Save),
        "follow" => alone(Intent::Follow),
        _ if cmd == "go" || cmd.starts_with("go:") => match line.strip_prefix("go:") {
            Some("artist") => Ok(Intent::GoTo(GoTo::Artist)),
            Some("album") => Ok(Intent::GoTo(GoTo::Album)),
            _ => Err("Usage: :go:artist or :go:album".into()),
        },
        _ if cmd == "view" || cmd.starts_with("view:") => match line.strip_prefix("view:") {
            Some("grid") => Ok(Intent::View(ViewMode::Grid)),
            Some("list") => Ok(Intent::View(ViewMode::List)),
            Some("compact") => Ok(Intent::View(ViewMode::Compact)),
            _ => Err("Usage: :view:list, :view:grid or :view:compact".into()),
        },
        _ if cmd == "col" || cmd.starts_with("col:") => match line.strip_prefix("col:") {
            Some("album") => Ok(Intent::Column(Row::AlbumColumn)),
            Some("time") => Ok(Intent::Column(Row::TimeColumn)),
            _ => Err("Usage: :col:album or :col:time".into()),
        },
        _ if cmd == "sort" || cmd.starts_with("sort:") => match line.strip_prefix("sort:").and_then(Sort::words) {
            None if line != "sort" => {
                Err("Usage: :sort:title, :sort:album, :sort:artist, :sort:time or :sort:year (:asc or :desc), or :sort"
                    .into())
            }
            words => Ok(Intent::Sort(words)),
        },
        _ => Err(format!("Unknown command: :{line}")),
    }
}
