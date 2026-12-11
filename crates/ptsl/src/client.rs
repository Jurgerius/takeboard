use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde_json::json;
use tokio_stream::StreamExt as _;
use tonic::transport::{Channel, Endpoint};
use tracing::{debug, warn};

use crate::command::Command;
use crate::enums::EnumValue;
use crate::error::{CommandError, Error, Result, parse_error_json};
use crate::events::{Event, EventKind, EventStream};
use crate::pb::{self, TaskStatus, ptsl_client::PtslClient};
use crate::types;
use crate::version::{HostCapabilities, MIN_SUPPORTED_HOST, SDK_VERSION, Version};

/// Which gRPC method carries regular commands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RpcMode {
    /// `SendGrpcStreamingRequest`, read until a final status. What the C++ SDK client does.
    #[default]
    Streaming,
    /// `SendGrpcRequest`, single response.
    Unary,
}

#[derive(Clone, Debug)]
pub struct ClientConfig {
    /// PTSL listens only on localhost.
    pub address: String,
    pub company_name: String,
    pub application_name: String,
    /// Per-command timeout (does not apply to `PollEvents`).
    pub timeout: Duration,
    pub connect_timeout: Duration,
    pub rpc_mode: RpcMode,
    /// Client API version sent in request headers.
    pub header_version: Version,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            address: "http://localhost:31416".into(),
            company_name: "TakeBoard".into(),
            application_name: "TakeBoard".into(),
            timeout: Duration::from_secs(5),
            connect_timeout: Duration::from_secs(2),
            rpc_mode: RpcMode::default(),
            header_version: SDK_VERSION,
        }
    }
}

/// Successful command result.
#[derive(Clone, Debug)]
pub struct Reply {
    pub command: Command,
    pub status: EnumValue<TaskStatus>,
    pub body_json: String,
    /// Entries of `response_error_json` on a completed command (warnings / info).
    pub warnings: Vec<CommandError>,
    /// Wall-clock time of the whole call.
    pub elapsed: Duration,
    /// Number of gRPC messages received (streaming mode).
    pub messages: usize,
}

/// Connected, registered PTSL client. Cheap to clone; clones share the connection.
#[derive(Clone)]
pub struct Client {
    grpc: PtslClient<Channel>,
    config: ClientConfig,
    session_id: String,
    header_version: Version,
    host_version: Version,
    capabilities: HostCapabilities,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("address", &self.config.address)
            .field("host_version", &self.host_version)
            .field("header_version", &self.header_version)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// Connects, checks that Pro Tools is ready, runs `RegisterConnection` and
    /// `GetPTSLVersion`, and derives [`HostCapabilities`].
    pub async fn connect(config: ClientConfig) -> Result<Self> {
        let endpoint = Endpoint::from_shared(config.address.clone())
            .map_err(|_| Error::InvalidAddress(config.address.clone()))?
            .connect_timeout(config.connect_timeout)
            .tcp_nodelay(true);
        let channel = endpoint.connect().await.map_err(|source| Error::Connect {
            addr: config.address.clone(),
            source,
        })?;

        let mut client = Self {
            grpc: PtslClient::new(channel),
            header_version: config.header_version,
            config,
            session_id: String::new(),
            host_version: Version::default(),
            capabilities: HostCapabilities::from_version(Version::default()),
        };

        // Older hosts may refuse this client's header version (on any command, HostReadyCheck
        // included) or may not offer the streaming RPC. Each fallback changes the state its
        // own condition checks, so it is taken at most once and the loop ends.
        loop {
            match client.handshake().await {
                Ok(()) => break,
                Err(e)
                    if e.is_version_mismatch() && client.header_version != MIN_SUPPORTED_HOST =>
                {
                    warn!(
                        "host rejected client version {}, retrying with {}",
                        client.header_version, MIN_SUPPORTED_HOST
                    );
                    client.header_version = MIN_SUPPORTED_HOST;
                }
                Err(e) if e.is_unimplemented() && client.config.rpc_mode == RpcMode::Streaming => {
                    warn!("host has no streaming RPC ({e}), retrying with unary RPC");
                    client.config.rpc_mode = RpcMode::Unary;
                }
                Err(e) => return Err(e),
            }
        }

        let v: types::PtslVersion = client.send_typed(Command::GET_PTSL_VERSION, "").await?;
        client.host_version = v.to_version();
        client.capabilities = HostCapabilities::from_version(client.host_version);
        if !client.capabilities.is_supported() {
            return Err(Error::UnsupportedHost(client.host_version));
        }
        debug!(
            host = %client.host_version,
            header = %client.header_version,
            rpc = ?client.config.rpc_mode,
            "PTSL connected"
        );
        Ok(client)
    }

    /// `HostReadyCheck`, then `RegisterConnection`.
    ///
    /// A host that answers "not ready" stops here. A host whose `HostReadyCheck` fails with
    /// a command error other than a version mismatch (it may not know or not answer it
    /// before registration) still gets `RegisterConnection`, which then decides.
    async fn handshake(&mut self) -> Result<()> {
        match self.host_ready().await {
            Ok(true) => {}
            Ok(false) => return Err(Error::HostNotReady),
            Err(e @ Error::Command { .. }) if !e.is_version_mismatch() => {
                debug!("HostReadyCheck: {e}; trying RegisterConnection anyway");
            }
            Err(e) => return Err(e),
        }
        self.register().await
    }

    /// `HostReadyCheck`. Old hosts answer with an empty body: then a completed status
    /// means ready (same as the C++ SDK client). A failed command is returned as an error,
    /// not as "not ready", so that its reason (e.g. a version mismatch) is not lost.
    pub async fn host_ready(&self) -> Result<bool> {
        let r = self.send(Command::HOST_READY_CHECK, "").await?;
        if r.body_json.trim().is_empty() {
            return Ok(true);
        }
        Ok(parse::<types::HostReadyCheck>(r.command, &r.body_json)?.is_host_ready)
    }

    async fn register(&mut self) -> Result<()> {
        let body = json!({
            "company_name": self.config.company_name,
            "application_name": self.config.application_name,
        });
        let r: types::RegisterConnection = self
            .send_typed(Command::REGISTER_CONNECTION, &body.to_string())
            .await?;
        if r.session_id.is_empty() {
            return Err(Error::NoResponse {
                command: "RegisterConnection (empty session_id)".into(),
            });
        }
        self.session_id = r.session_id;
        Ok(())
    }

    pub fn host_version(&self) -> Version {
        self.host_version
    }

    pub fn capabilities(&self) -> HostCapabilities {
        self.capabilities
    }

    /// Client API version actually used in headers (after a possible fallback).
    pub fn header_version(&self) -> Version {
        self.header_version
    }

    /// RPC actually used for commands (after a possible fallback to unary).
    pub fn rpc_mode(&self) -> RpcMode {
        self.config.rpc_mode
    }

    pub fn config(&self) -> &ClientConfig {
        &self.config
    }

    fn request(&self, command: Command, body_json: &str) -> pb::Request {
        pb::Request {
            header: Some(pb::RequestHeader {
                task_id: String::new(),
                command: command.id().into(),
                version: self.header_version.major,
                session_id: self.session_id.clone(),
                version_minor: self.header_version.minor,
                version_revision: self.header_version.revision,
                versioned_request_header_json: String::new(),
            }),
            request_body_json: body_json.to_string(),
        }
    }

    /// Sends an allowlisted command and waits for its final status (with timeout).
    pub async fn send(&self, command: Command, body_json: &str) -> Result<Reply> {
        let start = Instant::now();
        let request = self.request(command, body_json);
        let timeout = self.config.timeout;
        let mut reply = tokio::time::timeout(timeout, self.exchange(command, request))
            .await
            .map_err(|_| Error::Timeout {
                command: command.name().into(),
                timeout,
            })??;
        reply.elapsed = start.elapsed();
        Ok(reply)
    }

    /// [`Client::send`] and parse the response body.
    pub async fn send_typed<T: DeserializeOwned>(
        &self,
        command: Command,
        body_json: &str,
    ) -> Result<T> {
        let reply = self.send(command, body_json).await?;
        parse(command, &reply.body_json)
    }

    async fn exchange(&self, command: Command, request: pb::Request) -> Result<Reply> {
        let mut grpc = self.grpc.clone();
        match self.config.rpc_mode {
            RpcMode::Unary => {
                let resp = grpc.send_grpc_request(request).await?.into_inner();
                finish(command, resp, 1)
            }
            RpcMode::Streaming => {
                let mut stream = grpc
                    .send_grpc_streaming_request(request)
                    .await?
                    .into_inner();
                let mut last = None;
                let mut messages = 0;
                while let Some(resp) = stream.message().await? {
                    messages += 1;
                    let status = resp.header.as_ref().map_or(0, |h| h.status);
                    last = Some(resp);
                    if is_final(status) {
                        break;
                    }
                }
                let resp = last.ok_or_else(|| Error::NoResponse {
                    command: command.name().into(),
                })?;
                finish(command, resp, messages)
            }
        }
    }

    // ---- typed helpers -------------------------------------------------------------

    pub async fn transport_state(&self) -> Result<types::TransportState> {
        self.send_typed(Command::GET_TRANSPORT_STATE, "").await
    }

    pub async fn record_mode(&self) -> Result<types::RecordMode> {
        self.send_typed(Command::GET_RECORD_MODE, "").await
    }

    /// Edit cursor / selection in samples. Hosts from 2025.06 take `location_type`, older
    /// ones the now deprecated `time_scale`.
    pub async fn timeline_selection(&self) -> Result<types::TimelineSelection> {
        let body = if self.host_version >= Version::new(2025, 6, 0) {
            json!({ "location_type": "TLType_Samples" })
        } else {
            json!({ "time_scale": "Samples" })
        };
        self.send_typed(Command::GET_TIMELINE_SELECTION, &body.to_string())
            .await
    }

    pub async fn session_name(&self) -> Result<types::SessionName> {
        self.send_typed(Command::GET_SESSION_NAME, "").await
    }

    pub async fn session_path(&self) -> Result<types::SessionPath> {
        self.send_typed(Command::GET_SESSION_PATH, "").await
    }

    pub async fn session_sample_rate(&self) -> Result<types::SessionSampleRate> {
        self.send_typed(Command::GET_SESSION_SAMPLE_RATE, "").await
    }

    pub async fn session_timecode_rate(&self) -> Result<types::SessionTimeCodeRate> {
        self.send_typed(Command::GET_SESSION_TIME_CODE_RATE, "")
            .await
    }

    pub async fn session_start_time(&self) -> Result<types::SessionStartTime> {
        self.send_typed(Command::GET_SESSION_START_TIME, "").await
    }

    /// All tracks (`GetTrackList` with the `All` filter), following pagination if needed.
    pub async fn track_list(&self) -> Result<Vec<types::Track>> {
        const PAGE: i32 = 1000;
        let mut tracks = Vec::new();
        loop {
            let mut body = json!({
                "page_limit": PAGE,
                "track_filter_list": [{ "filter": "All", "is_inverted": false }],
            });
            // Only send pagination when needed: old hosts may not know the field.
            if !tracks.is_empty() {
                body["pagination_request"] = json!({ "limit": PAGE, "offset": tracks.len() });
            }
            let page: types::TrackList = self
                .send_typed(Command::GET_TRACK_LIST, &body.to_string())
                .await?;
            let got = page.track_list.len();
            tracks.extend(page.track_list);
            let total = page.pagination_response.map_or(0, |p| p.total) as usize;
            if got == 0 || tracks.len() >= total {
                return Ok(tracks);
            }
        }
    }

    /// Audio files known to the session (`GetFileLocation` with `Audio_Files`).
    pub async fn audio_file_locations(&self) -> Result<Vec<types::FileLocation>> {
        const PAGE: i32 = 1000;
        let mut files = Vec::new();
        loop {
            let mut body = json!({ "page_limit": PAGE, "file_filters": ["Audio_Files"] });
            if !files.is_empty() {
                body["pagination_request"] = json!({ "limit": PAGE, "offset": files.len() });
            }
            let page: types::FileLocations = self
                .send_typed(Command::GET_FILE_LOCATION, &body.to_string())
                .await?;
            let got = page.file_locations.len();
            files.extend(page.file_locations);
            let total = page.pagination_response.map_or(0, |p| p.total) as usize;
            if got == 0 || files.len() >= total {
                return Ok(files);
            }
        }
    }

    /// `GetMediaFileInfo` (2025.06+).
    pub async fn media_file_info(&self, file_id: &str) -> Result<types::MediaFileInfo> {
        if !self.capabilities.media_file_info {
            return Err(Error::Unsupported("GetMediaFileInfo"));
        }
        let body = json!({ "file_id": file_id });
        self.send_typed(Command::GET_MEDIA_FILE_INFO, &body.to_string())
            .await
    }

    fn check_event_support(&self, kinds: &[(EventKind, Option<String>)]) -> Result<()> {
        let c = self.capabilities;
        if !c.event_system {
            return Err(Error::Unsupported("the PTSL event system"));
        }
        for (kind, _) in kinds {
            let ok = match kind {
                EventKind::SessionOpened | EventKind::SessionClosed => c.session_events,
                EventKind::TrackRecordEnabledStateChanged => c.track_record_enabled_events,
                EventKind::TrackNameChanged => c.track_name_events,
                EventKind::TrackDeleted => c.track_deleted_events,
            };
            if !ok {
                return Err(Error::Unsupported(kind.proto_name()));
            }
        }
        Ok(())
    }

    fn events_body(kinds: &[(EventKind, Option<String>)]) -> String {
        let events: Vec<_> = kinds
            .iter()
            .map(|(kind, track_id)| {
                let data = match track_id {
                    Some(id) => json!({ "track_id": id }).to_string(),
                    None => String::new(),
                };
                json!({ "event_id": kind.proto_name(), "event_data_json": data })
            })
            .collect();
        json!({ "events": events }).to_string()
    }

    /// `SubscribeToEvents`. Track events need a track id.
    pub async fn subscribe(&self, kinds: &[(EventKind, Option<String>)]) -> Result<Reply> {
        self.check_event_support(kinds)?;
        self.send(Command::SUBSCRIBE_TO_EVENTS, &Self::events_body(kinds))
            .await
    }

    pub async fn unsubscribe(&self, kinds: &[(EventKind, Option<String>)]) -> Result<Reply> {
        self.check_event_support(kinds)?;
        self.send(Command::UNSUBSCRIBE_FROM_EVENTS, &Self::events_body(kinds))
            .await
    }

    /// Starts `PollEvents` (streaming, no timeout once open).
    pub async fn poll_events(&self) -> Result<EventStream> {
        if !self.capabilities.event_system {
            return Err(Error::Unsupported("PollEvents"));
        }
        let command = Command::POLL_EVENTS;
        let request = self.request(command, "");
        let mut grpc = self.grpc.clone();
        let timeout = self.config.timeout;
        let stream = tokio::time::timeout(timeout, grpc.send_grpc_streaming_request(request))
            .await
            .map_err(|_| Error::Timeout {
                command: command.name().into(),
                timeout,
            })??
            .into_inner();
        let inner = stream.filter_map(move |item| match item {
            Err(status) => Some(Err(Error::Grpc(status))),
            Ok(resp) => {
                let status = resp.header.as_ref().map_or(0, |h| h.status);
                if is_final(status) && !is_completed(status) {
                    // `finish` turns any non-completed final status into an error.
                    return finish(command, resp, 1).err().map(Err);
                }
                Event::from_poll_body(&resp.response_body_json).map(Ok)
            }
        });
        Ok(EventStream {
            inner: Box::pin(inner),
        })
    }
}

fn parse<T: DeserializeOwned>(command: Command, body: &str) -> Result<T> {
    let body = if body.trim().is_empty() { "{}" } else { body };
    serde_json::from_str(body).map_err(|source| Error::Json {
        command: command.name().into(),
        source,
    })
}

fn is_completed(status: i32) -> bool {
    status == i32::from(TaskStatus::Completed)
}

/// Queued / Pending / InProgress are intermediate; everything else ends the command.
fn is_final(status: i32) -> bool {
    !matches!(
        TaskStatus::try_from(status),
        Ok(TaskStatus::Queued | TaskStatus::Pending | TaskStatus::InProgress)
    )
}

fn finish(command: Command, resp: pb::Response, messages: usize) -> Result<Reply> {
    let header = resp.header.unwrap_or_default();
    let status = EnumValue::<TaskStatus>::from_i32(header.status);
    let errors = parse_error_json(&resp.response_error_json);
    if status.is(TaskStatus::Completed) {
        Ok(Reply {
            command,
            status,
            body_json: resp.response_body_json,
            warnings: errors,
            elapsed: Duration::ZERO,
            messages,
        })
    } else {
        Err(Error::Command {
            command: command.name().into(),
            status: status.to_string(),
            errors,
            raw_error_json: resp.response_error_json,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(status: TaskStatus, body: &str, err: &str) -> pb::Response {
        pb::Response {
            header: Some(pb::ResponseHeader {
                status: status.into(),
                ..Default::default()
            }),
            response_body_json: body.into(),
            response_error_json: err.into(),
        }
    }

    #[test]
    fn completed_is_ok_and_keeps_warnings() {
        let r = finish(
            Command::GET_SESSION_NAME,
            response(TaskStatus::Completed, r#"{"session_name":"A"}"#, r#"{"errors":[{"command_error_type":"PT_Info","command_error_message":"note","is_warning":true}]}"#),
            1,
        )
        .unwrap();
        assert_eq!(r.warnings.len(), 1);
    }

    #[test]
    fn failed_statuses_map_to_errors() {
        for s in [
            TaskStatus::Failed,
            TaskStatus::FailedWithBadErrorResponse,
            TaskStatus::CompletedWithBadResponse,
            TaskStatus::WaitingForUserInput,
        ] {
            let e = finish(
                Command::GET_SESSION_NAME,
                response(s, "", r#"{"errors":[{"command_error_type":"PT_NoOpenedSession","command_error_message":"no session"}]}"#),
                1,
            )
            .unwrap_err();
            assert!(matches!(e, Error::Command { .. }), "{s:?}");
        }
    }

    #[test]
    fn intermediate_statuses_are_not_final() {
        assert!(!is_final(TaskStatus::Queued.into()));
        assert!(!is_final(TaskStatus::InProgress.into()));
        assert!(is_final(TaskStatus::Completed.into()));
        assert!(is_final(TaskStatus::Failed.into()));
        assert!(is_final(99));
    }

    #[test]
    fn events_body_shape() {
        let body = Client::events_body(&[
            (EventKind::SessionOpened, None),
            (
                EventKind::TrackRecordEnabledStateChanged,
                Some("{1}".into()),
            ),
        ]);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["events"][0]["event_id"], "EId_SessionOpened");
        assert_eq!(v["events"][0]["event_data_json"], "");
        assert_eq!(v["events"][1]["event_data_json"], r#"{"track_id":"{1}"}"#);
    }
}
