//! The agent loop against a fake Pro Tools ([`Host`]) and a real Audio Files folder.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent::{AgentEvent, Host, MediaInfo, Options, SessionInfo, TrackInfo};
use ptsl::types::TransportState;
use tb_core::{Display, Status, TakeRecord};
use tokio::sync::{mpsc, oneshot};
use watcher::TcRate;

struct FakeState {
    transport: &'static str,
    delay: Duration,
    session: Option<SessionInfo>,
    tracks: Vec<TrackInfo>,
    cursor_calls: u32,
}

#[derive(Clone)]
struct FakeHost(Arc<Mutex<FakeState>>);

impl FakeHost {
    fn set(&self, transport: &'static str) {
        self.0.lock().unwrap().transport = transport;
    }

    fn delay(&self, d: Duration) {
        self.0.lock().unwrap().delay = d;
    }
}

impl Host for FakeHost {
    async fn transport(&self) -> Result<TransportState, String> {
        let (name, delay) = {
            let s = self.0.lock().unwrap();
            (s.transport, s.delay)
        };
        tokio::time::sleep(delay).await;
        serde_json::from_str(&format!(r#"{{"current_setting":"{name}"}}"#))
            .map_err(|e| e.to_string())
    }

    async fn session(&self) -> Result<Option<SessionInfo>, String> {
        Ok(self.0.lock().unwrap().session.clone())
    }

    async fn tracks(&self) -> Result<Vec<TrackInfo>, String> {
        Ok(self.0.lock().unwrap().tracks.clone())
    }

    async fn quick_punch(&self) -> Result<bool, String> {
        Ok(false)
    }

    async fn cursor(&self) -> Result<Option<u64>, String> {
        self.0.lock().unwrap().cursor_calls += 1;
        Ok(None)
    }

    async fn media_info(&self, _file_name: String) -> Result<Option<MediaInfo>, String> {
        Ok(None)
    }
}

struct Harness {
    host: FakeHost,
    audio: PathBuf,
    rx: mpsc::UnboundedReceiver<AgentEvent>,
    controls: mpsc::UnboundedSender<agent::Control>,
    stop: Option<oneshot::Sender<()>>,
    run: tokio::task::JoinHandle<Vec<TakeRecord>>,
}

impl Harness {
    async fn start(test: &str, existing: &[&str]) -> Self {
        let root = std::env::temp_dir().join(format!("tb-agent-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let audio = root.join("Audio Files");
        std::fs::create_dir_all(&audio).unwrap();
        for f in existing {
            std::fs::write(audio.join(f), b"").unwrap();
        }
        let host = FakeHost(Arc::new(Mutex::new(FakeState {
            transport: "TState_TransportStopped",
            delay: Duration::ZERO,
            session: Some(SessionInfo {
                path: root.join("Test.ptx"),
                tc_rate: TcRate::integer(25),
            }),
            tracks: vec![
                TrackInfo {
                    name: "Decca".into(),
                    armed: true,
                },
                TrackInfo {
                    name: "Vla".into(),
                    armed: true,
                },
            ],
            cursor_calls: 0,
        })));
        let (tx, rx) = mpsc::unbounded_channel();
        let (stop, stopped) = oneshot::channel();
        let (controls, control_rx) = mpsc::unbounded_channel();
        let run = tokio::spawn(agent::run(
            host.clone(),
            Options {
                reference: Some("Decca".into()),
                interval: Duration::from_millis(50),
            },
            tx,
            control_rx,
            async {
                let _ = stopped.await;
            },
        ));
        Self {
            host,
            audio,
            rx,
            controls,
            stop: Some(stop),
            run,
        }
    }

    /// Waits for an event matching `f`, failing after `secs`.
    async fn wait<T>(&mut self, secs: f64, mut f: impl FnMut(&AgentEvent) -> Option<T>) -> T {
        let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(secs);
        loop {
            let ev = tokio::time::timeout_at(deadline, self.rx.recv())
                .await
                .expect("timed out waiting for an agent event")
                .expect("agent stopped");
            if let Some(v) = f(&ev) {
                return v;
            }
        }
    }

    async fn wait_display(&mut self, secs: f64, mut f: impl FnMut(&Display) -> bool) -> Display {
        self.wait(secs, |e| match e {
            AgentEvent::Display(d) if f(d) => Some(d.clone()),
            _ => None,
        })
        .await
    }

    async fn finish(mut self) -> Vec<TakeRecord> {
        let _ = self.stop.take().unwrap().send(());
        let records = self.run.await.unwrap();
        let _ = std::fs::remove_dir_all(self.audio.parent().unwrap());
        records
    }
}

fn shown_take(d: &Display) -> Option<(bool, Option<u32>)> {
    d.shown.as_ref().map(|s| (s.rec, s.take))
}

#[tokio::test]
async fn take_number_rec_and_log_from_the_folder() {
    let mut h = Harness::start("take", &["Decca_08.wav", "Vla_08.wav"]).await;
    let between = h
        .wait_display(5.0, |d| shown_take(d).is_some_and(|(_, t)| t.is_some()))
        .await;
    assert_eq!(between.shown.unwrap().next, Some(9));

    h.host.set("TState_TransportIsCued");
    tokio::time::sleep(Duration::from_millis(120)).await;
    std::fs::write(h.audio.join("Decca_09.wav"), b"").unwrap();
    std::fs::write(h.audio.join("Vla_09.wav"), b"").unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    h.host.set("TState_TransportRecording");
    let rec = h
        .wait_display(3.0, |d| {
            shown_take(d) == Some((true, Some(9))) && !d.shown.as_ref().unwrap().provisional
        })
        .await;
    assert_eq!(rec.status, Status::Ok);

    tokio::time::sleep(Duration::from_millis(400)).await;
    h.host.set("TState_TransportIsStopping");
    tokio::time::sleep(Duration::from_millis(200)).await;
    h.host.set("TState_TransportStopped");

    let record = h
        .wait(5.0, |e| match e {
            AgentEvent::Take { record, .. } => Some(record.clone()),
            _ => None,
        })
        .await;
    assert_eq!(record.take, Some(9));
    assert_eq!(record.files, vec!["Decca_09.wav", "Vla_09.wav"]);
    assert!(!record.no_file && !record.fallback);
    assert!(
        record.rec_ms >= 500,
        "REC lasted through IsStopping: {}",
        record.rec_ms
    );

    let records = h.finish().await;
    assert_eq!(records.len(), 1);
}

#[tokio::test]
async fn slow_pro_tools_dims_the_display_and_rec_never_shows_stale() {
    let mut h = Harness::start("stale", &["Decca_08.wav"]).await;
    h.host.set("TState_TransportRecording");
    h.wait_display(5.0, |d| shown_take(d).is_some_and(|(rec, _)| rec))
        .await;

    // Pro Tools stops answering (e.g. while opening a session).
    h.host.delay(Duration::from_millis(2500));
    let t = tokio::time::Instant::now();
    let dimmed = h.wait_display(2.0, |d| d.status != Status::Ok).await;
    assert_eq!(dimmed.status, Status::Dimmed);
    assert!(dimmed.shown.is_none());
    assert!(
        t.elapsed() < Duration::from_millis(600),
        "dimmed after {:?}",
        t.elapsed()
    );
    let text = h
        .wait_display(3.0, |d| matches!(d.status, Status::Message(_)))
        .await;
    assert!(text.shown.is_none());

    h.host.delay(Duration::ZERO);
    h.wait_display(5.0, |d| d.status == Status::Ok).await;
    h.finish().await;
}

#[tokio::test]
async fn is_stopping_after_a_stale_stretch_does_not_bring_rec_back() {
    let mut h = Harness::start("stopping", &["Decca_08.wav"]).await;
    h.host.set("TState_TransportRecording");
    h.wait_display(5.0, |d| shown_take(d).is_some_and(|(rec, _)| rec))
        .await;

    // Pro Tools goes silent; during the outage the recording may have ended.
    h.host.delay(Duration::from_millis(700));
    h.host.set("TState_TransportIsStopping");
    h.wait_display(2.0, |d| d.status == Status::Dimmed).await;
    h.host.delay(Duration::ZERO);

    // While IsStopping keeps coming, REC must not light up again.
    let end = tokio::time::Instant::now() + Duration::from_millis(800);
    while let Ok(Some(ev)) = tokio::time::timeout_at(end, h.rx.recv()).await {
        if let AgentEvent::Display(d) = ev {
            assert!(
                !shown_take(&d).is_some_and(|(rec, _)| rec),
                "REC shown from an unverified state: {d:?}"
            );
        }
    }
    h.host.set("TState_TransportStopped");
    h.wait_display(3.0, |d| shown_take(d).is_some_and(|(rec, _)| !rec))
        .await;
    h.finish().await;
}

#[tokio::test]
async fn shutdown_right_after_a_stop_still_logs_the_take() {
    let mut h = Harness::start("shutdown", &["Decca_08.wav"]).await;
    h.wait_display(5.0, |d| shown_take(d).is_some()).await;
    h.host.set("TState_TransportIsCued");
    tokio::time::sleep(Duration::from_millis(100)).await;
    std::fs::write(h.audio.join("Decca_09.wav"), b"").unwrap();
    h.host.set("TState_TransportRecording");
    h.wait_display(3.0, |d| shown_take(d) == Some((true, Some(9))))
        .await;
    h.host.set("TState_TransportStopped");
    h.wait_display(3.0, |d| shown_take(d).is_some_and(|(rec, _)| !rec))
        .await;
    // Ctrl+C before the settle time is over.
    let records = h.finish().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].take, Some(9));
}

#[tokio::test]
async fn no_open_session_says_so() {
    let mut h = Harness::start("nosession", &[]).await;
    h.host.0.lock().unwrap().session = None;
    // The harness opened a session; close it and expect the message.
    h.wait_display(5.0, |d| {
        d.status == Status::Message(tb_core::MSG_NO_SESSION)
    })
    .await;
    h.finish().await;
}

#[tokio::test]
async fn app_can_change_the_reference_track() {
    let mut h = Harness::start("reference", &["Decca_08.wav", "Vla_03.wav"]).await;
    h.wait(5.0, |e| match e {
        AgentEvent::Reference(Some(r)) if r == "Decca" => Some(()),
        _ => None,
    })
    .await;
    h.wait(5.0, |e| match e {
        AgentEvent::Tracks(t) if t.len() == 2 => Some(()),
        _ => None,
    })
    .await;
    h.controls
        .send(agent::Control::SetReference("Vla".into()))
        .unwrap();
    h.wait(5.0, |e| match e {
        AgentEvent::Reference(Some(r)) if r == "Vla" => Some(()),
        _ => None,
    })
    .await;
    let d = h
        .wait_display(3.0, |d| shown_take(d).is_some_and(|(_, t)| t == Some(3)))
        .await;
    assert_eq!(d.shown.unwrap().next, Some(4));
    h.finish().await;
}

#[tokio::test]
async fn cursor_is_not_asked_while_recording() {
    let mut h = Harness::start("cursor-rec", &[]).await;
    h.host.set("TState_TransportRecording");
    h.wait_display(2.0, |d| d.shown.as_ref().is_some_and(|s| s.rec))
        .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    h.host.0.lock().unwrap().cursor_calls = 0;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(
        h.host.0.lock().unwrap().cursor_calls,
        0,
        "no cursor requests during REC"
    );
    h.host.set("TState_TransportStopped");
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(
        h.host.0.lock().unwrap().cursor_calls > 0,
        "cursor asked again after REC"
    );
    h.finish().await;
}
