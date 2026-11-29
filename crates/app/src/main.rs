//! TakeBoard Mac app: the agent runs inside (local mode), the take log is kept in SQLite in
//! the session folder, and two windows show the take number and the log.
//!
//! The app never takes focus by itself: windows only change their content, so Pro Tools
//! keeps the keyboard when REC starts.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent::{AgentEvent, Control, Options, PtslHost, TrackInfo};
use ptsl::ClientConfig;
use serde::Serialize;
use tauri::{Emitter, Manager};
use tb_core::log::{Label, LoggedTake, TakeLog, keys};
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
    /// Label of each take as it was when its REC started, keyed by REC start time: a label
    /// typed for the next take during REC or the settle second must not land on this one.
    rec_labels: Vec<(i64, Label)>,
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
    warnings: Vec<&'static str>,
}

#[derive(Serialize, Clone)]
struct TakeView {
    id: i64,
    take: Option<u32>,
    tc_start: Option<String>,
    tc_end: Option<String>,
    duration: Option<f64>,
    work: String,
    movement: String,
    bars: String,
    hidden: bool,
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
            warnings: Vec::new(),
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
            warnings: s.warnings.iter().map(|w| w.text()).collect(),
        },
        None => DisplayView {
            status,
            message,
            ..display_view(None)
        },
    }
}

fn take_view(t: &LoggedTake) -> TakeView {
    let r = &t.record;
    let mut notes = Vec::new();
    if t.recovered {
        notes.push("recovered after restart".to_string());
    }
    if r.no_file {
        notes.push("no file on reference track".to_string());
    }
    if r.fallback {
        notes.push("number from other tracks".to_string());
    }
    if r.punches > 1 {
        notes.push(format!("{} punch-ins", r.punches));
    }
    if !r.mismatch.is_empty() {
        let m: Vec<String> = r.mismatch.iter().map(|(t, n)| format!("{t} {n}")).collect();
        notes.push(format!("other numbers: {}", m.join(", ")));
    }
    TakeView {
        id: t.id,
        take: r.take,
        tc_start: t.tc_start.clone(),
        tc_end: t.tc_end.clone(),
        duration: r.duration_secs(),
        work: t.label.work.clone(),
        movement: t.label.movement.clone(),
        bars: t.label.bars.clone(),
        hidden: t.hidden,
        notes,
        recorded_at: r.recorded_at,
    }
}

/// The newest logged take whose file covers `pos` (works while clips stay where they were
/// recorded).
fn take_at(takes: &[LoggedTake], pos: u64) -> Option<&LoggedTake> {
    takes.iter().rev().find(|t| {
        let r = &t.record;
        matches!((r.tc_start_samples, r.frames), (Some(s), Some(f)) if f > 0 && pos >= s && pos < s + f)
    })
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
            take: t.record.take,
            label: [&t.label.work, &t.label.movement, &t.label.bars]
                .iter()
                .filter(|x| !x.trim().is_empty())
                .map(|x| x.as_str())
                .collect::<Vec<_>>()
                .join(" · "),
        });
    StateView {
        session: s
            .audio_dir
            .as_ref()
            .and_then(|d| d.parent())
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned()),
        log_path: s.log.as_ref().map(|l| l.path().display().to_string()),
        log_in_session: s.log.as_ref().is_some_and(TakeLog::in_session_folder),
        tracks: s
            .tracks
            .iter()
            .map(|t| TrackView {
                name: t.name.clone(),
                armed: t.armed,
            })
            .collect(),
        reference: s.reference.clone(),
        label: LabelView {
            work: s.label.work.clone(),
            movement: s.label.movement.clone(),
            bars: s.label.bars.clone(),
        },
        takes: logged.iter().rev().map(take_view).collect(),
        display: display_view(s.display.as_ref()),
        on_top: s.on_top,
        note: s.note.clone(),
        cursor,
        playing: s.playing,
    }
}

fn publish(app: &tauri::AppHandle, s: &AppState) {
    let _ = app.emit("state", state_view(s));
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
            if let Ok(Some(r)) = log.setting(keys::REFERENCE) {
                let _ = s.controls.send(Control::SetReference(r));
            }
            s.log = Some(log);
        }
        Err(e) => s.note = Some(format!("Cannot open the take log: {e}")),
    }
    s.audio_dir = Some(audio_dir);
}

/// Remembers the label when a REC (punch-in) starts.
fn on_display(s: &mut AppState, d: Display) {
    if let Some(since) = d.shown.as_ref().filter(|x| x.rec).and_then(|x| x.rec_since)
        && !s.rec_labels.iter().any(|(t, _)| *t == since)
    {
        s.rec_labels.push((since, s.label.clone()));
    }
    s.display = Some(d);
}

fn on_take(s: &mut AppState, record: &TakeRecord, tc_rate: TcRate) {
    // The label from when this take started; the current one only if REC was never seen.
    let label = s
        .rec_labels
        .iter()
        .find(|(t, _)| *t == record.recorded_at)
        .map(|(_, l)| l.clone())
        .unwrap_or_else(|| s.label.clone());
    s.rec_labels.retain(|(t, _)| *t > record.recorded_at);
    if let Some(log) = s.log.as_mut()
        && let Err(e) = log.add(record, &label, tc_rate, false)
    {
        s.note = Some(format!("Cannot write the take log: {e}"));
    }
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
    let tc_rate = s.tc_rate;
    let Some(log) = s.log.as_mut() else {
        return;
    };
    let (Ok(logged), Ok(since)) = (log.logged_files(), log.created_at()) else {
        return;
    };
    let Ok(files) = watch::scan_takes(&dir) else {
        return;
    };
    // One entry per take number (non-interleaved .L/.R files are one take).
    let mut missing: Vec<TakeRecord> = Vec::new();
    for f in files {
        let on_ref = f.name.track == reference
            || f.name
                .track
                .strip_prefix(&format!("{reference}."))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        let file_name = f
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let born = f.created.map(agent_ms);
        if !on_ref || logged.contains(&file_name) || born.is_none_or(|b| b <= since) {
            continue;
        }
        let Ok(h) = bwf::read(&f.path) else { continue };
        if !h.header_finalized {
            // Still being recorded: the agent logs it when it stops.
            continue;
        }
        if let Some(r) = missing.iter_mut().find(|r| r.take == Some(f.name.take)) {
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
        let _ = log.add(&record, &label, tc_rate, true);
    }
}

fn agent_ms(t: std::time::SystemTime) -> i64 {
    t.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn on_agent_event(app: &tauri::AppHandle, shared: &Shared, ev: AgentEvent) {
    let mut s = shared.lock().expect("state lock");
    match ev {
        AgentEvent::Display(d) => on_display(&mut s, d),
        AgentEvent::Take { record, tc_rate } => on_take(&mut s, &record, tc_rate),
        AgentEvent::Session(opened) => on_session(&mut s, opened),
        AgentEvent::Tracks(t) => s.tracks = t,
        AgentEvent::Reference(r) => on_reference(&mut s, r),
        AgentEvent::Note(n) => tracing::info!("{n}"),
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

/// Shows the take window again after it was closed.
#[tauri::command]
fn show_take_window(app: tauri::AppHandle) -> Result<(), String> {
    match app.get_webview_window("take") {
        Some(w) => w.show().map_err(|e| e.to_string()),
        None => Err("take window missing".into()),
    }
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(
            std::env::var("TAKEBOARD_LOG").unwrap_or_else(|_| "warn".into()),
        ))
        .init();

    let (controls, control_rx) = mpsc::unbounded_channel();
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_state,
            set_reference,
            set_label,
            edit_take,
            set_hidden,
            set_on_top,
            show_take_window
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
        }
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
            .find(|(t, _)| *t == 1000)
            .map(|(_, l)| l.work.clone());
        assert_eq!(label.as_deref(), Some("Dvořák 9"));
        let mut r = logged(0, 9, 0, 1).record;
        r.recorded_at = 1000;
        on_take(&mut s, &r, TcRate::integer(25));
        assert!(s.rec_labels.is_empty(), "snapshot used up");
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
