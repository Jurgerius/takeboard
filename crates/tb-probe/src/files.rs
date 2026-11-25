//! `tb-probe files`: watch Audio Files, relate new files to REC start/stop, read BWF.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result, bail};
use ptsl::types::{RecState, TransportState};
use ptsl::{Client, ClientConfig};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use watcher::{BwfInfo, FileEvent, FolderWatcher, ParsedName, TcRate, bwf, name, timecode, watch};

use crate::util::{
    Clock, STALE_AFTER, local_path, rec_label, sleep_until, transport_state_watched, utc_hms,
};

#[derive(clap::Args, Debug)]
pub struct FilesArgs {
    /// Audio Files folder to watch (default: `<session folder>/Audio Files` from PTSL).
    /// With --dir the probe also runs without Pro Tools (no REC timing).
    #[arg(long)]
    dir: Option<PathBuf>,
    /// Transport poll interval in milliseconds.
    #[arg(long, default_value_t = 100)]
    interval_ms: u64,
    /// Wait after REC stop before reading the final BWF headers, in milliseconds.
    #[arg(long, default_value_t = 1000)]
    settle_ms: u64,
    /// Timecode fps used when PTSL does not provide it.
    #[arg(long, default_value_t = 25)]
    fps: u32,
}

struct NewFile {
    path: PathBuf,
    parsed: ParsedName,
    seen_at: Instant,
}

struct TakeRun {
    started: Instant,
    started_wall: SystemTime,
    stopped: Option<Instant>,
    files: Vec<NewFile>,
}

/// What the transport poller task reports to the main loop.
enum TransportMsg {
    State(TransportState),
    /// No valid answer for [`STALE_AFTER`]; the call is still running.
    Stale,
    Error(String),
}

/// Polls `GetTransportState` in its own task, so a slow answer never blocks file events
/// and a stale state is reported while the call is still running.
fn spawn_transport_poller(
    client: Client,
    interval: Duration,
    tx: mpsc::UnboundedSender<TransportMsg>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_valid: Option<Instant> = None;
        let mut stale_sent = false;
        loop {
            // The state goes stale between polls too (an interval above 300 ms).
            let stale_at = last_valid.map(|t| tokio::time::Instant::from_std(t + STALE_AFTER));
            tokio::select! {
                _ = ticker.tick() => {}
                _ = sleep_until(stale_at), if stale_at.is_some() && !stale_sent => {
                    stale_sent = true;
                    if tx.send(TransportMsg::Stale).is_err() {
                        break;
                    }
                    continue;
                }
            }
            let result = transport_state_watched(&client, last_valid, || {
                if !stale_sent {
                    stale_sent = true;
                    let _ = tx.send(TransportMsg::Stale);
                }
            })
            .await;
            let msg = match result {
                Ok(s) => {
                    last_valid = Some(Instant::now());
                    stale_sent = false;
                    TransportMsg::State(s)
                }
                Err(e) => TransportMsg::Error(e.to_string()),
            };
            if tx.send(msg).is_err() {
                break;
            }
        }
    })
}

pub async fn run(config: &ClientConfig, args: &FilesArgs) -> Result<()> {
    let client = match Client::connect(config.clone()).await {
        Ok(c) => Some(c),
        Err(e) if args.dir.is_some() => {
            println!("PTSL not available ({e}); watching files only, no REC timing.");
            None
        }
        Err(e) => {
            return Err(e).context("connecting to PTSL (use --dir to watch without Pro Tools)");
        }
    };

    let dir = match (&args.dir, &client) {
        (Some(d), _) => d.clone(),
        (None, Some(c)) => {
            let p = c.session_path().await.context("GetSessionPath")?;
            let session = local_path(&p.session_path.path)
                .with_context(|| format!("no session open? path = {:?}", p.session_path.path))?;
            session
                .parent()
                .context("session path has no parent")?
                .join("Audio Files")
        }
        (None, None) => unreachable!(),
    };
    if !dir.is_dir() {
        bail!("{} is not a folder", dir.display());
    }
    let dir = dir.canonicalize().unwrap_or(dir);

    let tc_rate = match &client {
        Some(c) => match c.session_timecode_rate().await.ok().and_then(|r| r.rate()) {
            Some(r) => TcRate {
                nominal_fps: r.nominal_fps,
                fps: r.fps,
                drop_frame: r.drop_frame,
            },
            None => TcRate::integer(args.fps),
        },
        None => TcRate::integer(args.fps),
    };
    let session_rate = match &client {
        Some(c) => c.session_sample_rate().await.ok().and_then(|r| r.hz()),
        None => None,
    };

    println!("watching {}", dir.display());
    println!(
        "TC {:.3} fps{}, session sample rate {}",
        tc_rate.fps,
        if tc_rate.drop_frame { " DF" } else { "" },
        session_rate.map_or("?".into(), |r| format!("{r} Hz"))
    );
    let existing = watch::scan_takes(&dir).unwrap_or_default();
    println!("{} take file(s) already in the folder", existing.len());
    print_latest(&existing);
    println!("Ctrl+C to stop\n");

    let mut fw = FolderWatcher::new(&dir).context("starting folder watcher")?;
    let clock = Clock::start();
    let settle = Duration::from_millis(args.settle_ms);
    let (tx, mut transport_rx) = mpsc::unbounded_channel();
    let poller = client
        .clone()
        .map(|c| spawn_transport_poller(c, Duration::from_millis(args.interval_ms), tx.clone()));
    drop(tx);
    // Take summaries run in their own tasks so metadata queries never stall the watch loop.
    let mut summaries: Vec<JoinHandle<()>> = Vec::new();

    let mut rec: Option<RecState> = None;
    let mut current: Option<TakeRun> = None;
    let mut finishing: Vec<(tokio::time::Instant, TakeRun)> = Vec::new();
    let mut last_rec_start: Option<Instant> = None;
    // Pro Tools creates the file during the short cue phase, often before the probe sees
    // `Recording`. Files seen while not recording wait here and join a REC that starts soon.
    let mut pre_rec: Vec<NewFile> = Vec::new();
    const PRE_REC_WINDOW: Duration = Duration::from_millis(1000);

    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    loop {
        let next_deadline = finishing.first().map(|(d, _)| *d);
        tokio::select! {
            _ = &mut ctrl_c => break,

            ev = fw.next() => match ev {
                None => { println!("{}  folder watcher stopped", clock.now()); break; }
                Some(Err(e)) => println!("{}  FOLDER WATCH ERROR: {e}", clock.now()),
                Some(Ok(FileEvent::Created { path, .. })) => {
                    let f = on_created(&clock, &path, last_rec_start, current.as_ref(), tc_rate);
                    match current.as_mut() {
                        Some(t) => t.files.push(f),
                        // Right after a stop: a late file of the take that just ended.
                        None if !finishing.is_empty() => {
                            if let Some((_, t)) = finishing.last_mut() { t.files.push(f) }
                        }
                        None => pre_rec.push(f),
                    }
                }
                Some(Ok(FileEvent::Removed { path, .. })) => {
                    println!("{}  removed  {}", clock.now(), file_name(&path));
                }
                Some(Ok(FileEvent::Modified { .. })) => {}
            },

            Some(msg) = transport_rx.recv(), if poller.is_some() => {
                let state = match msg {
                    TransportMsg::State(s) => s.rec_state_after(rec.unwrap_or(RecState::Unknown)),
                    TransportMsg::Stale => {
                        if rec != Some(RecState::Unknown) {
                            println!(
                                "{}  STALE / UNKNOWN: no valid answer for {} ms",
                                clock.now(),
                                STALE_AFTER.as_millis()
                            );
                        }
                        RecState::Unknown
                    }
                    TransportMsg::Error(e) => {
                        if rec != Some(RecState::Unknown) {
                            println!("{}  CONNECTION LOST / UNKNOWN: {e}", clock.now());
                        }
                        RecState::Unknown
                    }
                };
                if rec != Some(state) {
                    match state {
                        RecState::Recording if current.is_none() => {
                            let now = Instant::now();
                            println!("{}  ==== REC START", clock.now());
                            last_rec_start = Some(now);
                            let early: Vec<NewFile> = pre_rec
                                .drain(..)
                                .filter(|f| now.duration_since(f.seen_at) <= PRE_REC_WINDOW)
                                .collect();
                            for f in &early {
                                println!(
                                    "              {} was created {:.0} ms before REC was detected (cue phase)",
                                    file_name(&f.path),
                                    now.duration_since(f.seen_at).as_secs_f64() * 1000.0
                                );
                            }
                            current = Some(TakeRun { started: now, started_wall: SystemTime::now(), stopped: None, files: early });
                        }
                        // An unknown stretch inside a take does not end it; only a known stop does.
                        RecState::NotRecording if current.is_some() => {
                            let now = Instant::now();
                            if let Some(mut t) = current.take() {
                                println!("{}  ==== REC STOP ({:.2} s), now {}", clock.now(), (now - t.started).as_secs_f64(), rec_label(state));
                                t.stopped = Some(now);
                                finishing.push((tokio::time::Instant::now() + settle, t));
                            }
                        }
                        _ => println!("{}  transport: {}", clock.now(), rec_label(state)),
                    }
                    rec = Some(state);
                }
            }

            _ = sleep_until(next_deadline), if next_deadline.is_some() => {
                let (_, take) = finishing.remove(0);
                summaries.retain(|h| !h.is_finished());
                summaries.push(tokio::spawn(finalize(client.clone(), dir.clone(), take, tc_rate, session_rate)));
            }
        }
    }

    if let Some(p) = poller {
        p.abort();
    }
    for h in summaries {
        let _ = h.await;
    }
    for (_, take) in finishing.drain(..) {
        finalize(client.clone(), dir.clone(), take, tc_rate, session_rate).await;
    }
    if let Some(take) = current.take() {
        println!("(REC still running at exit)");
        finalize(client.clone(), dir.clone(), take, tc_rate, session_rate).await;
    }
    Ok(())
}

/// `a - b` in milliseconds, negative when `a` is earlier.
fn signed_ms(a: Instant, b: Instant) -> f64 {
    if a >= b {
        (a - b).as_secs_f64() * 1000.0
    } else {
        -((b - a).as_secs_f64() * 1000.0)
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn describe(parsed: &ParsedName) -> String {
    match parsed {
        ParsedName::Take(t) => format!(
            "track={:?} take={}{}",
            t.track,
            t.take,
            t.channel
                .as_ref()
                .map(|c| format!(" channel={c}"))
                .unwrap_or_default()
        ),
        ParsedName::EditClip {
            track, take, clip, ..
        } => {
            format!("EDIT CLIP track={track:?} take={take} clip={clip} (not a new take)")
        }
        ParsedName::Other => "not a take file".into(),
    }
}

fn on_created(
    clock: &Clock,
    path: &Path,
    last_rec_start: Option<Instant>,
    current: Option<&TakeRun>,
    tc_rate: TcRate,
) -> NewFile {
    let seen_at = Instant::now();
    let name = file_name(path);
    let parsed = name::parse(&name);
    let since_rec = match (current, last_rec_start) {
        (Some(_), Some(t)) => format!("{:+.0} ms after REC start", signed_ms(seen_at, t)),
        _ => "while not recording (joins a REC that starts within 1 s)".into(),
    };
    println!("{}  new file {name}", clock.now());
    println!("              parser:   {}", describe(&parsed));
    println!("              timing:   seen {since_rec}");
    if let Some(t) = current
        && let Some(birth) = std::fs::metadata(path).ok().and_then(|m| m.created().ok())
    {
        let d = birth
            .duration_since(t.started_wall)
            .map(|d| d.as_secs_f64() * 1000.0)
            .unwrap_or_else(|e| -(e.duration().as_secs_f64() * 1000.0));
        println!(
            "              birth:    {} ({d:+.0} ms vs REC detected)",
            utc_hms(birth)
        );
    }
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    match bwf::read(path) {
        Ok(info) => println!(
            "              at creation ({size} B): {}",
            bwf_summary(&info, tc_rate)
        ),
        Err(e) => println!("              at creation ({size} B): header not readable yet: {e}"),
    }
    NewFile {
        path: path.to_path_buf(),
        parsed,
        seen_at,
    }
}

fn bwf_summary(info: &BwfInfo, tc_rate: TcRate) -> String {
    let tr = match info.time_reference {
        Some(tr) => format!(
            "TimeReference {tr} = {}",
            timecode::from_samples(tr, info.sample_rate, tc_rate)
        ),
        None => "no bext/TimeReference".into(),
    };
    format!(
        "{tr}; {} ch {} Hz {} bit; {} frames = {:.3} s{}",
        info.channels,
        info.sample_rate,
        info.bits_per_sample,
        info.frames,
        info.duration_secs(),
        if info.header_finalized {
            ""
        } else {
            " (header not final)"
        }
    )
}

/// Prints the summary of one take as a single block (it runs in its own task, so its
/// lines must not interleave with the live output).
async fn finalize(
    client: Option<Client>,
    dir: PathBuf,
    take: TakeRun,
    tc_rate: TcRate,
    session_rate: Option<u32>,
) {
    let mut out = String::new();
    let client = client.as_ref();
    let rec_secs = take.stopped.map(|s| (s - take.started).as_secs_f64());
    let _ = writeln!(
        out,
        "---- take summary: REC {} s, {} new file(s)",
        rec_secs.map_or("?".into(), |s| format!("{s:.2}")),
        take.files.len()
    );
    if take.files.is_empty() {
        let _ = writeln!(
            out,
            "     no new file for this REC (false start? QuickPunch? file appears later?)"
        );
    }

    let media = match client {
        Some(c) if c.capabilities().media_file_info => c.audio_file_locations().await.ok(),
        _ => None,
    };

    let mut takes_by_track: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for f in &take.files {
        let name = file_name(&f.path);
        let first_seen = signed_ms(f.seen_at, take.started);
        let _ = writeln!(
            out,
            "     {name}  ({})  first seen {first_seen:+.0} ms",
            describe(&f.parsed)
        );
        if let ParsedName::Take(t) = &f.parsed {
            takes_by_track
                .entry(t.track.clone())
                .or_default()
                .push(t.take);
        }
        match bwf::read(&f.path) {
            Ok(info) => {
                let _ = writeln!(out, "       final: {}", bwf_summary(&info, tc_rate));
                if let Some(sr) = session_rate
                    && info.sample_rate != sr
                {
                    let _ = writeln!(
                        out,
                        "       !! file sample rate {} differs from session {sr}",
                        info.sample_rate
                    );
                }
                if let (Some(c), Some(files)) = (client, &media) {
                    compare_media_info(&mut out, c, files, &f.path, &info).await;
                }
            }
            Err(e) => {
                let _ = writeln!(out, "       final: cannot read BWF: {e}");
            }
        }
    }

    if !takes_by_track.is_empty() {
        let list: Vec<String> = takes_by_track
            .iter()
            .map(|(track, takes)| {
                format!(
                    "{track}={}",
                    takes
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join("/")
                )
            })
            .collect();
        let mut all: Vec<u32> = takes_by_track.values().flatten().copied().collect();
        all.sort_unstable();
        all.dedup();
        let consistent = if all.len() == 1 {
            "same take number on all tracks"
        } else {
            "!! take numbers differ between tracks"
        };
        let _ = writeln!(
            out,
            "     takes in this REC: {}  ({consistent})",
            list.join(", ")
        );
    }
    if let Ok(existing) = watch::scan_takes(&dir) {
        let _ = writeln!(out, "{}", latest_line(&existing));
    }
    println!("{out}");
}

async fn compare_media_info(
    out: &mut String,
    client: &Client,
    files: &[ptsl::types::FileLocation],
    path: &Path,
    info: &BwfInfo,
) {
    let name = file_name(path);
    let found = files.iter().find(|f| {
        local_path(&f.path).is_some_and(|p| p == path)
            || Path::new(&f.path)
                .file_name()
                .is_some_and(|n| n.to_string_lossy() == name)
            || f.path.ends_with(&format!(":{name}"))
    });
    let Some(loc) = found else {
        let _ = writeln!(
            out,
            "       GetMediaFileInfo: file not in GetFileLocation list (yet)"
        );
        return;
    };
    match client.media_file_info(&loc.file_id).await {
        Ok(m) => {
            let a = m.audio_file_info;
            let ts = a.original_timestamp.location.trim().parse::<u64>().ok();
            let ts_cmp = match (ts, info.time_reference) {
                (Some(p), Some(b)) if p == b => "match".to_string(),
                (Some(p), Some(b)) => format!("DIFF {:+}", p as i64 - b as i64),
                _ => "n/a".into(),
            };
            let len_cmp = if a.length.length as u64 == info.frames {
                "match".to_string()
            } else {
                format!("DIFF {:+}", a.length.length - info.frames as i64)
            };
            let _ = writeln!(
                out,
                "       GetMediaFileInfo: original_timestamp {} ({}) [{ts_cmp}], length {} ({}) [{len_cmp}]",
                a.original_timestamp.location,
                a.original_timestamp.time_type,
                a.length.length,
                a.length.time_type
            );
        }
        Err(e) => {
            let _ = writeln!(out, "       GetMediaFileInfo failed: {e}");
        }
    }
}

fn print_latest(takes: &[watch::TakeFile]) {
    if !takes.is_empty() {
        println!("{}", latest_line(takes));
    }
}

fn latest_line(takes: &[watch::TakeFile]) -> String {
    let mut tracks: Vec<&str> = takes.iter().map(|t| t.name.track.as_str()).collect();
    tracks.sort_unstable();
    tracks.dedup();
    let latest: Vec<String> = tracks
        .iter()
        .filter_map(|tr| watch::latest_take(takes, tr).map(|t| format!("{tr} → {}", t.name.take)))
        .collect();
    format!(
        "     current take (newest file) per track: {}",
        latest.join(", ")
    )
}
