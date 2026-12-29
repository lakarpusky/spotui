//! Both Spotify logins (Web API and streaming), kept in the system keychain
//! and nowhere else. One entry holds both, so macOS asks for permission once.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use keyring::Entry;
use librespot::core::authentication::Credentials;
use serde::{Deserialize, Serialize};

/// No `Debug`: it must never reach the log.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Login {
    refresh_token: Option<String>,
    /// What the Web API login was granted; a refresh keeps it.
    scopes: Vec<String>,
    streaming: Option<Credentials>,
    access: Option<Access>,
}

/// The Web API token last handed out, so a start within its hour waits for none.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Access {
    token: String,
    /// Another app's token is no use.
    client_id: String,
    /// Seconds since 1970.
    expires: u64,
}

pub struct Vault {
    /// `None`: no keychain here, so the logins last until spotui quits.
    entry: Option<Entry>,
    login: Mutex<Login>,
}

pub fn system_entry() -> keyring::Result<Entry> {
    Entry::new("spotui", "login")
}

/// Where versions before 0.21.0 kept the logins: Web API, streaming.
fn old_files(dir: &Path) -> (PathBuf, PathBuf) {
    (dir.join("web.json"), dir.join("librespot").join("credentials.json"))
}

impl Vault {
    /// Reads the keychain once. Logins that older versions left in files in
    /// `dir` move into it.
    pub fn open(entry: Option<Entry>, dir: &Path) -> Self {
        let stored = entry.as_ref().map(Entry::get_password);
        let login = match stored {
            Some(Ok(json)) => serde_json::from_str(&json).unwrap_or_default(),
            Some(Err(keyring::Error::NoEntry)) | None => Login::default(),
            Some(Err(e)) => {
                tracing::warn!(%e, "couldn't read the keychain");
                Login::default()
            }
        };
        let vault = Self { entry, login: Mutex::new(login) };
        vault.move_in(dir);
        vault
    }

    /// The old files go only once the keychain has what they held.
    fn move_in(&self, dir: &Path) {
        let (web, streaming) = old_files(dir);
        let read = |file: &Path| std::fs::read(file).ok();
        let (old_web, old_streaming) = (read(&web), read(&streaming));
        if old_web.is_none() && old_streaming.is_none() {
            return;
        }
        let saved = self.change(|login| {
            if let Some(old) = old_web.and_then(|b| serde_json::from_slice::<Login>(&b).ok()) {
                if login.refresh_token.is_none() {
                    (login.refresh_token, login.scopes) = (old.refresh_token, old.scopes);
                }
            }
            if login.streaming.is_none() {
                login.streaming = old_streaming.and_then(|b| serde_json::from_slice(&b).ok());
            }
        });
        if saved {
            let _ = std::fs::remove_file(web);
            let _ = std::fs::remove_file(&streaming);
            // Only if nothing else is in it.
            let _ = std::fs::remove_dir(dir.join("librespot"));
            tracing::info!("moved the saved logins into the keychain");
        }
    }

    /// Both logins go, from the keychain and from any file still in `dir`. An
    /// error says what's left.
    pub fn forget(&self, dir: &Path) -> Result<(), String> {
        let mut left = vec![];
        if let Ok(mut login) = self.login.lock() {
            *login = Login::default();
        }
        match self.entry.as_ref().map(Entry::delete_credential) {
            None | Some(Ok(()) | Err(keyring::Error::NoEntry)) => {}
            Some(Err(e)) => left.push(format!("the `spotui` entry in your keychain ({e})")),
        }
        let (web, streaming) = old_files(dir);
        for file in [web, streaming] {
            match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => left.push(format!("{} ({e})", file.display())),
                _ => {}
            }
        }
        if left.is_empty() {
            Ok(())
        } else {
            Err(left.join(", "))
        }
    }

    /// The Web API login, if it was granted every one of `scopes`.
    pub fn refresh_token(&self, scopes: &[&str]) -> Option<String> {
        let login = self.login.lock().ok()?;
        let granted = scopes.iter().all(|s| login.scopes.iter().any(|g| g == s));
        login.refresh_token.clone().filter(|_| granted)
    }

    pub fn save_web_login(&self, refresh: &str, scopes: &[&str]) {
        self.change(|login| {
            login.refresh_token = Some(refresh.to_string());
            login.scopes = scopes.iter().map(|s| s.to_string()).collect();
        });
    }

    /// Spotify may hand out a new refresh token with each access token.
    pub fn save_refresh_token(&self, refresh: &str) {
        if !refresh.is_empty() {
            self.change(|login| login.refresh_token = Some(refresh.to_string()));
        }
    }

    /// The kept token and how long it has left, if that's more than `ahead`.
    pub fn access_token(&self, client_id: &str, ahead: Duration) -> Option<(String, Duration)> {
        let access = self.login.lock().ok()?.access.clone().filter(|a| a.client_id == client_id)?;
        let left = (UNIX_EPOCH + Duration::from_secs(access.expires)).duration_since(SystemTime::now()).ok()?;
        (left > ahead).then_some((access.token, left))
    }

    pub fn save_access(&self, client_id: &str, token: &str, expires: SystemTime) {
        let Ok(expires) = expires.duration_since(UNIX_EPOCH) else { return };
        let access = Access { token: token.into(), client_id: client_id.into(), expires: expires.as_secs() };
        self.change(|login| login.access = Some(access));
    }

    /// False if the keychain still has it.
    pub fn forget_access(&self) -> bool {
        self.change(|login| login.access = None)
    }

    /// Whether the keychain now holds another Web API login than `used`, so
    /// something else wrote it. `None` if it can't be read.
    pub fn holds_another(&self, used: &str) -> Option<bool> {
        let json = self.entry.as_ref()?.get_password().ok()?;
        let stored: Login = serde_json::from_str(&json).ok()?;
        Some(stored.refresh_token.as_deref() != Some(used))
    }

    pub fn streaming(&self) -> Option<Credentials> {
        self.login.lock().ok()?.streaming.clone()
    }

    pub fn save_streaming(&self, credentials: Credentials) {
        self.change(|login| login.streaming = Some(credentials));
    }

    /// The next start logs streaming in again in the browser.
    pub fn forget_streaming(&self) {
        self.change(|login| login.streaming = None);
    }

    /// False if the keychain doesn't have it. Never written to a file instead.
    fn change(&self, edit: impl FnOnce(&mut Login)) -> bool {
        let Ok(mut login) = self.login.lock() else { return false };
        let before = login.clone();
        edit(&mut login);
        let Some(entry) = &self.entry else { return false };
        if *login == before {
            return true;
        }
        let saved = serde_json::to_string(&*login).map_err(|e| e.to_string());
        match saved.and_then(|json| entry.set_password(&json).map_err(|e| e.to_string())) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(%e, "couldn't save the login in the keychain; the next start will ask for it");
                false
            }
        }
    }
}
