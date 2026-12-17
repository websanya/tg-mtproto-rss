#![forbid(unsafe_code)]

//! tg-mtproto-rss — MTProto bridge that turns Telegram channel updates into RSS feeds.
//! Passive update stream only (zero polling); secrets come exclusively from env vars.

mod session;
mod store;
mod telemetry;

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::extract::Path as AxumPath;
use axum::extract::State;
use axum::http::header::{self, HeaderMap};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Json;
use axum::Router;

use grammers_client::message::Message;
use grammers_client::{Client, SignInError};
use grammers_mtsender::{ConnectionParams, SenderPool, SenderPoolFatHandle, UpdatesConfiguration};
use grammers_session::updates::UpdatesLike;
use telemetry::MetricsRegistry;

use store::{Post, Store};

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BridgeConfig {
    pub listen: String,
    pub db_path: String,
    pub session_path: String,
    pub proxy_url: Option<String>,
    pub max_posts_per_channel: usize,
    pub channels: Vec<ChannelConfig>,
}

impl Default for BridgeConfig {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:18106".to_string(),
            db_path: "/var/lib/tg-mtproto-rss/posts.db".to_string(),
            session_path: "/var/lib/tg-mtproto-rss/session.json".to_string(),
            proxy_url: None,
            max_posts_per_channel: 50,
            channels: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelConfig {
    pub slug: String,
    pub channel_id: i64,
    pub title: String,
}

/// Normalize channel IDs: accepts both bare positive IDs (`1234567890`)
/// and Telegram Bot API `-100` prefixed IDs (`-1001234567890`).
fn normalize_channel_id(channel_id: i64) -> i64 {
    let abs = channel_id.unsigned_abs();
    if channel_id < 0 && abs >= 1_000_000_000_000 {
        (abs - 1_000_000_000_000) as i64
    } else {
        abs as i64
    }
}

fn redact_proxy_url(url: &str) -> String {
    if let Some((scheme, rest)) = url.split_once("://") {
        if let Some((_, host)) = rest.rsplit_once('@') {
            return format!("{scheme}://***@{host}");
        }
    }
    url.to_string()
}

fn load_config(path: &str) -> Result<BridgeConfig, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("read config {path}: {e}"))?;
    toml::from_str(&text).map_err(|e| format!("parse config {path}: {e}"))
}

// ---------------------------------------------------------------------------
// Secrets (env only)
// ---------------------------------------------------------------------------

struct Secrets {
    api_id: i32,
    api_hash: String,
    token: String,
}

fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

fn load_secrets(require_token: bool) -> Result<Secrets, String> {
    let api_id = std::env::var("TG_API_ID")
        .map_err(|_| "TG_API_ID is not set".to_string())?
        .parse::<i32>()
        .map_err(|_| "TG_API_ID must be an integer".to_string())?;
    let api_hash = env_nonempty("TG_API_HASH").ok_or("TG_API_HASH is not set")?;
    let token = if require_token {
        env_nonempty("TG_RSS_TOKEN").ok_or("TG_RSS_TOKEN is not set")?
    } else {
        env_nonempty("TG_RSS_TOKEN").unwrap_or_default()
    };
    Ok(Secrets {
        api_id,
        api_hash,
        token,
    })
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

struct CliFlags {
    config: Option<String>,
    dry_run: bool,
    login: bool,
    list_channels: bool,
}

fn parse_args(argv: &[String]) -> CliFlags {
    let mut flags = CliFlags {
        config: None,
        dry_run: false,
        login: false,
        list_channels: false,
    };
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--config" => {
                if i + 1 >= argv.len() {
                    eprintln!("--config requires a path");
                    std::process::exit(2);
                }
                flags.config = Some(argv[i + 1].clone());
                i += 2;
            }
            "--dry-run" => {
                flags.dry_run = true;
                i += 1;
            }
            "--login" => {
                flags.login = true;
                i += 1;
            }
            "--list-channels" => {
                flags.list_channels = true;
                i += 1;
            }
            other => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
    }
    flags
}

// ---------------------------------------------------------------------------
// Shared session/pool bootstrap
// ---------------------------------------------------------------------------

fn build_session(cfg: &BridgeConfig) -> Result<Arc<session::FileSession>, String> {
    Ok(Arc::new(session::FileSession::open(Path::new(
        &cfg.session_path,
    ))?))
}

fn build_pool(
    cfg: &BridgeConfig,
    session: Arc<session::FileSession>,
    api_id: i32,
) -> (
    tokio::task::JoinHandle<()>,
    tokio::sync::mpsc::Receiver<UpdatesLike>,
    SenderPoolFatHandle,
    Client,
) {
    let params = ConnectionParams {
        proxy_url: cfg.proxy_url.clone(),
        ..ConnectionParams::default()
    };
    let SenderPool {
        runner,
        updates,
        handle,
    } = SenderPool::with_configuration(Arc::clone(&session), api_id, params);
    let client = Client::new(handle.clone());
    let pool_task = tokio::spawn(runner.run());
    (pool_task, updates, handle, client)
}

fn prompt_line(label: &str) -> Result<String, String> {
    use std::io::{BufRead, Write};
    eprint!("{label}");
    std::io::stderr().flush().ok();
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| format!("read stdin: {e}"))?;
    Ok(line.trim().to_string())
}

// ---------------------------------------------------------------------------
// --login
// ---------------------------------------------------------------------------

async fn do_login(cfg: &BridgeConfig) -> Result<(), String> {
    let secrets = load_secrets(false)?;
    let session = build_session(cfg)?;
    let (pool_task, _updates, handle, client) = build_pool(cfg, session, secrets.api_id);

    let outcome = async {
        if client
            .is_authorized()
            .await
            .map_err(|e| format!("is_authorized: {e}"))?
        {
            println!("already authorized — session is valid");
            return Ok(());
        }

        let phone = match env_nonempty("TG_PHONE") {
            Some(p) => p,
            None => prompt_line("Phone number (e.g. +1234567890): ")?,
        };

        let login_token = client
            .request_login_code(&phone, &secrets.api_hash)
            .await
            .map_err(|e| format!("request_login_code: {e}"))?;

        let code = prompt_line("Verification code: ")?;
        match client.sign_in(&login_token, &code).await {
            Err(SignInError::PasswordRequired(pt)) => {
                let password = rpassword::prompt_password("2FA password: ")
                    .map_err(|e| format!("read 2FA password: {e}"))?;
                client
                    .check_password(pt, &password)
                    .await
                    .map_err(|e| format!("check_password: {e}"))?;
            }
            Ok(_) => {}
            Err(e) => return Err(format!("sign_in: {e}")),
        }
        println!("authorized — session saved to {}", cfg.session_path);
        Ok(())
    }
    .await;

    handle.quit();
    let _ = pool_task.await;
    outcome
}

// ---------------------------------------------------------------------------
// --list-channels
// ---------------------------------------------------------------------------

async fn do_list_channels(cfg: &BridgeConfig) -> Result<(), String> {
    let secrets = load_secrets(false)?;
    let session = build_session(cfg)?;
    let (pool_task, _updates, handle, client) = build_pool(cfg, session, secrets.api_id);

    let outcome = async {
        if !client
            .is_authorized()
            .await
            .map_err(|e| format!("is_authorized: {e}"))?
        {
            return Err(
                "session is not authorized — run `tg-mtproto-rss --login` first".to_string(),
            );
        }
        let mut dialogs = client.iter_dialogs();
        while let Some(d) = dialogs
            .next()
            .await
            .map_err(|e| format!("iter_dialogs: {e}"))?
        {
            let p = d.peer();
            if p.id().kind() == grammers_session::types::PeerKind::Channel {
                if let Some(bid) = p.id().bare_id() {
                    println!("{bid}\t{}", p.name().unwrap_or(""));
                }
            }
        }
        Ok(())
    }
    .await;

    handle.quit();
    let _ = pool_task.await;
    outcome
}

// ---------------------------------------------------------------------------
// --dry-run
// ---------------------------------------------------------------------------

fn run_dry_run(cfg: &BridgeConfig) {
    println!("[dry-run] config parsed OK");
    println!("  listen:                 {}", cfg.listen);
    println!("  db_path:                {}", cfg.db_path);
    println!("  session_path:           {}", cfg.session_path);
    println!(
        "  proxy_url:              {}",
        cfg.proxy_url
            .as_deref()
            .map(redact_proxy_url)
            .unwrap_or_else(|| "(none)".to_string())
    );
    println!("  max_posts_per_channel:  {}", cfg.max_posts_per_channel);
    println!("  channels:");
    if cfg.channels.is_empty() {
        println!("    (none configured)");
    }
    for ch in &cfg.channels {
        println!("    - {} (id={}) {}", ch.slug, ch.channel_id, ch.title);
    }
    for key in ["TG_API_ID", "TG_API_HASH", "TG_RSS_TOKEN"] {
        let state = if env_nonempty(key).is_some() {
            "set"
        } else {
            "MISSING"
        };
        println!("  env {key}: {state}");
    }
}

// ---------------------------------------------------------------------------
// Daemon
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct AppState {
    token: String,
    store: Arc<Mutex<Store>>,
    channels: Arc<Vec<ChannelConfig>>,
    max_posts: usize,
    metrics: Arc<MetricsRegistry>,
}

fn tg_web_link(channel_id: i64, msg_id: i64) -> String {
    let base = normalize_channel_id(channel_id);
    format!("https://t.me/c/{base}/{msg_id}")
}

fn ingest_message(
    store: &Arc<Mutex<Store>>,
    wanted: &HashSet<i64>,
    max_keep: usize,
    msg: &Message,
) {
    if msg.peer_id().kind() != grammers_session::types::PeerKind::Channel {
        return;
    }
    let Some(cid) = msg.peer_id().bare_id() else {
        return;
    };
    if !wanted.contains(&cid) {
        return;
    }
    let body = msg.text().to_string();
    if body.trim().is_empty() {
        return;
    }
    let post = Post {
        channel_id: cid,
        msg_id: msg.id() as i64,
        title: store::derive_title(&body),
        body,
        published_at: msg.date().to_string(),
        link: tg_web_link(cid, msg.id() as i64),
    };
    match store
        .lock()
        .expect("store mutex poisoned")
        .insert_post(&post, max_keep)
    {
        Ok(_) => tracing::debug!(channel_id = cid, msg_id = msg.id(), "stored post"),
        Err(e) => tracing::warn!(error = %e, "insert post failed"),
    }
}

async fn run_daemon(cfg: &BridgeConfig, secrets: &Secrets) -> Result<(), String> {
    let store = Store::open(cfg.db_path.as_str()).map_err(|e| format!("open store: {e}"))?;
    let store = Arc::new(Mutex::new(store));
    let session = build_session(cfg)?;
    let (pool_task, updates, handle, client) = build_pool(cfg, session, secrets.api_id);

    // Fail-closed: require an already-authorized session.
    if !client
        .is_authorized()
        .await
        .map_err(|e| format!("is_authorized: {e}"))?
    {
        handle.quit();
        let _ = pool_task.await;
        return Err("session is not authorized — run `tg-mtproto-rss --login` first".to_string());
    }

    // Passive update stream — zero polling.
    let mut stream = client
        .stream_updates(updates, UpdatesConfiguration { catch_up: true })
        .await
        .map_err(|e| format!("stream_updates: {e}"))?;

    let wanted: HashSet<i64> = cfg
        .channels
        .iter()
        .map(|c| normalize_channel_id(c.channel_id))
        .collect();
    let max_keep = cfg.max_posts_per_channel;
    let store_pump = Arc::clone(&store);

    let state = AppState {
        token: secrets.token.clone(),
        store: Arc::clone(&store),
        channels: Arc::new(cfg.channels.clone()),
        max_posts: max_keep,
        metrics: MetricsRegistry::new(
            "tg-mtproto-rss",
            env!("CARGO_PKG_VERSION"),
            option_env!("GIT_SHA").unwrap_or("dev"),
        ),
    };

    let listener = tokio::net::TcpListener::bind(&cfg.listen)
        .await
        .map_err(|e| format!("bind {}: {e}", cfg.listen))?;
    tracing::info!(listen = %cfg.listen, "tg-mtproto-rss listening");

    // Pump: borrow stream mutably; all captures are Unpin so the block is Unpin.
    let pump = async {
        loop {
            match stream.next().await {
                Ok(update) => {
                    if let grammers_client::update::Update::NewMessage(msg) = update {
                        ingest_message(&store_pump, &wanted, max_keep, &msg);
                    }
                }
                Err(e) => {
                    tracing::error!(error = %e, "update stream error, stopping pump");
                    return Err::<(), String>(format!("update stream error: {e}"));
                }
            }
        }
    };

    // Wrap serve/shutdown in blocks so the select! futures are Unpin by
    // construction (async blocks are Unpin when their captures are).
    let serve = async { axum::serve(listener, build_router(state)).await };
    let shutdown = async {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            match signal(SignalKind::terminate()) {
                Ok(mut term) => {
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {}
                        _ = term.recv() => {}
                    }
                }
                Err(_) => {
                    let _ = tokio::signal::ctrl_c().await;
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
    };

    let mut exit_err: Option<String> = None;
    tokio::select! {
        r = serve => {
            if let Err(e) = r {
                tracing::error!(error = %e, "http server error");
                exit_err = Some(format!("http server error: {e}"));
            }
        }
        _ = shutdown => {
            tracing::info!("signal received, shutting down");
        }
        r = pump => {
            if let Err(e) = r {
                exit_err = Some(e);
            } else {
                tracing::info!("update stream ended");
            }
        }
    }

    // Graceful shutdown: persist update state, stop the sender pool.
    let _ = stream.sync_update_state().await;
    handle.quit();
    let _ = pool_task.await;
    tracing::info!("stopped");
    match exit_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= (x ^ y) as usize;
    }
    diff == 0
}

fn bearer_ok(headers: &HeaderMap, expected: &str) -> bool {
    let Some(raw) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let Some(provided) = raw.strip_prefix("Bearer ") else {
        return false;
    };
    constant_time_eq(provided.as_bytes(), expected.as_bytes())
}

async fn healthz() -> impl IntoResponse {
    (StatusCode::OK, Json(serde_json::json!({ "status": "ok" })))
}

async fn metrics_handler(State(state): State<AppState>) -> Response {
    let body = state.metrics.render_prometheus();
    let mut resp = (StatusCode::OK, body).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
    );
    resp
}

async fn feed_handler(
    State(state): State<AppState>,
    AxumPath(slug): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    if !bearer_ok(&headers, &state.token) {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    let Some(ch) = state.channels.iter().find(|c| c.slug == slug) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let norm_id = normalize_channel_id(ch.channel_id);
    let posts = match state
        .store
        .lock()
        .expect("store mutex poisoned")
        .list_posts(norm_id, state.max_posts as i64)
    {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "list_posts failed");
            Vec::new()
        }
    };
    let xml = store::render_rss_xml(&ch.title, norm_id, &posts);
    let mut resp = (StatusCode::OK, xml).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str("application/rss+xml; charset=utf-8").expect("valid content type"),
    );
    resp
}

fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/metrics", get(metrics_handler))
        .route("/feed/:slug", get(feed_handler))
        .with_state(state)
}

// ---------------------------------------------------------------------------
// main
// ---------------------------------------------------------------------------

#[tokio::main]
async fn main() {
    // nosemgrep: rust.lang.security.args.args -- CLI flag parsing only, argv[0] is skipped
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let flags = parse_args(&argv);

    let config_path = flags
        .config
        .clone()
        .unwrap_or_else(|| "tg-mtproto-rss.toml".to_string());
    let cfg = match load_config(&config_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    };

    if flags.dry_run {
        run_dry_run(&cfg);
        return;
    }

    if flags.login {
        match do_login(&cfg).await {
            Ok(()) => {}
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    if flags.list_channels {
        match do_list_channels(&cfg).await {
            Ok(()) => {}
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    // Daemon mode: fail-closed on missing secrets.
    let secrets = match load_secrets(true) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = run_daemon(&cfg, &secrets).await {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn test_state() -> AppState {
        let store = Store::open_in_memory().expect("in-memory store");
        store
            .insert_post(
                &Post {
                    channel_id: 1234567890,
                    msg_id: 7,
                    title: "Hello".to_string(),
                    body: "Hello <world> & \"friends\"".to_string(),
                    link: "https://t.me/c/1234567890/7".to_string(),
                    published_at: "2026-12-17T12:00:00+00:00".to_string(),
                },
                50,
            )
            .expect("insert test post");
        AppState {
            token: "t0k3n".to_string(),
            store: Arc::new(Mutex::new(store)),
            channels: Arc::new(vec![ChannelConfig {
                slug: "main".to_string(),
                channel_id: -1001234567890,
                title: "Main channel".to_string(),
            }]),
            max_posts: 50,
            metrics: MetricsRegistry::new("tg-mtproto-rss", env!("CARGO_PKG_VERSION"), "test"),
        }
    }

    async fn spawn_server() -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, build_router(test_state()))
                .await
                .expect("serve");
        });
        (addr, handle)
    }

    async fn http_status(addr: std::net::SocketAddr, path: &str, auth: Option<&str>) -> u16 {
        let mut sock = tokio::net::TcpStream::connect(addr).await.expect("connect");
        let mut req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
        if let Some(auth) = auth {
            req.push_str("Authorization: ");
            req.push_str(auth);
            req.push_str("\r\n");
        }
        req.push_str("\r\n");
        sock.write_all(req.as_bytes()).await.expect("write");
        let mut buf = Vec::new();
        sock.read_to_end(&mut buf).await.expect("read");
        let head = String::from_utf8_lossy(&buf);
        head.lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .expect("status line")
            .parse::<u16>()
            .expect("numeric status")
    }

    #[test]
    fn default_listen_is_loopback() {
        let cfg = BridgeConfig::default();
        assert_eq!(cfg.listen, "127.0.0.1:18106");
        assert!(cfg.listen.starts_with("127.0.0.1:"));
        assert_eq!(normalize_channel_id(1234567890), 1234567890);
        assert_eq!(normalize_channel_id(-1001234567890), 1234567890);
        assert_eq!(
            redact_proxy_url("socks5://user:secret@127.0.0.1:10815"),
            "socks5://***@127.0.0.1:10815"
        );
        assert!(toml::from_str::<BridgeConfig>("api_hash = \"leak\"").is_err());
    }

    #[test]
    fn constant_time_eq_basics() {
        assert!(constant_time_eq(b"t0k3n", b"t0k3n"));
        assert!(!constant_time_eq(b"t0k3n", b"t0k3nX"));
        assert!(!constant_time_eq(b"t0k3n", b"t0k0n"));
        assert!(constant_time_eq(b"", b""));
    }

    #[tokio::test]
    async fn feed_bearer_auth_401_200_404() {
        let (addr, handle) = spawn_server().await;
        assert_eq!(http_status(addr, "/feed/main", None).await, 401);
        assert_eq!(
            http_status(addr, "/feed/main", Some("Bearer wrong")).await,
            401
        );
        assert_eq!(
            http_status(addr, "/feed/main", Some("Bearer t0k3n")).await,
            200
        );
        assert_eq!(
            http_status(addr, "/feed/nope", Some("Bearer t0k3n")).await,
            404
        );
        handle.abort();
    }

    #[tokio::test]
    async fn healthz_and_metrics_reach_200() {
        let (addr, handle) = spawn_server().await;
        assert_eq!(http_status(addr, "/healthz", None).await, 200);
        assert_eq!(http_status(addr, "/metrics", None).await, 200);
        handle.abort();
    }
}
