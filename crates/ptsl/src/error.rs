use std::fmt;
use std::time::Duration;

use serde::Deserialize;

use crate::enums::EnumValue;
use crate::pb;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("command {0} is not on the read-only allowlist")]
    NotAllowed(String),
    #[error("unknown PTSL command {0}")]
    UnknownCommand(String),
    #[error("cannot connect to PTSL at {addr}: {source}. Is Pro Tools running?")]
    Connect {
        addr: String,
        #[source]
        source: tonic::transport::Error,
    },
    #[error("invalid PTSL address {0}")]
    InvalidAddress(String),
    #[error("gRPC error: {0}")]
    Grpc(#[from] tonic::Status),
    #[error("{command} timed out after {timeout:?}")]
    Timeout { command: String, timeout: Duration },
    #[error("{command} failed with status {status}: {}", ErrorList(.errors))]
    Command {
        command: String,
        status: String,
        errors: Vec<CommandError>,
        raw_error_json: String,
    },
    #[error("{command}: no response from Pro Tools")]
    NoResponse { command: String },
    #[error("{command}: cannot parse response JSON: {source}")]
    Json {
        command: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("Pro Tools is not ready for PTSL commands yet")]
    HostNotReady,
    #[error("Pro Tools {0} is older than the minimum supported 2023.03")]
    UnsupportedHost(crate::Version),
    #[error("{0} is not supported by this Pro Tools version")]
    Unsupported(&'static str),
}

impl Error {
    /// `true` for `CEType_SDK_VersionMismatch` command errors.
    pub fn is_version_mismatch(&self) -> bool {
        match self {
            Self::Command { errors, .. } => errors.iter().any(|e| {
                e.command_error_type
                    .is(pb::CommandErrorType::SdkVersionMismatch)
            }),
            _ => false,
        }
    }

    /// `true` when the host does not offer the gRPC method (`Unimplemented`).
    pub fn is_unimplemented(&self) -> bool {
        matches!(self, Self::Grpc(s) if s.code() == tonic::Code::Unimplemented)
    }

    /// `true` when Pro Tools has no session open (`PT_NoOpenedSession`, seen on 2025.06 for
    /// `GetSessionPath` and `GetSessionName`).
    pub fn is_no_open_session(&self) -> bool {
        match self {
            Self::Command { errors, .. } => errors.iter().any(|e| {
                e.command_error_type
                    .is(pb::CommandErrorType::PtNoOpenedSession)
            }),
            _ => false,
        }
    }
}

/// One entry of `response_error_json`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CommandError {
    pub command_error_type: EnumValue<pb::CommandErrorType>,
    pub command_error_message: String,
    pub is_warning: bool,
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = if self.is_warning { "warning" } else { "error" };
        write!(
            f,
            "{kind} {}: {}",
            self.command_error_type, self.command_error_message
        )
    }
}

/// Parses `response_error_json` leniently: `{"errors": [...]}`, a single error object, or
/// anything else (kept as a message).
pub(crate) fn parse_error_json(json: &str) -> Vec<CommandError> {
    if json.trim().is_empty() {
        return Vec::new();
    }
    #[derive(Deserialize)]
    struct List {
        errors: Vec<CommandError>,
    }
    if let Ok(l) = serde_json::from_str::<List>(json) {
        return l.errors;
    }
    if let Ok(e) = serde_json::from_str::<CommandError>(json)
        && !e.command_error_message.is_empty()
    {
        return vec![e];
    }
    vec![CommandError {
        command_error_message: json.trim().to_string(),
        ..Default::default()
    }]
}

struct ErrorList<'a>(&'a [CommandError]);

impl fmt::Display for ErrorList<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return f.write_str("no error details");
        }
        for (i, e) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str("; ")?;
            }
            write!(f, "{e}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_error_list_with_old_and_new_names() {
        let old = r#"{"errors":[{"command_error_type":"SDK_VersionMismatch","command_error_message":"x"}]}"#;
        let new = r#"{"errors":[{"command_error_type":"CEType_SDK_VersionMismatch","command_error_message":"x","is_warning":false}]}"#;
        for json in [old, new] {
            let e = parse_error_json(json);
            assert_eq!(e.len(), 1);
            assert!(
                e[0].command_error_type
                    .is(pb::CommandErrorType::SdkVersionMismatch)
            );
        }
    }

    #[test]
    fn no_open_session_with_old_and_new_names() {
        for t in ["PT_NoOpenedSession", "CEType_PT_NoOpenedSession"] {
            let e = Error::Command {
                command: "GetSessionPath".into(),
                status: "TStatus_Failed".into(),
                errors: parse_error_json(&format!(
                    r#"{{"errors":[{{"command_error_type":"{t}","command_error_message":"There is no open session."}}]}}"#
                )),
                raw_error_json: String::new(),
            };
            assert!(e.is_no_open_session(), "{t}");
            assert!(!e.is_version_mismatch());
        }
    }

    #[test]
    fn unimplemented_is_only_the_grpc_code() {
        assert!(Error::Grpc(tonic::Status::unimplemented("x")).is_unimplemented());
        assert!(!Error::Grpc(tonic::Status::unavailable("x")).is_unimplemented());
        assert!(!Error::HostNotReady.is_unimplemented());
    }

    #[test]
    fn parses_single_error_and_garbage() {
        let e = parse_error_json(
            r#"{"command_error_type":"PT_Info","command_error_message":"hi","is_warning":true}"#,
        );
        assert!(e[0].is_warning);
        let e = parse_error_json("boom");
        assert_eq!(e[0].command_error_message, "boom");
        assert!(parse_error_json("").is_empty());
    }
}
