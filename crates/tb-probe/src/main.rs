//! `tb-probe`: phase 1 spike tool. Talks to Pro Tools over PTSL (read-only) and watches the
//! session's Audio Files folder, printing what TakeBoard will rely on.

mod files;
mod stats;
mod util;

use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use clap::{Parser, Subcommand};
use ptsl::types::RecState;
use ptsl::{Client, ClientConfig, Command, EventKind, RpcMode, Version};
use tokio_stream::StreamExt as _;

use crate::stats::LatencyStats;
use crate::util::{Clock, STALE_AFTER, rec_label, sleep_until, transport_state_watched};

#[derive(Parser, Debug)]
#[command(
    name = "tb-probe",
    version,
    about = "TakeBoard phase 1 probe (read-only PTSL client)"
)]
struct Cli {
    /// PTSL address (Pro Tools accepts local connections only).
    #[arg(long, global = true, default_value = "http://localhost:31416")]
    address: String,
    /// Per-command timeout in milliseconds.
    #[arg(long, global = true, default_value_t = 2000)]
    timeout_ms: u64,
    /// Use unary SendGrpcRequest instead of the streaming RPC (for latency comparison).
    #[arg(long, global = true)]
    unary: bool,
    /// Client API version sent in request headers, e.g. 2023.3.0 (default: SDK version).
    #[arg(long, global = true, value_parser = parse_version)]
    client_version: Option<Version>,
    /// Debug logging.
    #[arg(short, long, global = true)]
    verbose: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// PTSL host version and detected capabilities.
    Version,
    /// Session name, path, sample rate, timecode rate, start time.
    Session,
    /// Tracks: name, type, format, record enable.
    Tracks,
    /// Poll GetTransportState, print state changes; latency statistics on Ctrl+C.
    Watch {
        /// Poll interval in milliseconds.
        #[arg(long, default_value_t = 100)]
        interval_ms: u64,
    },
    /// Subscribe to SessionOpened/SessionClosed/TrackRecordEnabledStateChanged (2025.06+).
    Events,
    /// Watch the session's Audio Files folder and analyse every new file.
    Files(files::FilesArgs),
    /// Send any allowlisted (read-only) command and print the raw JSON response.
    Raw {
        /// Command name, e.g. GetSessionInterleavedState or CId_GetRecordMode.
        command: String,
        /// Request body JSON.
        #[arg(default_value = "")]
        body: String,
    },
}

fn parse_version(s: &str) -> Result<Version, String> {
    let parts: Vec<i32> = s
        .split('.')
        .map(|p| p.parse::<i32>().map_err(|e| format!("{s}: {e}")))
        .collect::<Result<_, _>>()?;
    match parts.as_slice() {
        [a] => Ok(Version::new(*a, 0, 0)),
        [a, b] => Ok(Version::new(*a, *b, 0)),
        [a, b, c] => Ok(Version::new(*a, *b, *c)),
        _ => Err(format!("{s}: expected YEAR[.MINOR[.REVISION]]")),
    }
}

impl Cli {
    fn config(&self) -> ClientConfig {
        let mut c = ClientConfig {
            address: self.address.clone(),
            timeout: Duration::from_millis(self.timeout_ms),
            rpc_mode: if self.unary {
                RpcMode::Unary
            } else {
                RpcMode::Streaming
            },
            ..ClientConfig::default()
        };
        if let Some(v) = self.client_version {
            c.header_version = v;
        }
        c
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let filter = if cli.verbose {
        "debug,h2=info,hyper=info,tower=info"
    } else {
        "warn"
    };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| filter.into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let config = cli.config();
    match &cli.cmd {
        Cmd::Version => cmd_version(&config).await,
        Cmd::Session => cmd_session(&connect(&config).await?).await,
        Cmd::Tracks => cmd_tracks(&connect(&config).await?).await,
        Cmd::Watch { interval_ms } => cmd_watch(&config, Duration::from_millis(*interval_ms)).await,
        Cmd::Events => cmd_events(&connect(&config).await?).await,
        Cmd::Files(args) => files::run(&config, args).await,
        Cmd::Raw { command, body } => cmd_raw(&connect(&config).await?, command, body).await,
    }
}

async fn connect(config: &ClientConfig) -> Result<Client> {
    let t = Instant::now();
    let client = Client::connect(config.clone())
        .await
        .with_context(|| format!("connecting to PTSL at {}", config.address))?;
    tracing::debug!("connected in {:?}", t.elapsed());
    Ok(client)
}

async fn cmd_version(config: &ClientConfig) -> Result<()> {
    let t = Instant::now();
    let client = connect(config).await?;
    let c = client.capabilities();
    println!("PTSL host version:     {}", client.host_version());
    println!("client header version: {}", client.header_version());
    println!("RPC:                   {:?}", client.rpc_mode());
    println!("connect + register:    {:?}", t.elapsed());
    println!("supported (>= 2023.03): {}", yes_no(c.is_supported()));
    println!();
    println!("capabilities:");
    println!(
        "  event system (Subscribe/PollEvents)   {}",
        yes_no(c.event_system)
    );
    println!(
        "  SessionOpened / SessionClosed events  {}",
        fallback(
            c.session_events,
            "poll GetSessionName/GetSessionPath every 1 s"
        )
    );
    println!(
        "  TrackRecordEnabledStateChanged event  {}",
        fallback(c.track_record_enabled_events, "poll GetTrackList every 1 s")
    );
    println!(
        "  TrackNameChanged event                {}",
        fallback(c.track_name_events, "poll GetTrackList")
    );
    println!(
        "  TrackDeleted event                    {}",
        fallback(c.track_deleted_events, "poll GetTrackList")
    );
    println!(
        "  GetMediaFileInfo                      {}",
        fallback(c.media_file_info, "read BWF bext from the WAV")
    );
    Ok(())
}

fn yes_no(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

fn fallback(b: bool, alt: &str) -> String {
    if b {
        "yes".into()
    } else {
        format!("no  -> fallback: {alt}")
    }
}

async fn cmd_session(client: &Client) -> Result<()> {
    let name = client.session_name().await?;
    let path = client.session_path().await?;
    let rate = client.session_sample_rate().await?;
    let tc = client.session_timecode_rate().await?;
    let start = client.session_start_time().await?;
    println!("name:        {}", name.session_name);
    println!("path:        {}", path.session_path.path);
    if let Some(p) = util::local_path(&path.session_path.path) {
        if p.to_string_lossy() != path.session_path.path {
            println!("local path:  {}", p.display());
        }
        if let Some(dir) = p.parent() {
            println!("audio files: {}", dir.join("Audio Files").display());
        }
    }
    println!("online:      {}", path.session_path.info.is_online);
    println!(
        "sample rate: {} ({})",
        rate.hz().map_or("?".into(), |hz| format!("{hz} Hz")),
        rate.sample_rate
    );
    match tc.rate() {
        Some(r) => println!(
            "TC rate:     {:.3} fps{} ({})",
            r.fps,
            if r.drop_frame { " drop-frame" } else { "" },
            tc.current_setting
        ),
        None => println!("TC rate:     ? ({})", tc.current_setting),
    }
    println!("start time:  {}", start.session_start_time);
    Ok(())
}

async fn cmd_tracks(client: &Client) -> Result<()> {
    let tracks = client.track_list().await?;
    println!(
        "{:>3}  {:<24} {:<18} {:<14} {:<5} {:<6} {:<10} id",
        "#", "name", "type", "format", "rec", "safe", "inactive"
    );
    for t in &tracks {
        let a = &t.track_attributes;
        println!(
            "{:>3}  {:<24} {:<18} {:<14} {:<5} {:<6} {:<10} {}",
            t.index,
            t.name,
            t.track_type.to_string(),
            t.format.to_string(),
            if a.is_record_enabled { "REC" } else { "-" },
            if a.is_record_enabled_safe {
                "safe"
            } else {
                "-"
            },
            a.is_inactive.to_string(),
            t.id
        );
    }
    println!("{} tracks", tracks.len());
    Ok(())
}

/// Reports a stale transport state once and marks it unknown.
fn mark_stale(
    clock: &Clock,
    why: &str,
    last: &mut Option<String>,
    last_rec: &mut Option<RecState>,
) {
    if *last_rec != Some(RecState::Unknown) {
        println!(
            "{}  STALE / UNKNOWN: no valid answer for {} ms, {why}",
            clock.now(),
            STALE_AFTER.as_millis()
        );
        *last = Some("<stale>".into());
        *last_rec = Some(RecState::Unknown);
    }
}

async fn cmd_watch(config: &ClientConfig, interval: Duration) -> Result<()> {
    let mut client = connect(config).await?;
    let clock = Clock::start();
    println!(
        "polling GetTransportState every {interval:?} ({:?} RPC), Ctrl+C to stop",
        client.rpc_mode()
    );

    let mut ticker = tokio::time::interval(interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut stats = LatencyStats::default();
    let mut last: Option<String> = None;
    let mut last_rec: Option<RecState> = None;
    let mut last_valid: Option<Instant> = None;
    let mut consecutive_errors = 0u32;
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    loop {
        // The state goes stale between polls too (an interval above 300 ms).
        let stale_at = last_valid.map(|t| tokio::time::Instant::from_std(t + STALE_AFTER));
        tokio::select! {
            _ = &mut ctrl_c => break,
            _ = ticker.tick() => {}
            _ = sleep_until(stale_at), if stale_at.is_some() && last_rec != Some(RecState::Unknown) => {
                mark_stale(&clock, "waiting for the next poll", &mut last, &mut last_rec);
                continue;
            }
        }
        let t = Instant::now();
        let result = transport_state_watched(&client, last_valid, || {
            mark_stale(&clock, "call still running", &mut last, &mut last_rec);
        })
        .await;
        match result {
            Ok(state) => {
                stats.record(t.elapsed());
                last_valid = Some(Instant::now());
                consecutive_errors = 0;
                let label = state.current_setting.to_string();
                let rec = state.rec_state_after(last_rec.unwrap_or(RecState::Unknown));
                if last.as_deref() != Some(label.as_str()) {
                    let marker = match (last_rec, rec) {
                        (Some(RecState::Unknown), RecState::Recording | RecState::NotRecording) => {
                            "  (state valid again)"
                        }
                        (Some(RecState::Recording), RecState::Recording)
                        | (_, RecState::NotRecording)
                        | (None, _) => "",
                        (_, RecState::Recording) => "  <<< REC START",
                        (_, RecState::Unknown) => "  ??? UNKNOWN",
                    };
                    let stop =
                        if last_rec == Some(RecState::Recording) && rec != RecState::Recording {
                            "  >>> REC STOP"
                        } else {
                            ""
                        };
                    println!(
                        "{}  {:<34} {:<9} call {:>6.1} ms{marker}{stop}",
                        clock.now(),
                        label,
                        rec_label(rec),
                        ms(t.elapsed())
                    );
                    last = Some(label);
                    last_rec = Some(rec);
                }
            }
            Err(e) => {
                stats.error();
                consecutive_errors += 1;
                if last.as_deref() != Some("<error>") {
                    println!("{}  CONNECTION LOST / UNKNOWN: {e}", clock.now());
                    last = Some("<error>".into());
                    last_rec = Some(RecState::Unknown);
                }
                // After a Pro Tools restart the PTSL session id is no longer valid.
                if consecutive_errors.is_multiple_of(10) {
                    match Client::connect(config.clone()).await {
                        Ok(c) => {
                            println!("{}  reconnected (host {})", clock.now(), c.host_version());
                            client = c;
                        }
                        Err(e) => tracing::debug!("reconnect failed: {e}"),
                    }
                }
            }
        }
    }

    println!();
    stats.print("GetTransportState call latency");
    if let Some(p95) = stats.p95() {
        println!(
            "worst-case REC detection estimate (interval + p95): {:.1} ms",
            ms(interval) + ms(p95)
        );
    }
    Ok(())
}

async fn cmd_events(client: &Client) -> Result<()> {
    let c = client.capabilities();
    if !c.event_system {
        println!(
            "Host {} has no PTSL event system (needs Pro Tools 2025.06+). TakeBoard will poll instead.",
            client.host_version()
        );
        return Ok(());
    }
    let mut subs: Vec<(EventKind, Option<String>)> = Vec::new();
    if c.session_events {
        subs.push((EventKind::SessionOpened, None));
        subs.push((EventKind::SessionClosed, None));
    }
    let tracks = client.track_list().await.unwrap_or_default();
    if c.track_record_enabled_events {
        for t in tracks.iter().filter(|t| t.is_audio()) {
            subs.push((
                EventKind::TrackRecordEnabledStateChanged,
                Some(t.id.clone()),
            ));
        }
    } else {
        println!("TrackRecordEnabledStateChanged needs 2025.10+; not subscribed.");
    }

    // Start polling first so no event between subscribe and poll is lost.
    let mut stream = client.poll_events().await?;
    let reply = client.subscribe(&subs).await?;
    for w in &reply.warnings {
        println!("subscribe warning: {w}");
    }
    let names: std::collections::HashMap<String, String> = tracks
        .iter()
        .map(|t| (t.id.clone(), t.name.clone()))
        .collect();
    println!(
        "subscribed to {} event(s); waiting (Ctrl+C to stop)",
        subs.len()
    );

    let clock = Clock::start();
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);
    loop {
        tokio::select! {
            _ = &mut ctrl_c => break,
            ev = stream.next() => match ev {
                Some(Ok(ev)) => {
                    let track = ev.data.get("track_id").and_then(|v| v.as_str())
                        .map(|id| names.get(id).cloned().unwrap_or_else(|| id.to_string()));
                    println!("{}  {:<40} {}{}", clock.now(), ev.id.to_string(),
                        track.map(|t| format!("track={t} ")).unwrap_or_default(), ev.data);
                }
                Some(Err(e)) => { println!("{}  EVENT STREAM ERROR (state unknown): {e}", clock.now()); break; }
                None => { println!("{}  event stream closed by Pro Tools", clock.now()); break; }
            }
        }
    }
    if let Err(e) = client.unsubscribe(&subs).await {
        println!("unsubscribe failed: {e}");
    }
    Ok(())
}

async fn cmd_raw(client: &Client, command: &str, body: &str) -> Result<()> {
    let command = Command::from_name(command)?;
    let reply = client.send(command, body).await?;
    println!(
        "status: {}  ({:?}, {} message(s))",
        reply.status, reply.elapsed, reply.messages
    );
    for w in &reply.warnings {
        println!("warning: {w}");
    }
    match serde_json::from_str::<serde_json::Value>(&reply.body_json) {
        Ok(v) => println!("{}", serde_json::to_string_pretty(&v)?),
        Err(_) => println!("{}", reply.body_json),
    }
    Ok(())
}

pub(crate) fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}
