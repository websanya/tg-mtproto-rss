#![forbid(unsafe_code)]

//! tg-mtproto-rss - MTProto bridge that turns Telegram channel updates into RSS feeds.
//! Passive update stream only (zero polling); secrets come exclusively from env vars.

mod entities;
mod session;
mod store;
mod telemetry;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::Path as AxumPath;
use axum::extract::State;
use axum::http::header::{self, HeaderMap};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Json;
use axum::Router;

use grammers_client::media::Media;
use grammers_client::message::Message;
use grammers_client::{Client, SignInError};
use grammers_mtsender::{
    ConnectionParams, InvocationError, SenderPool, SenderPoolFatHandle, UpdatesConfiguration,
};
use grammers_session::types::{PeerId, PeerRef};
use grammers_session::updates::UpdatesLike;
use grammers_session::Session;
use telemetry::MetricsRegistry;

use session::SessionKey;
use store::{Post, Store};

/// Exit code signaling a fatal MTProto auth/session error (`AUTH_KEY_DUPLICATED`,
/// `USER_DEACTIVATED_BAN`, `SESSION_REVOKED`, `AUTH_KEY_UNREGISTERED`).
/// Paired with `RestartPreventExitStatus=78` in `deploy/tg-mtproto-rss.service`.
const EXIT_FATAL_AUTH: i32 = 78;

const STATE_SYNC_INTERVAL: Duration = Duration::from_secs(60);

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
    pub device_model: String,
    pub system_version: String,
    pub app_version: String,
    pub max_posts_per_channel: usize,
    /// One-shot history seed for empty channels; 0 disables seeding entirely.
    pub cold_start_seed_limit: usize,
    /// Drop media-only messages that have no text caption.
    pub skip_media_only: bool,
    pub channels: Vec<ChannelConfig>,
}

impl Default for BridgeConfig {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:18106".to_string(),
            db_path: "/var/lib/tg-mtproto-rss/posts.db".to_string(),
            session_path: "/var/lib/tg-mtproto-rss/session.json".to_string(),
            proxy_url: None,
            device_model: "Linux Workstation".to_string(),
            system_version: "Linux 6.12".to_string(),
            app_version: concat!("tg-mtproto-rss ", env!("CARGO_PKG_VERSION")).to_string(),
            max_posts_per_channel: 50,
            cold_start_seed_limit: 15,
            skip_media_only: true,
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
// MTProto error classification (FLOOD_WAIT & fatal auth errors)
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
enum MtprotoErrorKind {
    FloodWait(u64),
    FatalAuth(&'static str),
    Other,
}

const FATAL_AUTH_ERRORS: &[&str] = &[
    "AUTH_KEY_DUPLICATED",
    "AUTH_KEY_UNREGISTERED",
    "SESSION_REVOKED",
    "USER_DEACTIVATED",
    "USER_DEACTIVATED_BAN",
];

fn classify_rpc_name(name: &str, value: Option<u32>) -> MtprotoErrorKind {
    if name == "FLOOD_WAIT" || name == "FLOOD_PREMIUM_WAIT" {
        return MtprotoErrorKind::FloodWait(u64::from(value.unwrap_or(30)));
    }
    for &fatal in FATAL_AUTH_ERRORS {
        if name == fatal {
            return MtprotoErrorKind::FatalAuth(fatal);
        }
    }
    MtprotoErrorKind::Other
}

fn classify_invocation_error(err: &InvocationError) -> MtprotoErrorKind {
    match err {
        InvocationError::Rpc(rpc) => classify_rpc_name(&rpc.name, rpc.value),
        _ => MtprotoErrorKind::Other,
    }
}

fn flood_jitter_secs() -> u64 {
    let mut b = [0u8; 1];
    let _ = getrandom::fill(&mut b);
    1 + u64::from(b[0] % 5)
}

#[derive(Debug)]
struct RunError {
    message: String,
    exit_code: i32,
}

impl RunError {
    fn normal(msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
            exit_code: 1,
        }
    }

    fn fatal_auth(msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
            exit_code: EXIT_FATAL_AUTH,
        }
    }

    fn from_invocation(ctx: &str, err: InvocationError) -> Self {
        match classify_invocation_error(&err) {
            MtprotoErrorKind::FatalAuth(name) => Self::fatal_auth(format!(
                "{ctx}: fatal Telegram session error ({name}); stopping without retry - resolve cause and re-run --login"
            )),
            _ => Self::normal(format!("{ctx}: {err}")),
        }
    }
}

// ---------------------------------------------------------------------------
// Secrets (env only)
// ---------------------------------------------------------------------------

struct Secrets {
    api_id: i32,
    api_hash: String,
    session_key: SessionKey,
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
    let raw_key = env_nonempty("TG_SESSION_KEY")
        .ok_or("TG_SESSION_KEY is not set (required: 64 hex chars from `openssl rand -hex 32`)")?;
    let session_key = SessionKey::from_hex(&raw_key)?;
    let token = if require_token {
        env_nonempty("TG_RSS_TOKEN").ok_or("TG_RSS_TOKEN is not set")?
    } else {
        env_nonempty("TG_RSS_TOKEN").unwrap_or_default()
    };
    Ok(Secrets {
        api_id,
        api_hash,
        session_key,
        token,
    })
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct CliFlags {
    config: Option<String>,
    dry_run: bool,
    login: bool,
    list_channels: bool,
    private_only: bool,
    version: bool,
    healthcheck: bool,
}

fn parse_args_inner(argv: &[String]) -> Result<CliFlags, String> {
    let mut flags = CliFlags {
        config: None,
        dry_run: false,
        login: false,
        list_channels: false,
        private_only: false,
        version: false,
        healthcheck: false,
    };
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--config" => {
                if i + 1 >= argv.len() {
                    return Err("--config requires a path".to_string());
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
            "--private-only" => {
                flags.private_only = true;
                i += 1;
            }
            "--version" | "-V" => {
                flags.version = true;
                i += 1;
            }
            "--healthcheck" => {
                flags.healthcheck = true;
                i += 1;
            }
            other => {
                return Err(format!("unknown argument: {other}"));
            }
        }
    }
    if flags.private_only && !flags.list_channels {
        return Err("--private-only requires --list-channels".to_string());
    }
    Ok(flags)
}

fn parse_args(argv: &[String]) -> CliFlags {
    match parse_args_inner(argv) {
        Ok(flags) => flags,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    }
}

fn run_healthcheck(listen: &str) -> bool {
    use std::io::{Read, Write};
    use std::net::TcpStream;

    let port = listen
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .unwrap_or(18106);
    let addr = format!("127.0.0.1:{port}");
    let Ok(mut stream) = TcpStream::connect(&addr) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let req = format!("GET /healthz HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 64];
    let Ok(n) = stream.read(&mut buf) else {
        return false;
    };
    let head = std::str::from_utf8(&buf[..n]).unwrap_or("");
    head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200")
}

// ---------------------------------------------------------------------------
// Shared session/pool bootstrap
// ---------------------------------------------------------------------------

fn build_session(
    cfg: &BridgeConfig,
    key: SessionKey,
    allow_plaintext_migration: bool,
) -> Result<Arc<session::FileSession>, RunError> {
    Ok(Arc::new(
        session::FileSession::open(Path::new(&cfg.session_path), key, allow_plaintext_migration)
            .map_err(RunError::fatal_auth)?,
    ))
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
        device_model: cfg.device_model.clone(),
        system_version: cfg.system_version.clone(),
        app_version: cfg.app_version.clone(),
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

async fn do_login(cfg: &BridgeConfig) -> Result<(), RunError> {
    let secrets = load_secrets(false).map_err(RunError::fatal_auth)?;
    let session = build_session(cfg, secrets.session_key.clone(), true)?;
    let (pool_task, _updates, handle, client) = build_pool(cfg, session, secrets.api_id);

    let outcome = async {
        if client
            .is_authorized()
            .await
            .map_err(|e| RunError::from_invocation("is_authorized", e))?
        {
            println!("already authorized - session is valid");
            return Ok(());
        }

        let phone = match env_nonempty("TG_PHONE") {
            Some(p) => p,
            None => prompt_line("Phone number (e.g. +1234567890): ").map_err(RunError::normal)?,
        };

        let login_token = client
            .request_login_code(&phone, &secrets.api_hash)
            .await
            .map_err(|e| RunError::from_invocation("request_login_code", e))?;

        let code = prompt_line("Verification code: ").map_err(RunError::normal)?;
        match client.sign_in(&login_token, &code).await {
            Err(SignInError::PasswordRequired(pt)) => {
                let password = rpassword::prompt_password("2FA password: ")
                    .map_err(|e| RunError::normal(format!("read 2FA password: {e}")))?;
                client
                    .check_password(pt, &password)
                    .await
                    .map_err(|e| RunError::normal(format!("check_password: {e}")))?;
            }
            Ok(_) => {}
            Err(e) => return Err(RunError::normal(format!("sign_in: {e}"))),
        }
        println!(
            "authorized - encrypted session saved to {}",
            cfg.session_path
        );
        Ok(())
    }
    .await;

    handle.quit();
    let _ = pool_task.await;
    outcome
}

fn pick_public_username<'a>(
    primary: Option<&'a str>,
    usernames: Option<&'a [grammers_tl_types::enums::Username]>,
) -> Option<&'a str> {
    if let Some(u) = primary.map(str::trim).filter(|u| !u.is_empty()) {
        return Some(u);
    }
    for entry in usernames.unwrap_or(&[]) {
        let grammers_tl_types::enums::Username::Username(u) = entry;
        if u.active && !u.username.trim().is_empty() {
            return Some(u.username.trim());
        }
    }
    None
}

fn channel_public_username(ch: &grammers_tl_types::types::Channel) -> Option<&str> {
    pick_public_username(ch.username.as_deref(), ch.usernames.as_deref())
}

fn folder_label_for_id(folder_id: Option<i32>) -> &'static str {
    if folder_id == Some(1) {
        "archived"
    } else {
        "feed"
    }
}

fn dialog_folder_label(dialog: &grammers_tl_types::enums::Dialog) -> &'static str {
    match dialog {
        grammers_tl_types::enums::Dialog::Dialog(dlg) => folder_label_for_id(dlg.folder_id),
        _ => "feed",
    }
}

fn sanitize_tsv_field(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

// ---------------------------------------------------------------------------
// --list-channels
// ---------------------------------------------------------------------------

async fn do_list_channels(cfg: &BridgeConfig, private_only: bool) -> Result<(), RunError> {
    let secrets = load_secrets(false).map_err(RunError::fatal_auth)?;
    let session = build_session(cfg, secrets.session_key.clone(), false)?;
    let session_clone = Arc::clone(&session);
    let (pool_task, _updates, handle, client) = build_pool(cfg, session, secrets.api_id);

    let outcome = async {
        if !client
            .is_authorized()
            .await
            .map_err(|e| RunError::from_invocation("is_authorized", e))?
        {
            return Err(RunError::fatal_auth(
                "session is not authorized - run `tg-mtproto-rss --login` first",
            ));
        }
        let mut dialogs = client.iter_dialogs();
        loop {
            match dialogs.next().await {
                Ok(Some(d)) => {
                    let peer = d.peer();
                    if let grammers_client::peer::Peer::Channel(ch) = peer {
                        if ch.raw.left {
                            continue;
                        }
                        if private_only && channel_public_username(&ch.raw).is_some() {
                            continue;
                        }
                        let Some(bid) = ch.id().bare_id() else {
                            continue;
                        };
                        let clean_title = sanitize_tsv_field(ch.title());
                        if private_only {
                            println!("{bid}\t{}\t{clean_title}", dialog_folder_label(&d.raw));
                        } else {
                            println!("{bid}\t{clean_title}");
                        }
                    }
                }
                Ok(None) => break,
                Err(e) => match classify_invocation_error(&e) {
                    MtprotoErrorKind::FloodWait(secs) => {
                        let wait = secs + flood_jitter_secs();
                        tracing::warn!(
                            wait_secs = wait,
                            "FLOOD_WAIT during iter_dialogs; sleeping"
                        );
                        tokio::time::sleep(Duration::from_secs(wait)).await;
                    }
                    _ => return Err(RunError::from_invocation("iter_dialogs", e)),
                },
            }
        }
        if let Err(e) = session_clone.mark_peer_cache_warmed() {
            eprintln!("warning: failed to persist peer_cache_warmed flag: {e}");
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
    println!("  device_model:           {}", cfg.device_model);
    println!("  system_version:         {}", cfg.system_version);
    println!("  app_version:            {}", cfg.app_version);
    println!(
        "  proxy_url:              {}",
        cfg.proxy_url
            .as_deref()
            .map(redact_proxy_url)
            .unwrap_or_else(|| "(none)".to_string())
    );
    println!("  max_posts_per_channel:  {}", cfg.max_posts_per_channel);
    println!("  cold_start_seed_limit:  {}", cfg.cold_start_seed_limit);
    println!("  skip_media_only:        {}", cfg.skip_media_only);
    println!("  channels:");
    if cfg.channels.is_empty() {
        println!("    (none configured)");
    }
    for ch in &cfg.channels {
        println!("    - {} (id={}) {}", ch.slug, ch.channel_id, ch.title);
    }
    for key in ["TG_API_ID", "TG_API_HASH", "TG_SESSION_KEY", "TG_RSS_TOKEN"] {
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
    /// Flipped to true right before the HTTP server starts serving; gates /readyz.
    ready: Arc<AtomicBool>,
}

fn tg_web_link(channel_id: i64, msg_id: i64, username: Option<&str>) -> String {
    if let Some(u) = username.filter(|u| !u.trim().is_empty()) {
        return format!("https://t.me/{}/{msg_id}", u.trim());
    }
    let base = normalize_channel_id(channel_id);
    format!("https://t.me/c/{base}/{msg_id}")
}

fn media_label(media: &Media) -> &'static str {
    match media {
        Media::Photo(_) => "[Photo]",
        Media::Document(_) => "[Document]",
        Media::Sticker(_) => "[Sticker]",
        Media::Contact(_) => "[Contact]",
        Media::Poll(_) => "[Poll]",
        Media::WebPage(_) => "[Link preview]",
        _ => "[Media]",
    }
}

/// Ingest one channel message through the shared hygiene pipeline (trailing
/// promo strip, `skip_media_only` policy). Returns true when the post was
/// successfully inserted or updated in the store.
fn ingest_message(
    store: &Arc<Mutex<Store>>,
    wanted: &HashSet<i64>,
    titles: &HashMap<i64, String>,
    max_keep: usize,
    skip_media_only: bool,
    msg: &Message,
) -> bool {
    if msg.peer_id().kind() != grammers_session::types::PeerKind::Channel {
        return false;
    }
    let Some(cid) = msg.peer_id().bare_id() else {
        return false;
    };
    if !wanted.contains(&cid) {
        return false;
    }

    let channel_title = titles.get(&cid).map(String::as_str).unwrap_or("");
    let media_tag = msg.media().map(|m| media_label(&m));
    let plain_text = match store::plan_message_text(
        msg.text(),
        channel_title,
        media_tag.is_some(),
        skip_media_only,
    ) {
        store::TextPlan::Drop => return false,
        store::TextPlan::MediaStub => String::new(),
        store::TextPlan::Keep(text) => text,
    };
    let has_text = !plain_text.trim().is_empty();

    let html_body = if has_text {
        let formatted = match msg.fmt_entities() {
            Some(ents) => entities::entities_to_html(&plain_text, ents),
            None => entities::entities_to_html(&plain_text, &[]),
        };
        match media_tag {
            Some(tag) if !matches!(msg.media(), Some(Media::WebPage(_))) => {
                format!("{formatted}<br/>\n{tag}")
            }
            _ => formatted,
        }
    } else {
        media_tag.unwrap_or("[Media]").to_string()
    };

    let title_src: &str = if has_text {
        plain_text.as_str()
    } else {
        media_tag.unwrap_or("[Media]")
    };
    let username = msg.peer().and_then(|p| match p {
        grammers_client::peer::Peer::Channel(ch) => channel_public_username(&ch.raw),
        other => other.username().filter(|u| !u.trim().is_empty()),
    });

    let post = Post {
        channel_id: cid,
        msg_id: msg.id() as i64,
        grouped_id: msg.grouped_id(),
        title: store::derive_title(title_src),
        body: html_body,
        published_at: msg.date().to_string(),
        link: tg_web_link(cid, msg.id() as i64, username),
    };
    match store
        .lock()
        .expect("store mutex poisoned")
        .insert_post(&post, max_keep)
    {
        Ok(_) => {
            tracing::debug!(
                channel_id = cid,
                msg_id = msg.id(),
                grouped_id = ?msg.grouped_id(),
                "stored post"
            );
            true
        }
        Err(e) => {
            tracing::warn!(error = %e, "insert post failed");
            false
        }
    }
}

/// Ensure configured channels exist in the session peer cache so `grammers`
/// can resolve `getChannelDifference` gaps after downtime. Runs `iter_dialogs()`
/// at most once per session (`peer_cache_warmed`) so an inaccessible channel ID
/// never triggers repeated full dialog scans on restart.
async fn warm_channel_peer_cache(
    client: &Client,
    session: &Arc<session::FileSession>,
    wanted: &HashSet<i64>,
) -> Result<(), RunError> {
    if wanted.is_empty() {
        return Ok(());
    }
    if session.is_peer_cache_warmed() {
        return Ok(());
    }
    let mut missing = false;
    for &cid in wanted {
        if let Some(pid) = PeerId::channel(cid) {
            if session.peer(pid).await.ok().flatten().is_none() {
                missing = true;
                break;
            }
        }
    }
    if !missing {
        let _ = session.mark_peer_cache_warmed();
        return Ok(());
    }
    tracing::info!("warming channel peer cache via one-time iter_dialogs pass");
    let mut dialogs = client.iter_dialogs();
    loop {
        match dialogs.next().await {
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(e) => match classify_invocation_error(&e) {
                MtprotoErrorKind::FloodWait(secs) => {
                    let wait = secs + flood_jitter_secs();
                    tracing::warn!(wait_secs = wait, "FLOOD_WAIT during peer warmup; sleeping");
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                }
                _ => return Err(RunError::from_invocation("peer cache warmup", e)),
            },
        }
    }
    for &cid in wanted {
        if let Some(pid) = PeerId::channel(cid) {
            if session.peer(pid).await.ok().flatten().is_none() {
                tracing::warn!(
                    channel_id = cid,
                    "configured channel not found in account dialogs after peer warmup"
                );
            }
        }
    }
    if let Err(e) = session.mark_peer_cache_warmed() {
        tracing::warn!(error = %e, "failed to persist peer_cache_warmed flag");
    }
    Ok(())
}

/// Jittered pause (300..=900 ms) taken between cold-start seeds of different
/// empty channels.
fn seed_pause_ms() -> u64 {
    let mut b = [0u8; 2];
    let _ = getrandom::fill(&mut b);
    let r = (u64::from(b[0]) << 8) | u64::from(b[1]);
    300 + r % 601
}

/// One-shot cold-start seed for empty channels. For every configured channel
/// that has zero rows in the store, fetch at most `cold_start_seed_limit`
/// recent messages and ingest them through the shared `ingest_message` path.
/// Channels that already have >= 1 stored post are never re-fetched. A peer
/// missing from the session cache is skipped with a warning (no full
/// `iter_dialogs` pass). FLOOD_WAIT / FLOOD_PREMIUM_WAIT are honored with
/// jitter; fatal auth errors abort the run with exit code 78.
async fn cold_start_seed(
    client: &Client,
    session: &Arc<session::FileSession>,
    store: &Arc<Mutex<Store>>,
    cfg: &BridgeConfig,
    wanted: &HashSet<i64>,
    titles: &HashMap<i64, String>,
    metrics: &MetricsRegistry,
) -> Result<(), RunError> {
    let limit = cfg.cold_start_seed_limit;
    if limit == 0 {
        return Ok(());
    }
    let max_keep = cfg.max_posts_per_channel;
    let mut seeded_channels = 0usize;

    for ch in &cfg.channels {
        let norm_id = normalize_channel_id(ch.channel_id);
        let existing = match store
            .lock()
            .expect("store mutex poisoned")
            .count_posts(norm_id)
        {
            Ok(n) => n,
            Err(e) => {
                tracing::warn!(
                    channel_id = norm_id,
                    error = %e,
                    "count_posts failed; skipping cold-start seed for channel"
                );
                continue;
            }
        };
        if existing > 0 {
            // History for this channel is already in the store: never fetch it.
            continue;
        }

        let Some(pid) = PeerId::channel(norm_id) else {
            tracing::warn!(
                channel_id = norm_id,
                "cannot build channel PeerId; skipping cold-start seed"
            );
            continue;
        };
        let peer = match session.peer(pid).await.ok().flatten() {
            Some(p) => p,
            None => {
                tracing::warn!(
                    channel_id = norm_id,
                    "peer not found in session cache; skipping cold-start seed"
                );
                continue;
            }
        };

        // Pause between two different empty channels.
        if seeded_channels > 0 {
            let pause_ms = seed_pause_ms();
            tracing::debug!(pause_ms, "cold-start seed pause between empty channels");
            tokio::time::sleep(Duration::from_millis(pause_ms)).await;
        }
        seeded_channels += 1;

        let Some(auth) = peer.auth() else {
            tracing::warn!(
                channel_id = norm_id,
                "peer auth hash missing in session cache; skipping cold-start seed"
            );
            continue;
        };
        let peer_ref = PeerRef {
            id: peer.id(),
            auth,
        };

        let mut messages = client.iter_messages(peer_ref).limit(limit);
        loop {
            match messages.next().await {
                Ok(Some(msg)) => {
                    if ingest_message(store, wanted, titles, max_keep, cfg.skip_media_only, &msg) {
                        metrics.inc_seeded();
                    }
                }
                Ok(None) => break,
                Err(e) => match classify_invocation_error(&e) {
                    MtprotoErrorKind::FloodWait(secs) => {
                        let wait = secs + flood_jitter_secs();
                        tracing::warn!(
                            channel_id = norm_id,
                            wait_secs = wait,
                            "FLOOD_WAIT during cold-start seed; sleeping"
                        );
                        tokio::time::sleep(Duration::from_secs(wait)).await;
                    }
                    MtprotoErrorKind::FatalAuth(name) => {
                        tracing::error!(
                            channel_id = norm_id,
                            error = name,
                            "fatal MTProto auth error during cold-start seed; stopping"
                        );
                        return Err(RunError::from_invocation("cold-start seed", e));
                    }
                    MtprotoErrorKind::Other => {
                        tracing::warn!(
                            channel_id = norm_id,
                            error = %e,
                            "iter_messages error; skipping the rest of this channel"
                        );
                        break;
                    }
                },
            }
        }
    }
    Ok(())
}

async fn run_daemon(cfg: &BridgeConfig, secrets: &Secrets) -> Result<(), RunError> {
    let store = Store::open(cfg.db_path.as_str())
        .map_err(|e| RunError::normal(format!("open store: {e}")))?;
    let store = Arc::new(Mutex::new(store));
    let session = build_session(cfg, secrets.session_key.clone(), false)?;
    let (pool_task, updates, handle, client) =
        build_pool(cfg, Arc::clone(&session), secrets.api_id);

    // Fail-closed: require an already-authorized session.
    match client.is_authorized().await {
        Ok(true) => {}
        Ok(false) => {
            handle.quit();
            let _ = pool_task.await;
            return Err(RunError::fatal_auth(
                "session is not authorized - run `tg-mtproto-rss --login` first",
            ));
        }
        Err(e) => {
            handle.quit();
            let _ = pool_task.await;
            return Err(RunError::from_invocation("is_authorized", e));
        }
    }

    let wanted: HashSet<i64> = cfg
        .channels
        .iter()
        .map(|c| normalize_channel_id(c.channel_id))
        .collect();
    let titles: HashMap<i64, String> = cfg
        .channels
        .iter()
        .map(|c| (normalize_channel_id(c.channel_id), c.title.clone()))
        .collect();

    if let Err(e) = warm_channel_peer_cache(&client, &session, &wanted).await {
        handle.quit();
        let _ = pool_task.await;
        return Err(e);
    }

    // Passive update stream - zero polling.
    let mut stream = client
        .stream_updates(updates, UpdatesConfiguration { catch_up: true })
        .await
        .map_err(|e| RunError::normal(format!("stream_updates: {e}")))?;

    let metrics = MetricsRegistry::new(
        "tg-mtproto-rss",
        env!("CARGO_PKG_VERSION"),
        option_env!("GIT_SHA").unwrap_or("dev"),
    );

    // One-shot cold-start seed for empty channels, before the pump loop.
    if let Err(e) =
        cold_start_seed(&client, &session, &store, cfg, &wanted, &titles, &metrics).await
    {
        handle.quit();
        let _ = pool_task.await;
        return Err(e);
    }

    let max_keep = cfg.max_posts_per_channel;
    let skip_media_only = cfg.skip_media_only;
    let store_pump = Arc::clone(&store);
    let metrics_pump = Arc::clone(&metrics);
    let ready = Arc::new(AtomicBool::new(false));

    let state = AppState {
        token: secrets.token.clone(),
        store: Arc::clone(&store),
        channels: Arc::new(cfg.channels.clone()),
        max_posts: max_keep,
        metrics,
        ready: Arc::clone(&ready),
    };

    let listener = tokio::net::TcpListener::bind(&cfg.listen)
        .await
        .map_err(|e| RunError::normal(format!("bind {}: {e}", cfg.listen)))?;
    tracing::info!(listen = %cfg.listen, "tg-mtproto-rss listening");

    // Pump: borrow stream mutably; sync pts state between updates at least every 60s
    // without cancelling `stream.next()` mid-`getDifference`.
    let pump = async {
        let mut last_sync = tokio::time::Instant::now();

        loop {
            match stream.next().await {
                Ok(update) => {
                    match update {
                        grammers_client::update::Update::NewMessage(msg)
                        | grammers_client::update::Update::MessageEdited(msg)
                            if ingest_message(
                                &store_pump,
                                &wanted,
                                &titles,
                                max_keep,
                                skip_media_only,
                                &msg,
                            ) =>
                        {
                            metrics_pump.inc_ingested();
                        }
                        _ => {}
                    }
                    if last_sync.elapsed() >= STATE_SYNC_INTERVAL {
                        if let Err(e) = stream.sync_update_state().await {
                            tracing::warn!(error = %e, "periodic sync_update_state failed");
                        }
                        last_sync = tokio::time::Instant::now();
                    }
                }
                Err(e) => match classify_invocation_error(&e) {
                    MtprotoErrorKind::FloodWait(secs) => {
                        let wait = secs + flood_jitter_secs();
                        tracing::warn!(
                            wait_secs = wait,
                            "FLOOD_WAIT in update stream; honoring wait with jitter"
                        );
                        tokio::time::sleep(Duration::from_secs(wait)).await;
                    }
                    MtprotoErrorKind::FatalAuth(name) => {
                        tracing::error!(error = name, "fatal MTProto auth error; stopping");
                        return Err::<(), RunError>(RunError::from_invocation("update stream", e));
                    }
                    MtprotoErrorKind::Other => {
                        tracing::error!(error = %e, "update stream error, stopping pump");
                        return Err::<(), RunError>(RunError::normal(format!(
                            "update stream error: {e}"
                        )));
                    }
                },
            }
        }
    };

    // Readiness: MTProto auth, peer cache warmup, cold-start seed and the
    // update stream are all up; flip /readyz right before serving.
    ready.store(true, Ordering::Relaxed);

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

    let mut exit_err: Option<RunError> = None;
    tokio::select! {
        r = serve => {
            if let Err(e) = r {
                tracing::error!(error = %e, "http server error");
                exit_err = Some(RunError::normal(format!("http server error: {e}")));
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

async fn readyz(State(state): State<AppState>) -> impl IntoResponse {
    if state.ready.load(Ordering::Relaxed) {
        (StatusCode::OK, Json(serde_json::json!({ "status": "ok" })))
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "status": "starting" })),
        )
    }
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
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics_handler))
        .route("/feed/{slug}", get(feed_handler))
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

    if flags.version {
        println!(
            "tg-mtproto-rss {} ({})",
            env!("CARGO_PKG_VERSION"),
            option_env!("GIT_SHA").unwrap_or("dev")
        );
        return;
    }

    if flags.healthcheck {
        let listen = flags
            .config
            .as_deref()
            .and_then(|p| load_config(p).ok())
            .map(|c| c.listen)
            .unwrap_or_else(|| "127.0.0.1:18106".to_string());
        if run_healthcheck(&listen) {
            return;
        }
        std::process::exit(1);
    }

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
        if let Err(e) = do_login(&cfg).await {
            eprintln!("error: {}", e.message);
            std::process::exit(e.exit_code);
        }
        return;
    }

    if flags.list_channels {
        if let Err(e) = do_list_channels(&cfg, flags.private_only).await {
            eprintln!("error: {}", e.message);
            std::process::exit(e.exit_code);
        }
        return;
    }

    // Daemon mode: fail-closed on missing or invalid secrets (exit 78 / EX_CONFIG).
    let secrets = match load_secrets(true) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(EXIT_FATAL_AUTH);
        }
    };
    if let Err(e) = run_daemon(&cfg, &secrets).await {
        eprintln!("error: {}", e.message);
        std::process::exit(e.exit_code);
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
                    grouped_id: None,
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
            ready: Arc::new(AtomicBool::new(false)),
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

    async fn http_status_and_body(addr: std::net::SocketAddr, path: &str) -> (u16, String) {
        let mut sock = tokio::net::TcpStream::connect(addr).await.expect("connect");
        let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        sock.write_all(req.as_bytes()).await.expect("write");
        let mut buf = Vec::new();
        sock.read_to_end(&mut buf).await.expect("read");
        let raw = String::from_utf8_lossy(&buf).into_owned();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_str(), ""));
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .expect("status line")
            .parse::<u16>()
            .expect("numeric status");
        (status, body.to_string())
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
    fn cold_start_config_defaults() {
        let cfg: BridgeConfig = toml::from_str("").expect("all defaults");
        assert_eq!(cfg.cold_start_seed_limit, 15);
        assert!(cfg.skip_media_only);
        let cfg: BridgeConfig =
            toml::from_str("cold_start_seed_limit = 0\nskip_media_only = false\n")
                .expect("override");
        assert_eq!(cfg.cold_start_seed_limit, 0);
        assert!(!cfg.skip_media_only);
    }

    #[test]
    fn seed_pause_within_jitter_bounds() {
        for _ in 0..50 {
            let ms = seed_pause_ms();
            assert!((300..=900).contains(&ms), "pause {ms} out of bounds");
        }
    }

    #[test]
    fn rpc_error_classification_covers_flood_and_fatal_auth() {
        assert_eq!(
            classify_rpc_name("FLOOD_WAIT", Some(42)),
            MtprotoErrorKind::FloodWait(42)
        );
        assert_eq!(
            classify_rpc_name("FLOOD_PREMIUM_WAIT", Some(15)),
            MtprotoErrorKind::FloodWait(15)
        );
        assert_eq!(
            classify_rpc_name("AUTH_KEY_DUPLICATED", None),
            MtprotoErrorKind::FatalAuth("AUTH_KEY_DUPLICATED")
        );
        assert_eq!(
            classify_rpc_name("USER_DEACTIVATED_BAN", None),
            MtprotoErrorKind::FatalAuth("USER_DEACTIVATED_BAN")
        );
        assert_eq!(
            classify_rpc_name("CHANNEL_PRIVATE", None),
            MtprotoErrorKind::Other
        );
    }

    #[test]
    fn tg_web_link_prefers_public_username_when_available() {
        assert_eq!(
            tg_web_link(-1001234567890, 42, Some("mychannel")),
            "https://t.me/mychannel/42"
        );
        assert_eq!(
            tg_web_link(-1001234567890, 42, None),
            "https://t.me/c/1234567890/42"
        );
    }

    #[test]
    fn constant_time_eq_basics() {
        assert!(constant_time_eq(b"t0k3n", b"t0k3n"));
        assert!(!constant_time_eq(b"t0k3n", b"t0k3nX"));
        assert!(!constant_time_eq(b"t0k3n", b"t0k0n"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn parse_args_private_only_requires_list_channels() {
        let argv: Vec<String> = ["--list-channels", "--private-only"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let flags = parse_args_inner(&argv).expect("both flags set");
        assert!(flags.list_channels);
        assert!(flags.private_only);

        let argv: Vec<String> = ["--private-only"].iter().map(|s| s.to_string()).collect();
        let err = parse_args_inner(&argv).expect_err("solo --private-only is rejected");
        assert_eq!(err, "--private-only requires --list-channels");
    }

    #[test]
    fn pick_public_username_checks_primary_and_active_collectible() {
        assert_eq!(pick_public_username(None, None), None);
        assert_eq!(pick_public_username(Some("pubchan"), None), Some("pubchan"));
        assert_eq!(
            pick_public_username(
                Some("  "),
                Some(&[] as &[grammers_tl_types::enums::Username]),
            ),
            None
        );

        let collectibles = vec![
            grammers_tl_types::enums::Username::Username(grammers_tl_types::types::Username {
                editable: false,
                active: false,
                deletable: false,
                expired: false,
                username: "colchan".to_string(),
            }),
            grammers_tl_types::enums::Username::Username(grammers_tl_types::types::Username {
                editable: false,
                active: true,
                deletable: false,
                expired: false,
                username: "colchan2".to_string(),
            }),
        ];
        assert_eq!(
            pick_public_username(None, Some(&collectibles)),
            Some("colchan2")
        );
    }

    #[test]
    fn folder_label_detects_archive() {
        assert_eq!(folder_label_for_id(Some(1)), "archived");
        assert_eq!(folder_label_for_id(Some(2)), "feed");
        assert_eq!(folder_label_for_id(None), "feed");
    }

    #[test]
    fn sanitize_tsv_field_replaces_control_whitespace() {
        assert_eq!(sanitize_tsv_field("a\tb\rc\nd"), "a b c d");
        assert_eq!(sanitize_tsv_field("  padded  "), "padded");
        assert_eq!(sanitize_tsv_field("\t\n  x  \r\n"), "x");
        assert_eq!(sanitize_tsv_field("ok\x1b[31mred"), "ok [31mred");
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

    #[tokio::test]
    async fn readyz_reports_503_while_starting_and_200_when_ready() {
        let state = test_state();
        let ready = Arc::clone(&state.ready);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, build_router(state))
                .await
                .expect("serve");
        });
        let (status, body) = http_status_and_body(addr, "/readyz").await;
        assert_eq!(status, 503);
        assert!(body.contains("starting"));
        ready.store(true, Ordering::Relaxed);
        let (status, body) = http_status_and_body(addr, "/readyz").await;
        assert_eq!(status, 200);
        assert!(body.contains("ok"));
        handle.abort();
    }

    #[tokio::test]
    async fn metrics_endpoint_exposes_seed_and_ingest_counters() {
        let state = test_state();
        state.metrics.inc_seeded();
        state.metrics.inc_ingested();
        state.metrics.inc_ingested();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let handle = tokio::spawn(async move {
            axum::serve(listener, build_router(state))
                .await
                .expect("serve");
        });
        let (status, body) = http_status_and_body(addr, "/metrics").await;
        assert_eq!(status, 200);
        assert!(body.contains("mtproto_seeded_posts_total 1"));
        assert!(body.contains("mtproto_ingested_posts_total 2"));
        handle.abort();
    }
}
