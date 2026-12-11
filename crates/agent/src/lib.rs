//! The agent runs next to Pro Tools. It polls the transport, the session and the tracks,
//! watches the Audio Files folder and feeds everything into [`tb_core::Core`], which decides
//! what the display shows and which takes go into the log.
//!
//! Only read-only PTSL commands are used (see `ptsl::command`). Slow PTSL answers never block
//! file events: the transport and the slower questions run in their own tasks.

pub mod host;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ptsl::types::{RecState, TransportState};
use tb_core::{Core, Display, ExistingFile, FileHeader, Ms, Rec, STALE_AFTER_MS, TakeRecord};
use tokio::sync::mpsc;
use watcher::{FileEvent, FolderWatcher, TcRate, bwf, watch};

pub use host::{Host, MediaInfo, PtslHost, SessionInfo, TrackInfo};

/// How often the display state is evaluated (staleness is noticed within this time).
const DISPLAY_TICK: Duration = Duration::from_millis(50);
/// Session, track list and record mode are asked once a second (bible: fallback polling).
const SLOW_POLL: Duration = Duration::from_secs(1);
/// The edit cursor is asked four times a second (PTSL has no playhead position or event).
const CURSOR_POLL: Duration = Duration::from_millis(250);

#[derive(Clone, Debug)]
pub struct Options {
    /// Reference track forced for every session (`tb-agent --ref`). `None`: the first armed
    /// track, until [`Control::SetReference`] chooses another.
    pub reference: Option<String>,
    /// Transport poll interval.
    pub interval: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            reference: None,
            interval: Duration::from_millis(100),
        }
    }
}

/// Requests from the app to the running agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Control {
    /// Reference track for the next take (a take in progress keeps its own).
    SetReference(String),
}

/// What the agent reports. The terminal tool prints these; later the app and the iPad
/// server will show them.
#[derive(Clone, Debug, PartialEq)]
pub enum AgentEvent {
    /// The display changed.
    Display(Display),
    /// A take was finalized and goes into the log.
    Take { record: TakeRecord, tc_rate: TcRate },
    /// A session was opened (its Audio Files folder and TC rate) or closed (`None`).
    Session(Option<(PathBuf, TcRate)>),
    /// Audio tracks of the session in session order (sent when they change).
    Tracks(Vec<TrackInfo>),
    /// The reference track changed (chosen automatically or by the app).
    Reference(Option<String>),
    /// The edit cursor moved (timeline position in samples).
    Cursor(Option<u64>),
    /// Playback (not recording) started or stopped, from a valid transport answer.
    Playing(bool),
    /// Something worth a line in the terminal (folder watching, `GetMediaFileInfo` check).
    Note(String),
    /// A take file was removed from Audio Files (e.g. Undo after recording).
    FileRemoved(String),
    /// Sent on every display tick: the agent is alive and its display is current. A
    /// receiver that stops getting it must treat the display as unverified (rule 1). It
    /// carries the tick time: one that arrives late (receiver stuck) proves nothing.
    Heartbeat(std::time::Instant),
}

enum Msg {
    Transport(Ms, Result<TransportState, String>),
    Session(Result<Option<SessionInfo>, String>),
    Tracks(Vec<TrackInfo>),
    QuickPunch(bool),
}

pub fn now_ms() -> Ms {
    ms_of(SystemTime::now())
}

fn ms_of(t: SystemTime) -> Ms {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as Ms)
}

fn birth_ms(path: &Path) -> Option<Ms> {
    std::fs::metadata(path)
        .and_then(|m| m.created())
        .ok()
        .map(ms_of)
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn header_of(path: &Path) -> Option<FileHeader> {
    let info = bwf::read(path).ok()?;
    Some(FileHeader {
        time_reference: info.time_reference,
        sample_rate: info.sample_rate,
        frames: info.frames,
        finalized: info.header_finalized,
    })
}

/// A recurring problem (polled many times a second), logged once and again only when its
/// text changes, so that the log shows why the display is dimmed without flooding it.
#[derive(Default)]
struct Issue(Option<String>);

impl Issue {
    fn report(&mut self, what: &str, msg: String) {
        if self.0.as_deref() != Some(msg.as_str()) {
            tracing::warn!("{what}: {msg}");
            self.0 = Some(msg);
        }
    }

    fn clear(&mut self, what: &str) {
        if self.0.take().is_some() {
            tracing::info!("{what}: OK again");
        }
    }
}

fn spawn_transport<H: Host>(host: H, interval: Duration, tx: mpsc::UnboundedSender<Msg>) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let r = host.transport().await;
            // The answer's time is when it arrived; the core judges its age from that.
            if tx.send(Msg::Transport(now_ms(), r)).is_err() {
                break;
            }
        }
    });
}

/// While recording (or while REC is not verified) the cursor is not asked: the display shows
/// the take being recorded, and Pro Tools gets fewer requests while it records.
fn spawn_cursor<H: Host>(
    host: H,
    events: mpsc::UnboundedSender<AgentEvent>,
    recording: tokio::sync::watch::Receiver<bool>,
) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(CURSOR_POLL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last: Option<Option<u64>> = None;
        loop {
            ticker.tick().await;
            if *recording.borrow() {
                continue;
            }
            let pos = host.cursor().await.unwrap_or(None);
            if last != Some(pos) {
                if events.send(AgentEvent::Cursor(pos)).is_err() {
                    break;
                }
                last = Some(pos);
            }
        }
    });
}

fn spawn_slow<H: Host>(host: H, tx: mpsc::UnboundedSender<Msg>) {
    tokio::spawn(async move {
        let mut session_issue = Issue::default();
        let mut tracks_issue = Issue::default();
        let mut ticker = tokio::time::interval(SLOW_POLL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let session = host.session().await;
            match &session {
                Ok(_) => session_issue.clear("GetSessionPath"),
                Err(e) => session_issue.report("GetSessionPath", e.clone()),
            }
            let open = matches!(session, Ok(Some(_)));
            if tx.send(Msg::Session(session)).is_err() {
                break;
            }
            if !open {
                continue;
            }
            match host.tracks().await {
                Ok(t) => {
                    tracks_issue.clear("GetTrackList");
                    let _ = tx.send(Msg::Tracks(t));
                }
                Err(e) => tracks_issue.report("GetTrackList", e),
            }
            if let Ok(q) = host.quick_punch().await {
                let _ = tx.send(Msg::QuickPunch(q));
            }
        }
    });
}

async fn next_file_event(fw: &mut Option<FolderWatcher>) -> Option<Result<FileEvent, String>> {
    match fw.as_mut() {
        Some(w) => w.next().await.map(|r| r.map_err(|e| e.to_string())),
        None => std::future::pending().await,
    }
}

/// Runs until `shutdown` completes. Returns the take log of this run.
pub async fn run<H: Host>(
    host: H,
    options: Options,
    events: mpsc::UnboundedSender<AgentEvent>,
    mut controls: mpsc::UnboundedReceiver<Control>,
    shutdown: impl Future<Output = ()>,
) -> Vec<TakeRecord> {
    let mut core = Core::new(now_ms());
    core.set_reference(options.reference.clone());
    let (tx, mut rx) = mpsc::unbounded_channel();
    spawn_transport(host.clone(), options.interval, tx.clone());
    spawn_slow(host.clone(), tx);
    let (recording_tx, recording_rx) = tokio::sync::watch::channel(false);
    spawn_cursor(host.clone(), events.clone(), recording_rx);

    let mut prev_rec = RecState::Unknown;
    let mut last_ok: Option<Ms> = None;
    let mut playing = false;
    let mut transport_issue = Issue::default();
    // `None` until the first answer: "no session" must be reported too, not only changes.
    let mut session: Option<Option<SessionInfo>> = None;
    let mut audio_dir: Option<PathBuf> = None;
    let mut fw: Option<FolderWatcher> = None;
    let mut last_display: Option<Display> = None;
    let mut last_tracks: Option<Vec<TrackInfo>> = None;
    let mut last_reference: Option<String> = None;
    let mut tick = tokio::time::interval(DISPLAY_TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            () = &mut shutdown => break,

            Some(c) = controls.recv() => match c {
                Control::SetReference(r) => core.set_reference(Some(r)),
            },

            Some(msg) = rx.recv() => match msg {
                Msg::Transport(at, Ok(state)) => {
                    // After a stale stretch the previous state is not verified any more, so
                    // IsStopping must not bring REC back.
                    if last_ok.is_none_or(|t| at - t > STALE_AFTER_MS) {
                        prev_rec = RecState::Unknown;
                    }
                    last_ok = Some(at);
                    if state.rec_state() == RecState::Unknown {
                        transport_issue.report(
                            "GetTransportState",
                            format!("unknown transport state {}", state.current_setting),
                        );
                    } else {
                        transport_issue.clear("GetTransportState");
                    }
                    let rec = state.rec_state_after(prev_rec);
                    prev_rec = rec;
                    let rec = match rec {
                        RecState::Recording => Rec::Recording,
                        RecState::NotRecording => Rec::NotRecording,
                        RecState::Unknown => Rec::Unknown,
                    };
                    recording_tx.send_if_modified(|r| {
                        let now = rec != Rec::NotRecording;
                        std::mem::replace(r, now) != now
                    });
                    core.transport(at, rec, state.is_stopped());
                    if state.is_playing() != playing {
                        playing = state.is_playing();
                        let _ = events.send(AgentEvent::Playing(playing));
                    }
                }
                Msg::Transport(at, Err(e)) => {
                    // A failed query proves the state is unverified: dim at once. The next
                    // answer starts from an unknown state (IsStopping keeps nothing).
                    prev_rec = RecState::Unknown;
                    core.transport_error(at);
                    transport_issue.report("GetTransportState", e);
                }
                Msg::Session(Ok(s)) if session.as_ref() != Some(&s) => {
                    fw = None;
                    audio_dir = None;
                    match &s {
                        Some(info) => tracing::info!(
                            "session {} ({} fps), Audio Files: {}",
                            info.path.display(),
                            info.tc_rate.fps,
                            info.audio_dir().display()
                        ),
                        None => tracing::info!("no session open"),
                    }
                    match &s {
                        Some(info) => {
                            // A new session starts with the forced or automatic reference;
                            // the app then sends the one saved with the session.
                            core.set_reference(options.reference.clone());
                            last_tracks = None;
                            // Announce the reference again for the new session, even if it
                            // is the same name (the app recovers takes on that event).
                            last_reference = None;
                            let dir = info.audio_dir();
                            let existing: Vec<ExistingFile> = watch::scan_takes(&dir)
                                .map(|t| {
                                    t.iter()
                                        .map(|f| ExistingFile {
                                            name: file_name(&f.path),
                                            birth: f.created.map(ms_of),
                                            // Header not final: Pro Tools records into it now.
                                            being_recorded: bwf::read(&f.path)
                                                .is_ok_and(|h| !h.header_finalized),
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            core.session_opened(info.tc_rate, &existing);
                            match FolderWatcher::new(&dir) {
                                Ok(w) => fw = Some(w),
                                Err(e) => {
                                    let _ = events.send(AgentEvent::Note(format!(
                                        "cannot watch {}: {e}",
                                        dir.display()
                                    )));
                                }
                            }
                            let _ = events.send(AgentEvent::Session(Some((dir.clone(), info.tc_rate))));
                            audio_dir = Some(dir);
                        }
                        None => {
                            core.session_closed();
                            let _ = events.send(AgentEvent::Session(None));
                        }
                    }
                    session = Some(s);
                }
                Msg::Session(_) => {}
                Msg::Tracks(t) => {
                    let all = t.iter().map(|t| t.name.clone()).collect();
                    let armed = t.iter().filter(|t| t.armed).map(|t| t.name.clone()).collect();
                    core.tracks(all, armed);
                    if last_tracks.as_ref() != Some(&t) {
                        let _ = events.send(AgentEvent::Tracks(t.clone()));
                        last_tracks = Some(t);
                    }
                }
                Msg::QuickPunch(q) => core.record_mode(q),
            },

            ev = next_file_event(&mut fw) => match ev {
                None => {
                    fw = None;
                    let _ = events.send(AgentEvent::Note("folder watcher stopped".into()));
                }
                Some(Err(e)) => {
                    let _ = events.send(AgentEvent::Note(format!("folder watch error: {e}")));
                }
                Some(Ok(FileEvent::Created { path, at })) => {
                    let name = file_name(&path);
                    core.file_created(&name, birth_ms(&path).unwrap_or_else(|| ms_of(at)));
                    if let Some(h) = header_of(&path) {
                        core.file_header(&name, h);
                    }
                }
                Some(Ok(FileEvent::Removed { path, .. })) => {
                    let name = file_name(&path);
                    core.file_removed(&name);
                    let _ = events.send(AgentEvent::FileRemoved(name));
                }
                Some(Ok(FileEvent::Modified { .. })) => {}
            },

            _ = tick.tick() => {
                let now = now_ms();
                let reference = core.reference().map(str::to_string);
                if reference != last_reference {
                    let _ = events.send(AgentEvent::Reference(reference.clone()));
                    last_reference = reference;
                }
                if let Some(dir) = audio_dir.clone() {
                    while let Some(req) = core.finalize_due(now) {
                        finalize(&mut core, &host, &dir, &events, req.seq);
                    }
                }
                let d = core.display(now);
                if last_display.as_ref() != Some(&d) {
                    let _ = events.send(AgentEvent::Display(d.clone()));
                    last_display = Some(d);
                }
                let _ = events.send(AgentEvent::Heartbeat(std::time::Instant::now()));
            }
        }
    }
    // Takes that already stopped (or REC still running) go into the log before returning:
    // wait for the headers to settle, then finalize them.
    let waiting = core.end_all(now_ms());
    if let (false, Some(dir)) = (waiting.is_empty(), audio_dir) {
        tokio::time::sleep(Duration::from_millis(tb_core::SETTLE_MS as u64)).await;
        for seq in waiting {
            finalize(&mut core, &host, &dir, &events, seq);
        }
    }
    core.records().to_vec()
}

fn finalize<H: Host>(
    core: &mut Core,
    host: &H,
    dir: &Path,
    events: &mpsc::UnboundedSender<AgentEvent>,
    seq: u64,
) {
    // Control scan after every stop (bible): files whose event was missed.
    if let Ok(files) = watch::scan_takes(dir) {
        for f in files {
            if let Some(b) = f.created.map(ms_of) {
                core.file_created(&file_name(&f.path), b);
            }
        }
    }
    let files = core.take_files(seq);
    for name in &files {
        if let Some(h) = header_of(&dir.join(name)) {
            core.file_header(name, h);
        }
    }
    // Always finalize the requested take, so the caller's loop ends.
    let Some(record) = core.finalize(seq) else {
        return;
    };
    // Cross-check with GetMediaFileInfo without blocking the loop.
    for name in record.files.clone() {
        let host = host.clone();
        let events = events.clone();
        let local = header_of(&dir.join(&name));
        tokio::spawn(async move {
            let note = match host.media_info(name.clone()).await {
                Ok(Some(m)) => {
                    let ts = match (m.original_timestamp, local.and_then(|h| h.time_reference)) {
                        (Some(a), Some(b)) if a == b => "match".to_string(),
                        (Some(a), Some(b)) => format!("DIFF {:+}", a as i64 - b as i64),
                        _ => "n/a".into(),
                    };
                    let len = match local {
                        Some(h) if m.length == h.frames as i64 => "match".to_string(),
                        Some(h) => format!("DIFF {:+}", m.length - h.frames as i64),
                        None => "n/a".into(),
                    };
                    format!("GetMediaFileInfo {name}: timestamp {ts}, length {len}")
                }
                Ok(None) => return,
                Err(e) => format!("GetMediaFileInfo {name} failed: {e}"),
            };
            let _ = events.send(AgentEvent::Note(note));
        });
    }
    let _ = events.send(AgentEvent::Take {
        record,
        tc_rate: core.tc_rate(),
    });
}
