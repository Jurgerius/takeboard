//! `tb-agent`: the phase 2 agent in the terminal. Prints what the display would show and
//! every take that goes into the log. Read-only towards Pro Tools.

use std::time::Duration;

use agent::{AgentEvent, Options, PtslHost, now_ms};
use clap::Parser;
use ptsl::ClientConfig;
use tb_core::{Display, Status, TakeRecord};
use watcher::TcRate;

#[derive(Parser, Debug)]
#[command(
    version,
    about = "TakeBoard agent (phase 2): take number, REC and take log"
)]
struct Cli {
    /// Reference track whose files give the take number (e.g. Decca).
    #[arg(long = "ref")]
    reference: Option<String>,
    /// Transport poll interval in milliseconds.
    #[arg(long, default_value_t = 100)]
    interval_ms: u64,
    /// PTSL address (Pro Tools accepts local connections only).
    #[arg(long, default_value = "http://localhost:31416")]
    address: String,
    /// Log level for diagnostics (error, warn, info, debug).
    #[arg(long, default_value = "warn")]
    log: String,
}

fn clock() -> String {
    let ms = now_ms();
    let s = (ms / 1000) % 86_400;
    format!(
        "{:02}:{:02}:{:02}.{:03}Z",
        s / 3600,
        (s / 60) % 60,
        s % 60,
        ms % 1000
    )
}

fn display_line(d: &Display) -> String {
    match (d.status, &d.shown) {
        (Status::Dimmed, _) => "(dimmed: state not verified)".into(),
        (Status::Message(m), _) => format!("(dimmed) {m}"),
        (Status::Ok, None) => String::new(),
        (Status::Ok, Some(s)) => {
            let take = s.take.map_or("--".into(), |t| t.to_string());
            let mut line = if s.rec {
                format!(
                    "REC      Take {take}{}",
                    if s.provisional { " (provisional)" } else { "" }
                )
            } else {
                format!(
                    "         Take {take}   Next {}",
                    s.next.map_or("--".into(), |n| n.to_string())
                )
            };
            if s.fallback {
                line.push_str("   [number from other armed tracks]");
            }
            for w in &s.warnings {
                line.push_str(&format!("   [{}]", w.text()));
            }
            line
        }
    }
}

fn take_block(r: &TakeRecord, rate: TcRate) -> String {
    let take = r.take.map_or("--".into(), |t| t.to_string());
    let tc = |t: Option<watcher::Timecode>| t.map_or("--:--:--:--".into(), |t| t.to_string());
    let mut s = format!(
        "---- TAKE {take}  ref {}  TC {} - {}  length {}  (REC {:.2} s, {} punch-in{})",
        r.ref_track.as_deref().unwrap_or("-"),
        tc(r.tc_start(rate)),
        tc(r.tc_end(rate)),
        r.duration_secs()
            .map_or("?".into(), |d| format!("{d:.3} s")),
        r.rec_ms as f64 / 1000.0,
        r.punches,
        if r.punches == 1 { "" } else { "s" }
    );
    if r.no_file {
        s.push_str("\n     !! no file on the reference track");
    }
    if r.fallback {
        s.push_str("\n     !! number taken from other armed tracks");
    }
    if !r.mismatch.is_empty() {
        let m: Vec<String> = r.mismatch.iter().map(|(t, n)| format!("{t}={n}")).collect();
        s.push_str(&format!("\n     other numbers: {}", m.join(", ")));
    }
    s.push_str(&format!("\n     files: {}", r.files.join(", ")));
    s
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(&cli.log))
        .with_writer(std::io::stderr)
        .init();

    let host = PtslHost::new(ClientConfig {
        address: cli.address.clone(),
        ..ClientConfig::default()
    });
    let options = Options {
        reference: cli.reference.clone(),
        interval: Duration::from_millis(cli.interval_ms),
    };
    println!(
        "tb-agent: reference track {}, transport every {} ms. Ctrl+C prints the take log.",
        cli.reference.as_deref().unwrap_or("(none)"),
        cli.interval_ms
    );

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let printer = tokio::spawn(async move {
        let mut rate = TcRate::integer(25);
        while let Some(ev) = rx.recv().await {
            match ev {
                AgentEvent::Display(d) => println!("{}  {}", clock(), display_line(&d)),
                AgentEvent::Take { record, tc_rate } => {
                    rate = tc_rate;
                    println!("{}\n{}\n", clock(), take_block(&record, rate));
                }
                AgentEvent::Session(Some((dir, _))) => {
                    println!("{}  session open, watching {}", clock(), dir.display());
                }
                AgentEvent::Session(None) => println!("{}  session closed", clock()),
                AgentEvent::Note(n) => println!("{}  {n}", clock()),
                AgentEvent::FileRemoved(f) => println!("{}  file removed: {f}", clock()),
                AgentEvent::Heartbeat(_) => {}
                AgentEvent::Reference(r) => println!(
                    "{}  reference track: {}",
                    clock(),
                    r.as_deref().unwrap_or("(none)")
                ),
                AgentEvent::Tracks(_) | AgentEvent::Cursor(_) | AgentEvent::Playing(_) => {}
            }
        }
        rate
    });

    let shutdown = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    let (_controls, control_rx) = tokio::sync::mpsc::unbounded_channel();
    let records = agent::run(host, options, tx, control_rx, shutdown).await;
    let rate = printer.await.unwrap_or(TcRate::integer(25));

    println!("\n==== take log of this run ({} takes)", records.len());
    println!(
        "{:>5}  {:<11}  {:<11}  {:>9}  {:>7}  notes",
        "take", "tc start", "tc end", "length", "punches"
    );
    for r in &records {
        let mut notes = Vec::new();
        if r.no_file {
            notes.push("no file on ref".to_string());
        }
        if r.fallback {
            notes.push("number from other tracks".to_string());
        }
        if !r.mismatch.is_empty() {
            notes.push(format!("{} track(s) differ", r.mismatch.len()));
        }
        println!(
            "{:>5}  {:<11}  {:<11}  {:>9}  {:>7}  {}",
            r.take.map_or("--".into(), |t| t.to_string()),
            r.tc_start(rate).map_or("--".into(), |t| t.to_string()),
            r.tc_end(rate).map_or("--".into(), |t| t.to_string()),
            r.duration_secs()
                .map_or("?".into(), |d| format!("{d:.3} s")),
            r.punches,
            notes.join("; ")
        );
    }
    Ok(())
}
