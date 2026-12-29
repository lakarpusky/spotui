//! Web API OAuth and the authenticated HTTP layer. The user's own app id mints the
//! token (its own rate quota); streaming logs in separately, in `player.rs`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{anyhow, Context, Result};
use librespot::oauth::{OAuthClientBuilder, OAuthToken};
use reqwest::{Client, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{Notify, RwLock};

use crate::app::ports::{PortError, PortResult};
use crate::app::Action;
use crate::gate::{in_background, retrying, RateGate};
use crate::timing;

use super::browser::{self, Login};
use super::client_id::ClientId;
use super::disk_cache::{DiskCache, Fresh};

use super::paths::config_dir;
use super::session;
use super::vault::Vault;

pub const WEB_REDIRECT: &str = "http://127.0.0.1:8889/login";
pub const API_BASE: &str = "https://api.spotify.com/v1";
const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";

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

/// Waits before each new try of a read that got a server error.
const SERVER_RETRIES: [Duration; 3] = [Duration::from_secs(3), Duration::from_secs(5), Duration::from_secs(7)];

/// Refresh the Web API token this long before it expires, so no call ever
/// meets an expired one.
const REFRESH_AHEAD: Duration = Duration::from_secs(120);

/// When `tok` expires, on the wall clock: `Instant` stops while the Mac
/// sleeps, so it would think the token fresher than it is after a nap.
fn expiry(tok: &OAuthToken) -> SystemTime {
    SystemTime::now() + tok.expires_at.saturating_duration_since(Instant::now())
}

/// Check every 30s, so the token is renewed even while nothing calls the API.
fn keep_fresh(auth: &Arc<WebAuth>) {
    let weak = Arc::downgrade(auth);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let Some(auth) = weak.upgrade() else { break };
            auth.refresh_if_due().await;
        }
    });
}

/// How the token at start was come by.
#[derive(PartialEq)]
enum Got {
    /// Still good from last time, and not yet tried.
    Kept,
    Renewed,
    /// Another account may have logged in.
    Browser,
}

/// The token kept from last time, else a silent renewal with the saved login,
/// else the browser.
async fn reuse_or_login(client: &ClientId, vault: &Vault) -> Result<(OAuthToken, Got)> {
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
fn log_refreshed(sent: &str, got: &OAuthToken) {
    let rotated = got.refresh_token != sent;
    tracing::info!(pid = std::process::id(), rotated, "refreshed the Web API token");
}

/// One for all of it: building it takes a while.
fn http_client() -> Client {
    static HTTP: LazyLock<Client> = LazyLock::new(|| {
        let _t = timing::start("http client");
        Client::builder()
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| Client::new())
    });
    HTTP.clone()
}

/// Without the request's address, which means nothing to the user.
fn no_network(e: reqwest::Error) -> PortError {
    PortError::Network(e.without_url().to_string())
}

/// Asked before a browser login, which never returns for a refused id: its error
/// shows only after sign-in, and `/authorize` redirects any id there. Only a
/// made-up code tells them apart (`invalid_client`, else `invalid_grant`); a
/// made-up refresh token gets `invalid_grant` for any id (seen 2026-12-28).
async fn client_refused(http: &Client, url: &str, client_id: &str) -> bool {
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
async fn refresh_token(http: &Client, url: &str, client_id: &str, refresh: &str) -> PortResult<OAuthToken> {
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

pub struct WebAuth {
    http: Client,
    client_id: String,
    vault: Arc<Vault>,
    token: RwLock<String>,
    refresh_token: RwLock<String>,
    expires: RwLock<SystemTime>,
    /// One refresh at a time: Spotify may rotate the refresh token.
    refreshing: tokio::sync::Mutex<()>,
    /// Spotify refused the login: nothing more is sent until a new one.
    expired: AtomicBool,
    /// It's the Client ID that's refused, so no new login helps.
    client_refused: AtomicBool,
    /// Running on the token kept from last time, which Spotify hasn't answered yet.
    kept: AtomicBool,
    /// Told when that happens.
    tx: Option<UnboundedSender<Action>>,
    /// R again: drop the browser login that's waiting for one started over.
    login_again: Notify,
    logging_in: tokio::sync::Mutex<()>,
    /// Endpoints Spotify has blocked for longer than a retry, with when the
    /// block lifts. Saved to `blocks_file`, so a restart doesn't knock on a
    /// blocked endpoint again: calling it during a block may extend it.
    blocks: std::sync::Mutex<HashMap<String, SystemTime>>,
    blocks_file: PathBuf,
    /// Calls made this session, by endpoint.
    calls: std::sync::Mutex<HashMap<String, u32>>,
    /// Paces every call (shared with the runtime, which applies 429 backoff).
    gate: Arc<RateGate>,
    disk: DiskCache,
    /// Where the app was left: another account's goes with its cache.
    session_file: PathBuf,
    /// Spotify's addresses and our waits; tests answer in its place.
    api_base: String,
    token_url: String,
    server_retries: [Duration; 3],
}

impl Drop for WebAuth {
    fn drop(&mut self) {
        if let Ok(calls) = self.calls.lock() {
            let total: u32 = calls.values().sum();
            tracing::info!(total, by_endpoint = %tally(&calls), "web api calls this session");
        }
    }
}

/// "/search 12, /artists/{id} 4", most-called first.
fn tally(calls: &HashMap<String, u32>) -> String {
    let mut v: Vec<_> = calls.iter().collect();
    v.sort_by(|a, b| b.1.cmp(a.1));
    v.iter().map(|(e, n)| format!("{e} {n}")).collect::<Vec<_>>().join(", ")
}

pub(super) fn cache_key(path: &str, query: &[(&str, String)]) -> String {
    let q: Vec<String> = query.iter().map(|(k, v)| format!("{k}={v}")).collect();
    format!("{path}?{}", q.join("&"))
}

/// A reply as `T`. A null field counts as missing, so the wire structs'
/// defaults cover both ways Spotify leaves one out.
pub(super) fn parse<T: DeserializeOwned>(mut reply: serde_json::Value) -> PortResult<T> {
    drop_nulls(&mut reply);
    serde_json::from_value(reply).map_err(|e| PortError::Unreadable(e.to_string()))
}

fn drop_nulls(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(fields) => {
            fields.retain(|_, field| !field.is_null());
            fields.values_mut().for_each(drop_nulls);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(drop_nulls),
        _ => {}
    }
}

/// A 429 asking for a longer wait than this is a block, not a hiccup.
const BLOCK_AFTER: u64 = 32;

/// "/artists/3YV8…/albums" → "/artists/{id}/albums": Spotify blocks an
/// endpoint, not one item.
fn endpoint(path: &str) -> String {
    let is_id = |s: &str| s.len() == 22 && s.chars().all(|c| c.is_ascii_alphanumeric());
    path.split('/').map(|s| if is_id(s) { "{id}" } else { s }).collect::<Vec<_>>().join("/")
}

fn load_blocks(file: &Path) -> HashMap<String, SystemTime> {
    let now = SystemTime::now();
    std::fs::read_to_string(file)
        .ok()
        .and_then(|s| serde_json::from_str::<HashMap<String, u64>>(&s).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|(k, secs)| (k, SystemTime::UNIX_EPOCH + Duration::from_secs(secs)))
        .filter(|(_, until)| *until > now)
        .collect()
}

fn save_blocks(file: &Path, blocks: &HashMap<String, SystemTime>) {
    let secs: HashMap<&String, u64> = blocks
        .iter()
        .filter_map(|(k, t)| Some((k, t.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs())))
        .collect();
    if let Ok(json) = serde_json::to_string(&secs) {
        let _ = std::fs::write(file, json);
    }
}

fn blocked_feature(endpoint: &str) -> &'static str {
    match endpoint {
        "/artists/{id}/albums" => "loading artists' releases",
        "/search" => "searching",
        "/me/tracks" => "loading Liked Songs",
        e if e.starts_with("/playlists") || e.starts_with("/me/playlists") => "loading playlists",
        e if e.starts_with("/albums") || e.starts_with("/me/albums") => "loading albums",
        _ => "part of the app",
    }
}

fn blocked(endpoint: &str, left: Duration) -> PortError {
    let secs = left.as_secs();
    let when = match secs {
        0..=5399 => format!("{} minutes", secs.div_ceil(60).max(1)),
        _ => format!("about {} hours", (secs + 1800) / 3600),
    };
    // Not `RateLimited`: nothing should retry this.
    PortError::Http {
        status: 429,
        message: format!(
            "Spotify has paused {} for spotui: its usage limit is reached. Back in {when}.",
            blocked_feature(endpoint)
        ),
    }
}

impl WebAuth {
    pub(super) fn new(
        client_id: String,
        token: OAuthToken,
        dir: &Path,
        gate: Arc<RateGate>,
        vault: Arc<Vault>,
    ) -> Self {
        let blocks_file = dir.join("rate_limits.json");
        Self {
            http: http_client(),
            client_id,
            vault,
            expires: RwLock::new(expiry(&token)),
            token: RwLock::new(token.access_token),
            refresh_token: RwLock::new(token.refresh_token),
            refreshing: tokio::sync::Mutex::new(()),
            expired: AtomicBool::new(false),
            client_refused: AtomicBool::new(false),
            kept: AtomicBool::new(false),
            tx: None,
            login_again: Notify::new(),
            logging_in: Default::default(),
            blocks: std::sync::Mutex::new(load_blocks(&blocks_file)),
            blocks_file,
            calls: Default::default(),
            gate,
            disk: DiskCache::open(&dir.join("cache")),
            session_file: dir.join(session::FILE),
            api_base: API_BASE.into(),
            token_url: TOKEN_URL.into(),
            server_retries: SERVER_RETRIES,
        }
    }

    /// Ask `server` instead of Spotify, with no wait before another try.
    #[cfg(test)]
    pub(super) fn answered_by(mut self, server: &str) -> Self {
        self.api_base = server.into();
        self.token_url = format!("{server}/token");
        self.server_retries = [Duration::ZERO; 3];
        self
    }

    /// Tally the call, logging the session's totals every 25 calls, so the
    /// log shows what spends the quota.
    fn count(&self, endpoint: &str) {
        let Ok(mut calls) = self.calls.lock() else { return };
        *calls.entry(endpoint.to_string()).or_default() += 1;
        let total: u32 = calls.values().sum();
        if total.is_multiple_of(25) {
            tracing::info!(total, by_endpoint = %tally(&calls), "web api calls this session");
        }
    }

    fn blocked_for(&self, endpoint: &str) -> Option<Duration> {
        let blocks = self.blocks.lock().ok()?;
        blocks.get(endpoint)?.duration_since(SystemTime::now()).ok()
    }

    fn block(&self, endpoint: &str, secs: u64) {
        if let Ok(mut blocks) = self.blocks.lock() {
            blocks.insert(endpoint.to_string(), SystemTime::now() + Duration::from_secs(secs));
            save_blocks(&self.blocks_file, &blocks);
        }
    }

    /// Refused before anything was answered, it's `Action::SavedLoginRefused`.
    pub fn on_a_kept_token(self) -> Self {
        self.kept.store(true, Ordering::Relaxed);
        self
    }

    /// Send `Action::LoginExpired` or `ClientRefused` there when refused.
    pub fn telling(mut self, tx: UnboundedSender<Action>) -> Self {
        self.tx = Some(tx);
        self
    }

    fn expired(&self) -> bool {
        self.expired.load(Ordering::Relaxed)
    }

    /// What every call comes back with once refused.
    fn refusal(&self) -> PortError {
        if self.client_refused.load(Ordering::Relaxed) {
            PortError::ClientRefused
        } else {
            PortError::Unauthorized
        }
    }

    /// R after a refused login: the browser again. `false` when a later R
    /// called this one off, and answers instead.
    pub async fn log_in_again(&self) -> PortResult<bool> {
        self.login_again.notify_waiters();
        let _one_at_a_time = self.logging_in.lock().await;
        let failed = |why: String| PortError::Other(format!("Couldn't log in to Spotify: {why}"));
        let login = browser::log_in_for_a_while(&self.client_id, WEB_REDIRECT, WEB_SCOPES, &self.login_again).await;
        match login.map_err(|e| failed(e.to_string()))? {
            Login::Done(tok) => self.accept(tok).await,
            Login::CalledOff => return Ok(false),
            Login::Unanswered => return Err(failed("no answer from the browser".into())),
        }
        self.drop_other_account().await;
        Ok(true)
    }

    /// A new login takes over, and calls go out again.
    pub async fn accept(&self, tok: OAuthToken) {
        let _no_refresh_meanwhile = self.refreshing.lock().await;
        self.vault.save_access(&self.client_id, &tok.access_token, expiry(&tok));
        *self.expires.write().await = expiry(&tok);
        *self.token.write().await = tok.access_token;
        self.vault.save_web_login(&tok.refresh_token, WEB_SCOPES);
        *self.refresh_token.write().await = tok.refresh_token;
        self.expired.store(false, Ordering::Relaxed);
        self.client_refused.store(false, Ordering::Relaxed);
    }

    async fn refresh_if_due(&self) {
        let due = |at: SystemTime| SystemTime::now() + REFRESH_AHEAD >= at;
        if self.expired() || !due(*self.expires.read().await) {
            return;
        }
        let _one_at_a_time = self.refreshing.lock().await;
        if due(*self.expires.read().await) {
            if let Err(e) = self.refresh().await {
                tracing::warn!(pid = std::process::id(), %e, "Web API token refresh failed");
            }
        }
    }

    /// A GET answered from the disk cache when `fresh` allows, else fetched
    /// and stored. A cached answer costs no call and no wait.
    pub async fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        fresh: Fresh<'_>,
    ) -> PortResult<T> {
        if let Some(stored) = self.cached_json(path, query, fresh) {
            tracing::debug!(path, "from disk cache");
            return Ok(stored);
        }
        let v = self.request(Method::GET, path, query, None).await?;
        // Read before it's stored: one that can't be would fail until it expired.
        let answer = parse(v.clone())?;
        self.disk.put(&cache_key(path, query), fresh, &v);
        Ok(answer)
    }

    /// The stored answer if it's fresh; never goes to the network.
    pub fn cached_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        fresh: Fresh<'_>,
    ) -> Option<T> {
        parse(self.disk.get(&cache_key(path, query), fresh)?).ok()
    }

    pub async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<serde_json::Value>,
    ) -> PortResult<()> {
        self.request(method, path, query, body).await.map(|_| ())
    }

    pub async fn send_json(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<serde_json::Value>,
    ) -> PortResult<serde_json::Value> {
        self.request(method, path, query, body).await
    }

    pub fn store(&self, path: &str, query: &[(&str, String)], fresh: Fresh<'_>, reply: &serde_json::Value) {
        self.disk.put(&cache_key(path, query), fresh, reply);
    }

    /// After a browser login: what's stored goes unless it's the same user's.
    /// One call (`/me`).
    async fn drop_other_account(&self) {
        let id = |me: serde_json::Value| me.get("id").and_then(|id| id.as_str()).map(str::to_string);
        let before = self.cached_json("/me", &[], Fresh::For(Duration::MAX)).and_then(id);
        let now = self.get_json("/me", &[], Fresh::Refetch).await.ok().and_then(id);
        if before.is_none() || before != now {
            self.disk.clear();
            let _ = std::fs::remove_file(&self.session_file);
        }
    }

    /// False if there was none.
    pub fn forget(&self, path: &str, query: &[(&str, String)]) -> bool {
        self.disk.forget(&cache_key(path, query))
    }

    pub fn stored_cover(&self, url: &str) -> Option<Vec<u8>> {
        self.disk.cover(url)
    }

    pub fn store_cover(&self, url: &str, bytes: &[u8]) {
        self.disk.put_cover(url, bytes);
    }

    /// Album art on the image CDN: no auth.
    pub async fn get_bytes(&self, url: &str) -> PortResult<Vec<u8>> {
        let _t = timing::start("cover download");
        let resp = self.http.get(url).send().await.map_err(no_network)?;
        // A 429 too: the image CDN's limits aren't the Web API's.
        if !resp.status().is_success() {
            return Err(PortError::Network(format!("status {}", resp.status().as_u16())));
        }
        resp.bytes().await.map(|b| b.to_vec()).map_err(no_network)
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<serde_json::Value>,
    ) -> PortResult<serde_json::Value> {
        let url = format!("{}{path}", self.api_base);
        let endpoint = endpoint(path);
        if let Some(left) = self.blocked_for(&endpoint) {
            tracing::debug!(endpoint, "skipped: blocked by Spotify");
            return Err(blocked(&endpoint, left));
        }
        self.refresh_if_due().await;
        if self.expired() {
            return Err(self.refusal());
        }
        self.count(&endpoint);
        tracing::debug!(%method, endpoint, "web api call");
        let (mut refreshed, mut waits) = (false, self.server_retries.iter());
        loop {
            {
                let _t = timing::start(format!("wait for the call budget, {endpoint}"));
                self.gate.wait().await;
            }
            let _t = timing::start(format!("{method} {endpoint}"));
            let token = self.token.read().await.clone();
            let mut rb = self.http.request(method.clone(), &url).query(query).bearer_auth(&token);
            if let Some(b) = &body {
                rb = rb.json(b);
            } else if matches!(method, Method::PUT | Method::POST) {
                // Spotify's player endpoints reject bodyless PUT/POST with
                // 411 Length Required; send an explicit zero length.
                rb = rb.header(reqwest::header::CONTENT_LENGTH, "0");
            }
            let resp = rb.send().await.map_err(no_network)?;
            let status = resp.status();

            if status == StatusCode::UNAUTHORIZED && !refreshed {
                self.refresh_after(&token).await?;
                refreshed = true;
                continue;
            }
            // A read the user asked for is tried again. Never a write, which
            // may have gone through: it would add or create twice.
            let again = method == Method::GET && matches!(status.as_u16(), 500 | 502..=504) && !in_background();
            if let Some(&wait) = again.then(|| waits.next()).flatten() {
                tracing::warn!(path, status = status.as_u16(), ?wait, "server error, trying again");
                let failed = PortError::Http { status: status.as_u16(), message: String::new() };
                retrying(&failed, self.server_retries.len() - waits.len(), self.server_retries.len());
                self.count(&endpoint);
                tokio::time::sleep(wait).await;
                continue;
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                let wait = resp
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok());
                // Spotify sends 429 for two things: a short rate limit (no
                // reason) and a used-up quota (`"reason": "QUOTA_EXCEEDED"`),
                // shared by every app on the developer account. A quota must
                // never be retried.
                let body = resp.text().await.unwrap_or_default();
                let quota = body.contains("QUOTA_EXCEEDED");
                tracing::warn!(path, retry_after = ?wait, quota, "rate limited");
                if quota || wait.is_some_and(|s| s > BLOCK_AFTER) {
                    let secs = wait.unwrap_or(3600).max(60);
                    tracing::warn!(endpoint, secs, "Spotify blocked an endpoint");
                    self.block(&endpoint, secs);
                    return Err(blocked(&endpoint, Duration::from_secs(secs)));
                }
                return Err(PortError::RateLimited { retry_after: wait });
            }
            if status.is_success() {
                self.kept.store(false, Ordering::Relaxed);
            }
            if status == StatusCode::NO_CONTENT || status == StatusCode::ACCEPTED {
                return Ok(serde_json::Value::Null);
            }
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                tracing::warn!(%method, path, status = status.as_u16(), body = %clip(&body), "web api error");
                return Err(PortError::Http { status: status.as_u16(), message: error_message(&body, status) });
            }
            let text = resp.text().await.map_err(no_network)?;
            if text.trim().is_empty() {
                return Ok(serde_json::Value::Null);
            }
            return serde_json::from_str(&text).map_err(|e| {
                tracing::warn!(path, %e, body = %clip(&text), "web api reply isn't json");
                PortError::Unreadable(e.to_string())
            });
        }
    }

    /// `used` was refused. Another call may have replaced it meanwhile.
    async fn refresh_after(&self, used: &str) -> PortResult<()> {
        let _one_at_a_time = self.refreshing.lock().await;
        if *self.token.read().await != used {
            return Ok(());
        }
        self.refresh().await
    }

    /// Hold `refreshing` while it runs.
    async fn refresh(&self) -> PortResult<()> {
        // Refused while this call waited its turn.
        if self.expired() {
            return Err(self.refusal());
        }
        let refresh = self.refresh_token.read().await.clone();
        let tok = refresh_token(&self.http, &self.token_url, &self.client_id, &refresh)
            .await
            .inspect_err(|e| self.refused(e, &refresh))?;
        log_refreshed(&refresh, &tok);
        self.kept.store(false, Ordering::Relaxed);
        self.vault.save_access(&self.client_id, &tok.access_token, expiry(&tok));
        *self.expires.write().await = expiry(&tok);
        *self.token.write().await = tok.access_token;
        self.vault.save_refresh_token(&tok.refresh_token);
        *self.refresh_token.write().await = tok.refresh_token;
        Ok(())
    }

    fn refused(&self, e: &PortError, used: &str) {
        let client = matches!(e, PortError::ClientRefused);
        if !client && !matches!(e, PortError::Unauthorized) {
            return;
        }
        self.client_refused.fetch_or(client, Ordering::Relaxed);
        let forgotten = self.vault.forget_access();
        if !self.expired.swap(true, Ordering::Relaxed) {
            let changed_elsewhere = self.vault.holds_another(used);
            tracing::warn!(pid = std::process::id(), client, ?changed_elsewhere, "the Web API login was refused");
            if let Some(tx) = &self.tx {
                // Starting over with it still stored would only meet it again.
                let start_over = self.kept.swap(false, Ordering::Relaxed) && forgotten;
                let _ = tx.send(match (start_over, client) {
                    (true, client) => Action::SavedLoginRefused { client },
                    (false, true) => Action::ClientRefused,
                    (false, false) => Action::LoginExpired,
                });
            }
        }
    }
}

/// Spotify's error body is `{"error": {"status": n, "message": "..."}}`.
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
