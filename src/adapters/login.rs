//! The Web API's OAuth login, under the user's own app id (its own rate quota);
//! streaming logs in apart, in `stream.rs`.

pub mod browser;
pub mod client_id;

use crate::adapters::login::client_id::ClientId;
use crate::adapters::storage::paths::config_dir;
use crate::adapters::storage::vault::Vault;
use crate::adapters::web::gate::RateGate;
use crate::adapters::web::http::*;
use crate::app::ports::{PortError, PortResult};
use crate::app::Action;
use crate::timing;
use anyhow::{anyhow, Context, Result};
use librespot::oauth::{OAuthClientBuilder, OAuthToken};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

pub const WEB_REDIRECT: &str = "http://127.0.0.1:8889/login";

pub(super) const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";

pub const WEB_SCOPES: &[&str] = &[
    "playlist-read-private",
    "playlist-read-collaborative",
    "playlist-modify-private",
    "playlist-modify-public",
    "user-library-read",
    "user-library-modify",
    "user-follow-read",
    "user-follow-modify",
];

pub async fn login(
    client: &ClientId,
    gate: Arc<RateGate>,
    vault: Arc<Vault>,
    tx: UnboundedSender<Action>,
) -> Result<Arc<WebAuth>> {
    let dir = config_dir()?;
    let (token, got) = reuse_or_login(client, &vault).await?;
    if got != Got::Kept {
        vault.save_refresh_token(&token.refresh_token);
        vault.save_access(&client.id, &token.access_token, expiry(&token));
    }
    let mut auth = WebAuth::new(client.id.clone(), token, &dir, gate, vault).telling(tx);
    if got == Got::Kept {
        auth = auth.on_a_kept_token();
    }
    let auth = Arc::new(auth);
    if got == Got::Browser {
        auth.drop_other_account().await;
    }
    keep_fresh(&auth);
    Ok(auth)
}

/// How the token at start was come by.
#[derive(PartialEq)]
pub(super) enum Got {
    /// Still good from last time, and not yet tried.
    Kept,
    Renewed,
    /// Another account may have logged in.
    Browser,
}

/// The token kept from last time, else a silent renewal with the saved login,
/// else the browser.
pub(super) async fn reuse_or_login(client: &ClientId, vault: &Vault) -> Result<(OAuthToken, Got)> {
    let client_id = client.id.as_str();
    // A login saved under another id can't be renewed with one typed just now.
    // A refresh keeps the scopes of the login it came from, so a new scope
    // needs a browser login once.
    let saved = if client.new { None } else { vault.refresh_token(WEB_SCOPES) };
    if let Some(refresh) = &saved {
        if let Some((access_token, left)) = vault.access_token(client_id, REFRESH_AHEAD) {
            let token = OAuthToken {
                access_token,
                refresh_token: refresh.clone(),
                expires_at: Instant::now() + left,
                token_type: "Bearer".into(),
                scopes: vec![],
            };
            return Ok((token, Got::Kept));
        }
    }
    match saved {
        Some(refresh) => match refresh_token(&http_client(), TOKEN_URL, client_id, &refresh).await {
            Ok(tok) => {
                log_refreshed(&refresh, &tok);
                return Ok((tok, Got::Renewed));
            }
            Err(e @ PortError::ClientRefused) => return Err(e.into()),
            // Only this one is worth a new login.
            Err(PortError::Unauthorized) => {
                tracing::warn!(pid = std::process::id(), "the saved Web API login was refused at start")
            }
            Err(PortError::Network(e)) => {
                return Err(anyhow!(
                    "Can't reach Spotify ({e}). Check your internet connection, then start spotui again."
                ))
            }
            Err(e) => return Err(anyhow!("Spotify couldn't renew your login ({e}). Try again in a while.")),
        },
        None if client_refused(&http_client(), TOKEN_URL, client_id).await => {
            return Err(PortError::ClientRefused.into())
        }
        None => {}
    }
    let client = OAuthClientBuilder::new(client_id, WEB_REDIRECT, WEB_SCOPES.to_vec())
        .open_in_browser()
        .build()
        .context("building OAuth client")?;
    let tok = client
        .get_access_token_async()
        .await
        .context("Web API login failed — check your client id and that the redirect URI is registered")?;
    vault.save_web_login(&tok.refresh_token, WEB_SCOPES);
    Ok((tok, Got::Browser))
}

/// Which process got a token, and whether the one it sent is now spent. The
/// tokens themselves never reach the log.
pub(super) fn log_refreshed(sent: &str, got: &OAuthToken) {
    let rotated = got.refresh_token != sent;
    tracing::info!(pid = std::process::id(), rotated, "refreshed the Web API token");
}

/// Asked before a browser login, which never returns for a refused id: its error
/// shows only after sign-in, and `/authorize` redirects any id there. Only a
/// made-up code tells them apart (`invalid_client`, else `invalid_grant`); a
/// made-up refresh token gets `invalid_grant` for any id (seen 2026-12-28).
pub(super) async fn client_refused(http: &Client, url: &str, client_id: &str) -> bool {
    let form = [
        ("grant_type", "authorization_code"),
        ("code", "none"),
        ("redirect_uri", WEB_REDIRECT),
        ("code_verifier", "0123456789012345678901234567890123456789012"),
        ("client_id", client_id),
    ];
    // Anything else, no network included, is left to the browser login.
    let Ok(resp) = http.post(url).form(&form).send().await else { return false };
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    matches!(read_refresh(status, &body, ""), Err(PortError::ClientRefused))
}

/// Our own call, not librespot's: that one has no timeout, and can't tell a
/// refused login from no network.
pub(super) async fn refresh_token(http: &Client, url: &str, client_id: &str, refresh: &str) -> PortResult<OAuthToken> {
    let _t = timing::start("token refresh");
    let form = [("grant_type", "refresh_token"), ("refresh_token", refresh), ("client_id", client_id)];
    let resp = http.post(url).form(&form).send().await.map_err(no_network)?;
    let status = resp.status();
    read_refresh(status, &resp.text().await.map_err(no_network)?, refresh)
}

/// `Unauthorized` only when Spotify says the login itself is no longer good
/// (expired after 180 days, revoked or replaced), `ClientRefused` when it's the
/// Client ID.
pub(super) fn read_refresh(status: StatusCode, body: &str, refresh: &str) -> PortResult<OAuthToken> {
    #[derive(Deserialize)]
    struct Token {
        access_token: String,
        #[serde(default)]
        expires_in: Option<u64>,
        /// Only when it replaces the one sent.
        #[serde(default)]
        refresh_token: Option<String>,
    }
    #[derive(Deserialize)]
    struct Refused {
        error: String,
    }
    if !status.is_success() {
        let why = serde_json::from_str::<Refused>(body).map(|r| r.error).unwrap_or_default();
        match why.as_str() {
            "invalid_grant" => return Err(PortError::Unauthorized),
            "invalid_client" => return Err(PortError::ClientRefused),
            _ => {}
        }
        return Err(PortError::Http { status: status.as_u16(), message: format!("status {} {why}", status.as_u16()) });
    }
    let token: Token = serde_json::from_str(body).map_err(|e| PortError::Unreadable(format!("login: {e}")))?;
    Ok(OAuthToken {
        access_token: token.access_token,
        refresh_token: token.refresh_token.filter(|t| !t.is_empty()).unwrap_or_else(|| refresh.to_string()),
        expires_at: Instant::now() + Duration::from_secs(token.expires_in.unwrap_or(3600)),
        token_type: "Bearer".into(),
        scopes: vec![],
    })
}
