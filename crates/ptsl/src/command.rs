//! Read-only command allowlist.
//!
//! TakeBoard only ever reads from Pro Tools. A [`Command`] can only be constructed for a
//! command on the allowlist, and [`crate::Client`] only sends [`Command`]s, so nothing that
//! changes a session, the transport or tracks can reach PTSL through this crate.

use std::fmt;

use crate::enums::{self, ProtoEnum};
use crate::error::{Error, Result};
use crate::pb::CommandId;

/// Commands allowed besides the `Get*` family.
const ALLOWED_EXACT: &[&str] = &[
    "RegisterConnection",
    "GetPTSLVersion",
    "HostReadyCheck",
    "SubscribeToEvents",
    "PollEvents",
    "UnsubscribeFromEvents",
];

/// Command name without the 2025.06 `CId_` prefix (`CId_GetTrackList` → `GetTrackList`).
pub fn canonical_name(id: CommandId) -> &'static str {
    let name = id.proto_str_name();
    name.strip_prefix("CId_").unwrap_or(name)
}

/// `true` when `id` is a read-only command TakeBoard may send.
pub fn is_allowed(id: CommandId) -> bool {
    let name = canonical_name(id);
    ALLOWED_EXACT.contains(&name) || name.starts_with("Get")
}

/// A PTSL command that passed the allowlist.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Command(CommandId);

impl Command {
    pub const REGISTER_CONNECTION: Self = Self(CommandId::RegisterConnection);
    pub const GET_PTSL_VERSION: Self = Self(CommandId::GetPtslVersion);
    pub const HOST_READY_CHECK: Self = Self(CommandId::HostReadyCheck);
    pub const GET_TRANSPORT_STATE: Self = Self(CommandId::GetTransportState);
    pub const GET_SESSION_NAME: Self = Self(CommandId::GetSessionName);
    pub const GET_SESSION_PATH: Self = Self(CommandId::GetSessionPath);
    pub const GET_SESSION_SAMPLE_RATE: Self = Self(CommandId::GetSessionSampleRate);
    pub const GET_SESSION_TIME_CODE_RATE: Self = Self(CommandId::GetSessionTimeCodeRate);
    pub const GET_SESSION_START_TIME: Self = Self(CommandId::GetSessionStartTime);
    pub const GET_TRACK_LIST: Self = Self(CommandId::GetTrackList);
    pub const GET_RECORD_MODE: Self = Self(CommandId::GetRecordMode);
    pub const GET_TIMELINE_SELECTION: Self = Self(CommandId::GetTimelineSelection);
    pub const GET_FILE_LOCATION: Self = Self(CommandId::GetFileLocation);
    pub const GET_MEDIA_FILE_INFO: Self = Self(CommandId::CIdGetMediaFileInfo);
    pub const SUBSCRIBE_TO_EVENTS: Self = Self(CommandId::CIdSubscribeToEvents);
    pub const POLL_EVENTS: Self = Self(CommandId::CIdPollEvents);
    pub const UNSUBSCRIBE_FROM_EVENTS: Self = Self(CommandId::CIdUnsubscribeFromEvents);

    /// Checks `id` against the allowlist.
    pub fn new(id: CommandId) -> Result<Self> {
        if is_allowed(id) {
            Ok(Self(id))
        } else {
            Err(Error::NotAllowed(canonical_name(id).to_string()))
        }
    }

    /// Looks a command up by name, with or without the `CId_` prefix, and checks it.
    pub fn from_name(name: &str) -> Result<Self> {
        let number = enums::value_of(CommandId::PROTO_NAME, name)
            .or_else(|| enums::value_of(CommandId::PROTO_NAME, &format!("CId_{name}")))
            .ok_or_else(|| Error::UnknownCommand(name.to_string()))?;
        let id =
            CommandId::try_from(number).map_err(|_| Error::UnknownCommand(name.to_string()))?;
        Self::new(id)
    }

    pub fn id(self) -> CommandId {
        self.0
    }

    pub fn name(self) -> &'static str {
        canonical_name(self.0)
    }
}

impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Command({})", self.name())
    }
}

impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONSTANTS: &[Command] = &[
        Command::REGISTER_CONNECTION,
        Command::GET_PTSL_VERSION,
        Command::HOST_READY_CHECK,
        Command::GET_TRANSPORT_STATE,
        Command::GET_SESSION_NAME,
        Command::GET_SESSION_PATH,
        Command::GET_SESSION_SAMPLE_RATE,
        Command::GET_SESSION_TIME_CODE_RATE,
        Command::GET_SESSION_START_TIME,
        Command::GET_TRACK_LIST,
        Command::GET_FILE_LOCATION,
        Command::GET_MEDIA_FILE_INFO,
        Command::SUBSCRIBE_TO_EVENTS,
        Command::POLL_EVENTS,
        Command::UNSUBSCRIBE_FROM_EVENTS,
    ];

    #[test]
    fn every_constant_is_allowed() {
        for c in CONSTANTS {
            assert!(is_allowed(c.id()), "{c} must be on the allowlist");
        }
    }

    #[test]
    fn mutating_commands_are_rejected() {
        for name in [
            "CreateSession",
            "OpenSession",
            "CloseSession",
            "SaveSession",
            "Import",
            "TogglePlayState",
            "ToggleRecordEnable",
            "SetTrackRecordEnableState",
            "SetSessionLength",
            "RenameTargetTrack",
            "CreateNewTracks",
            "ClearAllMemoryLocations",
            "CreateMemoryLocation",
            "SetRecordMode",
            "SetTransportArmed",
        ] {
            // Some names may not exist in every SDK; the point is that none is ever allowed.
            match Command::from_name(name) {
                Err(Error::NotAllowed(_)) | Err(Error::UnknownCommand(_)) => {}
                other => panic!("{name} must be rejected, got {other:?}"),
            }
        }
    }

    #[test]
    fn whole_command_enum_obeys_the_rule() {
        let mut allowed = 0;
        for (name, number) in enums::values_of(CommandId::PROTO_NAME) {
            let Ok(id) = CommandId::try_from(number) else {
                continue;
            };
            let canonical = name.strip_prefix("CId_").unwrap_or(name);
            if is_allowed(id) {
                allowed += 1;
                assert!(
                    ALLOWED_EXACT.contains(&canonical) || canonical.starts_with("Get"),
                    "{name} allowed without matching the rule"
                );
                for verb in [
                    "Set", "Create", "Delete", "Clear", "Toggle", "Rename", "Save", "Close", "Open",
                ] {
                    assert!(!canonical.starts_with(verb), "{name} looks mutating");
                }
            }
        }
        assert!(allowed >= CONSTANTS.len());
    }

    #[test]
    fn from_name_accepts_both_spellings() {
        assert_eq!(
            Command::from_name("GetTrackList").unwrap(),
            Command::GET_TRACK_LIST
        );
        assert_eq!(
            Command::from_name("CId_GetTrackList").unwrap(),
            Command::GET_TRACK_LIST
        );
        assert_eq!(
            Command::from_name("PollEvents").unwrap(),
            Command::POLL_EVENTS
        );
        assert!(matches!(
            Command::from_name("NoSuchCommand"),
            Err(Error::UnknownCommand(_))
        ));
    }
}
