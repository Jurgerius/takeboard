use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ptsl::types::RecState;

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
