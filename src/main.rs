//! Entry point: set up the terminal, build the backend (live by default),
//! run the loop, and always restore the terminal on the way out.

mod adapters;
mod app;
mod gate;
mod runtime;
mod ui;

use std::io::{stdout, Stdout};
use std::sync::Arc;

use anyhow::Result;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::execute;
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use tokio::sync::mpsc;

use app::ports::{Player, SpotifyApi};
use runtime::Runtime;

type Backend = (Arc<dyn SpotifyApi>, Arc<dyn Player>, Option<String>);

#[tokio::main]
async fn main() -> Result<()> {
    init_tracing();

    let (tx, rx) = mpsc::unbounded_channel();
    // Build the backend before touching the terminal, so any browser login
    // prompt isn't hidden behind the alternate screen.
    let gate = Arc::new(gate::RateGate::new());
    let (api, player, initial_context) = build_backend(tx.clone(), gate.clone()).await?;

    let mut terminal = setup_terminal()?;
    install_panic_hook();

    let runtime = Runtime::new(api, player, tx, gate);
    let result = runtime.run(&mut terminal, rx, initial_context).await;

    restore_terminal(&mut terminal)?;
    result
}

/// Logs go to `~/.config/spotui/spotui.log`, never stderr: anything printed to
/// the terminal paints over the TUI. No log file means no logging.
fn init_tracing() {
    let Ok(dir) = adapters::paths::config_dir() else { return };
    let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("spotui.log")) else {
        return;
    };
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| "spotui=info,librespot=warn".into());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(std::sync::Mutex::new(file))
        .try_init();
}

#[cfg(feature = "live")]
async fn build_backend(tx: mpsc::UnboundedSender<app::Action>, gate: Arc<gate::RateGate>) -> Result<Backend> {
    use adapters::api::LiveApi;
    use adapters::{auth, player};
    use app::model::LIKED_URI;

    // spotui's own Spotify app (PKCE, so the id isn't a secret). Override with
    // SPOTUI_CLIENT_ID to use a different app's rate quota.
    const DEFAULT_CLIENT_ID: &str = "ddae3dc1e70542adbdc6f54354c07132";
    let client_id =
        std::env::var("SPOTUI_CLIENT_ID").unwrap_or_else(|_| DEFAULT_CLIENT_ID.to_string());

    let web = auth::login(&client_id, gate).await?;
    // Own the playback: drive librespot's player directly and advance on its
    // end-of-track events, rather than remote-controlling a Connect device.
    let (controller, events) = player::start(tx.clone()).await?;
    player::forward_player_events(events, tx, controller.clone());

    let api: Arc<dyn SpotifyApi> = Arc::new(LiveApi::new(web));
    let player: Arc<dyn Player> = controller;
    Ok((api, player, Some(LIKED_URI.to_string())))
}

#[cfg(feature = "mock")]
async fn build_backend(tx: mpsc::UnboundedSender<app::Action>) -> Result<Backend> {
    let _ = tx;
    use adapters::mock::{MockApi, MockPlayer};
    use adapters::sample::LIKED_URI;

    let api: Arc<dyn SpotifyApi> = Arc::new(MockApi);
    let player: Arc<dyn Player> = Arc::new(MockPlayer);
    Ok((api, player, Some(LIKED_URI.to_string())))
}

fn setup_terminal() -> Result<Terminal<CrosstermBackend<Stdout>>> {
    enable_raw_mode()?;
    let mut out = stdout();
    execute!(out, EnterAlternateScreen)?;
    Ok(Terminal::new(CrosstermBackend::new(out))?)
}

fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<Stdout>>) -> Result<()> {
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(())
}

/// Restore the terminal even on panic, so a crash doesn't leave a broken shell.
fn install_panic_hook() {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(stdout(), LeaveAlternateScreen);
        hook(info);
    }));
}
