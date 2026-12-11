//! What the agent asks Pro Tools. [`Host`] keeps the agent loop testable with a fake;
//! [`PtslHost`] is the real implementation over the read-only `ptsl` client.

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use ptsl::types::TransportState;
use ptsl::{Client, ClientConfig};
use tokio::sync::Mutex;
use watcher::TcRate;

/// The open Pro Tools session.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionInfo {
    /// The `.ptx` file.
    pub path: PathBuf,
    pub tc_rate: TcRate,
}

impl SessionInfo {
    pub fn audio_dir(&self) -> PathBuf {
        self.path
            .parent()
            .map(|p| p.join("Audio Files"))
            .unwrap_or_else(|| PathBuf::from("Audio Files"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackInfo {
    pub name: String,
    pub armed: bool,
}

/// `GetMediaFileInfo` result for one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaInfo {
    pub original_timestamp: Option<u64>,
    pub length: i64,
}

/// Read-only questions the agent asks Pro Tools. Errors are plain text: the agent only
/// reports them, the take logic treats any failure as "no valid answer".
pub trait Host: Clone + Send + Sync + 'static {
    fn transport(&self) -> impl Future<Output = Result<TransportState, String>> + Send;
    /// `Ok(None)` when no session is open.
    fn session(&self) -> impl Future<Output = Result<Option<SessionInfo>, String>> + Send;
    fn tracks(&self) -> impl Future<Output = Result<Vec<TrackInfo>, String>> + Send;
    fn quick_punch(&self) -> impl Future<Output = Result<bool, String>> + Send;
    /// Edit cursor (start of the timeline selection) in samples, `Ok(None)` if unknown.
    fn cursor(&self) -> impl Future<Output = Result<Option<u64>, String>> + Send;
    /// `Ok(None)` when the host has no `GetMediaFileInfo` or does not know the file.
    fn media_info(
        &self,
        file_name: String,
    ) -> impl Future<Output = Result<Option<MediaInfo>, String>> + Send;
}

/// Calls in a row that may fail before the client registers again (after a Pro Tools
/// restart the PTSL session id is no longer valid).
const ERRORS_BEFORE_RECONNECT: u32 = 10;
const RECONNECT_EVERY: Duration = Duration::from_secs(1);

/// [`Host`] over PTSL. Connects on first use and again after repeated failures.
#[derive(Clone)]
pub struct PtslHost {
    inner: Arc<Inner>,
}

struct Inner {
    config: ClientConfig,
    client: Mutex<Option<Client>>,
    last_attempt: Mutex<Option<Instant>>,
    errors: AtomicU32,
    /// Last connect error, logged once until it changes or a connect succeeds.
    connect_error: Mutex<Option<String>>,
    /// Last session path seen, with its TC rate (asked only when the session changes).
    session: Mutex<Option<SessionInfo>>,
}

impl PtslHost {
    pub fn new(config: ClientConfig) -> Self {
        Self {
            inner: Arc::new(Inner {
                config,
                client: Mutex::new(None),
                last_attempt: Mutex::new(None),
                errors: AtomicU32::new(0),
                connect_error: Mutex::new(None),
                session: Mutex::new(None),
            }),
        }
    }

    async fn client(&self) -> Result<Client, String> {
        if let Some(c) = self.inner.client.lock().await.as_ref() {
            return Ok(c.clone());
        }
        {
            let mut last = self.inner.last_attempt.lock().await;
            if last.is_some_and(|t| t.elapsed() < RECONNECT_EVERY) {
                // The reason of the last attempt, so that callers see (and log) one stable text.
                let reason = self.inner.connect_error.lock().await.clone();
                return Err(reason.unwrap_or_else(|| "Pro Tools not connected".into()));
            }
            *last = Some(Instant::now());
        }
        let c = match Client::connect(self.inner.config.clone()).await {
            Ok(c) => c,
            Err(e) => {
                // Retried every second: log the reason once, again only when it changes.
                let e = e.to_string();
                let mut last = self.inner.connect_error.lock().await;
                if last.as_deref() != Some(e.as_str()) {
                    tracing::warn!("cannot connect to Pro Tools: {e}");
                    *last = Some(e.clone());
                }
                return Err(e);
            }
        };
        *self.inner.connect_error.lock().await = None;
        tracing::info!(
            host = %c.host_version(),
            header = %c.header_version(),
            rpc = ?c.rpc_mode(),
            "connected to Pro Tools"
        );
        self.inner.errors.store(0, Ordering::Relaxed);
        *self.inner.client.lock().await = Some(c.clone());
        Ok(c)
    }

    async fn track<T>(&self, r: ptsl::Result<T>) -> Result<T, String> {
        match r {
            Ok(v) => {
                self.inner.errors.store(0, Ordering::Relaxed);
                Ok(v)
            }
            Err(e) => {
                let n = self.inner.errors.fetch_add(1, Ordering::Relaxed) + 1;
                if n >= ERRORS_BEFORE_RECONNECT {
                    self.inner.errors.store(0, Ordering::Relaxed);
                    *self.inner.client.lock().await = None;
                }
                Err(e.to_string())
            }
        }
    }

    /// The Pro Tools version once connected.
    pub async fn host_version(&self) -> Option<ptsl::Version> {
        self.inner
            .client
            .lock()
            .await
            .as_ref()
            .map(Client::host_version)
    }
}

fn tc_rate_of(r: Option<ptsl::types::TimecodeRate>) -> TcRate {
    r.map_or(TcRate::integer(25), |r| TcRate {
        nominal_fps: r.nominal_fps,
        fps: r.fps,
        drop_frame: r.drop_frame,
    })
}

impl Host for PtslHost {
    async fn transport(&self) -> Result<TransportState, String> {
        let c = self.client().await?;
        let r = c.transport_state().await;
        self.track(r).await
    }

    async fn session(&self) -> Result<Option<SessionInfo>, String> {
        let c = self.client().await?;
        let r = c.session_path().await;
        if r.as_ref().is_err_and(ptsl::Error::is_no_open_session) {
            // A valid answer: Pro Tools runs, no session is open.
            let _ = self.track(Ok(())).await;
            *self.inner.session.lock().await = None;
            return Ok(None);
        }
        let p = self.track(r).await?;
        let raw = p.session_path.path;
        let Some(path) = local_path(&raw) else {
            *self.inner.session.lock().await = None;
            return Ok(None);
        };
        let mut cached = self.inner.session.lock().await;
        if let Some(s) = cached.as_ref().filter(|s| s.path == path) {
            return Ok(Some(s.clone()));
        }
        let rate = c.session_timecode_rate().await.ok().and_then(|r| r.rate());
        let info = SessionInfo {
            path,
            tc_rate: tc_rate_of(rate),
        };
        *cached = Some(info.clone());
        Ok(Some(info))
    }

    async fn tracks(&self) -> Result<Vec<TrackInfo>, String> {
        let c = self.client().await?;
        let r = c.track_list().await;
        Ok(self
            .track(r)
            .await?
            .into_iter()
            .filter(ptsl::types::Track::is_audio)
            .map(|t| TrackInfo {
                armed: t.track_attributes.is_record_enabled,
                name: t.name,
            })
            .collect())
    }

    async fn quick_punch(&self) -> Result<bool, String> {
        let c = self.client().await?;
        let r = c.record_mode().await;
        Ok(self.track(r).await?.is_quick_punch())
    }

    async fn cursor(&self) -> Result<Option<u64>, String> {
        let c = self.client().await?;
        // Not counted towards reconnects: the transport query decides those.
        let s = c.timeline_selection().await.map_err(|e| e.to_string())?;
        Ok(s.in_samples())
    }

    async fn media_info(&self, file_name: String) -> Result<Option<MediaInfo>, String> {
        let c = self.client().await?;
        if !c.capabilities().media_file_info {
            return Ok(None);
        }
        let files = c.audio_file_locations().await.map_err(|e| e.to_string())?;
        let Some(loc) = files.iter().find(|f| {
            f.path.ends_with(&format!("/{file_name}")) || f.path.ends_with(&format!(":{file_name}"))
        }) else {
            return Ok(None);
        };
        let m = c
            .media_file_info(&loc.file_id)
            .await
            .map_err(|e| e.to_string())?;
        let a = m.audio_file_info;
        Ok(Some(MediaInfo {
            original_timestamp: a.original_timestamp.location.trim().parse().ok(),
            length: a.length.length,
        }))
    }
}

/// POSIX path from what Pro Tools reports; also accepts HFS `Volume:dir:file` paths.
pub fn local_path(p: &str) -> Option<PathBuf> {
    if p.is_empty() {
        return None;
    }
    if p.starts_with('/') {
        return Some(PathBuf::from(p));
    }
    let (volume, rest) = p.split_once(':')?;
    let rest = rest.replace(':', "/");
    let boot = PathBuf::from("/").join(&rest);
    let mounted = PathBuf::from("/Volumes").join(volume).join(&rest);
    if mounted.exists() || !boot.exists() {
        Some(mounted)
    } else {
        Some(boot)
    }
}
