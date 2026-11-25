//! Read-only client for the Pro Tools Scripting Library (PTSL).
//!
//! Safety rules enforced here (see `CLAUDE.md`):
//! - Only commands on the allowlist in [`command`] can be sent. The generated gRPC stub is
//!   private to this crate, so the allowlist cannot be bypassed from other crates.
//! - JSON responses accept both the pre-2025.06 and the current enum spellings
//!   (e.g. `TS_TransportRecording` and `TState_TransportRecording`) and ignore unknown fields
//!   and values.

mod client;
pub mod command;
pub mod enums;
mod error;
pub mod events;
pub mod types;
mod version;

/// Code generated from `proto/PTSL.proto`. Private: use [`Client`].
#[allow(clippy::all, clippy::pedantic, dead_code)]
pub(crate) mod pb {
    tonic::include_proto!("ptsl");
}

pub use client::{Client, ClientConfig, Reply, RpcMode};
pub use command::{Command, is_allowed};
pub use enums::EnumValue;
pub use error::{CommandError, Error, Result};
pub use events::{Event, EventKind, EventStream};
pub use version::{HostCapabilities, MIN_SUPPORTED_HOST, Version};

/// Selected generated enums, re-exported for typed responses.
pub mod proto {
    pub use crate::pb::{
        CommandErrorType, CommandId, EventId, SampleRate, SessionTimeCodeRate, TaskStatus,
        TrackFormat, TrackType, TransportState,
    };
}

#[cfg(test)]
mod mock_tests;
