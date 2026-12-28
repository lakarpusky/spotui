//! The one place Web API calls go out, against a server on this machine: what
//! is sent again, what never is, and what stays blocked.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use librespot::oauth::OAuthToken;
use reqwest::Method;

use crate::adapters::auth::WebAuth;
use crate::adapters::vault::Vault;
use crate::app::ports::{PortError, PortResult};
use crate::app::Action;
use crate::gate::{RateGate, BACKGROUND, LENGTHS};

/// Answers one request per reply, then nothing.
struct Server {
    url: String,
    /// "METHOD /path token" of each request.
    seen: Arc<Mutex<Vec<String>>>,
}

/// A status, extra header lines, and a body.
type Reply = (u16, &'static str, &'static str);

const OK: Reply = (200, "", "{}");

impl Server {
    fn new(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen: Arc<Mutex<Vec<String>>> = Default::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for (status, headers, body) in replies {
                let Ok((mut stream, _)) = listener.accept() else { return };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut first, mut token, mut length) = (String::new(), String::new(), 0);
                reader.read_line(&mut first).unwrap();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let line = line.trim().to_ascii_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(sent) = line.strip_prefix("authorization: bearer ") {
                        token = sent.to_string();
                    }
                    if let Some(n) = line.strip_prefix("content-length: ") {
                        length = n.parse().unwrap();
                    }
                }
                reader.read_exact(&mut vec![0; length]).unwrap();
                let request = first.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
                log.lock().unwrap().push(format!("{request} {token}").trim_end().to_string());
                let reply = format!(
                    "HTTP/1.1 {status} X\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        Self { url, seen }
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("spotui-requests-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn auth(dir: &Path, server: &Server) -> WebAuth {
    let token = OAuthToken {
        access_token: "old".into(),
        refresh_token: "refresh".into(),
        expires_at: Instant::now() + Duration::from_secs(3600),
        token_type: String::new(),
        scopes: vec![],
    };
    let vault = Arc::new(Vault::open(None, dir));
    WebAuth::new(String::new(), token, dir, Arc::new(RateGate::new()), vault).answered_by(&server.url)
}

async fn get(auth: &WebAuth, path: &str) -> PortResult<serde_json::Value> {
    auth.send_json(Method::GET, path, &[], None).await
}

fn status(result: PortResult<serde_json::Value>) -> u16 {
    match result {
        Err(PortError::Http { status, .. }) => status,
        other => panic!("not refused: {other:?}"),
    }
}

#[tokio::test]
async fn a_read_is_tried_three_more_times_after_a_server_error() {
    let server = Server::new(vec![(500, "", ""), (502, "", ""), (503, "", ""), (504, "", ""), OK]);
    let auth = auth(&dir("server"), &server);
    assert_eq!(status(get(&auth, "/me").await), 504);
    assert_eq!(server.seen().len(), 4);
    assert!(get(&auth, "/me").await.is_ok());
}

#[tokio::test]
async fn a_refused_login_is_told_once_and_nothing_is_sent_until_a_new_one() {
    let server = Server::new(vec![(401, "", ""), (400, "", r#"{"error":"invalid_grant"}"#), OK]);
    let (tx, mut told) = tokio::sync::mpsc::unbounded_channel();
    let auth = auth(&dir("refused"), &server).telling(tx);
    for _ in 0..3 {
        assert!(matches!(get(&auth, "/me").await, Err(PortError::Unauthorized)));
    }
    assert_eq!(server.seen().len(), 2, "the call and one refresh");
    assert!(matches!(told.try_recv(), Ok(Action::LoginExpired)));
    assert!(told.try_recv().is_err());

    let new = OAuthToken {
        access_token: "new".into(),
        refresh_token: "another".into(),
        expires_at: Instant::now() + Duration::from_secs(3600),
        token_type: String::new(),
        scopes: vec![],
    };
    auth.accept(new).await;
    assert!(get(&auth, "/me").await.is_ok());
    assert_eq!(server.seen()[2], "GET /me new");
}

#[tokio::test]
async fn a_refused_client_id_is_told_once_and_nothing_more_is_sent() {
    let server = Server::new(vec![(401, "", ""), (400, "", r#"{"error":"invalid_client"}"#), OK]);
    let (tx, mut told) = tokio::sync::mpsc::unbounded_channel();
    let auth = auth(&dir("client"), &server).telling(tx);
    for _ in 0..3 {
        assert!(matches!(get(&auth, "/me").await, Err(PortError::ClientRefused)));
    }
    assert_eq!(server.seen().len(), 2, "the call and one refresh");
    assert!(matches!(told.try_recv(), Ok(Action::ClientRefused)));
    assert!(told.try_recv().is_err());
}

#[tokio::test]
async fn a_write_is_never_sent_twice() {
    let server = Server::new(vec![(502, "", ""), OK]);
    let auth = auth(&dir("write"), &server);
    let body = serde_json::json!({"name": "Trip"});
    assert_eq!(status(auth.send_json(Method::POST, "/me/playlists", &[], Some(body)).await), 502);
    assert_eq!(server.seen(), ["POST /me/playlists old"]);
}

#[tokio::test]
async fn a_background_read_isnt_tried_again() {
    let server = Server::new(vec![(502, "", ""), OK]);
    let auth = auth(&dir("background"), &server);
    assert_eq!(status(BACKGROUND.scope(Some(LENGTHS), get(&auth, "/me")).await), 502);
    assert_eq!(server.seen().len(), 1);
}

#[tokio::test]
async fn a_short_limit_is_left_to_the_caller() {
    let server = Server::new(vec![(429, "Retry-After: 2\r\n", ""), OK]);
    let auth = auth(&dir("short"), &server);
    let got = get(&auth, "/me").await;
    assert!(matches!(got, Err(PortError::RateLimited { retry_after: Some(2) })), "{got:?}");
    assert!(get(&auth, "/me").await.is_ok(), "nothing is blocked");
}

#[tokio::test]
async fn a_used_up_quota_blocks_that_endpoint_past_a_restart() {
    let quota = r#"{"error":{"status":429,"reason":"QUOTA_EXCEEDED"}}"#;
    let server = Server::new(vec![(429, "", quota), OK, OK]);
    let dir = dir("quota");
    let first = auth(&dir, &server);
    assert_eq!(status(get(&first, "/artists/0123456789012345678901/albums").await), 429);
    // Another artist: the same endpoint.
    assert_eq!(status(get(&first, "/artists/1123456789012345678901/albums").await), 429);
    assert_eq!(status(get(&auth(&dir, &server), "/artists/0123456789012345678901/albums").await), 429);
    assert_eq!(server.seen().len(), 1, "refused here, not by asking");
    assert!(get(&first, "/me").await.is_ok(), "others still go");
}

#[tokio::test]
async fn a_long_wait_blocks_too() {
    let server = Server::new(vec![(429, "Retry-After: 3600\r\n", ""), OK]);
    let auth = auth(&dir("long"), &server);
    assert_eq!(status(get(&auth, "/search").await), 429);
    assert_eq!(status(get(&auth, "/search").await), 429);
    assert_eq!(server.seen().len(), 1);
}

#[tokio::test]
async fn a_refused_token_is_refreshed_once_and_the_call_sent_again() {
    let token = (200, "", r#"{"access_token":"new","expires_in":3600}"#);
    let server = Server::new(vec![(401, "", ""), token, (401, "", ""), OK]);
    let auth = auth(&dir("token"), &server);
    assert_eq!(status(get(&auth, "/me").await), 401, "a second refusal isn't chased");
    assert_eq!(server.seen(), ["GET /me old", "POST /token", "GET /me new"]);
}
