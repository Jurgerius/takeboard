//! Typed response bodies for the commands phase 1 needs.
//!
//! All structs use `#[serde(default)]` (proto3 JSON omits zero values) and ignore unknown
//! fields, so newer hosts never break parsing.

use serde::{Deserialize, Deserializer};

use crate::enums::EnumValue;
use crate::pb;
use crate::version::Version;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct HostReadyCheck {
    pub is_host_ready: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RegisterConnection {
    pub session_id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PtslVersion {
    pub version: i32,
    pub version_minor: i32,
    pub version_revision: i32,
}

impl PtslVersion {
    pub fn to_version(&self) -> Version {
        Version::new(self.version, self.version_minor, self.version_revision)
    }
}

/// Transport state as TakeBoard sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecState {
    Recording,
    NotRecording,
    /// The host answered with a value this build does not know. Never treat as either.
    Unknown,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TransportState {
    pub current_setting: EnumValue<pb::TransportState>,
}

impl TransportState {
    pub fn rec_state(&self) -> RecState {
        use pb::TransportState as T;
        match self.current_setting.known() {
            Some(T::TsTransportRecording | T::TsTransportRecordingHalfSpeed) => RecState::Recording,
            Some(T::TStateUnknown) | None => RecState::Unknown,
            Some(_) => RecState::NotRecording,
        }
    }

    /// REC state of this answer given the state shown before it.
    ///
    /// REC stays lit until the transport is `Stopped`: `IsStopping` keeps the previous state
    /// (REC after recording, not-rec after playing, unknown when the previous state was not
    /// known). A punch-out goes straight from recording to playing and ends REC.
    /// Playing back (normal or half speed), not recording.
    pub fn is_playing(&self) -> bool {
        use pb::TransportState as T;
        matches!(
            self.current_setting.known(),
            Some(T::TsTransportPlaying | T::TsTransportPlayingHalfSpeed)
        )
    }

    /// `true` only for `Stopped` (the end of a pass; not `IsStopping`).
    pub fn is_stopped(&self) -> bool {
        self.current_setting
            .is(pb::TransportState::TsTransportStopped)
    }

    pub fn rec_state_after(&self, previous: RecState) -> RecState {
        match self.current_setting.known() {
            Some(pb::TransportState::TsTransportIsStopping) => previous,
            _ => self.rec_state(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RecordMode {
    pub current_setting: EnumValue<pb::RecordMode>,
}

impl RecordMode {
    /// QuickPunch records the whole Play pass into one file (phase 1 test).
    pub fn is_quick_punch(&self) -> bool {
        self.current_setting.is(pb::RecordMode::RmQuickPunch)
    }
}

/// `GetTimelineSelection` with sample locations.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TimelineSelection {
    pub play_start_marker_time: String,
    pub in_time: String,
    pub out_time: String,
}

impl TimelineSelection {
    /// Start of the selection or the edit cursor, in samples (Pro Tools 2025.06 answers with
    /// a sample count as text).
    pub fn in_samples(&self) -> Option<u64> {
        self.in_time.trim().parse().ok()
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SessionName {
    pub session_name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct FileLocationInfo {
    pub is_online: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct FileLocation {
    pub path: String,
    pub info: FileLocationInfo,
    pub file_id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SessionPath {
    pub session_path: FileLocation,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SessionSampleRate {
    pub sample_rate: EnumValue<pb::SampleRate>,
}

impl SessionSampleRate {
    /// Sample rate in Hz (the enum numbers are the rates themselves, e.g. 48000).
    pub fn hz(&self) -> Option<u32> {
        let n: i32 = self.sample_rate.known()?.into();
        (n > 1).then_some(n as u32)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SessionTimeCodeRate {
    pub current_setting: EnumValue<pb::SessionTimeCodeRate>,
}

/// Timecode rate as frames per second and drop-frame flag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimecodeRate {
    /// Nominal integer frame count per second used for TC labels (24, 25, 30, …).
    pub nominal_fps: u32,
    /// Real frame rate (e.g. 29.97).
    pub fps: f64,
    pub drop_frame: bool,
}

impl SessionTimeCodeRate {
    pub fn rate(&self) -> Option<TimecodeRate> {
        // Derived from the value name, e.g. `STCR_Fps2997Drop`, so it works for any alias.
        let name = self.current_setting.display_name();
        let rest = name.split("Fps").nth(1)?;
        let drop_frame = rest.ends_with("Drop");
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        let fps = match digits.as_str() {
            "23976" => 24_000.0 / 1001.0,
            "2997" => 30_000.0 / 1001.0,
            "47952" => 48_000.0 / 1001.0,
            "5994" => 60_000.0 / 1001.0,
            "11988" => 120_000.0 / 1001.0,
            d => d.parse::<f64>().ok()?,
        };
        Some(TimecodeRate {
            nominal_fps: fps.round() as u32,
            fps,
            drop_frame,
        })
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SessionStartTime {
    pub session_start_time: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TrackAttributes {
    pub is_record_enabled: bool,
    pub is_record_enabled_safe: bool,
    pub is_inactive: EnumValue<pb::TrackAttributeState>,
    pub is_hidden: EnumValue<pb::TrackAttributeState>,
    pub is_online: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Track {
    pub name: String,
    #[serde(rename = "type")]
    pub track_type: EnumValue<pb::TrackType>,
    pub id: String,
    pub index: i32,
    pub format: EnumValue<pb::TrackFormat>,
    pub track_attributes: TrackAttributes,
}

impl Track {
    pub fn is_audio(&self) -> bool {
        self.track_type.is(pb::TrackType::AudioTrack)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PaginationResponse {
    pub total: i32,
    pub limit: i32,
    pub offset: i32,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TrackList {
    pub track_list: Vec<Track>,
    pub pagination_response: Option<PaginationResponse>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct FileLocations {
    pub file_locations: Vec<FileLocation>,
    pub pagination_response: Option<PaginationResponse>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TimelineLocation {
    pub location: String,
    pub time_type: EnumValue<pb::TimelineLocationType>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TimeLength {
    #[serde(deserialize_with = "lenient_i64")]
    pub length: i64,
    pub time_type: EnumValue<pb::BasicTimeType>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct AudioFileInfo {
    pub file_id: String,
    pub num_channels: i32,
    pub sample_rate: EnumValue<pb::SampleRate>,
    pub original_timestamp: TimelineLocation,
    pub user_timestamp: TimelineLocation,
    pub length: TimeLength,
    pub file_path: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MediaFileInfo {
    pub audio_file_info: AudioFileInfo,
}

/// Proto3 JSON writes int64 as a string; accept both strings and numbers.
fn lenient_i64<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum N {
        Int(i64),
        Str(String),
    }
    match N::deserialize(d)? {
        N::Int(n) => Ok(n),
        N::Str(s) => s.trim().parse().map_err(serde::de::Error::custom),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_state_old_and_new_names() {
        for json in [
            r#"{"current_setting":"TS_TransportRecording","possible_settings":[]}"#,
            r#"{"current_setting":"TState_TransportRecording"}"#,
        ] {
            let t: TransportState = serde_json::from_str(json).unwrap();
            assert_eq!(t.rec_state(), RecState::Recording);
        }
        for json in [
            r#"{"current_setting":"TS_TransportStopped"}"#,
            r#"{"current_setting":"TState_TransportPlaying"}"#,
        ] {
            let t: TransportState = serde_json::from_str(json).unwrap();
            assert_eq!(t.rec_state(), RecState::NotRecording);
        }
    }

    #[test]
    fn transport_state_unknown_is_never_recording_or_stopped() {
        for json in [
            "{}",
            r#"{"current_setting":"TState_Unknown"}"#,
            r#"{"current_setting":"TState_Warp"}"#,
        ] {
            let t: TransportState = serde_json::from_str(json).unwrap();
            assert_eq!(t.rec_state(), RecState::Unknown, "{json}");
        }
    }

    #[test]
    fn rec_stays_lit_until_stopped() {
        let parse = |json: &str| serde_json::from_str::<TransportState>(json).unwrap();
        for name in ["TS_TransportIsStopping", "TState_TransportIsStopping"] {
            let stopping = parse(&format!(r#"{{"current_setting":"{name}"}}"#));
            assert_eq!(
                stopping.rec_state_after(RecState::Recording),
                RecState::Recording
            );
            assert_eq!(
                stopping.rec_state_after(RecState::NotRecording),
                RecState::NotRecording
            );
            assert_eq!(
                stopping.rec_state_after(RecState::Unknown),
                RecState::Unknown
            );
        }
        let stopped = parse(r#"{"current_setting":"TState_TransportStopped"}"#);
        assert!(stopped.is_stopped());
        assert!(!stopped.is_playing());
        assert!(parse(r#"{"current_setting":"TS_TransportPlaying"}"#).is_playing());
        assert!(parse(r#"{"current_setting":"TState_TransportPlaying"}"#).is_playing());
        assert!(!parse(r#"{"current_setting":"TS_TransportIsStopping"}"#).is_stopped());
        assert_eq!(
            stopped.rec_state_after(RecState::Recording),
            RecState::NotRecording
        );
        // Punch-out during playback ends REC at once.
        let playing = parse(r#"{"current_setting":"TS_TransportPlaying"}"#);
        assert_eq!(
            playing.rec_state_after(RecState::Recording),
            RecState::NotRecording
        );
        let unknown = parse(r#"{"current_setting":"TState_Warp"}"#);
        assert_eq!(
            unknown.rec_state_after(RecState::Recording),
            RecState::Unknown
        );
    }

    #[test]
    fn record_mode_old_and_new_names() {
        for json in [
            r#"{"current_setting":"RM_QuickPunch"}"#,
            r#"{"current_setting":"RMode_QuickPunch"}"#,
        ] {
            let m: RecordMode = serde_json::from_str(json).unwrap();
            assert!(m.is_quick_punch(), "{json}");
        }
        let m: RecordMode = serde_json::from_str(r#"{"current_setting":"RM_Normal"}"#).unwrap();
        assert!(!m.is_quick_punch());
    }

    #[test]
    fn half_speed_recording_counts_as_recording() {
        for json in [
            r#"{"current_setting":"TS_TransportRecordingHalfSpeed"}"#,
            r#"{"current_setting":"TState_TransportRecordingHalfSpeed"}"#,
        ] {
            let t: TransportState = serde_json::from_str(json).unwrap();
            assert_eq!(t.rec_state(), RecState::Recording);
        }
    }

    #[test]
    fn sample_rate_both_names() {
        for json in [
            r#"{"sample_rate":"SR_48000"}"#,
            r#"{"sample_rate":"SRate_48000"}"#,
        ] {
            let s: SessionSampleRate = serde_json::from_str(json).unwrap();
            assert_eq!(s.hz(), Some(48_000));
        }
    }

    #[test]
    fn timecode_rate_both_names() {
        for json in [
            r#"{"current_setting":"STCR_Fps25"}"#,
            r#"{"current_setting":"STCRate_Fps25"}"#,
        ] {
            let r: SessionTimeCodeRate = serde_json::from_str(json).unwrap();
            assert_eq!(r.rate().unwrap().nominal_fps, 25);
            assert!(!r.rate().unwrap().drop_frame);
        }
        let r: SessionTimeCodeRate =
            serde_json::from_str(r#"{"current_setting":"STCR_Fps2997Drop"}"#).unwrap();
        let rate = r.rate().unwrap();
        assert!(rate.drop_frame && rate.nominal_fps == 30);
    }

    #[test]
    fn track_list_old_and_new_names_and_unknown_fields() {
        let old = r#"{"track_list":[{"name":"Vn1","type":"TT_Audio","id":"{1}","index":1,"format":"TF_Mono",
            "track_attributes":{"is_record_enabled":true,"is_inactive":"None"},"future_field":42}],
            "pagination_response":{"total":1,"limit":0,"offset":0}}"#;
        let new = r#"{"track_list":[{"name":"Vn1","type":"TType_Audio","id":"{1}","index":1,"format":"TFormat_Mono",
            "track_attributes":{"is_record_enabled":true}}]}"#;
        for json in [old, new] {
            let l: TrackList = serde_json::from_str(json).unwrap();
            let t = &l.track_list[0];
            assert!(t.is_audio());
            assert!(t.format.is(pb::TrackFormat::TfMono));
            assert!(t.track_attributes.is_record_enabled);
        }
    }

    #[test]
    fn media_file_info_int64_as_string_or_number() {
        let json = r#"{"audio_file_info":{"file_id":"x","num_channels":1,"sample_rate":"SRate_48000",
            "length":{"length":"1024","time_type":"BTType_Samples"},
            "original_timestamp":{"location":"512","time_type":"TLType_Samples"}}}"#;
        let m: MediaFileInfo = serde_json::from_str(json).unwrap();
        assert_eq!(m.audio_file_info.length.length, 1024);
        let json = r#"{"audio_file_info":{"length":{"length":2048}}}"#;
        let m: MediaFileInfo = serde_json::from_str(json).unwrap();
        assert_eq!(m.audio_file_info.length.length, 2048);
    }
}
