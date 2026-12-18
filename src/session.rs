//! File-backed `grammers_session::Session`: DC options, peer cache and
//! updates state persisted as authenticated ciphertext (`ENC1:`) on disk,
//! protected by an exclusive advisory lock (`<session>.lock`) to prevent
//! concurrent processes from causing `AUTH_KEY_DUPLICATED`.

use std::collections::HashMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chacha20::cipher::{KeyIvInit, StreamCipher};
use chacha20::ChaCha20;
use grammers_session::types::{DcOption, PeerId, PeerInfo, UpdateState, UpdatesState};
use grammers_session::{BoxFuture, Session, SessionData};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

const ENVELOPE_PREFIX: &str = "ENC1:";
const NONCE_LEN: usize = 12;
const MAC_LEN: usize = 32;

/// Derived encryption + MAC subkeys for Encrypt-then-MAC (`ChaCha20` + `HMAC-SHA256`).
#[derive(Clone)]
pub struct SessionKey {
    enc_key: [u8; 32],
    mac_key: [u8; 32],
}

impl std::fmt::Debug for SessionKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionKey([REDACTED])")
    }
}

impl SessionKey {
    /// Derive independent 256-bit encryption and MAC keys from `TG_SESSION_KEY`.
    /// Requires exactly 32 random bytes encoded as 64 hex characters (`openssl rand -hex 32`).
    pub fn from_hex(secret: &str) -> Result<Self, String> {
        let trimmed = secret.trim();
        let raw = hex_decode(trimmed).map_err(|_| {
            "TG_SESSION_KEY must be 64 hex characters (32 random bytes, e.g. `openssl rand -hex 32`)"
                .to_string()
        })?;
        if raw.len() != 32 {
            return Err(
                "TG_SESSION_KEY must be exactly 64 hex characters (32 random bytes, e.g. `openssl rand -hex 32`)"
                    .to_string(),
            );
        }
        let mut h_enc = Sha256::new();
        h_enc.update(b"tg-mtproto-rss:session:enc:v1:");
        h_enc.update(&raw);
        let enc_key: [u8; 32] = h_enc.finalize().into();

        let mut h_mac = Sha256::new();
        h_mac.update(b"tg-mtproto-rss:session:mac:v1:");
        h_mac.update(&raw);
        let mac_key: [u8; 32] = h_mac.finalize().into();

        Ok(Self { enc_key, mac_key })
    }

    fn encrypt(&self, plaintext: &[u8]) -> Result<String, String> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|e| format!("csprng nonce failed: {e}"))?;

        let mut ciphertext = plaintext.to_vec();
        let mut cipher = ChaCha20::new(&self.enc_key.into(), &nonce.into());
        cipher.apply_keystream(&mut ciphertext);

        let mut mac =
            HmacSha256::new_from_slice(&self.mac_key).map_err(|e| format!("hmac init: {e}"))?;
        mac.update(ENVELOPE_PREFIX.as_bytes());
        mac.update(&nonce);
        mac.update(&ciphertext);
        let tag = mac.finalize().into_bytes();

        let mut payload = Vec::with_capacity(NONCE_LEN + MAC_LEN + ciphertext.len());
        payload.extend_from_slice(&nonce);
        payload.extend_from_slice(&tag);
        payload.extend_from_slice(&ciphertext);

        Ok(format!("{ENVELOPE_PREFIX}{}\n", hex_encode(&payload)))
    }

    fn decrypt(&self, raw: &str) -> Result<Vec<u8>, String> {
        let hex_body = raw
            .trim()
            .strip_prefix(ENVELOPE_PREFIX)
            .ok_or_else(|| "session file is missing ENC1: header".to_string())?;
        let payload = hex_decode(hex_body)?;
        if payload.len() < NONCE_LEN + MAC_LEN {
            return Err("encrypted session payload is truncated".to_string());
        }
        let nonce: [u8; NONCE_LEN] = payload[..NONCE_LEN]
            .try_into()
            .map_err(|_| "bad nonce slice".to_string())?;
        let tag = &payload[NONCE_LEN..NONCE_LEN + MAC_LEN];
        let ciphertext = &payload[NONCE_LEN + MAC_LEN..];

        let mut mac =
            HmacSha256::new_from_slice(&self.mac_key).map_err(|e| format!("hmac init: {e}"))?;
        mac.update(ENVELOPE_PREFIX.as_bytes());
        mac.update(&nonce);
        mac.update(ciphertext);
        mac.verify_slice(tag).map_err(|_| {
            "session MAC verification failed (wrong TG_SESSION_KEY or tampered file)".to_string()
        })?;

        let mut plaintext = ciphertext.to_vec();
        let mut cipher = ChaCha20::new(&self.enc_key.into(), &nonce.into());
        cipher.apply_keystream(&mut plaintext);
        Ok(plaintext)
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode(s: &str) -> Result<Vec<u8>, String> {
    if !s.len().is_multiple_of(2) {
        return Err("invalid hex length in session file".to_string());
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for &[hi_b, lo_b] in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(hi_b)?;
        let lo = hex_nibble(lo_b)?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, String> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err("invalid hex character in session file".to_string()),
    }
}

/// Everything the `Session` trait needs, in JSON-friendly shape.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedSession {
    pub home_dc: i32,
    pub dc_options: HashMap<i32, DcOption>,
    pub peers: Vec<PeerInfo>,
    pub updates_state: UpdatesState,
    #[serde(default)]
    pub peer_cache_warmed: bool,
}

impl PersistedSession {
    fn from_session_data(data: SessionData) -> Self {
        Self {
            home_dc: data.home_dc,
            dc_options: data.dc_options,
            peers: data.peer_infos.into_values().collect(),
            updates_state: data.updates_state,
            peer_cache_warmed: false,
        }
    }
}

impl Default for PersistedSession {
    fn default() -> Self {
        Self::from_session_data(SessionData::default())
    }
}

/// Acquire an exclusive advisory lock on `<session_path>.lock` so two processes
/// can never open the same MTProto auth key concurrently (`AUTH_KEY_DUPLICATED`).
fn acquire_session_lock(path: &Path) -> Result<File, String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
    }
    let name = path
        .file_name()
        .ok_or_else(|| "session path has no file name".to_string())?;
    let lock_path = path.with_file_name(format!("{}.lock", name.to_string_lossy()));

    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let lock_file = opts
        .open(&lock_path)
        .map_err(|e| format!("open lock {}: {e}", lock_path.display()))?;
    lock_file.try_lock().map_err(|_| {
        format!(
            "session lock {} is held by another process (refusing concurrent access to prevent AUTH_KEY_DUPLICATED)",
            lock_path.display()
        )
    })?;
    Ok(lock_file)
}

/// Atomic save: encrypt with `SessionKey`, write `<name>.tmp` (0600), fsync, rename.
fn persist(path: &Path, key: &SessionKey, data: &PersistedSession) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
    }
    let json = serde_json::to_vec(data).map_err(|e| format!("serialize session: {e}"))?;
    let envelope = key.encrypt(&json)?;

    let tmp = {
        let name = path
            .file_name()
            .ok_or_else(|| "session path has no file name".to_string())?;
        path.with_file_name(format!("{}.tmp", name.to_string_lossy()))
    };
    {
        use std::io::Write;
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .map_err(|e| format!("open {}: {e}", tmp.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("chmod {}: {e}", tmp.display()))?;
        }
        f.write_all(envelope.as_bytes())
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        f.sync_all()
            .map_err(|e| format!("fsync {}: {e}", tmp.display()))?;
    }
    fs::rename(&tmp, path)
        .map_err(|e| format!("rename {} -> {}: {e}", tmp.display(), path.display()))?;
    Ok(())
}

pub struct FileSession {
    path: PathBuf,
    key: SessionKey,
    _lock: File,
    data: Mutex<PersistedSession>,
}

impl FileSession {
    /// Acquire exclusive lock, load encrypted session, and persist encrypted copy.
    /// Plaintext legacy JSON migration is only allowed when `allow_plaintext_migration`
    /// is true (`--login`); daemon mode rejects unauthenticated plaintext to prevent
    /// MAC bypass via file overwrite.
    pub fn open(
        path: &Path,
        key: SessionKey,
        allow_plaintext_migration: bool,
    ) -> Result<Self, String> {
        let lock = acquire_session_lock(path)?;
        let persisted = if path.exists() {
            let raw =
                fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
            let trimmed = raw.trim();
            if trimmed.starts_with(ENVELOPE_PREFIX) {
                let plain = key.decrypt(trimmed)?;
                serde_json::from_slice::<PersistedSession>(&plain)
                    .map_err(|e| format!("parse decrypted {}: {e}", path.display()))?
            } else if trimmed.starts_with('{') {
                if !allow_plaintext_migration {
                    return Err(format!(
                        "refusing unencrypted plaintext session file {} (run --login to migrate to ENC1)",
                        path.display()
                    ));
                }
                tracing::warn!(
                    path = %path.display(),
                    "migrating legacy plaintext session file to encrypted ENC1 format"
                );
                serde_json::from_str::<PersistedSession>(trimmed)
                    .map_err(|e| format!("parse legacy {}: {e}", path.display()))?
            } else {
                return Err(format!(
                    "unrecognized session file format: {}",
                    path.display()
                ));
            }
        } else {
            PersistedSession::default()
        };
        persist(path, &key, &persisted)?;
        Ok(Self {
            path: path.to_path_buf(),
            key,
            _lock: lock,
            data: Mutex::new(persisted),
        })
    }

    pub fn is_peer_cache_warmed(&self) -> bool {
        self.data
            .lock()
            .map(|g| g.peer_cache_warmed)
            .unwrap_or(false)
    }

    pub fn mark_peer_cache_warmed(&self) -> Result<(), String> {
        let mut guard = self.data.lock().map_err(|e| e.to_string())?;
        guard.peer_cache_warmed = true;
        persist(&self.path, &self.key, &guard)
    }
}

#[derive(Debug)]
pub struct SessionError(pub String);

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SessionError {}

impl Session for FileSession {
    type Error = SessionError;

    fn home_dc_id(&self) -> Result<i32, SessionError> {
        let guard = self.data.lock().map_err(|e| SessionError(e.to_string()))?;
        Ok(guard.home_dc)
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, Result<(), SessionError>> {
        let data = &self.data;
        let path = &self.path;
        let key = &self.key;
        Box::pin(async move {
            let mut guard = data.lock().map_err(|e| SessionError(e.to_string()))?;
            guard.home_dc = dc_id;
            persist(path, key, &guard).map_err(SessionError)
        })
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, SessionError> {
        let guard = self.data.lock().map_err(|e| SessionError(e.to_string()))?;
        Ok(guard.dc_options.get(&dc_id).cloned())
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, Result<(), SessionError>> {
        let data = &self.data;
        let path = &self.path;
        let key = &self.key;
        let opt = dc_option.clone();
        Box::pin(async move {
            let mut guard = data.lock().map_err(|e| SessionError(e.to_string()))?;
            guard.dc_options.insert(opt.id, opt);
            persist(path, key, &guard).map_err(SessionError)
        })
    }

    fn peer(&self, peer: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, SessionError>> {
        let data = &self.data;
        Box::pin(async move {
            let guard = data.lock().map_err(|e| SessionError(e.to_string()))?;
            if peer == PeerId::self_user() {
                return Ok(guard
                    .peers
                    .iter()
                    .find(|p| {
                        matches!(
                            p,
                            PeerInfo::User {
                                is_self: Some(true),
                                ..
                            }
                        )
                    })
                    .cloned());
            }
            Ok(guard.peers.iter().find(|p| p.id() == peer).cloned())
        })
    }

    fn cache_peer(&self, mut peer: PeerInfo) -> BoxFuture<'_, Result<(), SessionError>> {
        let data = &self.data;
        let path = &self.path;
        let key = &self.key;
        let peer_id = peer.id();
        Box::pin(async move {
            let mut guard = data.lock().map_err(|e| SessionError(e.to_string()))?;
            let was_self = guard.peers.iter().any(|p| {
                p.id() == peer_id
                    && matches!(
                        p,
                        PeerInfo::User {
                            is_self: Some(true),
                            ..
                        }
                    )
            });
            if was_self {
                if let PeerInfo::User { is_self, .. } = &mut peer {
                    if is_self.is_none() {
                        *is_self = Some(true);
                    }
                }
            }
            guard.peers.retain(|p| p.id() != peer_id);
            guard.peers.push(peer);
            persist(path, key, &guard).map_err(SessionError)
        })
    }

    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, SessionError>> {
        let data = &self.data;
        Box::pin(async move {
            let guard = data.lock().map_err(|e| SessionError(e.to_string()))?;
            Ok(guard.updates_state.clone())
        })
    }

    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, Result<(), SessionError>> {
        let data = &self.data;
        let path = &self.path;
        let key = &self.key;
        Box::pin(async move {
            let mut guard = data.lock().map_err(|e| SessionError(e.to_string()))?;
            match update {
                UpdateState::All(updates_state) => {
                    guard.updates_state = updates_state;
                }
                UpdateState::Primary { pts, date, seq } => {
                    guard.updates_state.pts = pts;
                    guard.updates_state.date = date;
                    guard.updates_state.seq = seq;
                }
                UpdateState::Secondary { qts } => {
                    guard.updates_state.qts = qts;
                }
                UpdateState::Channel { id, pts } => {
                    guard.updates_state.channels.retain(|c| c.id != id);
                    guard
                        .updates_state
                        .channels
                        .push(grammers_session::types::ChannelState { id, pts });
                }
            }
            persist(path, key, &guard).map_err(SessionError)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_key() -> SessionKey {
        SessionKey::from_hex("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
            .unwrap()
    }

    fn tmp_path(tag: &str) -> PathBuf {
        // nosemgrep: rust.lang.security.temp-dir.temp-dir -- unit test scratch dir scoped by PID and test tag
        let dir = std::env::temp_dir().join(format!(
            "tg-mtproto-rss-session-{}-{}",
            std::process::id(),
            tag
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("session.json")
    }

    #[tokio::test]
    async fn save_reload_roundtrip_is_encrypted_at_rest() {
        let path = tmp_path("roundtrip");
        let default_home = SessionData::default().home_dc;

        {
            let session = FileSession::open(&path, test_key(), false).unwrap();
            assert_eq!(session.home_dc_id().unwrap(), default_home);
            assert!(session.dc_option(2).unwrap().is_some());
            assert!(!session.is_peer_cache_warmed());

            session.set_home_dc_id(2).await.unwrap();
            session.mark_peer_cache_warmed().unwrap();
            assert_eq!(session.home_dc_id().unwrap(), 2);

            let raw = fs::read_to_string(&path).unwrap();
            assert!(raw.starts_with(ENVELOPE_PREFIX), "must be encrypted");
            assert!(
                !raw.contains("home_dc"),
                "plaintext JSON must not appear on disk"
            );
        }

        // Reload after lock is released.
        let reloaded = FileSession::open(&path, test_key(), false).unwrap();
        assert_eq!(reloaded.home_dc_id().unwrap(), 2);
        assert!(reloaded.is_peer_cache_warmed());
        let _ = fs::remove_file(&path);
    }

    #[tokio::test]
    async fn wrong_key_and_tampering_are_rejected() {
        let path = tmp_path("tamper");
        {
            let session = FileSession::open(&path, test_key(), false).unwrap();
            session.set_home_dc_id(4).await.unwrap();
        }
        let wrong = SessionKey::from_hex(
            "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210",
        )
        .unwrap();
        assert!(FileSession::open(&path, wrong, false).is_err());

        // Flip one byte in ciphertext.
        let mut raw = fs::read_to_string(&path).unwrap();
        let last = raw.pop().unwrap(); // newline
        let flipped = if raw.ends_with('a') { 'b' } else { 'a' };
        raw.pop();
        raw.push(flipped);
        raw.push(last);
        fs::write(&path, raw).unwrap();
        assert!(FileSession::open(&path, test_key(), false).is_err());
        let _ = fs::remove_file(&path);
    }

    #[tokio::test]
    async fn plaintext_rejected_in_daemon_mode_and_migrated_in_login_mode() {
        let path = tmp_path("plaintext");
        let legacy = serde_json::to_string(&PersistedSession::default()).unwrap();
        fs::write(&path, legacy).unwrap();

        assert!(FileSession::open(&path, test_key(), false).is_err());

        {
            let migrated = FileSession::open(&path, test_key(), true).unwrap();
            assert_eq!(
                migrated.home_dc_id().unwrap(),
                SessionData::default().home_dc
            );
        }
        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.starts_with(ENVELOPE_PREFIX));
        assert!(FileSession::open(&path, test_key(), false).is_ok());
        let _ = fs::remove_file(&path);
    }

    #[tokio::test]
    async fn concurrent_open_is_rejected_by_exclusive_lock() {
        let path = tmp_path("lock");
        let _first = FileSession::open(&path, test_key(), false).unwrap();
        let second = FileSession::open(&path, test_key(), false);
        assert!(second.is_err());
        let err = second.err().unwrap();
        assert!(err.contains("AUTH_KEY_DUPLICATED"), "got: {err}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn file_permissions_are_0600() {
        use std::os::unix::fs::PermissionsExt;
        let path = tmp_path("perms");
        let session = FileSession::open(&path, test_key(), false).unwrap();
        session.set_home_dc_id(3).await.unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn rejects_invalid_hex_session_key() {
        assert!(SessionKey::from_hex("too-short").is_err());
        assert!(SessionKey::from_hex("0123456789abcdef").is_err());
        assert!(SessionKey::from_hex(
            "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"
        )
        .is_err());
    }
}
