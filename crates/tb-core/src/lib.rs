//! Take logic for TakeBoard: what the display shows and which takes go into the log.
//!
//! [`Core`] has no I/O and no clock. Every input carries its time in milliseconds since the
//! UNIX epoch (the same clock as file birth times), so all rules can be tested without
//! Pro Tools. The rules come from the bible and the phase 1 report:
//!
//! - The take number is the suffix of the newest file on the reference track (CLAUDE.md,
//!   rule 4), judged by birth time. When that file is removed (Undo after recording), the
//!   newest file still there gives the number again, because Pro Tools then reuses the
//!   number (decision of 29 Nov 2026). A playlist (`Vn1.01`) belongs to its track (`Vn1`).
//! - REC is shown only while the last valid transport answer says recording. An answer older
//!   than [`STALE_AFTER_MS`] makes the state unknown: the display dims with no number, REC or
//!   text, and shows text after [`TEXT_AFTER_MS`] (CLAUDE.md, rule 1).
//! - A file belongs to a REC when it was born after the transport last stood in `Stopped`
//!   before that REC and no later than the end of the pass. This covers the cue phase (the
//!   file appears before `Recording` is reported) and QuickPunch (the file appears at Play).
//! - In QuickPunch several punch-ins in one Play pass are one take with one log entry.

pub mod log;

use std::collections::{BTreeMap, BTreeSet};

use watcher::name::{self, ParsedName};
use watcher::timecode::{self, TcRate, Timecode};

/// Milliseconds since the UNIX epoch.
pub type Ms = i64;

/// A transport state older than this is unknown (CLAUDE.md, rule 1).
pub const STALE_AFTER_MS: Ms = 300;
/// After this long without a valid answer the dimmed display also shows text.
pub const TEXT_AFTER_MS: Ms = 2000;
/// No file on the reference track this long after REC start: warning (bible).
pub const NO_FILE_AFTER_MS: Ms = 2000;
/// Wait after the end of a pass before the take is finalized (headers are written at stop).
pub const SETTLE_MS: Ms = 1000;
/// A transport answer arrives a few ms after Pro Tools sampled the state, so a file can be
/// born just before the time of the last `Stopped` answer and still belong to the next REC.
const BIRTH_SLACK_MS: Ms = 50;

/// REC state of one valid transport answer (after the `IsStopping` rule in `ptsl`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rec {
    Recording,
    NotRecording,
    Unknown,
}

/// What the display shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Display {
    pub status: Status,
    /// Number, REC and warnings. `None` unless the status is [`Status::Ok`]: an unverified
    /// state never shows a number or REC.
    pub shown: Option<Shown>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    /// State not verified for more than [`STALE_AFTER_MS`]: grey, no number, REC or text.
    Dimmed,
    /// Grey with a message (after [`TEXT_AFTER_MS`], or no session open).
    Message(&'static str),
}

pub const MSG_NOT_CONNECTED: &str = "Pro Tools not connected";
pub const MSG_NO_SESSION: &str = "No session";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub rec: bool,
    /// Big number: the take being recorded, or the last take between takes.
    pub take: Option<u32>,
    /// The number is a guess (NN+1) until the file on the reference track confirms it.
    pub provisional: bool,
    /// The number comes from other armed tracks because the reference track is not armed.
    pub fallback: bool,
    /// Small "Next: NN" between takes.
    pub next: Option<u32>,
    /// When the current REC (punch) started, for the running time.
    pub rec_since: Option<Ms>,
    /// When the take being recorded started (its first punch-in): the same for every
    /// punch-in of a QuickPunch pass, and the take's `recorded_at` in the log.
    pub take_started: Option<Ms>,
    pub warnings: Vec<Warning>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Warning {
    /// No reference track chosen, or it is not in the session.
    NoReferenceTrack,
    /// The reference track is not record-enabled.
    ReferenceNotArmed,
    /// REC runs for [`NO_FILE_AFTER_MS`] and the reference track has no new file.
    NoFileOnReference,
}

impl Warning {
    pub fn text(self) -> &'static str {
        match self {
            Self::NoReferenceTrack => "No reference track",
            Self::ReferenceNotArmed => "Reference track not armed",
            Self::NoFileOnReference => "No file on reference track",
        }
    }
}

/// Header values of a take file (from BWF, read by the agent).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileHeader {
    pub time_reference: Option<u64>,
    pub sample_rate: u32,
    pub frames: u64,
    /// `false` while Pro Tools is still recording into the file.
    pub finalized: bool,
}

/// One entry of the take log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TakeRecord {
    /// Order of the take in this session run (not the take number).
    pub seq: u64,
    pub take: Option<u32>,
    pub ref_track: Option<String>,
    /// Number taken from other armed tracks (reference track not armed or without a file).
    pub fallback: bool,
    /// No file on the reference track (and none to fall back on).
    pub no_file: bool,
    /// TC start in samples since midnight (BWF `TimeReference` of the reference file).
    pub tc_start_samples: Option<u64>,
    pub sample_rate: Option<u32>,
    /// Length of the reference file in sample frames.
    pub frames: Option<u64>,
    /// Time REC was lit, summed over all punch-ins.
    pub rec_ms: Ms,
    pub punches: u32,
    /// When the take started (REC start), wall clock.
    pub recorded_at: Ms,
    /// Other tracks whose take number differs from `take`.
    pub mismatch: Vec<(String, u32)>,
    /// Take files of this REC on all tracks.
    pub files: Vec<String>,
}

impl TakeRecord {
    pub fn tc_start(&self, rate: TcRate) -> Option<Timecode> {
        Some(timecode::from_samples(
            self.tc_start_samples?,
            self.sample_rate?,
            rate,
        ))
    }

    pub fn tc_end(&self, rate: TcRate) -> Option<Timecode> {
        Some(timecode::from_samples(
            self.tc_start_samples? + self.frames?,
            self.sample_rate?,
            rate,
        ))
    }

    pub fn duration_secs(&self) -> Option<f64> {
        Some(self.frames? as f64 / f64::from(self.sample_rate?))
    }
}

/// A take that waits for its final file headers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinalizeRequest {
    pub seq: u64,
    /// Files whose final headers the agent should read before [`Core::finalize`].
    pub files: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Session {
    Unknown,
    Closed,
    Open,
}

#[derive(Clone, Debug)]
struct KnownFile {
    track: String,
    take: u32,
    header: Option<FileHeader>,
    birth: Option<Ms>,
    /// Found at session open with a header Pro Tools has not finished yet: the take being
    /// recorded when the agent started.
    being_recorded: bool,
    /// Removed from disk but kept because a take not yet logged lists it.
    gone: bool,
}

/// A take file already in Audio Files when the session is opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExistingFile {
    pub name: String,
    pub birth: Option<Ms>,
    /// Its header is not final yet (Pro Tools is recording into it).
    pub being_recorded: bool,
}

impl ExistingFile {
    /// A finished file.
    pub fn done(name: &str) -> Self {
        Self {
            name: name.to_string(),
            birth: None,
            being_recorded: false,
        }
    }
}

/// A REC pass: from REC start until the transport stands in `Stopped` again (or the next
/// pass starts). In QuickPunch it can hold several punch-ins.
#[derive(Clone, Debug)]
struct Run {
    seq: u64,
    /// Last time the transport was seen in `Stopped` before this pass.
    pass_start: Option<Ms>,
    first_rec: Ms,
    /// Start of the current punch-in while REC is lit.
    rec_since: Option<Ms>,
    rec_ms: Ms,
    punches: u32,
    /// End of the last punch-in.
    last_rec_end: Option<Ms>,
    /// When the pass ended (transport `Stopped` or the next pass started).
    pass_end: Option<Ms>,
    reference: Option<String>,
    fallback: bool,
    /// Tracks armed when the take started (for the fallback number).
    armed: BTreeSet<String>,
    /// The take started before the first track list: `armed` and `fallback` wait for it.
    snapshot_open: bool,
    files: Vec<String>,
}

impl Run {
    /// Born while this pass was recording (before its last punch-out): certainly its file.
    fn recorded_birth(&self, birth: Ms) -> bool {
        let end = self.last_rec_end.or(self.pass_end);
        self.pass_start.is_none_or(|s| birth > s - BIRTH_SLACK_MS)
            && end.is_some_and(|e| birth <= e)
    }

    fn holds_birth(&self, birth: Ms) -> bool {
        self.pass_start.is_none_or(|s| birth > s - BIRTH_SLACK_MS)
            && self.pass_end.is_none_or(|e| birth <= e)
    }

    /// The open pass takes a new file. Outside QuickPunch a file born after a punch-out
    /// belongs to the next punch-in, which is a new take.
    fn accepts(&self, birth: Ms, quick_punch: bool) -> bool {
        let after_punch_out = self.rec_since.is_none()
            && !quick_punch
            && self.last_rec_end.is_some_and(|e| birth > e);
        self.holds_birth(birth) && !after_punch_out
    }
}

#[derive(Clone, Debug)]
struct Tracks {
    all: BTreeSet<String>,
    armed: BTreeSet<String>,
}

/// The take state machine. Feed it inputs in time order, read [`Core::display`].
#[derive(Debug)]
pub struct Core {
    created: Ms,
    reference: Option<String>,
    session: Session,
    tc_rate: TcRate,
    last_valid: Option<Ms>,
    rec: Rec,
    last_stopped: Option<Ms>,
    tracks: Option<Tracks>,
    quick_punch: bool,
    /// Newest take file per raw track name in this session, as (birth, take). When it is
    /// removed, the newest file still there takes its place (Pro Tools reuses the number).
    ever: BTreeMap<String, (Option<Ms>, u32)>,
    known: BTreeMap<String, KnownFile>,
    /// Take files that appeared while no pass was running (cue phase before `Recording`).
    pending: Vec<(String, Ms)>,
    run: Option<Run>,
    finishing: Vec<Run>,
    records: Vec<TakeRecord>,
    next_seq: u64,
}

impl Core {
    pub fn new(now: Ms) -> Self {
        Self {
            created: now,
            reference: None,
            session: Session::Unknown,
            tc_rate: TcRate::integer(25),
            last_valid: None,
            rec: Rec::Unknown,
            last_stopped: None,
            tracks: None,
            quick_punch: false,
            ever: BTreeMap::new(),
            known: BTreeMap::new(),
            pending: Vec::new(),
            run: None,
            finishing: Vec::new(),
            records: Vec::new(),
            next_seq: 1,
        }
    }

    // ---- inputs ------------------------------------------------------------------

    /// Reference track for the next take (a change never touches the take being recorded).
    pub fn set_reference(&mut self, track: Option<String>) {
        // All playlists of a track are that one track (see [`playlist_family`]).
        self.reference = track.map(|t| playlist_family(&t).to_string());
    }

    pub fn reference(&self) -> Option<&str> {
        self.reference.as_deref()
    }

    /// A session was opened. `existing` are the take files already in Audio Files.
    pub fn session_opened(&mut self, tc_rate: TcRate, existing: &[ExistingFile]) {
        self.reset_session();
        self.session = Session::Open;
        self.tc_rate = tc_rate;
        for f in existing {
            if let ParsedName::Take(t) = name::parse(&f.name) {
                self.bump(&t.track, t.take, f.birth);
                self.known.insert(
                    f.name.clone(),
                    KnownFile {
                        track: t.track,
                        take: t.take,
                        header: None,
                        birth: f.birth,
                        being_recorded: f.being_recorded,
                        gone: false,
                    },
                );
            }
        }
    }

    pub fn session_closed(&mut self) {
        self.reset_session();
        self.session = Session::Closed;
    }

    pub fn tc_rate(&self) -> TcRate {
        self.tc_rate
    }

    /// A valid transport answer. `stopped` is `true` for exactly `Stopped`.
    pub fn transport(&mut self, at: Ms, rec: Rec, stopped: bool) {
        self.rec = rec;
        if rec == Rec::Unknown {
            // Not a verified state: dim now, and let the age grow towards the text.
            return;
        }
        self.last_valid = Some(at);
        let in_rec = self.run.as_ref().is_some_and(|r| r.rec_since.is_some());
        match rec {
            Rec::Recording if !in_rec => self.rec_start(at),
            // Only a known stop ends REC; an unknown stretch inside a take does not.
            Rec::NotRecording if in_rec => self.rec_stop(at),
            _ => {}
        }
        if stopped {
            self.last_stopped = Some(at);
            self.end_pass(at);
        }
    }

    /// A transport query failed: the state is unverified from now on (dimmed at once).
    /// The take in progress continues and the age still counts from the last valid answer.
    pub fn transport_error(&mut self, _at: Ms) {
        self.rec = Rec::Unknown;
    }

    /// Track names in the session and which of them are record-enabled.
    /// `all` is in session order. Without a reference track the first armed track becomes the
    /// reference (the first track when none is armed); see [`Core::reference`].
    pub fn tracks(&mut self, all: Vec<String>, armed: Vec<String>) {
        if self.reference.is_none() {
            self.reference = all
                .iter()
                .find(|t| armed.contains(t))
                .or(all.first())
                .map(|t| playlist_family(t).to_string());
        }
        // Pro Tools names a track after its current playlist (`Vla.05`) and, with playlist
        // lanes shown, lists every playlist as a track of its own (`Vla`, `Vla.01`, …, not
        // armed). They are one track: armed when any of them is.
        let all: BTreeSet<String> = all.iter().map(|t| playlist_family(t).to_string()).collect();
        let armed: BTreeSet<String> = armed
            .iter()
            .map(|t| playlist_family(t).to_string())
            .collect();
        // A take that started before the first track list gets its snapshot now; later
        // arming changes never touch it.
        for run in self.run.iter_mut().chain(self.finishing.iter_mut()) {
            if run.snapshot_open {
                run.snapshot_open = false;
                run.armed = armed.clone();
                run.fallback = run
                    .reference
                    .as_deref()
                    .is_none_or(|r| !all.contains(r) || !armed.contains(r));
            }
        }
        self.tracks = Some(Tracks { all, armed });
    }

    /// Ends the pass in progress and returns every take still waiting for the log, oldest
    /// first, so a shutdown can log them without waiting for the settle time.
    pub fn end_all(&mut self, now: Ms) -> Vec<u64> {
        if let Some(run) = self.run.as_ref()
            && run.rec_since.is_some()
        {
            self.rec_stop(now);
        }
        if let Some(mut run) = self.run.take() {
            run.pass_end = Some(now);
            self.finishing.push(run);
        }
        self.finishing.iter().map(|r| r.seq).collect()
    }

    pub fn record_mode(&mut self, quick_punch: bool) {
        self.quick_punch = quick_punch;
    }

    /// A file appeared in Audio Files. `birth` is its creation time on disk.
    pub fn file_created(&mut self, name: &str, birth: Ms) {
        let ParsedName::Take(t) = name::parse(name) else {
            return;
        };
        if self.known.contains_key(name) || self.pending.iter().any(|(n, _)| n == name) {
            return;
        }
        let quick_punch = self.quick_punch;
        let between_punches = self
            .run
            .as_ref()
            .is_none_or(|r| r.rec_since.is_none() && !quick_punch);
        if let Some(run) = self.finishing.iter_mut().find(|r| r.recorded_birth(birth)) {
            // Born before an ended take stopped recording: that take's file, even when the
            // next take's start tolerance overlaps it.
            run.files.push(name.to_string());
        } else if let Some(run) = self.run.as_mut().filter(|r| r.accepts(birth, quick_punch)) {
            run.files.push(name.to_string());
        } else if let Some(run) = self.finishing.iter_mut().find(|r| r.holds_birth(birth)) {
            // Reported late (FSEvents delay): belongs to a pass that already ended.
            run.files.push(name.to_string());
        } else if between_punches && self.last_stopped.is_none_or(|s| birth > s - BIRTH_SLACK_MS) {
            // Cue phase: Pro Tools creates the file before it reports `Recording`.
            self.pending.push((name.to_string(), birth));
            return;
        }
        self.bump(&t.track, t.take, Some(birth));
        self.known.insert(
            name.to_string(),
            KnownFile {
                track: t.track,
                take: t.take,
                header: None,
                birth: Some(birth),
                being_recorded: false,
                gone: false,
            },
        );
    }

    /// A file disappeared (Clear → Delete). The take number does not go down.
    ///
    /// A file of a take that is not in the log yet stays with that take: deleting it right
    /// after the stop must not change what was recorded.
    pub fn file_removed(&mut self, name: &str) {
        self.pending.retain(|(n, _)| n != name);
        let in_take = self
            .run
            .iter()
            .chain(self.finishing.iter())
            .any(|r| r.files.iter().any(|f| f == name));
        let track = if in_take {
            self.known.get_mut(name).map(|k| {
                k.gone = true;
                k.track.clone()
            })
        } else {
            self.known.remove(name).map(|k| k.track)
        };
        // Undo after recording removes the file and Pro Tools gives the next take the same
        // number again: the newest file still on the track gives the number.
        if let Some(track) = track {
            let newest = self
                .known
                .values()
                .filter(|k| k.track == track && !k.gone)
                .map(|k| (k.birth, k.take))
                .max();
            match newest {
                Some(e) => {
                    self.ever.insert(track, e);
                }
                None => {
                    self.ever.remove(&track);
                }
            }
        }
    }

    /// Header of a take file (read by the agent at creation and before finalizing).
    pub fn file_header(&mut self, name: &str, header: FileHeader) {
        if let Some(k) = self.known.get_mut(name) {
            k.header = Some(header);
        }
    }

    /// The oldest ended pass whose settle time is over, if any.
    pub fn finalize_due(&self, now: Ms) -> Option<FinalizeRequest> {
        let run = self
            .finishing
            .iter()
            .find(|r| r.pass_end.is_some_and(|e| now >= e + SETTLE_MS))?;
        Some(FinalizeRequest {
            seq: run.seq,
            files: run.files.clone(),
        })
    }

    /// Files of a take that waits for the log.
    pub fn take_files(&self, seq: u64) -> Vec<String> {
        self.finishing
            .iter()
            .find(|r| r.seq == seq)
            .map(|r| r.files.clone())
            .unwrap_or_default()
    }

    /// Turns an ended pass into a log entry. Call after reading the final headers.
    pub fn finalize(&mut self, seq: u64) -> Option<TakeRecord> {
        let i = self.finishing.iter().position(|r| r.seq == seq)?;
        let run = self.finishing.remove(i);
        let record = self.record_of(&run);
        self.records.push(record.clone());
        Some(record)
    }

    pub fn records(&self) -> &[TakeRecord] {
        &self.records
    }

    // ---- output ------------------------------------------------------------------

    pub fn display(&self, now: Ms) -> Display {
        let since = self.last_valid.unwrap_or(self.created);
        let age = now - since;
        if age > TEXT_AFTER_MS {
            return Display {
                status: Status::Message(MSG_NOT_CONNECTED),
                shown: None,
            };
        }
        if age > STALE_AFTER_MS || self.last_valid.is_none() || self.rec == Rec::Unknown {
            return Display {
                status: Status::Dimmed,
                shown: None,
            };
        }
        match self.session {
            Session::Unknown => {
                return Display {
                    status: Status::Dimmed,
                    shown: None,
                };
            }
            Session::Closed => {
                return Display {
                    status: Status::Message(MSG_NO_SESSION),
                    shown: None,
                };
            }
            Session::Open => {}
        }

        let mut warnings = self.track_warnings(self.reference.as_deref());
        let rec = self.rec == Rec::Recording;
        let shown = match self.run.as_ref() {
            Some(run) if run.rec_since.is_some() => {
                let (take, fallback) = self.take_of_run(run);
                let since = run.rec_since.unwrap_or(run.first_rec);
                if take.is_none() && now - since >= NO_FILE_AFTER_MS {
                    warnings.push(Warning::NoFileOnReference);
                }
                let (take, provisional, fallback) = match take {
                    Some(t) => (Some(t), false, fallback),
                    None => {
                        let (last, fb) = self.last_take(run.reference.as_deref(), run.fallback);
                        (Some(last.map_or(1, |n| n + 1)), true, fb)
                    }
                };
                Shown {
                    rec,
                    take,
                    provisional,
                    fallback,
                    next: None,
                    rec_since: Some(since),
                    take_started: Some(run.first_rec),
                    warnings,
                }
            }
            open_or_none => {
                // Between takes, or between punch-ins of a QuickPunch pass.
                // The reference track's own number, also when it is not armed (decision of
                // 29 Nov 2026); other tracks only when there is no usable reference at all.
                let pass = open_or_none.or(self.finishing.last());
                let missing = self.reference_missing();
                let (take, fallback) = match pass.map(|r| self.take_of_run(r)) {
                    Some((Some(t), false)) => (Some(t), false),
                    Some((Some(t), true)) if missing => (Some(t), true),
                    _ => self.last_take(self.reference.as_deref(), missing),
                };
                Shown {
                    rec,
                    take,
                    provisional: false,
                    fallback,
                    next: Some(take.map_or(1, |t| t + 1)),
                    rec_since: None,
                    take_started: None,
                    warnings,
                }
            }
        };
        let mut shown = shown;
        shown.warnings.sort_unstable();
        shown.warnings.dedup();
        Display {
            status: Status::Ok,
            shown: Some(shown),
        }
    }

    // ---- internals ---------------------------------------------------------------

    fn reset_session(&mut self) {
        self.ever.clear();
        self.known.clear();
        self.pending.clear();
        self.run = None;
        self.finishing.clear();
        self.tracks = None;
    }

    /// Remembers a take file if it is the newest on its track (birth time, then number).
    fn bump(&mut self, track: &str, take: u32, birth: Option<Ms>) {
        let e = self.ever.entry(track.to_string()).or_insert((birth, take));
        *e = (*e).max((birth, take));
    }

    /// Track a file name belongs to: all playlists of a track (`Vn1`, `Vn1.01`, `Vn1.02`)
    /// are that one track.
    fn base_track(&self, track: &str) -> String {
        playlist_family(track).to_string()
    }

    /// Take of the newest file on `track` (all its playlists).
    fn latest_on(&self, track: &str) -> Option<u32> {
        self.ever
            .iter()
            .filter(|(t, _)| self.base_track(t) == track)
            .map(|(_, e)| *e)
            .max()
            .map(|(_, n)| n)
    }

    fn armed(&self) -> Vec<&String> {
        self.tracks
            .as_ref()
            .map(|t| t.armed.iter().collect())
            .unwrap_or_default()
    }

    /// No reference track chosen, or it is not in the session.
    fn reference_missing(&self) -> bool {
        match (self.reference.as_deref(), &self.tracks) {
            (None, _) => true,
            (Some(r), Some(t)) => !t.all.contains(r),
            (Some(_), None) => false,
        }
    }

    /// The reference track cannot give the number (none chosen, missing, or not armed).
    fn reference_unusable(&self, reference: Option<&str>) -> bool {
        match (reference, &self.tracks) {
            (None, _) => true,
            (Some(r), Some(t)) => !t.all.contains(r) || !t.armed.contains(r),
            (Some(_), None) => false,
        }
    }

    fn track_warnings(&self, reference: Option<&str>) -> Vec<Warning> {
        match (reference, &self.tracks) {
            (None, _) => vec![Warning::NoReferenceTrack],
            (Some(r), Some(t)) if !t.all.contains(r) => vec![Warning::NoReferenceTrack],
            (Some(r), Some(t)) if !t.armed.contains(r) => vec![Warning::ReferenceNotArmed],
            _ => Vec::new(),
        }
    }

    /// Last take number for the display between takes, and whether it is a fallback.
    fn last_take(&self, reference: Option<&str>, fallback: bool) -> (Option<u32>, bool) {
        if !fallback && let Some(r) = reference {
            return (self.latest_on(r), false);
        }
        let n = self
            .armed()
            .into_iter()
            .filter_map(|t| self.latest_on(t))
            .max();
        match (n, reference) {
            (Some(n), _) => (Some(n), true),
            // No armed track has a take yet: the reference track's own last take is still
            // the best answer (the warning says it is not armed).
            (None, Some(r)) => (self.latest_on(r), false),
            (None, None) => (None, true),
        }
    }

    /// Take number of a pass from its files: the reference track, or (fallback) the highest
    /// number on the other armed tracks.
    fn take_of_run(&self, run: &Run) -> (Option<u32>, bool) {
        let files: Vec<(String, u32)> = run
            .files
            .iter()
            .filter_map(|f| self.known.get(f))
            .map(|k| (self.base_track(&k.track), k.take))
            .collect();
        if !run.fallback
            && let Some(r) = run.reference.as_deref()
        {
            let on_ref = files.iter().filter(|(t, _)| t == r).map(|(_, n)| *n).max();
            // No file yet: provisional while recording, flagged in the log.
            return (on_ref, false);
        }
        // Fallback over the tracks armed when this take started, so arming changes after
        // the stop do not rewrite it.
        let n = files
            .iter()
            .filter(|(t, _)| run.armed.is_empty() || run.armed.contains(t))
            .map(|(_, n)| *n)
            .max();
        (n, true)
    }

    fn rec_start(&mut self, at: Ms) {
        if let Some(run) = self.run.as_mut()
            && self.quick_punch
            && run.pass_start == self.last_stopped
        {
            // Another punch-in in the same QuickPunch pass: same take, same file.
            run.rec_since = Some(at);
            run.punches += 1;
            return;
        }
        // A new punch-in in the same pass outside QuickPunch is a new take; its file is born
        // after the previous punch-out, which closes the previous take.
        let mut pass_start = self.last_stopped;
        if let Some(mut old) = self.run.take() {
            old.pass_end = old.last_rec_end.or(Some(at));
            pass_start = pass_start.max(old.pass_end);
            self.finishing.push(old);
        }
        let reference = self.reference.clone();
        let fallback = self.reference_unusable(reference.as_deref());
        let mut run = Run {
            seq: self.next_seq,
            pass_start,
            first_rec: at,
            rec_since: Some(at),
            rec_ms: 0,
            punches: 1,
            last_rec_end: None,
            pass_end: None,
            reference,
            fallback,
            armed: self.armed().into_iter().cloned().collect(),
            snapshot_open: self.tracks.is_none(),
            files: Vec::new(),
        };
        self.next_seq += 1;
        let pending = std::mem::take(&mut self.pending);
        for (name, birth) in pending {
            if run.holds_birth(birth) {
                run.files.push(name.clone());
            }
            self.adopt(&name, birth);
        }
        // The agent started during this REC: the files Pro Tools is writing were already
        // there at session open.
        for (name, k) in self.known.iter_mut() {
            if k.being_recorded && k.birth.is_none_or(|b| run.holds_birth(b)) {
                k.being_recorded = false;
                run.files.push(name.clone());
            }
        }
        self.run = Some(run);
    }

    fn rec_stop(&mut self, at: Ms) {
        if let Some(run) = self.run.as_mut()
            && let Some(since) = run.rec_since.take()
        {
            run.rec_ms += at - since;
            run.last_rec_end = Some(at);
        }
    }

    fn end_pass(&mut self, at: Ms) {
        if let Some(mut run) = self.run.take() {
            run.pass_end = Some(at);
            self.finishing.push(run);
        }
        // A file born just before this `Stopped` answer can still be the cue of the next REC
        // (the answer lags the real state by a few ms); older ones are not, they count now.
        let pending = std::mem::take(&mut self.pending);
        for (name, birth) in pending {
            if birth > at - BIRTH_SLACK_MS {
                self.pending.push((name, birth));
            } else {
                self.adopt(&name, birth);
            }
        }
    }

    /// Records a pending file as known (it now counts for the take number).
    fn adopt(&mut self, name: &str, birth: Ms) {
        if let ParsedName::Take(t) = name::parse(name) {
            self.bump(&t.track, t.take, Some(birth));
            self.known.insert(
                name.to_string(),
                KnownFile {
                    track: t.track,
                    take: t.take,
                    header: None,
                    birth: Some(birth),
                    being_recorded: false,
                    gone: false,
                },
            );
        }
    }

    fn record_of(&self, run: &Run) -> TakeRecord {
        let (mut take, mut fallback) = self.take_of_run(run);
        let no_ref_file = take.is_none() || fallback;
        if take.is_none() {
            // No file on the reference track: log the number of the other tracks, flagged.
            take = run
                .files
                .iter()
                .filter_map(|f| self.known.get(f))
                .map(|k| k.take)
                .max();
            fallback = take.is_some();
        }
        let ref_file = run
            .files
            .iter()
            .filter_map(|f| self.known.get(f).map(|k| (f, k)))
            .filter(|(_, k)| Some(k.take) == take)
            .find(|(_, k)| {
                fallback || run.reference.as_deref() == Some(self.base_track(&k.track).as_str())
            })
            .map(|(_, k)| k);
        let header = ref_file.and_then(|k| k.header);
        let mut mismatch: Vec<(String, u32)> = run
            .files
            .iter()
            .filter_map(|f| self.known.get(f))
            .filter(|k| take.is_some_and(|t| t != k.take))
            .map(|k| (self.base_track(&k.track), k.take))
            .collect();
        mismatch.sort();
        mismatch.dedup();
        let mut files = run.files.clone();
        files.sort();
        TakeRecord {
            seq: run.seq,
            take,
            ref_track: run.reference.clone(),
            fallback,
            no_file: no_ref_file,
            tc_start_samples: header.and_then(|h| h.time_reference),
            sample_rate: header.map(|h| h.sample_rate),
            frames: header.map(|h| h.frames),
            rec_ms: run.rec_ms,
            punches: run.punches,
            recorded_at: run.first_rec,
            mismatch,
            files,
        }
    }
}

/// Name of a track without its playlist number: `Vn1.01` -> `Vn1`. Pro Tools names a track
/// after its current playlist (two or more digits), so `Vn1` and `Vn1.01` are the same track.
/// A single digit (`Mic.1`) is part of the name.
pub fn playlist_family(track: &str) -> &str {
    track
        .rsplit_once('.')
        .filter(|(b, n)| !b.is_empty() && n.len() >= 2 && n.bytes().all(|b| b.is_ascii_digit()))
        .map_or(track, |(b, _)| b)
}
