use std::fmt;

/// A PTSL / Pro Tools version (`2025.6.0` is Pro Tools 2025.06).
///
/// Hosts older than Pro Tools 2025.06 report only the major version (the year) from
/// `GetPTSLVersion`; for them `minor` and `revision` are 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Version {
    pub major: i32,
    pub minor: i32,
    pub revision: i32,
}

impl Version {
    pub const fn new(major: i32, minor: i32, revision: i32) -> Self {
        Self {
            major,
            minor,
            revision,
        }
    }

    /// `true` when the host reported a minor version (Pro Tools 2025.06 and newer).
    pub fn has_minor(&self) -> bool {
        self.minor != 0 || self.revision != 0
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.has_minor() {
            write!(f, "{}.{:02}.{}", self.major, self.minor, self.revision)
        } else {
            write!(f, "{} (minor not reported)", self.major)
        }
    }
}

/// Oldest Pro Tools release TakeBoard supports (first one with `RegisterConnection`).
pub const MIN_SUPPORTED_HOST: Version = Version::new(2023, 3, 0);

/// Version of the PTSL SDK whose `PTSL.proto` this crate is built against. Sent in request
/// headers, like the C++ client wrapper does.
pub const SDK_VERSION: Version = Version::new(2026, 11, 0);

const V2025_06: Version = Version::new(2025, 6, 0);
const V2025_10: Version = Version::new(2025, 10, 0);
const V2025_12: Version = Version::new(2025, 12, 0);
const V2026_04: Version = Version::new(2026, 4, 0);

/// Optional host features, derived only from the reported host version.
///
/// A feature is enabled only when the version proves it exists. A host that reports no
/// minor version (anything before 2025.06) gets the baseline only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostCapabilities {
    pub host_version: Version,
    /// `SubscribeToEvents` / `PollEvents` / `UnsubscribeFromEvents`.
    pub event_system: bool,
    /// `EId_SessionOpened`, `EId_SessionClosed`.
    pub session_events: bool,
    /// `EId_TrackRecordEnabledStateChanged`.
    pub track_record_enabled_events: bool,
    /// `EId_TrackNameChanged`.
    pub track_name_events: bool,
    /// `EId_TrackDeleted`.
    pub track_deleted_events: bool,
    /// `GetMediaFileInfo` (otherwise read BWF `bext` from the WAV file).
    pub media_file_info: bool,
}

impl HostCapabilities {
    pub fn from_version(v: Version) -> Self {
        let at_least = |min: Version| v.has_minor() && v >= min;
        Self {
            host_version: v,
            event_system: at_least(V2025_06),
            session_events: at_least(V2025_06),
            track_record_enabled_events: at_least(V2025_10),
            track_name_events: at_least(V2025_12),
            track_deleted_events: at_least(V2026_04),
            media_file_info: at_least(V2025_06),
        }
    }

    /// `false` for hosts that are certainly older than [`MIN_SUPPORTED_HOST`].
    ///
    /// Hosts before 2025.06 report only the year, so `2023` is accepted: a successful
    /// `RegisterConnection` already proves 2023.03 or newer.
    pub fn is_supported(&self) -> bool {
        self.host_version.major >= MIN_SUPPORTED_HOST.major
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_hosts_get_baseline_only() {
        for v in [
            Version::new(2023, 0, 0),
            Version::new(2024, 0, 0),
            Version::new(2025, 0, 0),
        ] {
            let c = HostCapabilities::from_version(v);
            assert!(c.is_supported());
            assert!(!c.event_system && !c.session_events && !c.media_file_info);
            assert!(
                !c.track_record_enabled_events && !c.track_name_events && !c.track_deleted_events
            );
        }
    }

    #[test]
    fn capabilities_follow_version() {
        let c = HostCapabilities::from_version(Version::new(2025, 6, 0));
        assert!(c.event_system && c.session_events && c.media_file_info);
        assert!(!c.track_record_enabled_events);

        let c = HostCapabilities::from_version(Version::new(2025, 10, 0));
        assert!(c.track_record_enabled_events && !c.track_name_events);

        let c = HostCapabilities::from_version(Version::new(2025, 12, 0));
        assert!(c.track_name_events && !c.track_deleted_events);

        let c = HostCapabilities::from_version(Version::new(2026, 4, 0));
        assert!(c.track_deleted_events);
    }

    #[test]
    fn rejects_pre_2023_hosts() {
        assert!(!HostCapabilities::from_version(Version::new(2022, 12, 0)).is_supported());
    }

    #[test]
    fn display() {
        assert_eq!(Version::new(2025, 6, 1).to_string(), "2025.06.1");
        assert_eq!(
            Version::new(2023, 0, 0).to_string(),
            "2023 (minor not reported)"
        );
    }
}
