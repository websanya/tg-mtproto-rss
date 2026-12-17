//! File-backed `grammers_session::Session`: DC options, peer cache and
//! updates state persisted as JSON, atomically rewritten on every mutation.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use grammers_session::types::{DcOption, PeerId, PeerInfo, UpdateState, UpdatesState};
use grammers_session::{BoxFuture, Session, SessionData};
use serde::{Deserialize, Serialize};

/// Everything the `Session` trait needs, in JSON-friendly shape.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedSession {
    pub home_dc: i32,
    pub dc_options: HashMap<i32, DcOption>,
    pub peers: Vec<PeerInfo>,
    pub updates_state: UpdatesState,
}

impl PersistedSession {
    fn from_session_data(data: SessionData) -> Self {
        Self {
            home_dc: data.home_dc,
            dc_options: data.dc_options,
            peers: data.peer_infos.into_values().collect(),
            updates_state: data.updates_state,
        }
    }
}

impl Default for PersistedSession {
    fn default() -> Self {
        Self::from_session_data(SessionData::default())
    }
}

/// Atomic save: write `<name>.tmp`, chmod 0600 (unix), then `fs::rename`.
fn persist(path: &Path, data: &PersistedSession) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
    }
    let json = serde_json::to_string_pretty(data).map_err(|e| format!("serialize session: {e}"))?;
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
        f.write_all(json.as_bytes())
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
    data: Mutex<PersistedSession>,
}

impl FileSession {
    /// Load existing JSON or initialize from `SessionData::default()`;
    /// always leaves a fresh persisted copy on disk.
    pub fn open(path: &Path) -> Result<Self, String> {
        let persisted = if path.exists() {
            let raw =
                fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
            serde_json::from_str::<PersistedSession>(&raw)
                .map_err(|e| format!("parse {}: {e}", path.display()))?
        } else {
            PersistedSession::default()
        };
        persist(path, &persisted)?;
        Ok(Self {
            path: path.to_path_buf(),
            data: Mutex::new(persisted),
        })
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
        Box::pin(async move {
            let mut guard = data.lock().map_err(|e| SessionError(e.to_string()))?;
            guard.home_dc = dc_id;
            persist(path, &guard).map_err(SessionError)
        })
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, SessionError> {
        let guard = self.data.lock().map_err(|e| SessionError(e.to_string()))?;
        Ok(guard.dc_options.get(&dc_id).cloned())
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, Result<(), SessionError>> {
        let data = &self.data;
        let path = &self.path;
        let opt = dc_option.clone();
        Box::pin(async move {
            let mut guard = data.lock().map_err(|e| SessionError(e.to_string()))?;
            guard.dc_options.insert(opt.id, opt);
            persist(path, &guard).map_err(SessionError)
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
            persist(path, &guard).map_err(SessionError)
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
            persist(path, &guard).map_err(SessionError)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    async fn save_reload_roundtrip() {
        let path = tmp_path("roundtrip");
        let default_home = SessionData::default().home_dc;

        let session = FileSession::open(&path).unwrap();
        assert_eq!(session.home_dc_id().unwrap(), default_home);
        assert!(session.dc_option(2).unwrap().is_some());

        session.set_home_dc_id(2).await.unwrap();
        assert_eq!(session.home_dc_id().unwrap(), 2);

        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"home_dc\": 2"), "got: {raw}");

        // Reload from disk and confirm state survived.
        let reloaded = FileSession::open(&path).unwrap();
        assert_eq!(reloaded.home_dc_id().unwrap(), 2);
        let _ = fs::remove_file(&path);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn file_permissions_are_0600() {
        use std::os::unix::fs::PermissionsExt;
        let path = tmp_path("perms");
        let session = FileSession::open(&path).unwrap();
        session.set_home_dc_id(3).await.unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let _ = fs::remove_file(&path);
    }
}
