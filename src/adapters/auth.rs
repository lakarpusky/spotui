//! Web API OAuth + the authenticated HTTP layer.
//!
//! The user's own app id mints the Web API token (dedicated rate quota). The
//! refresh token is cached, so first run logs in via the browser and later runs
//! mint a fresh access token silently. Session auth (keymaster) lives in
//! `player.rs`, which caches librespot credentials separately.
//!
//! We deliberately don't use a typed Web API SDK: Spotify keeps restricting
//! response fields (audio-features in 2024, `popularity` in 2026). We parse only
//! the fields we use, so a missing field never breaks us.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use librespot::oauth::{OAuthClientBuilder, OAuthToken};
use reqwest::{Client, Method, StatusCode};
use serde::de::DeserializeOwned;
use tokio::sync::RwLock;

use crate::app::ports::{PortError, PortResult};

use super::paths::config_dir;

pub const WEB_REDIRECT: &str = "http://127.0.0.1:8889/login";
pub const API_BASE: &str = "https://api.spotify.com/v1";

pub const WEB_SCOPES: &[&str] = &[
    "user-read-playback-state",
    "user-modify-playback-state",
    "user-read-currently-playing",
    "playlist-read-private",
    "playlist-read-collaborative",
    "playlist-modify-private",
    "playlist-modify-public",
    "user-library-read",
    "user-follow-read",
];

const KEYRING_SERVICE: &str = "spotui";
const KEYRING_USER: &str = "refresh_token";

pub async fn login(client_id: &str) -> Result<Arc<WebAuth>> {
    let cache = config_dir()?.join("web.json");
    let token = reuse_or_login(client_id, &cache).await?;
    save_refresh(&cache, &token.refresh_token);
    Ok(Arc::new(WebAuth::new(client_id.to_string(), token.access_token, token.refresh_token, cache)))
}

/// A cached refresh token means a silent token mint; otherwise, the browser.
/// Prefers the system keyring; falls back to the plaintext file.
async fn reuse_or_login(client_id: &str, cache: &PathBuf) -> Result<OAuthToken> {
    if let Some(refresh) = load_refresh(cache) {
        if let Ok(tok) = refresh_token(client_id, &refresh).await {
            return Ok(tok);
        }
    }
    let client = OAuthClientBuilder::new(client_id, WEB_REDIRECT, WEB_SCOPES.to_vec())
        .open_in_browser()
        .build()
        .context("building OAuth client")?;
    client
        .get_access_token_async()
        .await
        .context("Web API login failed — check your client id and that the redirect URI is registered")
}

async fn refresh_token(client_id: &str, refresh: &str) -> Result<OAuthToken> {
    let client = OAuthClientBuilder::new(client_id, WEB_REDIRECT, WEB_SCOPES.to_vec())
        .build()
        .context("building OAuth client")?;
    client.refresh_token_async(refresh).await.map_err(|e| anyhow!("{e}"))
}

fn load_refresh(path: &PathBuf) -> Option<String> {
    // Prefer keyring.
    #[cfg(feature = "live")]
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER) {
        if let Ok(token) = entry.get_password() {
            if !token.is_empty() {
                return Some(token);
            }
        }
    }
    // Fallback to file.
    let s = std::fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&s).ok()?;
    v.get("refresh_token").and_then(|r| r.as_str()).map(String::from)
}

fn save_refresh(path: &PathBuf, refresh: &str) {
    if refresh.is_empty() {
        return;
    }
    // Prefer keyring; always write the file as a fallback.
    #[cfg(feature = "live")]
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER) {
        let _ = entry.set_password(refresh);
    }
    let _ = std::fs::write(path, serde_json::json!({ "refresh_token": refresh }).to_string());
}

pub struct WebAuth {
    http: Client,
    client_id: String,
    cache: PathBuf,
    token: RwLock<String>,
    refresh_token: RwLock<String>,
}

impl WebAuth {
    fn new(client_id: String, token: String, refresh_token: String, cache: PathBuf) -> Self {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            http,
            client_id,
            cache,
            token: RwLock::new(token),
            refresh_token: RwLock::new(refresh_token),
        }
    }

    pub async fn get_json<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> PortResult<T> {
        let v = self.request(Method::GET, path, query, None).await?;
        serde_json::from_value(v).map_err(|e| PortError::Network(format!("json parse error: {e}")))
    }

    pub async fn send(&self, method: Method, path: &str, query: &[(&str, String)], body: Option<serde_json::Value>) -> PortResult<()> {
        self.request(method, path, query, body).await.map(|_| ())
    }

    /// Fetch raw bytes from an absolute URL (album art on i.scdn.co — no auth).
    pub async fn get_bytes(&self, url: &str) -> PortResult<Vec<u8>> {
        let resp = self.http.get(url).send().await.map_err(|e| PortError::Network(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(PortError::Network(format!("status {}", resp.status().as_u16())));
        }
        resp.bytes().await.map(|b| b.to_vec()).map_err(|e| PortError::Network(e.to_string()))
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<serde_json::Value>,
    ) -> PortResult<serde_json::Value> {
        let url = format!("{API_BASE}{path}");
        for attempt in 0..2u8 {
            let token = self.token.read().await.clone();
            let mut rb = self.http.request(method.clone(), &url).query(query).bearer_auth(token);
            if let Some(b) = &body {
                rb = rb.json(b);
            } else if matches!(method, Method::PUT | Method::POST) {
                // Spotify's player endpoints reject bodyless PUT/POST with
                // 411 Length Required; send an explicit zero length.
                rb = rb.header(reqwest::header::CONTENT_LENGTH, "0");
            }
            let resp = rb.send().await.map_err(|e| PortError::Network(e.to_string()))?;
            let status = resp.status();

            if status == StatusCode::UNAUTHORIZED && attempt == 0 {
                let _ = self.refresh().await;
                continue;
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                return Err(PortError::Network("http error: status code 429".into()));
            }
            if status == StatusCode::NO_CONTENT || status == StatusCode::ACCEPTED {
                return Ok(serde_json::Value::Null);
            }
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                tracing::warn!(%method, path, status = status.as_u16(), body = %clip(&body), "web api error");
                return Err(PortError::Http { status: status.as_u16(), message: error_message(&body, status) });
            }
            let text = resp.text().await.map_err(|e| PortError::Network(e.to_string()))?;
            if text.trim().is_empty() {
                return Ok(serde_json::Value::Null);
            }
            return serde_json::from_str(&text)
                .map_err(|e| PortError::Network(format!("json parse error: {e} — body: {}", clip(&text))));
        }
        Err(PortError::Unauthorized)
    }

    async fn refresh(&self) -> PortResult<()> {
        let refresh = self.refresh_token.read().await.clone();
        let tok = refresh_token(&self.client_id, &refresh).await.map_err(|_| PortError::Unauthorized)?;
        *self.token.write().await = tok.access_token;
        if !tok.refresh_token.is_empty() {
            *self.refresh_token.write().await = tok.refresh_token.clone();
            save_refresh(&self.cache, &tok.refresh_token);
        }
        Ok(())
    }
}

/// Spotify's error body is `{"error": {"status": n, "message": "..."}}`.
/// Use its message, or the status reason when there's none.
fn error_message(body: &str, status: StatusCode) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.pointer("/error/message")?.as_str().map(|m| m.trim().to_string()))
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| status.canonical_reason().unwrap_or("request failed").to_string())
}

fn clip(s: &str) -> String {
    s.chars().take(200).collect()
}
