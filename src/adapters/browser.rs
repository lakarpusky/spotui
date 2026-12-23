//! A login in the browser, through librespot's OAuth, for both of spotui's logins.

use std::time::Duration;

use anyhow::{Context, Result};
use librespot::oauth::{OAuthClientBuilder, OAuthToken};
use tokio::sync::Notify;

/// How long a browser login may take before it's called off.
const LOGIN_WAIT: Duration = Duration::from_secs(3 * 60);

pub enum Login {
    Done(OAuthToken),
    /// `again` asked for a new one.
    CalledOff,
    Unanswered,
}

/// Wait for the browser as long as it takes. `redirect` is `http://host:port/login`.
pub async fn log_in(client_id: &str, redirect: &str, scopes: &[&str]) -> Result<OAuthToken> {
    let client = OAuthClientBuilder::new(client_id, redirect, scopes.to_vec())
        .open_in_browser()
        .build()
        .context("building OAuth client")?;
    // It blocks its thread while it waits for the browser.
    let tokio = tokio::runtime::Handle::current();
    let login = tokio::task::spawn_blocking(move || tokio.block_on(client.get_access_token_async()));
    Ok(login.await??)
}

/// Up to `LOGIN_WAIT`, or until `again`: the page may have been closed, and
/// librespot would wait for it forever.
pub async fn log_in_for_a_while(client_id: &str, redirect: &str, scopes: &[&str], again: &Notify) -> Result<Login> {
    let login = log_in(client_id, redirect, scopes);
    tokio::pin!(login);
    let ended = tokio::select! {
        token = &mut login => return token.map(Login::Done),
        _ = again.notified() => Login::CalledOff,
        _ = tokio::time::sleep(LOGIN_WAIT) => Login::Unanswered,
    };
    // Only a connection ends its wait, and until then its port is taken.
    let address = redirect.trim_start_matches("http://").trim_end_matches("/login");
    loop {
        let _ = std::net::TcpStream::connect(address);
        tokio::select! {
            _ = &mut login => return Ok(ended),
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
    }
}
