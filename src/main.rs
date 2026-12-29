mod adapters;
mod app;
mod runtime;
mod timing;
mod ui;
mod util;

use std::io::{stderr, stdin, stdout, Stdout, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::Result;
use crossterm::cursor::Show;
use crossterm::event::{KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, supports_keyboard_enhancement, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use tokio::sync::mpsc;

use adapters::storage::vault::Vault;
use app::ports::{Player, PortError, SpotifyApi};
use app::settings::Settings;
use runtime::Runtime;

type Backend = (Arc<dyn SpotifyApi>, Arc<dyn Player>, Arc<Vault>, app::model::Connection);

/// How long quitting waits for the sound to stop.
const QUIT_WAIT: Duration = Duration::from_secs(1);

const HELP: &str = "A terminal Spotify player driven from the keyboard. Needs Spotify Premium.

Usage: spotui [--help | --version | --logout]

  -h, --help       show this help
  -V, --version    show the version
  --logout         delete the saved logins, as :logout does

In the app, ? shows the keys and : opens the command line. The first run asks
for the Client ID of your own Spotify app. Files are in ~/.config/spotui.

  SPOTUI_CLIENT_ID   use this Client ID instead of the saved one
  RUST_LOG           how much to log, e.g. spotui=debug";

/// What `--help` or `--version` prints.
fn answer(arg: &str) -> Option<String> {
    let version = concat!("spotui ", env!("CARGO_PKG_VERSION"));
    match arg {
        "-h" | "--help" => Some(format!("{version}\n{HELP}")),
        "-V" | "--version" => Some(version.to_string()),
        _ => None,
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        // As written, not `{:?}`: some of these are steps to follow.
        Err(e) => {
            let _ = writeln!(stderr(), "Error: {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    // Before anything is locked, logged or asked.
    if let Some(arg) = std::env::args_os().nth(1) {
        if arg == "--logout" {
            return log_out_without_starting();
        }
        // Not `println!`: it panics when the reader of a pipe has gone.
        let Some(text) = arg.to_str().and_then(answer) else {
            let _ = writeln!(stderr(), "spotui doesn't know {arg:?}. Try spotui --help.");
            std::process::exit(2);
        };
        let _ = writeln!(stdout(), "{text}");
        return Ok(());
    }
    // First: librespot can end the process before the screen is up.
    // SAFETY: atexit takes a plain function, and this one only writes to the terminal.
    unsafe { libc::atexit(at_exit) };
    let _left = LeftMain;
    init_tracing();
    // Until the process ends.
    let _only_one = adapters::storage::lock(&adapters::storage::config_dir()?)?;
    install_panic_hook();
    // One for the process: starting over mustn't start a new call budget.
    let gate = Arc::new(adapters::web::gate::RateGate::new());
    // Again only when the kept login turns out refused (`Action::SavedLoginRefused`)
    // or R logged in another account (`Action::OtherAccount`).
    loop {
        let startup = timing::start("startup, until the first screen");
        let tokio = tokio::runtime::Runtime::new()?;

        let (tx, rx) = mpsc::unbounded_channel();
        // Build the backend before touching the terminal, so any browser login
        // prompt isn't hidden behind the alternate screen.
        let settings = adapters::storage::load_settings(&adapters::storage::settings_path()?);
        let (api, player, vault, connection) = tokio.block_on(build_backend(tx.clone(), gate.clone(), &settings))?;
        // After the login: another account's is deleted there.
        let last = {
            let _t = timing::start("session load");
            adapters::storage::load_session(&adapters::storage::session_path()?)
        };

        let mut terminal = {
            let _t = timing::start("terminal setup");
            setup_terminal()?
        };

        let runtime = Runtime::new(api, player, tx, gate.clone(), settings, connection);
        let (mut logout, mut again) = (false, false);
        let result = tokio.block_on(runtime.run(&mut terminal, rx, last, &mut logout, &mut again, startup));

        // Ends every task, and with the last one the player, so the sound stops
        // before the shell is back. Pausing instead would play out its buffer.
        {
            let _t = timing::start("shutdown");
            tokio.shutdown_timeout(QUIT_WAIT);
        }

        restore_terminal();
        // Its drop only shows the cursor again, and panics saying so if the window is gone.
        std::mem::forget(terminal);
        if again {
            continue;
        }
        if logout {
            log_out(&vault)?;
        }
        return result;
    }
}

/// `--logout`: the way out when spotui can't stay up long enough for `:logout`.
fn log_out_without_starting() -> Result<()> {
    init_tracing();
    let dir = adapters::storage::config_dir()?;
    // A running spotui would write its login back.
    let _only_one = adapters::storage::lock(&dir)?;
    log_out(&Vault::open(adapters::storage::vault::system_entry().ok(), &dir))
}

/// `:logout`, once every task has ended, so none writes a login back.
fn log_out(vault: &Vault) -> Result<()> {
    let dir = adapters::storage::config_dir()?;
    // Not `println!`: it panics when the window is gone.
    let _ = writeln!(stdout(), "Logging out of Spotify…");
    vault.forget(&dir).map_err(|left| {
        tracing::warn!(%left, "couldn't log out");
        anyhow::anyhow!("spotui couldn't delete a saved login, so you're still logged in. Delete it yourself: {left}")
    })?;
    let _ = writeln!(
        stdout(),
        "Logged out: spotui deleted your saved logins. Your Client ID and settings are kept.\n\
         Your browser may still be signed in to Spotify: sign out there to log in with another account."
    );
    Ok(())
}

/// A log this big is set aside at the next start, over the one before it.
const LOG_MAX: u64 = 1024 * 1024;

/// Logs go to `~/.config/spotui/spotui.log`, never stderr: anything printed to
/// the terminal paints over the TUI. No log file means no logging.
fn init_tracing() {
    let Ok(dir) = adapters::storage::config_dir() else { return };
    let log = dir.join("spotui.log");
    if std::fs::metadata(&log).is_ok_and(|m| m.len() > LOG_MAX) {
        let _ = std::fs::rename(&log, dir.join("spotui.old.log"));
    }
    let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(log) else {
        return;
    };
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| "spotui=info,librespot=warn,rodio=warn".into());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(std::sync::Mutex::new(file))
        .try_init();
    // Before the logins, so a start that fails there shows too.
    tracing::info!(pid = std::process::id(), version = env!("CARGO_PKG_VERSION"), "starting");
}

async fn build_backend(
    tx: mpsc::UnboundedSender<app::Action>,
    gate: Arc<adapters::web::gate::RateGate>,
    settings: &Settings,
) -> Result<Backend> {
    use adapters::storage;
    use adapters::storage::vault;
    use adapters::web::endpoints::LiveApi;
    use adapters::{login, stream};

    // Alongside the logins, and heard from before the user is asked for anything.
    let mut sound = Some(std::thread::spawn(|| {
        let _t = timing::start("sound check");
        stream::check_sound()
    }));
    let mut sound_checked = move || match sound.take().map(std::thread::JoinHandle::join) {
        Some(Ok(checked)) => checked,
        Some(Err(_)) => Err(anyhow::anyhow!("spotui couldn't check the sound output.")),
        None => Ok(()),
    };

    let dir = storage::config_dir()?;
    // No keychain: log in at each start.
    let vault = {
        let _t = timing::start("keychain");
        let entry = vault::system_entry().inspect_err(|e| tracing::warn!(%e, "no system keychain")).ok();
        Arc::new(Vault::open(entry, &dir))
    };
    // With both logins saved nothing is asked, so the check can finish later.
    if vault.refresh_token(login::WEB_SCOPES).is_none() || vault.streaming().is_none() {
        sound_checked()?;
    }

    // The user's own Spotify app (PKCE, so the id isn't a secret).
    let set = std::env::var("SPOTUI_CLIENT_ID").ok().filter(|id| !id.is_empty());
    let from_env = set.is_some();
    let mut client = login::find_client_id(&dir, set, read_line, &mut stderr())?;

    let web_login = timing::start("web login");
    let web = loop {
        match login::login(&client, gate.clone(), vault.clone(), tx.clone()).await {
            Err(e) if matches!(e.downcast_ref(), Some(PortError::ClientRefused)) => {
                if from_env {
                    anyhow::bail!(
                        "Spotify no longer accepts the Client ID in SPOTUI_CLIENT_ID. Change it, then start spotui again."
                    );
                }
                let said = if client.new {
                    "Spotify doesn't accept that Client ID."
                } else {
                    "Spotify no longer accepts your saved Client ID."
                };
                let _ = writeln!(stderr(), "{said}\n");
                // A saved one stays until a new one has logged in.
                client = login::ask_client_id(read_line, &mut stderr())?;
            }
            web => break web?,
        }
    };
    // Saved only now, so a mistyped one is asked again.
    if client.new {
        if let Err(e) = login::save_client_id(&dir, &client.id) {
            tracing::warn!(%e, "couldn't save the client id");
        }
    }
    drop(web_login);
    sound_checked()?;
    let (controller, events, connection) = {
        let _t = timing::start("streaming login and player");
        stream::start(tx.clone(), settings, vault.clone()).await?
    };
    stream::forward_player_events(events, tx, controller.clone());

    let api: Arc<dyn SpotifyApi> = Arc::new(LiveApi::new(web));
    let player: Arc<dyn Player> = controller;
    Ok((api, player, vault, connection))
}

/// A line from the terminal; `None` at the end of the input.
fn read_line() -> std::io::Result<Option<String>> {
    let mut line = String::new();
    Ok((stdin().read_line(&mut line)? > 0).then_some(line))
}

/// Set while the terminal is the TUI's.
static IN_TUI: AtomicBool = AtomicBool::new(false);
/// Set once the terminal took the kitty keyboard protocol, so exit undoes it.
static KEYBOARD_ENHANCED: AtomicBool = AtomicBool::new(false);

/// Browser logins that have the terminal (librespot prints its link there), and
/// whether the screen was given back since the last draw.
struct Aside {
    logins: u32,
    returned: bool,
}

/// Held while drawing, so a login never prints into a frame.
static ASIDE: Mutex<Aside> = Mutex::new(Aside { logins: 0, returned: false });

fn aside() -> MutexGuard<'static, Aside> {
    ASIDE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The terminal is a browser login's until this is dropped. Raw mode stays, so
/// R and Ctrl-C still work.
pub struct StepAside;

pub fn step_aside() -> StepAside {
    let mut aside = aside();
    aside.logins += 1;
    if aside.logins == 1 && IN_TUI.load(Ordering::SeqCst) {
        leave_screen();
    }
    StepAside
}

impl Drop for StepAside {
    fn drop(&mut self) {
        let mut aside = aside();
        aside.logins -= 1;
        if aside.logins == 0 && IN_TUI.load(Ordering::SeqCst) {
            let _ = enter_screen();
            aside.returned = true;
        }
    }
}

pub fn is_aside() -> bool {
    aside().logins > 0
}

/// Draws if something `changed` or the screen was just given back (`draw` is
/// told, to paint it whole), and never while a login has the terminal.
pub fn on_screen<T>(changed: bool, draw: impl FnOnce(bool) -> T) -> Option<T> {
    let mut aside = aside();
    if aside.logins > 0 || !(changed || aside.returned) {
        return None;
    }
    Some(draw(std::mem::take(&mut aside.returned)))
}

fn enter_screen() -> std::io::Result<()> {
    execute!(stdout(), EnterAlternateScreen)?;
    if KEYBOARD_ENHANCED.load(Ordering::Relaxed) {
        execute!(stdout(), PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES))?;
    }
    Ok(())
}

fn leave_screen() {
    if KEYBOARD_ENHANCED.load(Ordering::Relaxed) {
        let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(stdout(), LeaveAlternateScreen, Show);
    // Not `println!`: it panics when the window is gone. Raw mode needs the `\r`.
    let _ = write!(
        stdout(),
        "\r\nspotui is waiting for you to log in to Spotify in your browser.\r\n\
         If you closed the page, R opens it again (30 s after the last R). Ctrl-C quits.\r\n\r\n"
    );
}

fn setup_terminal() -> Result<Terminal<CrosstermBackend<Stdout>>> {
    // A login may already be waiting, behind the first screen.
    let waiting = aside();
    IN_TUI.store(true, Ordering::SeqCst);
    enable_raw_mode()?;
    let mut out = stdout();
    execute!(out, EnterAlternateScreen)?;
    // The kitty keyboard protocol tells Ctrl+Enter (play an album in place)
    // from Enter. Terminals without it send Ctrl+Enter as a plain Enter.
    let enhanced = supports_keyboard_enhancement().unwrap_or(false);
    if enhanced {
        execute!(out, PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES))?;
        KEYBOARD_ENHANCED.store(true, Ordering::Relaxed);
    }
    tracing::info!(enhanced, "kitty keyboard protocol");
    let terminal = Terminal::new(CrosstermBackend::new(out))?;
    if waiting.logins > 0 {
        leave_screen();
    }
    Ok(terminal)
}

/// Set once `main` is left, by return or panic. `exit` skips that.
static LEFT_MAIN: AtomicBool = AtomicBool::new(false);

struct LeftMain;

impl Drop for LeftMain {
    fn drop(&mut self) {
        LEFT_MAIN.store(true, Ordering::SeqCst);
    }
}

/// librespot ends the process itself (an account without Premium, some player
/// states), so only C's exit handlers run.
extern "C" fn at_exit() {
    restore_terminal();
    if !LEFT_MAIN.load(Ordering::SeqCst) {
        // Not `eprintln!`: it panics when the window is gone.
        let _ = writeln!(
            stderr(),
            "spotui was closed by its audio library (it needs Spotify Premium). Details: ~/.config/spotui/spotui.log\n\
             Wrong account? Run `spotui --logout`, and sign out of Spotify in your browser."
        );
    }
}

/// Give the terminal back. Only the first call does anything. Failures are
/// ignored: the window may be gone.
fn restore_terminal() {
    if !IN_TUI.swap(false, Ordering::SeqCst) {
        return;
    }
    let _ = disable_raw_mode();
    // Already on the normal screen. `try_lock`: a crash in a draw holds it.
    if ASIDE.try_lock().is_ok_and(|aside| aside.logins > 0) {
        return;
    }
    if KEYBOARD_ENHANCED.swap(false, Ordering::Relaxed) {
        let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(stdout(), LeaveAlternateScreen, Show);
}

/// Restore the terminal even on panic, so a crash doesn't leave a broken shell.
/// Only the main thread's ends the app: another's goes to the log, and the
/// screen is still in use.
fn install_panic_hook() {
    let hook = std::panic::take_hook();
    let main = std::thread::current().id();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(%info, "crashed");
        if std::thread::current().id() != main {
            return;
        }
        restore_terminal();
        hook(info);
    }));
}
