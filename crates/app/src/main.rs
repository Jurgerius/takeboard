//! TakeBoard Mac app: the agent runs inside (local mode), the take log is kept in SQLite in
//! the session folder, and two windows show the take number and the log.
//!
//! The app never takes focus by itself: windows only change their content, so Pro Tools
//! keeps the keyboard when REC starts.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent::{AgentEvent, Control, Options, PtslHost, TrackInfo};
use ptsl::ClientConfig;
use serde::Serialize;
use tauri::{Emitter, Manager};
use tb_core::log::{Label, LoggedTake, TakeLog, keys, with_offset};
use tb_core::{Display, Status, TakeRecord};
use tokio::sync::mpsc;
use watcher::{TcRate, bwf, watch};

struct AppState {
    controls: mpsc::UnboundedSender<Control>,
    cache_dir: PathBuf,
    audio_dir: Option<PathBuf>,
    tc_rate: TcRate,
    log: Option<TakeLog>,
    label: Label,
    tracks: Vec<TrackInfo>,
    reference: Option<String>,
    display: Option<Display>,
    /// Restart recovery ran for this Audio Files folder and reference track.
    recovered_for: Option<(PathBuf, String)>,
    on_top: bool,
    note: Option<String>,
    /// Edit cursor in samples (PTSL has no live playhead).
    cursor: Option<u64>,
    playing: bool,
    /// Label and take offset of each take as they were when its REC started, keyed by REC
    /// start time: what is set for the next take during REC or the settle second must not
    /// land on this one.
    rec_labels: Vec<(i64, Label, i64)>,
    /// Added to file take numbers on the board ("count on from 100"); stored per session.
    offset: i64,
    /// Web display for iPads (`None` until it listens, or when no port was free).
    web: Option<server::Server>,
    /// Last heartbeat passed on to the windows and the web display.
    last_alive: Option<Instant>,
}

type Shared = Arc<Mutex<AppState>>;

// ---- what the windows get -----------------------------------------------------------

#[derive(Serialize, Clone)]
struct DisplayView {
    /// `ok`, `dimmed` or `message`.
    status: &'static str,
    message: Option<String>,
    rec: bool,
    take: Option<u32>,
    provisional: bool,
    fallback: bool,
    next: Option<u32>,
    rec_since: Option<i64>,
    /// First punch-in of the take being recorded (key of the label and offset snapshot).
    take_started: Option<i64>,
    warnings: Vec<&'static str>,
    /// The number in the file name when the board number differs (take offset).
    file_take: Option<u32>,
    file_next: Option<u32>,
}

#[derive(Serialize, Clone)]
struct TakeView {
    id: i64,
    take: Option<u32>,
    /// The number in the file name when it differs from `take`.
    file_take: Option<u32>,
    tc_start: Option<String>,
    tc_end: Option<String>,
    duration: Option<f64>,
    work: String,
    movement: String,
    bars: String,
    hidden: bool,
    /// Its file on the reference track is gone (Undo).
    deleted: bool,
    notes: Vec<String>,
    recorded_at: i64,
}

#[derive(Serialize, Clone)]
struct LabelView {
    work: String,
    movement: String,
    bars: String,
}

#[derive(Serialize, Clone)]
struct TrackView {
    name: String,
    armed: bool,
}

/// The logged take under the edit cursor.
#[derive(Serialize, Clone)]
struct CursorView {
    id: i64,
    take: Option<u32>,
    file_take: Option<u32>,
    label: String,
}

#[derive(Serialize, Clone)]
struct StateView {
    session: Option<String>,
    log_path: Option<String>,
    log_in_session: bool,
    tracks: Vec<TrackView>,
    reference: Option<String>,
    label: LabelView,
    takes: Vec<TakeView>,
    display: DisplayView,
    on_top: bool,
    note: Option<String>,
    /// The logged take under the edit cursor. While playing it is the take being played:
    /// the cursor stays at the play start.
    cursor: Option<CursorView>,
    playing: bool,
    /// Current take offset (0 = numbers as in the file names).
    offset: i64,
}

fn display_view(d: Option<&Display>) -> DisplayView {
    let Some(d) = d else {
        return DisplayView {
            status: "dimmed",
            message: None,
            rec: false,
            take: None,
            provisional: false,
            fallback: false,
            next: None,
            rec_since: None,
            take_started: None,
            warnings: Vec::new(),
            file_take: None,
            file_next: None,
        };
    };
    let (status, message) = match d.status {
        Status::Ok => ("ok", None),
        Status::Dimmed => ("dimmed", None),
        Status::Message(m) => ("message", Some(m.to_string())),
    };
    // An unverified state never carries a number or REC (rule 1): `shown` is `None` then.
    match &d.shown {
        Some(s) => DisplayView {
            status,
            message,
            rec: s.rec,
            take: s.take,
            provisional: s.provisional,
            fallback: s.fallback,
            next: s.next,
            rec_since: s.rec_since,
            take_started: s.take_started,
            warnings: s.warnings.iter().map(|w| w.text()).collect(),
            file_take: None,
            file_next: None,
        },
        None => DisplayView {
            status,
            message,
            ..display_view(None)
        },
    }
}

/// Board number and, when it differs, the file number.
fn board(file: Option<u32>, offset: i64) -> (Option<u32>, Option<u32>) {
    match file {
        Some(f) if offset != 0 => (with_offset(f, offset), Some(f)),
        f => (f, None),
    }
}

/// Moves the shown numbers by the take offset. The take being recorded keeps the offset from
/// its REC start; the last take between takes keeps the offset it was logged with; "Next"
/// uses the current one.
fn apply_offset(v: &mut DisplayView, s: &AppState, logged: &[LoggedTake]) {
    let take_offset = if v.rec {
        v.take_started
            .and_then(|since| s.rec_labels.iter().find(|(t, ..)| *t == since))
            .map_or(s.offset, |(_, _, o)| *o)
    } else {
        // The logged take with this number on the current reference track (any playlist).
        let family = s.reference.as_deref().map(tb_core::playlist_family);
        v.take
            .and_then(|n| {
                logged.iter().rev().find(|t| {
                    !t.deleted
                        && t.record.take == Some(n)
                        && t.record.ref_track.as_deref().map(tb_core::playlist_family) == family
                })
            })
            .map_or(s.offset, |t| t.offset)
    };
    (v.take, v.file_take) = board(v.take, take_offset);
    (v.next, v.file_next) = board(v.next, s.offset);
}

fn take_view(t: &LoggedTake) -> TakeView {
    let r = &t.record;
    let notes = t.notes();
    let (take, file_take) = board(r.take, t.offset);
    TakeView {
        id: t.id,
        take,
        file_take,
        tc_start: t.tc_start.clone(),
        tc_end: t.tc_end.clone(),
        duration: r.duration_secs(),
        work: t.label.work.clone(),
        movement: t.label.movement.clone(),
        bars: t.label.bars.clone(),
        hidden: t.hidden,
        deleted: t.deleted,
        notes,
        recorded_at: r.recorded_at,
    }
}

/// The newest logged take whose file covers `pos` (works while clips stay where they were
/// recorded). Undone takes are left out: their file is gone.
fn take_at(takes: &[LoggedTake], pos: u64) -> Option<&LoggedTake> {
    takes.iter().rev().filter(|t| !t.deleted).find(|t| {
        let r = &t.record;
        matches!((r.tc_start_samples, r.frames), (Some(s), Some(f)) if f > 0 && pos >= s && pos < s + f)
    })
}

/// One entry per track: its playlists (`Vla`, `Vla.01`, … also listed as lanes) are one
/// track, armed when any of them is.
fn track_views(tracks: &[TrackInfo]) -> Vec<TrackView> {
    let mut out: Vec<TrackView> = Vec::new();
    for t in tracks {
        let name = tb_core::playlist_family(&t.name);
        match out.iter_mut().find(|v| v.name == name) {
            Some(v) => v.armed |= t.armed,
            None => out.push(TrackView {
                name: name.to_string(),
                armed: t.armed,
            }),
        }
    }
    out
}

fn state_view(s: &AppState) -> StateView {
    let logged = s
        .log
        .as_ref()
        .and_then(|l| l.takes().ok())
        .unwrap_or_default();
    let cursor = s
        .cursor
        .and_then(|p| take_at(&logged, p))
        .map(|t| CursorView {
            id: t.id,
            take: board(t.record.take, t.offset).0,
            file_take: board(t.record.take, t.offset).1,
            label: [&t.label.work, &t.label.movement, &t.label.bars]
                .iter()
                .filter(|x| !x.trim().is_empty())
                .map(|x| x.as_str())
                .collect::<Vec<_>>()
                .join(" · "),
        });
    let mut display = display_view(s.display.as_ref());
    apply_offset(&mut display, s, &logged);
    StateView {
        session: s
            .audio_dir
            .as_ref()
            .and_then(|d| d.parent())
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned()),
        log_path: s.log.as_ref().map(|l| l.path().display().to_string()),
        log_in_session: s.log.as_ref().is_some_and(TakeLog::in_session_folder),
        tracks: track_views(&s.tracks),
        reference: s.reference.clone(),
        label: LabelView {
            work: s.label.work.clone(),
            movement: s.label.movement.clone(),
            bars: s.label.bars.clone(),
        },
        takes: logged.iter().rev().map(take_view).collect(),
        display,
        on_top: s.on_top,
        note: s.note.clone(),
        cursor,
        playing: s.playing,
        offset: s.offset,
    }
}

/// What the web display gets: the live display and the last takes, nothing to edit.
#[derive(Serialize)]
struct WebView<'a> {
    session: Option<&'a str>,
    reference: Option<&'a str>,
    label: &'a LabelView,
    display: &'a DisplayView,
    playing: bool,
    cursor: Option<&'a CursorView>,
    takes: Vec<WebTake<'a>>,
}

#[derive(Serialize)]
struct WebTake<'a> {
    take: Option<u32>,
    file_take: Option<u32>,
    duration: Option<f64>,
    work: &'a str,
    movement: &'a str,
    bars: &'a str,
    notes: &'a [String],
}

/// Takes on the web display (bible: the last 10). Hidden and undone takes are left out.
const WEB_TAKES: usize = 10;

fn web_view(v: &StateView) -> WebView<'_> {
    WebView {
        session: v.session.as_deref(),
        reference: v.reference.as_deref(),
        label: &v.label,
        display: &v.display,
        playing: v.playing,
        cursor: v.cursor.as_ref(),
        takes: v
            .takes
            .iter()
            .filter(|t| !t.hidden && !t.deleted)
            .take(WEB_TAKES)
            .map(|t| WebTake {
                take: t.take,
                file_take: t.file_take,
                duration: t.duration,
                work: &t.work,
                movement: &t.movement,
                bars: &t.bars,
                notes: &t.notes,
            })
            .collect(),
    }
}

fn publish(app: &tauri::AppHandle, s: &AppState) {
    let v = state_view(s);
    if let Some(web) = &s.web
        && let Ok(json) = serde_json::to_string(&web_view(&v))
    {
        web.publish(json);
    }
    let _ = app.emit("state", v);
}

/// Heartbeats go on at most every [`ALIVE_EVERY`]: often enough for the 300 ms limit,
/// half the work of the agent's 50 ms tick.
const ALIVE_EVERY: Duration = Duration::from_millis(90);
/// A heartbeat older than this when the app handles it (app was stuck) is dropped: it
/// proves nothing about the display now (rule 1, same limit as the windows).
const ALIVE_LATE: Duration = Duration::from_millis(300);

/// Heartbeat stamp for the windows and the web display: ms of the agent's tick since the
/// app started. The receivers compare it with their own clock, so a heartbeat held up on
/// the way (network, a stuck webview) does not make an old state look current.
fn stamp(at: Instant) -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = *START.get_or_init(Instant::now);
    u64::try_from(at.saturating_duration_since(start).as_millis()).unwrap_or(u64::MAX)
}

fn on_heartbeat(app: &tauri::AppHandle, s: &mut AppState, at: Instant, now: Instant) {
    let Some(ms) = heartbeat_due(s, at, now) else {
        return;
    };
    let _ = app.emit("alive", ms);
    if let Some(web) = &s.web {
        web.alive(ms);
    }
}

/// The stamp to pass on, or `None` when the heartbeat is late or one went out recently.
fn heartbeat_due(s: &mut AppState, at: Instant, now: Instant) -> Option<u64> {
    if now.saturating_duration_since(at) > ALIVE_LATE {
        return None;
    }
    if s.last_alive
        .is_some_and(|t| now.saturating_duration_since(t) < ALIVE_EVERY)
    {
        return None;
    }
    s.last_alive = Some(now);
    Some(stamp(at))
}

// ---- agent events -------------------------------------------------------------------

fn cache_name(audio_dir: &Path) -> String {
    // Stable name for the fallback copy of a session's log.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in audio_dir.to_string_lossy().bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("session-{h:016x}")
}

fn on_session(s: &mut AppState, opened: Option<(PathBuf, TcRate)>) {
    s.log = None;
    s.audio_dir = None;
    s.tracks.clear();
    s.recovered_for = None;
    s.note = None;
    s.offset = 0;
    let Some((audio_dir, tc_rate)) = opened else {
        return;
    };
    s.tc_rate = tc_rate;
    let session_dir = audio_dir.parent().unwrap_or(&audio_dir).to_path_buf();
    match TakeLog::open(&session_dir, &s.cache_dir, &cache_name(&audio_dir)) {
        Ok(log) => {
            if !log.in_session_folder() {
                s.note = Some(format!(
                    "Session folder is not writable; the log is kept in {}",
                    log.path().display()
                ));
            }
            s.label = log.current_label().unwrap_or_default();
            s.offset = log.take_offset().unwrap_or(0);
            if let Ok(Some(r)) = log.setting(keys::REFERENCE) {
                let _ = s.controls.send(Control::SetReference(r));
            }
            s.log = Some(log);
        }
        Err(e) => s.note = Some(format!("Cannot open the take log: {e}")),
    }
    s.audio_dir = Some(audio_dir);
}

/// Remembers the label and take offset when a take starts. Further punch-ins of the same
/// QuickPunch take keep them: a change applies from the next take.
fn on_display(s: &mut AppState, d: Display) {
    if let Some(since) = d
        .shown
        .as_ref()
        .filter(|x| x.rec)
        .and_then(|x| x.take_started)
        && !s.rec_labels.iter().any(|(t, ..)| *t == since)
    {
        s.rec_labels.push((since, s.label.clone(), s.offset));
    }
    s.display = Some(d);
}

fn on_take(s: &mut AppState, record: &TakeRecord, tc_rate: TcRate) {
    // Label and offset from when this take started; the current ones only if REC was never
    // seen.
    let (label, offset) = s
        .rec_labels
        .iter()
        .find(|(t, ..)| *t == record.recorded_at)
        .map(|(_, l, o)| (l.clone(), *o))
        .unwrap_or_else(|| (s.label.clone(), s.offset));
    s.rec_labels.retain(|(t, ..)| *t > record.recorded_at);
    if let Some(log) = s.log.as_mut() {
        // Recovery may have added this take from its file already (reference changed in
        // the settle second): the agent's own entry replaces it.
        if let Ok(takes) = log.takes() {
            for t in takes.iter().filter(|t| t.recovered && same_take(t, record)) {
                let _ = log.remove(t.id);
            }
        }
        if let Err(e) = log.add(record, &label, offset, tc_rate, false) {
            s.note = Some(format!("Cannot write the take log: {e}"));
        }
    }
    mark_deleted(s);
}

/// Flags logged takes whose files on the reference track are all gone. Undo after
/// recording deletes the file, and Pro Tools then gives the next take the same name, so a
/// file born after the take ended is not that take's file.
fn mark_deleted(s: &mut AppState) {
    let (Some(dir), Some(log)) = (s.audio_dir.clone(), s.log.as_mut()) else {
        return;
    };
    let Ok(takes) = log.takes() else { return };
    for t in takes.iter().filter(|t| !t.deleted) {
        if undone(t, &dir) {
            let _ = log.set_deleted(t.id);
        }
    }
}

/// A recovered entry for the same take: same number and one of its files, born at or after
/// the take's first punch-in (a cue file can be up to a second earlier).
fn same_take(t: &LoggedTake, record: &TakeRecord) -> bool {
    t.record.take == record.take
        && t.record.files.iter().any(|f| record.files.contains(f))
        && t.record.recorded_at + 1000 >= record.recorded_at
}

/// The file `name` born at `born` is a logged take's own file. After an Undo Pro Tools gives
/// the next take the same name, so a file born after the logged take ended is a new one.
fn is_logged(takes: &[LoggedTake], name: &str, born: Option<i64>) -> bool {
    takes.iter().any(|t| {
        t.record.files.iter().any(|f| f == name)
            && born.is_none_or(|b| b <= t.record.recorded_at + t.record.rec_ms + 1000)
    })
}

fn undone(t: &LoggedTake, dir: &Path) -> bool {
    let r = &t.record;
    let Some(reference) = r.ref_track.as_deref() else {
        return false;
    };
    let family = tb_core::playlist_family(reference);
    let on_ref: Vec<&String> = r
        .files
        .iter()
        .filter(|f| {
            watcher::name::parse(f)
                .take()
                .is_some_and(|n| tb_core::playlist_family(&n.track) == family)
        })
        .collect();
    !on_ref.is_empty()
        && on_ref.iter().all(|f| {
            match std::fs::metadata(dir.join(f.as_str())) {
                Err(e) => e.kind() == std::io::ErrorKind::NotFound,
                // Same name, newer file: a later take after an Undo.
                Ok(m) => m
                    .created()
                    .is_ok_and(|c| !is_logged(std::slice::from_ref(t), f, Some(agent_ms(c)))),
            }
        })
}

fn on_reference(s: &mut AppState, reference: Option<String>) {
    if let (Some(r), Some(log)) = (&reference, s.log.as_mut()) {
        let _ = log.set_setting(keys::REFERENCE, r);
    }
    s.reference = reference;
    recover(s);
}

/// After a crash or a quit during recording: take files on the reference track that no
/// logged take lists get an entry from their file (bible: "rozpracovaný záběr se doplní ze
/// souboru"). Files are matched by name, so other tracks' numbers never hide a take. Only
/// files born after the log was created count, so a new log does not import old history.
/// Runs once per session and reference track.
fn recover(s: &mut AppState) {
    let (Some(dir), Some(reference)) = (s.audio_dir.clone(), s.reference.clone()) else {
        return;
    };
    let key = (dir.clone(), reference.clone());
    if s.recovered_for.as_ref() == Some(&key) {
        return;
    }
    s.recovered_for = Some(key);
    let label = s.label.clone();
    let offset = s.offset;
    let tc_rate = s.tc_rate;
    let Some(log) = s.log.as_mut() else {
        return;
    };
    let (Ok(logged), Ok(since)) = (log.takes(), log.created_at()) else {
        return;
    };
    let Ok(files) = watch::scan_takes(&dir) else {
        return;
    };
    // One entry per pass (non-interleaved .L/.R files are one take).
    let mut missing: Vec<TakeRecord> = Vec::new();
    for f in files {
        // All playlists of the reference track (`Vla`, `Vla.01`, …).
        let on_ref =
            tb_core::playlist_family(&f.name.track) == tb_core::playlist_family(&reference);
        let file_name = f
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let born = f.created.map(agent_ms);
        if !on_ref || born.is_none_or(|b| b <= since) || is_logged(&logged, &file_name, born) {
            continue;
        }
        let Ok(h) = bwf::read(&f.path) else { continue };
        if !h.header_finalized {
            // Still being recorded: the agent logs it when it stops.
            continue;
        }
        if let Some(r) = missing
            .iter_mut()
            .find(|r| same_pass(r, &f.name.track, f.name.take, born))
        {
            r.files.push(file_name);
            continue;
        }
        missing.push(TakeRecord {
            seq: 0,
            take: Some(f.name.take),
            ref_track: Some(reference.clone()),
            fallback: false,
            no_file: false,
            tc_start_samples: h.time_reference,
            sample_rate: Some(h.sample_rate),
            frames: Some(h.frames),
            rec_ms: 0,
            punches: 0,
            recorded_at: born.unwrap_or(0),
            mismatch: Vec::new(),
            files: vec![file_name],
        });
    }
    missing.sort_by_key(|r| r.recorded_at);
    for record in missing {
        let _ = log.add(&record, &label, offset, tc_rate, true);
    }
    // Takes undone while the app was not running.
    mark_deleted(s);
}

/// A file of the recovered entry `r`: the channel files of one pass (`Vla.02_07.L`,
/// `Vla.02_07.R`) share the playlist, the number and their birth (within a second). The
/// same number on another playlist is another take.
fn same_pass(r: &TakeRecord, track: &str, take: u32, born: Option<i64>) -> bool {
    let first_track = r
        .files
        .first()
        .and_then(|f| watcher::name::parse(f).take().map(|n| n.track.clone()));
    r.take == Some(take)
        && first_track.as_deref() == Some(track)
        && born.is_some_and(|b| (b - r.recorded_at).abs() <= 1000)
}

fn agent_ms(t: std::time::SystemTime) -> i64 {
    t.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn on_agent_event(app: &tauri::AppHandle, shared: &Shared, ev: AgentEvent) {
    let mut s = shared.lock().expect("state lock");
    match ev {
        // The windows dim when these stop (agent or event delivery stuck, rule 1).
        AgentEvent::Heartbeat(at) => {
            on_heartbeat(app, &mut s, at, Instant::now());
            return;
        }
        AgentEvent::Display(d) => on_display(&mut s, d),
        AgentEvent::Take { record, tc_rate } => on_take(&mut s, &record, tc_rate),
        AgentEvent::Session(opened) => on_session(&mut s, opened),
        AgentEvent::Tracks(t) => s.tracks = t,
        AgentEvent::Reference(r) => on_reference(&mut s, r),
        AgentEvent::Note(n) => tracing::info!("{n}"),
        AgentEvent::FileRemoved(_) => mark_deleted(&mut s),
        AgentEvent::Playing(p) => s.playing = p,
        AgentEvent::Cursor(p) => {
            if s.cursor == p {
                return;
            }
            s.cursor = p;
        }
    }
    publish(app, &s);
}

// ---- commands from the windows ------------------------------------------------------

fn with_state<T>(
    app: &tauri::AppHandle,
    shared: &tauri::State<'_, Shared>,
    f: impl FnOnce(&mut AppState) -> Result<T, String>,
) -> Result<T, String> {
    let mut s = shared.lock().map_err(|e| e.to_string())?;
    let r = f(&mut s);
    publish(app, &s);
    r
}

#[tauri::command]
fn get_state(shared: tauri::State<'_, Shared>) -> Result<StateView, String> {
    let s = shared.lock().map_err(|e| e.to_string())?;
    Ok(state_view(&s))
}

#[tauri::command]
fn set_reference(
    app: tauri::AppHandle,
    shared: tauri::State<'_, Shared>,
    track: String,
) -> Result<(), String> {
    with_state(&app, &shared, |s| {
        s.controls
            .send(Control::SetReference(track))
            .map_err(|e| e.to_string())
    })
}

/// Label for the next takes; it stays until changed (bible).
#[tauri::command]
fn set_label(
    app: tauri::AppHandle,
    shared: tauri::State<'_, Shared>,
    work: String,
    movement: String,
    bars: String,
) -> Result<(), String> {
    with_state(&app, &shared, |s| {
        s.label = Label {
            work,
            movement,
            bars,
        };
        let label = s.label.clone();
        match s.log.as_mut() {
            Some(log) => log.set_current_label(&label).map_err(|e| e.to_string()),
            None => Ok(()),
        }
    })
}

/// The engineer decides to count on from another number: the next take is shown (and
/// logged) as `next` while Pro Tools keeps naming the files with its own number. `None`
/// goes back to the file numbers. The file number stays in the log next to it.
fn set_next(s: &mut AppState, next: Option<u32>) -> Result<(), String> {
    let offset = match next {
        None => 0,
        Some(0) => return Err("take numbers start at 1".into()),
        Some(n) => {
            let file_next = s
                .display
                .as_ref()
                .filter(|d| d.status == Status::Ok)
                .and_then(|d| d.shown.as_ref())
                .and_then(|x| x.next)
                .ok_or("the next take number is not known yet")?;
            i64::from(n) - i64::from(file_next)
        }
    };
    let log = s.log.as_mut().ok_or("no session")?;
    log.set_take_offset(offset).map_err(|e| e.to_string())?;
    s.offset = offset;
    Ok(())
}

#[tauri::command]
fn set_next_take(
    app: tauri::AppHandle,
    shared: tauri::State<'_, Shared>,
    next: Option<u32>,
) -> Result<(), String> {
    with_state(&app, &shared, |s| set_next(s, next))
}

/// Corrects the label of a take in the log.
#[tauri::command]
fn edit_take(
    app: tauri::AppHandle,
    shared: tauri::State<'_, Shared>,
    id: i64,
    work: String,
    movement: String,
    bars: String,
) -> Result<(), String> {
    with_state(&app, &shared, |s| {
        let log = s.log.as_mut().ok_or("no session")?;
        log.set_label(
            id,
            &Label {
                work,
                movement,
                bars,
            },
        )
        .map_err(|e| e.to_string())
    })
}

#[tauri::command]
fn set_hidden(
    app: tauri::AppHandle,
    shared: tauri::State<'_, Shared>,
    id: i64,
    hidden: bool,
) -> Result<(), String> {
    with_state(&app, &shared, |s| {
        let log = s.log.as_mut().ok_or("no session")?;
        log.set_hidden(id, hidden).map_err(|e| e.to_string())
    })
}

#[tauri::command]
fn set_on_top(
    app: tauri::AppHandle,
    shared: tauri::State<'_, Shared>,
    on_top: bool,
) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("take") {
        w.set_always_on_top(on_top).map_err(|e| e.to_string())?;
    }
    with_state(&app, &shared, |s| {
        s.on_top = on_top;
        Ok(())
    })
}

#[derive(Serialize)]
struct WebDisplayView {
    /// `http://<name>.local:<port>/`, or the IP address when the name is not known.
    url: String,
    /// `http://<ip>:<port>/` when the network has an address.
    ip_url: Option<String>,
    /// QR code of `url` as SVG.
    qr_svg: String,
}

/// Bonjour name of this Mac (`<name>.local` reaches it from an iPad).
fn local_host_name() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("/usr/sbin/scutil")
            .args(["--get", "LocalHostName"])
            .output()
            .ok()?;
        let name = String::from_utf8(out.stdout).ok()?.trim().to_string();
        (out.status.success() && !name.is_empty()).then_some(name)
    }
    #[cfg(not(target_os = "macos"))]
    None
}

/// Address of the web display and its QR code for the log window.
#[tauri::command]
fn web_display(shared: tauri::State<'_, Shared>) -> Result<WebDisplayView, String> {
    let port = {
        let s = shared.lock().map_err(|e| e.to_string())?;
        s.web.as_ref().ok_or("web display is not running")?.port()
    };
    let ip_url = server::local_ip().map(|ip| format!("http://{ip}:{port}/"));
    let url = local_host_name()
        .map(|n| format!("http://{n}.local:{port}/"))
        .or_else(|| ip_url.clone())
        .ok_or("no network")?;
    let qr = qrcode::QrCode::new(url.as_bytes()).map_err(|e| e.to_string())?;
    let qr_svg = qr
        .render::<qrcode::render::svg::Color<'_>>()
        .min_dimensions(180, 180)
        .dark_color(qrcode::render::svg::Color("#000000"))
        .light_color(qrcode::render::svg::Color("#ffffff"))
        .build();
    Ok(WebDisplayView {
        url,
        ip_url,
        qr_svg,
    })
}

/// Shows the take window again after it was closed.
/// Writes the log as CSV into the Pro Tools session folder (next to the `.ptx`), shows the
/// file in Finder and returns its path. When the log is in the app's data folder (session
/// folder not writable), the CSV goes next to it. The window knows the local time zone: `utc_offset_min` is the one now
/// (minutes east of UTC), `offsets` the one at each take's REC start (`recorded_at`), so
/// summer and winter time stay right. A take the window has not seen yet gets today's.
#[tauri::command]
fn export_csv(
    shared: tauri::State<'_, Shared>,
    utc_offset_min: i32,
    offsets: std::collections::HashMap<i64, i32>,
) -> Result<String, String> {
    let s = shared.lock().map_err(|e| e.to_string())?;
    let log = s
        .log
        .as_ref()
        .ok_or("No session open: nothing to export.")?;
    let takes = log.takes().map_err(|e| e.to_string())?;
    let project = log
        .setting(tb_core::log::keys::PROJECT)
        .map_err(|e| e.to_string())?;
    let session = state_view(&s).session.unwrap_or_default();
    let dir = export_dir(log).ok_or("The log has no folder.")?;
    let name = export::file_name(
        project.as_deref(),
        &session,
        agent::now_ms(),
        utc_offset_min,
    );
    let path = dir.join(name);
    std::fs::write(
        &path,
        export::csv(&takes, &|ms| {
            offsets.get(&ms).copied().unwrap_or(utc_offset_min)
        }),
    )
    .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    reveal(&path);
    Ok(path.display().to_string())
}

/// The session folder for a log in `<session>/TakeBoard/`, else the log's own folder.
fn export_dir(log: &TakeLog) -> Option<&Path> {
    let dir = log.path().parent()?;
    if log.in_session_folder() {
        dir.parent()
    } else {
        Some(dir)
    }
}

/// Shows the file in Finder (macOS); elsewhere the path is enough.
fn reveal(path: &std::path::Path) {
    #[cfg(target_os = "macos")]
    if let Err(e) = std::process::Command::new("open")
        .arg("-R")
        .arg(path)
        .spawn()
    {
        tracing::warn!("cannot show {} in Finder: {e}", path.display());
    }
    #[cfg(not(target_os = "macos"))]
    let _ = path;
}

#[tauri::command]
fn show_take_window(app: tauri::AppHandle) -> Result<(), String> {
    match app.get_webview_window("take") {
        Some(w) => w.show().map_err(|e| e.to_string()),
        None => Err("take window missing".into()),
    }
}

/// Log file, so that a problem on a studio Mac can be seen without a terminal:
/// `~/Library/Logs/TakeBoard/takeboard.log` (started afresh when over 5 MB).
fn open_log_file() -> Option<std::fs::File> {
    let dir = PathBuf::from(std::env::var_os("HOME")?).join("Library/Logs/TakeBoard");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("takeboard.log");
    let too_big = std::fs::metadata(&path).is_ok_and(|m| m.len() > 5 * 1024 * 1024);
    std::fs::OpenOptions::new()
        .create(true)
        .append(!too_big)
        .write(true)
        .truncate(too_big)
        .open(path)
        .ok()
}

fn init_logging() {
    use tracing_subscriber::fmt::writer::MakeWriterExt as _;
    // Connection problems are warnings; connect and session changes are info (a few lines).
    let filter = std::env::var("TAKEBOARD_LOG")
        .unwrap_or_else(|_| "warn,agent=info,ptsl=info,takeboard=info".into());
    let builder = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
        .with_ansi(false);
    match open_log_file() {
        Some(file) => builder
            .with_writer(std::io::stderr.and(Mutex::new(file)))
            .init(),
        None => builder.init(),
    }
    tracing::info!("TakeBoard {} started", env!("CARGO_PKG_VERSION"));
}

fn main() {
    init_logging();

    let (controls, control_rx) = mpsc::unbounded_channel();
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_state,
            set_reference,
            set_label,
            edit_take,
            set_hidden,
            set_next_take,
            set_on_top,
            show_take_window,
            web_display,
            export_csv
        ])
        .setup(move |app| {
            let cache_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("TakeBoard"))
                .join("logs");
            let shared: Shared = Arc::new(Mutex::new(AppState {
                controls,
                cache_dir,
                audio_dir: None,
                tc_rate: TcRate::integer(25),
                log: None,
                label: Label::default(),
                tracks: Vec::new(),
                reference: None,
                display: None,
                recovered_for: None,
                on_top: true,
                note: None,
                cursor: None,
                playing: false,
                rec_labels: Vec::new(),
                offset: 0,
                web: None,
                last_alive: None,
            }));
            app.manage(shared.clone());

            // Closing the take window only hides it, so it can come back from the log window.
            if let Some(w) = app.get_webview_window("take") {
                let w2 = w.clone();
                w.on_window_event(move |e| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                        api.prevent_close();
                        let _ = w2.hide();
                    }
                });
            }

            let handle = app.handle().clone();
            let (tx, mut rx) = mpsc::unbounded_channel();
            tauri::async_runtime::spawn(async move {
                let host = PtslHost::new(ClientConfig::default());
                let options = Options {
                    reference: None,
                    interval: Duration::from_millis(100),
                };
                agent::run(host, options, tx, control_rx, std::future::pending()).await;
            });
            let (web_app, web_shared) = (handle.clone(), shared.clone());
            tauri::async_runtime::spawn(async move {
                match server::Server::start(server::DEFAULT_PORT).await {
                    Ok(web) => {
                        let mut s = web_shared.lock().expect("state lock");
                        s.web = Some(web);
                        publish(&web_app, &s);
                    }
                    Err(e) => tracing::warn!("web display: no free port: {e}"),
                }
            });
            tauri::async_runtime::spawn(async move {
                while let Some(ev) = rx.recv().await {
                    on_agent_event(&handle, &shared, ev);
                }
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running TakeBoard");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unverified_display_has_no_number_or_rec() {
        let d = Display {
            status: Status::Dimmed,
            shown: None,
        };
        let v = display_view(Some(&d));
        assert_eq!(v.status, "dimmed");
        assert!(!v.rec);
        assert_eq!(v.take, None);
        let v = display_view(None);
        assert_eq!((v.status, v.rec, v.take), ("dimmed", false, None));
    }

    fn logged(id: i64, take: u32, start: u64, frames: u64) -> LoggedTake {
        LoggedTake {
            id,
            record: TakeRecord {
                seq: 0,
                take: Some(take),
                ref_track: None,
                fallback: false,
                no_file: false,
                tc_start_samples: Some(start),
                sample_rate: Some(48_000),
                frames: Some(frames),
                rec_ms: 0,
                punches: 1,
                recorded_at: 0,
                mismatch: Vec::new(),
                files: Vec::new(),
            },
            label: Label::default(),
            hidden: false,
            recovered: false,
            tc_start: None,
            tc_end: None,
            offset: 0,
            deleted: false,
        }
    }

    fn state() -> AppState {
        let (controls, _rx) = mpsc::unbounded_channel();
        AppState {
            controls,
            cache_dir: std::env::temp_dir(),
            audio_dir: None,
            tc_rate: TcRate::integer(25),
            log: None,
            label: Label::default(),
            tracks: Vec::new(),
            reference: None,
            display: None,
            recovered_for: None,
            on_top: true,
            note: None,
            cursor: None,
            playing: false,
            rec_labels: Vec::new(),
            offset: 0,
            web: None,
            last_alive: None,
        }
    }

    #[test]
    fn web_display_gets_the_last_ten_shown_takes_and_no_unverified_number() {
        let mut takes: Vec<LoggedTake> = (1..=14).map(|n| logged(n, n as u32, 0, 48_000)).collect();
        takes[13].hidden = true;
        takes[12].deleted = true;
        let views: Vec<TakeView> = takes.iter().rev().map(take_view).collect();
        let v = StateView {
            session: Some("Dvorak".into()),
            log_path: Some("/secret/path".into()),
            log_in_session: true,
            tracks: Vec::new(),
            reference: Some("Vla".into()),
            label: LabelView {
                work: "Dvořák 9".into(),
                movement: "II".into(),
                bars: String::new(),
            },
            takes: views,
            display: display_view(None),
            on_top: true,
            note: None,
            cursor: None,
            playing: false,
            offset: 0,
        };
        let w = web_view(&v);
        let numbers: Vec<Option<u32>> = w.takes.iter().map(|t| t.take).collect();
        assert_eq!(numbers, (3..=12).rev().map(Some).collect::<Vec<_>>());
        let json = serde_json::to_value(&w).unwrap();
        assert_eq!(json["display"]["status"], "dimmed");
        assert_eq!(json["display"]["take"], serde_json::Value::Null);
        assert_eq!(json["display"]["rec"], false);
        assert_eq!(json["label"]["work"], "Dvořák 9");
        // Only what the display shows: no log path, no tracks, no TC.
        assert!(json.get("log_path").is_none() && json.get("tracks").is_none());
        let take = &json["takes"][0];
        for key in ["take", "duration", "work", "movement", "bars", "notes"] {
            assert!(take.get(key).is_some(), "{key}");
        }
        assert!(take.get("tc_start").is_none() && take.get("tc_end").is_none());
    }

    #[test]
    fn late_heartbeat_is_dropped_and_others_carry_their_tick_time() {
        // Codex review, PR #4: a heartbeat held up (app stuck) must not revive old state.
        let mut s = state();
        let t0 = Instant::now();
        let fresh = heartbeat_due(&mut s, t0, t0 + Duration::from_millis(10));
        assert_eq!(fresh, Some(stamp(t0)));
        // Within 90 ms of the last one: not passed on (less work for the windows).
        let soon = t0 + Duration::from_millis(50);
        assert_eq!(heartbeat_due(&mut s, soon, soon), None);
        // Ticked 400 ms before the app got to it: proves nothing now.
        let late = t0 + Duration::from_millis(500);
        assert_eq!(
            heartbeat_due(&mut s, t0 + Duration::from_millis(100), late),
            None
        );
        // The next fresh one goes out with its own, later stamp.
        let next = heartbeat_due(&mut s, late, late).expect("fresh");
        assert!(next >= fresh.unwrap() + 400);
    }

    #[test]
    fn csv_goes_next_to_the_session_file() {
        let tmp = std::env::temp_dir().join(format!("tb-export-{}", std::process::id()));
        let session = tmp.join("Dvorak");
        std::fs::create_dir_all(&session).unwrap();
        let log = TakeLog::open(&session, &tmp.join("cache"), "x").unwrap();
        assert_eq!(export_dir(&log), Some(session.as_path()));
        drop(log);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn rec_display(since: i64) -> Display {
        Display {
            status: Status::Ok,
            shown: Some(tb_core::Shown {
                rec: true,
                take: Some(9),
                provisional: false,
                fallback: false,
                next: None,
                rec_since: Some(since),
                take_started: Some(since),
                warnings: Vec::new(),
            }),
        }
    }

    #[test]
    fn take_keeps_the_label_from_its_rec_start() {
        let mut s = state();
        s.label.work = "Dvořák 9".into();
        on_display(&mut s, rec_display(1000));
        // During REC (or the settle second) the label for the next take is typed.
        s.label.work = "Dvořák 8".into();
        let label = s
            .rec_labels
            .iter()
            .find(|(t, ..)| *t == 1000)
            .map(|(_, l, _)| l.work.clone());
        assert_eq!(label.as_deref(), Some("Dvořák 9"));
        let mut r = logged(0, 9, 0, 1).record;
        r.recorded_at = 1000;
        on_take(&mut s, &r, TcRate::integer(25));
        assert!(s.rec_labels.is_empty(), "snapshot used up");
    }

    fn between_takes(take: u32, next: u32) -> Display {
        Display {
            status: Status::Ok,
            shown: Some(tb_core::Shown {
                rec: false,
                take: Some(take),
                provisional: false,
                fallback: false,
                next: Some(next),
                rec_since: None,
                take_started: None,
                warnings: Vec::new(),
            }),
        }
    }

    #[test]
    fn next_take_offset() {
        let mut s = state();
        s.display = Some(between_takes(48, 49));
        // No session: nothing to store it in.
        assert!(set_next(&mut s, Some(100)).is_err());
        let dir = std::env::temp_dir().join(format!("tb-offset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        s.log = Some(TakeLog::open(&dir, &dir.join("cache"), "x").unwrap());
        assert!(set_next(&mut s, Some(0)).is_err());
        set_next(&mut s, Some(100)).unwrap();
        assert_eq!(s.offset, 51);

        // Between takes the last take keeps its own number, "Next" moves.
        let mut last = logged(1, 48, 0, 1);
        last.record.recorded_at = 500;
        let mut v = display_view(s.display.as_ref());
        apply_offset(&mut v, &s, std::slice::from_ref(&last));
        assert_eq!((v.take, v.file_take), (Some(48), None));
        assert_eq!((v.next, v.file_next), (Some(100), Some(49)));

        // REC: the take shows 100 (file 49) and is logged with the offset from its start,
        // even if the next number is changed during REC.
        let mut rec = rec_display(1000);
        rec.shown.as_mut().unwrap().take = Some(49);
        on_display(&mut s, rec);
        s.offset = 0;
        let mut v = display_view(s.display.as_ref());
        apply_offset(&mut v, &s, &[]);
        assert_eq!((v.take, v.file_take), (Some(100), Some(49)));
        let mut r = logged(0, 49, 0, 1).record;
        r.recorded_at = 1000;
        on_take(&mut s, &r, TcRate::integer(25));
        let t = s.log.as_ref().unwrap().takes().unwrap().pop().unwrap();
        assert_eq!((t.record.take, t.board_take()), (Some(49), Some(100)));
        let v = take_view(&t);
        assert_eq!((v.take, v.file_take), (Some(100), Some(49)));

        // QuickPunch: a second punch-in of the same take keeps the snapshot from the first.
        s.offset = 51;
        let mut first = rec_display(5000);
        first.shown.as_mut().unwrap().take = Some(50);
        on_display(&mut s, first);
        s.offset = 0; // "Use file numbers" during the first punch-in
        let mut second = rec_display(8000);
        let x = second.shown.as_mut().unwrap();
        x.take = Some(50);
        x.take_started = Some(5000);
        on_display(&mut s, second);
        let mut v = display_view(s.display.as_ref());
        apply_offset(&mut v, &s, &[]);
        assert_eq!(v.take, Some(101), "same take, same number");
        let mut r = logged(0, 50, 0, 1).record;
        r.recorded_at = 5000;
        on_take(&mut s, &r, TcRate::integer(25));
        let t = s.log.as_ref().unwrap().takes().unwrap().pop().unwrap();
        assert_eq!(t.board_take(), Some(101));

        // Between takes, a logged take of another reference track with the same file
        // number does not lend its offset.
        let mut decca = logged(1, 8, 0, 1);
        decca.record.ref_track = Some("Decca".into());
        decca.offset = 92;
        s.reference = Some("Vla".into());
        s.display = Some(between_takes(8, 9));
        let mut v = display_view(s.display.as_ref());
        apply_offset(&mut v, &s, std::slice::from_ref(&decca));
        assert_eq!((v.take, v.next), (Some(8), Some(9)));
        s.reference = Some("Decca".into());
        let mut v = display_view(s.display.as_ref());
        apply_offset(&mut v, &s, std::slice::from_ref(&decca));
        assert_eq!(v.take, Some(100));

        // Unverified state: still no number (rule 1).
        s.display = Some(Display {
            status: Status::Dimmed,
            shown: None,
        });
        let mut v = display_view(s.display.as_ref());
        apply_offset(&mut v, &s, &[]);
        assert_eq!((v.take, v.next), (None, None));
        assert!(set_next(&mut s, Some(5)).is_err(), "next number unknown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn undone_take_is_one_whose_reference_file_is_gone_or_newer() {
        let dir = std::env::temp_dir().join(format!("tb-undo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let now = agent_ms(std::time::SystemTime::now());
        let take = |files: &[&str], recorded_at: i64| {
            let mut t = logged(1, 7, 0, 1);
            t.record.ref_track = Some("Vla".into());
            t.record.files = files.iter().map(|f| f.to_string()).collect();
            t.record.recorded_at = recorded_at;
            t.record.rec_ms = 2000;
            t
        };
        std::fs::write(dir.join("Vla.06_07.wav"), b"x").unwrap();
        // The file on disk is this take's (born during it).
        assert!(!undone(&take(&["Vla.06_07.wav"], now - 500), &dir));
        // The same name, born long after this take: Undo, then the next take.
        assert!(undone(&take(&["Vla.06_07.wav"], now - 60_000), &dir));
        // Gone from disk.
        assert!(undone(&take(&["Vla.06_06.wav"], now), &dir));
        // Only another track's file is gone: not undone.
        assert!(!undone(
            &take(&["Vla.06_07.wav", "Vc_03.wav"], now - 500),
            &dir
        ));
        // No reference file at all (take without a file): nothing to judge.
        assert!(!undone(&take(&["Vc_03.wav"], now), &dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovery_tells_a_reused_file_name_from_the_logged_one() {
        let mut t = logged(1, 7, 0, 1);
        t.record.files = vec!["Vla.06_07.wav".into()];
        t.record.recorded_at = 10_000;
        t.record.rec_ms = 2_000;
        let takes = [t];
        // The logged take's own file (cue file born just before REC).
        assert!(is_logged(&takes, "Vla.06_07.wav", Some(9_900)));
        // Same name, born after an Undo: a new take that recovery must add.
        assert!(!is_logged(&takes, "Vla.06_07.wav", Some(20_000)));
        assert!(!is_logged(&takes, "Vla.06_08.wav", Some(9_900)));
    }

    #[test]
    fn agent_entry_replaces_the_recovered_one() {
        let mut s = state();
        let dir = std::env::temp_dir().join(format!("tb-dup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        s.log = Some(TakeLog::open(&dir, &dir.join("cache"), "x").unwrap());
        // An older take with the same file name (before an Undo) stays.
        let mut old = logged(0, 7, 0, 1).record;
        old.files = vec!["Vla_07.wav".into()];
        old.recorded_at = 1_000;
        let log = s.log.as_mut().unwrap();
        log.add(&old, &Label::default(), 0, TcRate::integer(25), true)
            .unwrap();
        // Recovery found the file (born 100 ms before REC) during the settle second.
        let mut recovered = old.clone();
        recovered.recorded_at = 59_900;
        log.add(&recovered, &Label::default(), 0, TcRate::integer(25), true)
            .unwrap();
        let mut r = old.clone();
        r.recorded_at = 60_000;
        r.rec_ms = 3_000;
        on_take(&mut s, &r, TcRate::integer(25));
        let takes = s.log.as_ref().unwrap().takes().unwrap();
        assert_eq!(takes.len(), 2);
        assert_eq!(takes[0].record.recorded_at, 1_000);
        assert!(!takes[1].recovered);
        assert_eq!(takes[1].record.recorded_at, 60_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovery_groups_channel_files_of_one_pass_only() {
        let mut r = logged(0, 7, 0, 1).record;
        r.files = vec!["Vla.02_07.L.wav".into()];
        r.recorded_at = 10_000;
        assert!(
            same_pass(&r, "Vla.02", 7, Some(10_020)),
            ".R of the same pass"
        );
        assert!(!same_pass(&r, "Vla.01", 7, Some(10_020)), "other playlist");
        assert!(
            !same_pass(&r, "Vla.02", 7, Some(40_000)),
            "later pass, same name"
        );
        assert!(!same_pass(&r, "Vla.02", 8, Some(10_020)));
    }

    #[test]
    fn take_under_the_cursor() {
        let takes = vec![logged(1, 14, 1000, 500), logged(2, 15, 2000, 500)];
        assert_eq!(take_at(&takes, 1200).map(|t| t.id), Some(1));
        assert_eq!(take_at(&takes, 1500), None, "end is exclusive");
        assert_eq!(take_at(&takes, 2499).map(|t| t.id), Some(2));
        assert_eq!(take_at(&takes, 10), None);
        // Overlapping takes (recorded over the same place): the newest wins.
        let takes = vec![logged(1, 14, 1000, 500), logged(2, 16, 1100, 500)];
        assert_eq!(take_at(&takes, 1200).map(|t| t.id), Some(2));
        // An undone take is not played: the older take under it is.
        let mut undone = logged(2, 16, 1100, 500);
        undone.deleted = true;
        let takes = vec![logged(1, 14, 1000, 500), undone];
        assert_eq!(take_at(&takes, 1200).map(|t| t.id), Some(1));
    }

    #[test]
    fn playlist_files_count_for_recovery() {
        // The recovery filter accepts `Decca.01_14` for the reference `Decca`.
        let t = watcher::name::parse("Decca.01_14.wav");
        let track = t.take().unwrap().track.clone();
        assert!(
            track
                .strip_prefix("Decca.")
                .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
        );
    }
}
