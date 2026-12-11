//! End-to-end tests of [`Client`] against an in-process mock PTSL gRPC server.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio_stream::StreamExt as _;
use tokio_stream::wrappers::{ReceiverStream, TcpListenerStream};
use tonic::{Request, Response, Status};

use crate::pb::{self, CommandId, TaskStatus, ptsl_server};
use crate::types::RecState;
use crate::{Client, ClientConfig, Command, Error, EventKind, RpcMode, Version};

#[derive(Clone)]
struct MockConfig {
    /// Version reported by GetPTSLVersion.
    host: Version,
    /// Every command (HostReadyCheck included) fails with a version mismatch above this
    /// header version.
    max_client_version: Option<Version>,
    /// Only the unary RPC exists; the streaming one answers `Unimplemented`.
    no_streaming: bool,
    /// HostReadyCheck fails as an unknown command.
    no_ready_check: bool,
    /// HostReadyCheck answers `is_host_ready: false`.
    not_ready: bool,
    /// Use pre-2025.06 enum spellings in responses.
    legacy_names: bool,
    /// Old hosts answer HostReadyCheck with an empty body.
    empty_ready_body: bool,
    session_name_delay: Duration,
}

impl Default for MockConfig {
    fn default() -> Self {
        Self {
            host: Version::new(2025, 10, 0),
            max_client_version: None,
            no_streaming: false,
            no_ready_check: false,
            not_ready: false,
            legacy_names: false,
            empty_ready_body: false,
            session_name_delay: Duration::ZERO,
        }
    }
}

#[derive(Default)]
struct Log {
    /// (command, session_id, header version) of every request received.
    requests: Vec<(i32, String, Version)>,
}

struct Mock {
    cfg: MockConfig,
    log: Arc<Mutex<Log>>,
}

fn resp(command: i32, status: TaskStatus, body: &str, err: &str) -> pb::Response {
    pb::Response {
        header: Some(pb::ResponseHeader {
            command,
            status: status.into(),
            ..Default::default()
        }),
        response_body_json: body.into(),
        response_error_json: err.into(),
    }
}

impl Mock {
    async fn handle(&self, req: &pb::Request) -> pb::Response {
        let h = req.header.clone().unwrap_or_default();
        let version = Version::new(h.version, h.version_minor, h.version_revision);
        self.log
            .lock()
            .unwrap()
            .requests
            .push((h.command, h.session_id.clone(), version));
        let cmd = CommandId::try_from(h.command).ok();
        let ok = |body: &str| resp(h.command, TaskStatus::Completed, body, "");
        if self.cfg.max_client_version.is_some_and(|max| version > max) {
            return resp(
                h.command,
                TaskStatus::Failed,
                "",
                r#"{"errors":[{"command_error_type":"SDK_VersionMismatch","command_error_message":"client too new"}]}"#,
            );
        }
        let needs_session = !matches!(
            cmd,
            Some(CommandId::HostReadyCheck | CommandId::RegisterConnection)
        );
        if needs_session && h.session_id != "S1" {
            return resp(
                h.command,
                TaskStatus::Failed,
                "",
                r#"{"errors":[{"command_error_type":"PT_UnknownError","command_error_message":"not registered"}]}"#,
            );
        }
        match cmd {
            Some(CommandId::HostReadyCheck) => {
                if self.cfg.no_ready_check {
                    resp(
                        h.command,
                        TaskStatus::Failed,
                        "",
                        r#"{"errors":[{"command_error_message":"mock: unknown command"}]}"#,
                    )
                } else if self.cfg.not_ready {
                    ok(r#"{"is_host_ready":false}"#)
                } else if self.cfg.empty_ready_body {
                    ok("")
                } else {
                    ok(r#"{"is_host_ready":true}"#)
                }
            }
            Some(CommandId::RegisterConnection) => {
                let body: serde_json::Value = serde_json::from_str(&req.request_body_json).unwrap();
                assert_eq!(body["company_name"], "TakeBoard");
                ok(r#"{"session_id":"S1"}"#)
            }
            Some(CommandId::GetPtslVersion) => {
                let v = self.cfg.host;
                if v.has_minor() {
                    ok(&format!(
                        r#"{{"version":{},"version_minor":{},"version_revision":{}}}"#,
                        v.major, v.minor, v.revision
                    ))
                } else {
                    ok(&format!(r#"{{"version":{}}}"#, v.major))
                }
            }
            Some(CommandId::GetTransportState) => ok(if self.cfg.legacy_names {
                r#"{"current_setting":"TS_TransportRecording","possible_settings":["TS_TransportStopped"]}"#
            } else {
                r#"{"current_setting":"TState_TransportRecording","possible_settings":["TState_TransportStopped"]}"#
            }),
            Some(CommandId::GetSessionName) => {
                tokio::time::sleep(self.cfg.session_name_delay).await;
                ok(r#"{"session_name":"Mock"}"#)
            }
            Some(CommandId::GetTrackList) => ok(if self.cfg.legacy_names {
                r#"{"track_list":[{"name":"Vn1","type":"TT_Audio","id":"{t1}","format":"TF_Mono","track_attributes":{"is_record_enabled":true}}],"pagination_response":{"total":1}}"#
            } else {
                r#"{"track_list":[{"name":"Vn1","type":"TType_Audio","id":"{t1}","format":"TFormat_Mono","track_attributes":{"is_record_enabled":true}}],"pagination_response":{"total":1}}"#
            }),
            Some(CommandId::CIdSubscribeToEvents) => ok("{}"),
            _ => resp(
                h.command,
                TaskStatus::Failed,
                "",
                r#"{"errors":[{"command_error_message":"mock: unhandled"}]}"#,
            ),
        }
    }
}

#[tonic::async_trait]
impl ptsl_server::Ptsl for Mock {
    async fn send_grpc_request(
        &self,
        request: Request<pb::Request>,
    ) -> Result<Response<pb::Response>, Status> {
        Ok(Response::new(self.handle(request.get_ref()).await))
    }

    type SendGrpcStreamingRequestStream = ReceiverStream<Result<pb::Response, Status>>;

    async fn send_grpc_streaming_request(
        &self,
        request: Request<pb::Request>,
    ) -> Result<Response<Self::SendGrpcStreamingRequestStream>, Status> {
        if self.cfg.no_streaming {
            return Err(Status::unimplemented("mock: no streaming RPC"));
        }
        let req = request.into_inner();
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        let command = req.header.as_ref().map_or(0, |h| h.command);
        if command == i32::from(CommandId::CIdPollEvents) {
            self.log
                .lock()
                .unwrap()
                .requests
                .push((command, String::new(), Version::default()));
            tokio::spawn(async move {
                for body in [
                    r#"{"event":{"event_id":"EId_SessionOpened","event_data_json":""}}"#,
                    "",
                    r#"{"event":{"event_id":"EId_TrackRecordEnabledStateChanged","event_data_json":"{\"track_id\":\"{t1}\",\"state\":true}"}}"#,
                ] {
                    let _ = tx
                        .send(Ok(resp(command, TaskStatus::InProgress, body, "")))
                        .await;
                }
                // Keep the stream open like Pro Tools does.
                tokio::time::sleep(Duration::from_secs(30)).await;
            });
        } else {
            // Like Pro Tools: progress messages first, then the final result.
            let final_resp = self.handle(&req).await;
            tokio::spawn(async move {
                let _ = tx.send(Ok(resp(command, TaskStatus::Queued, "", ""))).await;
                let _ = tx
                    .send(Ok(resp(command, TaskStatus::InProgress, "", "")))
                    .await;
                let _ = tx.send(Ok(final_resp)).await;
            });
        }
        Ok(Response::new(ReceiverStream::new(rx)))
    }
}

async fn start(cfg: MockConfig) -> (String, Arc<Mutex<Log>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let log = Arc::new(Mutex::new(Log::default()));
    let svc = ptsl_server::PtslServer::new(Mock {
        cfg,
        log: log.clone(),
    });
    tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(svc)
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    (format!("http://{addr}"), log)
}

fn config(address: String, mode: RpcMode) -> ClientConfig {
    ClientConfig {
        address,
        rpc_mode: mode,
        timeout: Duration::from_millis(300),
        ..ClientConfig::default()
    }
}

#[tokio::test]
async fn connect_registers_and_detects_capabilities() {
    for mode in [RpcMode::Streaming, RpcMode::Unary] {
        let (addr, log) = start(MockConfig::default()).await;
        let c = Client::connect(config(addr, mode)).await.unwrap();
        assert_eq!(c.host_version(), Version::new(2025, 10, 0));
        assert!(c.capabilities().track_record_enabled_events);
        assert!(!c.capabilities().track_name_events);

        let log = log.lock().unwrap();
        let cmds: Vec<i32> = log.requests.iter().map(|r| r.0).collect();
        assert_eq!(
            cmds,
            [
                i32::from(CommandId::HostReadyCheck),
                CommandId::RegisterConnection.into(),
                CommandId::GetPtslVersion.into()
            ]
        );
        // session id goes into the header after registration.
        assert_eq!(log.requests[2].1, "S1");
    }
}

#[tokio::test]
async fn transport_state_both_spellings_and_both_rpc_modes() {
    for legacy in [false, true] {
        for mode in [RpcMode::Streaming, RpcMode::Unary] {
            let (addr, _) = start(MockConfig {
                legacy_names: legacy,
                ..Default::default()
            })
            .await;
            let c = Client::connect(config(addr, mode)).await.unwrap();
            let t = c.transport_state().await.unwrap();
            assert_eq!(
                t.rec_state(),
                RecState::Recording,
                "legacy={legacy} mode={mode:?}"
            );
            let tracks = c.track_list().await.unwrap();
            assert!(tracks[0].is_audio() && tracks[0].track_attributes.is_record_enabled);
        }
    }
}

#[tokio::test]
async fn old_host_gets_baseline_only() {
    let (addr, _) = start(MockConfig {
        host: Version::new(2023, 0, 0),
        empty_ready_body: true,
        legacy_names: true,
        ..Default::default()
    })
    .await;
    let c = Client::connect(config(addr, RpcMode::Streaming))
        .await
        .unwrap();
    assert!(c.capabilities().is_supported());
    assert!(!c.capabilities().event_system);
    assert!(matches!(c.poll_events().await, Err(Error::Unsupported(_))));
    assert!(matches!(
        c.media_file_info("x").await,
        Err(Error::Unsupported(_))
    ));
}

#[tokio::test]
async fn version_mismatch_falls_back_to_minimum_header_version() {
    let (addr, log) = start(MockConfig {
        max_client_version: Some(Version::new(2024, 0, 0)),
        ..Default::default()
    })
    .await;
    let c = Client::connect(config(addr, RpcMode::Streaming))
        .await
        .unwrap();
    assert_eq!(c.header_version(), crate::MIN_SUPPORTED_HOST);
    let log = log.lock().unwrap();
    // Refused once (on HostReadyCheck), then every request uses the minimum version.
    assert_eq!(log.requests[0].2, crate::version::SDK_VERSION);
    assert!(
        log.requests[1..]
            .iter()
            .all(|r| r.2 == crate::MIN_SUPPORTED_HOST)
    );
}

/// Like Pro Tools 2024.10: only the year from GetPTSLVersion, old enum spellings, an empty
/// HostReadyCheck body, and the newer client version refused already on HostReadyCheck.
/// The fallback must happen before registration, not only on RegisterConnection.
#[tokio::test]
async fn pre_2025_host_refusing_new_version_on_every_command_connects() {
    for no_streaming in [false, true] {
        let (addr, log) = start(MockConfig {
            host: Version::new(2024, 0, 0),
            max_client_version: Some(Version::new(2024, 0, 0)),
            empty_ready_body: true,
            legacy_names: true,
            no_streaming,
            ..Default::default()
        })
        .await;
        let c = Client::connect(config(addr, RpcMode::Streaming))
            .await
            .unwrap_or_else(|e| panic!("no_streaming={no_streaming}: {e}"));
        assert_eq!(c.header_version(), crate::MIN_SUPPORTED_HOST);
        assert_eq!(c.host_version(), Version::new(2024, 0, 0));
        let expected_rpc = if no_streaming {
            RpcMode::Unary
        } else {
            RpcMode::Streaming
        };
        assert_eq!(c.rpc_mode(), expected_rpc);
        assert!(c.capabilities().is_supported());
        assert!(!c.capabilities().event_system);

        {
            let log = log.lock().unwrap();
            let cmds: Vec<(i32, Version)> = log.requests.iter().map(|r| (r.0, r.2)).collect();
            let min = crate::MIN_SUPPORTED_HOST;
            assert_eq!(
                cmds,
                [
                    (
                        i32::from(CommandId::HostReadyCheck),
                        crate::version::SDK_VERSION
                    ),
                    (CommandId::HostReadyCheck.into(), min),
                    (CommandId::RegisterConnection.into(), min),
                    (CommandId::GetPtslVersion.into(), min),
                ],
                "no_streaming={no_streaming}"
            );
        }

        // The baseline works after the fallbacks.
        assert_eq!(
            c.transport_state().await.unwrap().rec_state(),
            RecState::Recording
        );
        let tracks = c.track_list().await.unwrap();
        assert!(tracks[0].is_audio() && tracks[0].track_attributes.is_record_enabled);
    }
}

#[tokio::test]
async fn missing_streaming_rpc_falls_back_to_unary() {
    let (addr, _) = start(MockConfig {
        no_streaming: true,
        ..Default::default()
    })
    .await;
    let c = Client::connect(config(addr, RpcMode::Streaming))
        .await
        .unwrap();
    assert_eq!(c.rpc_mode(), RpcMode::Unary);
    assert_eq!(c.header_version(), crate::version::SDK_VERSION);
    assert_eq!(
        c.transport_state().await.unwrap().rec_state(),
        RecState::Recording
    );
}

#[tokio::test]
async fn failing_host_ready_check_still_registers() {
    let (addr, log) = start(MockConfig {
        no_ready_check: true,
        ..Default::default()
    })
    .await;
    let c = Client::connect(config(addr, RpcMode::Streaming))
        .await
        .unwrap();
    assert_eq!(c.host_version(), Version::new(2025, 10, 0));
    let log = log.lock().unwrap();
    assert_eq!(log.requests[1].0, i32::from(CommandId::RegisterConnection));
}

#[tokio::test]
async fn host_not_ready_is_reported_without_registering() {
    let (addr, log) = start(MockConfig {
        not_ready: true,
        ..Default::default()
    })
    .await;
    let e = Client::connect(config(addr, RpcMode::Streaming))
        .await
        .unwrap_err();
    assert!(matches!(e, Error::HostNotReady), "{e}");
    let log = log.lock().unwrap();
    assert_eq!(log.requests.len(), 1, "only HostReadyCheck");
}

#[tokio::test]
async fn timeout_is_reported() {
    let (addr, _) = start(MockConfig {
        session_name_delay: Duration::from_secs(2),
        ..Default::default()
    })
    .await;
    let c = Client::connect(config(addr, RpcMode::Streaming))
        .await
        .unwrap();
    assert!(matches!(c.session_name().await, Err(Error::Timeout { .. })));
}

#[tokio::test]
async fn failed_command_maps_to_error() {
    let (addr, _) = start(MockConfig::default()).await;
    let c = Client::connect(config(addr, RpcMode::Streaming))
        .await
        .unwrap();
    let e = c.send(Command::GET_SESSION_PATH, "").await.unwrap_err();
    assert!(matches!(e, Error::Command { .. }), "{e}");
}

#[tokio::test]
async fn mutating_commands_never_reach_the_server() {
    let (addr, log) = start(MockConfig::default()).await;
    let c = Client::connect(config(addr, RpcMode::Streaming))
        .await
        .unwrap();
    let before = log.lock().unwrap().requests.len();
    for name in [
        "TogglePlayState",
        "CreateSession",
        "CId_SetTrackRecordEnableState",
    ] {
        assert!(Command::from_name(name).is_err(), "{name}");
    }
    assert!(Command::new(CommandId::CreateSession).is_err());
    assert_eq!(log.lock().unwrap().requests.len(), before);
    drop(c);
}

#[tokio::test]
async fn events_are_streamed() {
    let (addr, _) = start(MockConfig::default()).await;
    let c = Client::connect(config(addr, RpcMode::Streaming))
        .await
        .unwrap();
    let mut stream = c.poll_events().await.unwrap();
    c.subscribe(&[(EventKind::SessionOpened, None)])
        .await
        .unwrap();
    let e1 = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(e1.kind(), Some(EventKind::SessionOpened));
    // The empty progress message in between is skipped.
    let e2 = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(e2.kind(), Some(EventKind::TrackRecordEnabledStateChanged));
    assert_eq!(e2.data["track_id"], "{t1}");
}

#[tokio::test]
async fn connect_error_when_nothing_listens() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let e = Client::connect(config(addr, RpcMode::Streaming))
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Connect { .. }), "{e}");
}
