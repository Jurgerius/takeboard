//! `tb-probe files`: watch Audio Files, relate new files to REC start/stop, read BWF.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result, bail};
use ptsl::types::RecState;
use ptsl::{Client, ClientConfig};
use watcher::{BwfInfo, FileEvent, FolderWatcher, ParsedName, TcRate, bwf, name, timecode, watch};

use crate::util::{Clock, local_path, rec_label, utc_hms};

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
    let mut ticker = tokio::time::interval(Duration::from_millis(args.interval_ms));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let settle = Duration::from_millis(args.settle_ms);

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

            _ = ticker.tick(), if client.is_some() => {
                let c = client.as_ref().expect("checked");
                let state = match c.transport_state().await {
                    Ok(s) => s.rec_state(),
                    Err(e) => {
                        if rec != Some(RecState::Unknown) {
                            println!("{}  CONNECTION LOST / UNKNOWN: {e}", clock.now());
                        }
                        RecState::Unknown
                    }
                };
                if rec != Some(state) {
                    let was_rec = rec == Some(RecState::Recording);
                    if state == RecState::Recording {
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
                    } else if was_rec {
                        let now = Instant::now();
                        let started = current.as_ref().map_or(now, |t| t.started);
                        println!("{}  ==== REC STOP ({:.2} s), now {}", clock.now(), (now - started).as_secs_f64(), rec_label(state));
                        if let Some(mut t) = current.take() {
                            t.stopped = Some(now);
                            finishing.push((tokio::time::Instant::now() + settle, t));
                        }
                    } else if state == RecState::Unknown || rec.is_none() {
                        println!("{}  transport: {}", clock.now(), rec_label(state));
                    }
                    rec = Some(state);
                }
            }

            _ = sleep_until(next_deadline), if next_deadline.is_some() => {
                let (_, take) = finishing.remove(0);
                finalize(client.as_ref(), &dir, take, tc_rate, session_rate).await;
            }
        }
    }

    for (_, take) in finishing.drain(..) {
        finalize(client.as_ref(), &dir, take, tc_rate, session_rate).await;
    }
    if let Some(take) = current.take() {
        println!("(REC still running at exit)");
        finalize(client.as_ref(), &dir, take, tc_rate, session_rate).await;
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

async fn sleep_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(d).await,
        None => std::future::pending().await,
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

async fn finalize(
    client: Option<&Client>,
    dir: &Path,
    take: TakeRun,
    tc_rate: TcRate,
    session_rate: Option<u32>,
) {
    let rec_secs = take.stopped.map(|s| (s - take.started).as_secs_f64());
    println!(
        "---- take summary: REC {} s, {} new file(s)",
        rec_secs.map_or("?".into(), |s| format!("{s:.2}")),
        take.files.len()
    );
    if take.files.is_empty() {
        println!("     no new file for this REC (false start? QuickPunch? file appears later?)");
    }

    let media = match client {
        Some(c) if c.capabilities().media_file_info => c.audio_file_locations().await.ok(),
        _ => None,
    };

    let mut takes_by_track: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for f in &take.files {
        let name = file_name(&f.path);
        let first_seen = signed_ms(f.seen_at, take.started);
        println!(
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
                println!("       final: {}", bwf_summary(&info, tc_rate));
                if let Some(sr) = session_rate
                    && info.sample_rate != sr
                {
                    println!(
                        "       !! file sample rate {} differs from session {sr}",
                        info.sample_rate
                    );
                }
                if let (Some(c), Some(files)) = (client, &media) {
                    compare_media_info(c, files, &f.path, &info).await;
                }
            }
            Err(e) => println!("       final: cannot read BWF: {e}"),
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
        println!(
            "     takes in this REC: {}  ({consistent})",
            list.join(", ")
        );
    }
    if let Ok(existing) = watch::scan_takes(dir) {
        print_latest(&existing);
    }
    println!();
}

async fn compare_media_info(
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
        println!("       GetMediaFileInfo: file not in GetFileLocation list (yet)");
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
            println!(
                "       GetMediaFileInfo: original_timestamp {} ({}) [{ts_cmp}], length {} ({}) [{len_cmp}]",
                a.original_timestamp.location,
                a.original_timestamp.time_type,
                a.length.length,
                a.length.time_type
            );
        }
        Err(e) => println!("       GetMediaFileInfo failed: {e}"),
    }
}

fn print_latest(takes: &[watch::TakeFile]) {
    let mut tracks: Vec<&str> = takes.iter().map(|t| t.name.track.as_str()).collect();
    tracks.sort_unstable();
    tracks.dedup();
    if tracks.is_empty() {
        return;
    }
    let latest: Vec<String> = tracks
        .iter()
        .filter_map(|tr| watch::latest_take(takes, tr).map(|t| format!("{tr} → {}", t.name.take)))
        .collect();
    println!(
        "     current take (newest file) per track: {}",
        latest.join(", ")
    );
}
