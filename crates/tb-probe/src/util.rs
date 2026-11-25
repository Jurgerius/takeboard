use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ptsl::Client;
use ptsl::types::{RecState, TransportState};

/// A transport state older than this counts as unknown (CLAUDE.md, rule 1).
pub const STALE_AFTER: Duration = Duration::from_millis(300);

/// Calls `GetTransportState` without letting a slow answer hide a stale state.
///
/// When no valid answer has arrived for [`STALE_AFTER`] (counted from `last_valid`),
/// `on_stale` runs once while the call keeps going. The call is never cancelled, so the
/// latency statistics still see the slow answer.
pub async fn transport_state_watched(
    client: &Client,
    last_valid: Option<Instant>,
    mut on_stale: impl FnMut(),
) -> ptsl::Result<TransportState> {
    let call = client.transport_state();
    tokio::pin!(call);
    let deadline = last_valid.map(|t| tokio::time::Instant::from_std(t + STALE_AFTER));
    let mut fired = false;
    loop {
        tokio::select! {
            r = &mut call => return r,
            _ = sleep_until(deadline), if deadline.is_some() && !fired => {
                fired = true;
                on_stale();
            }
        }
    }
}

/// Sleeps until `deadline`, or forever when there is none.
pub async fn sleep_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(d).await,
        None => std::future::pending().await,
    }
}

/// Prints times relative to the start of the probe plus UTC wall clock.
#[derive(Clone, Copy)]
pub struct Clock {
    start: Instant,
}

impl Clock {
    pub fn start() -> Self {
        Self {
            start: Instant::now(),
        }
    }

    pub fn now(&self) -> String {
        let rel = self.start.elapsed().as_secs_f64();
        format!("{} +{rel:>9.3}s", utc_hms(SystemTime::now()))
    }
}

/// `HH:MM:SS.mmm` UTC.
pub fn utc_hms(t: SystemTime) -> String {
    let d = t.duration_since(UNIX_EPOCH).unwrap_or_default();
    let s = d.as_secs() % 86_400;
    format!(
        "{:02}:{:02}:{:02}.{:03}Z",
        s / 3600,
        (s / 60) % 60,
        s % 60,
        d.subsec_millis()
    )
}

pub fn rec_label(r: RecState) -> &'static str {
    match r {
        RecState::Recording => "REC",
        RecState::NotRecording => "not-rec",
        RecState::Unknown => "UNKNOWN",
    }
}

/// Converts a path reported by Pro Tools to a local POSIX path. Accepts POSIX paths and
/// HFS-style `Volume:dir:file` paths (in case a host reports those).
pub fn local_path(p: &str) -> Option<PathBuf> {
    if p.is_empty() {
        return None;
    }
    if p.starts_with('/') {
        return Some(PathBuf::from(p));
    }
    // Windows-style paths are left alone.
    if p.len() > 2 && p.as_bytes()[1] == b':' && matches!(p.as_bytes()[2], b'/' | b'\\') {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_and_hfs_paths() {
        assert_eq!(
            local_path("/Users/a/S.ptx"),
            Some(PathBuf::from("/Users/a/S.ptx"))
        );
        assert_eq!(
            local_path("Rec SSD:Sessions:S:S.ptx"),
            Some(PathBuf::from("/Volumes/Rec SSD/Sessions/S/S.ptx"))
        );
        assert_eq!(local_path(""), None);
    }

    #[test]
    fn utc_format() {
        let t = UNIX_EPOCH + std::time::Duration::from_millis(3_723_045);
        assert_eq!(utc_hms(t), "01:02:03.045Z");
    }
}
