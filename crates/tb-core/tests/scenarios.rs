//! Take scenarios with the timing measured in phase 1 (Pro Tools 2025.06):
//! the file is born 80–150 ms before `Recording` is reported, FSEvents reports it 0–330 ms
//! after birth, the transport is polled every 100 ms.

use tb_core::{
    Core, Display, ExistingFile, FileHeader, MSG_NO_SESSION, MSG_NOT_CONNECTED, Ms, Rec, Shown,
    Status, TakeRecord, Warning,
};
use watcher::timecode::TcRate;

const POLL: Ms = 100;

/// Test driver: polls the transport every 100 ms like the agent does.
struct Sim {
    core: Core,
    now: Ms,
    rec: Rec,
    stopped: bool,
}

impl Sim {
    /// Open session with `existing` files, tracks `all` (armed: `armed`), reference `Decca`.
    fn new(existing: &[&str], all: &[&str], armed: &[&str]) -> Self {
        let mut core = Core::new(0);
        core.session_opened(
            TcRate::integer(25),
            &existing
                .iter()
                .map(|s| ExistingFile::done(s))
                .collect::<Vec<_>>(),
        );
        core.tracks(
            all.iter().map(|s| s.to_string()).collect(),
            armed.iter().map(|s| s.to_string()).collect(),
        );
        core.set_reference(Some("Decca".into()));
        let mut sim = Self {
            core,
            now: 0,
            rec: Rec::NotRecording,
            stopped: true,
        };
        sim.poll();
        sim
    }

    fn standard() -> Self {
        Self::new(
            &["Decca_08.wav", "Vla_08.wav"],
            &["Decca", "Vla"],
            &["Decca", "Vla"],
        )
    }

    fn poll(&mut self) {
        self.core.transport(self.now, self.rec, self.stopped);
    }

    /// Advances time to `t`, polling the transport on the way.
    fn run_to(&mut self, t: Ms) {
        while self.now + POLL <= t {
            self.now += POLL;
            self.poll();
        }
        self.now = t;
    }

    /// Advances time without any valid transport answer (Pro Tools busy or gone).
    fn silent_to(&mut self, t: Ms) {
        self.now = t;
    }

    fn set(&mut self, rec: Rec, stopped: bool) {
        self.rec = rec;
        self.stopped = stopped;
        self.poll();
    }

    fn rec_on(&mut self) {
        self.set(Rec::Recording, false);
    }

    fn play(&mut self) {
        self.set(Rec::NotRecording, false);
    }

    fn stop(&mut self) {
        self.set(Rec::NotRecording, true);
    }

    fn file(&mut self, name: &str, birth: Ms) {
        self.core.file_created(name, birth);
    }

    fn display(&self) -> Display {
        self.core.display(self.now)
    }

    fn shown(&self) -> Shown {
        let d = self.display();
        assert_eq!(d.status, Status::Ok, "{d:?}");
        d.shown.expect("shown")
    }

    /// Waits for the settle time, gives every file a final header and finalizes.
    fn finalize(&mut self, frames: u64) -> TakeRecord {
        self.run_to(self.now + 1100);
        let req = self.core.finalize_due(self.now).expect("finalize due");
        for (i, f) in req.files.iter().enumerate() {
            self.core.file_header(
                f,
                FileHeader {
                    time_reference: Some(3_192_000 + i as u64),
                    sample_rate: 48_000,
                    frames,
                    finalized: true,
                },
            );
        }
        self.core.finalize(req.seq).expect("record")
    }

    /// A whole normal take: cue file `files` born 100 ms before REC is seen.
    fn take(&mut self, files: &[&str], rec_ms: Ms) -> TakeRecord {
        let t = self.now;
        self.play();
        for f in files {
            self.file(f, t + 20);
        }
        self.run_to(t + 120);
        self.rec_on();
        self.run_to(t + 120 + rec_ms);
        self.stop();
        self.finalize(rec_ms as u64 * 48)
    }
}

#[test]
fn normal_take_with_file_in_cue_phase() {
    let mut s = Sim::standard();
    s.run_to(1000);
    let between = s.shown();
    assert_eq!(
        (between.rec, between.take, between.next),
        (false, Some(8), Some(9))
    );

    // Cue: Pro Tools creates the file before the transport reports Recording.
    s.play();
    s.run_to(1050);
    s.file("Decca_09.wav", 1010);
    s.file("Vla_09.wav", 1011);
    s.run_to(1100);
    s.rec_on();
    let rec = s.shown();
    assert!(rec.rec);
    assert_eq!(rec.take, Some(9));
    assert!(!rec.provisional);
    assert_eq!(rec.rec_since, Some(1100));

    s.run_to(6500);
    s.stop();
    let after = s.shown();
    assert_eq!(
        (after.rec, after.take, after.next),
        (false, Some(9), Some(10))
    );

    assert!(
        s.core.finalize_due(s.now).is_none(),
        "headers need the settle time"
    );
    let r = s.finalize(260_781);
    assert_eq!(r.take, Some(9));
    assert_eq!(r.ref_track.as_deref(), Some("Decca"));
    assert_eq!(r.tc_start_samples, Some(3_192_000));
    assert_eq!(
        r.tc_start(TcRate::integer(25)).unwrap().to_string(),
        "00:01:06:12"
    );
    assert!((r.duration_secs().unwrap() - 5.433).abs() < 0.001);
    assert_eq!(r.rec_ms, 5400);
    assert!(!r.no_file && !r.fallback && r.mismatch.is_empty());
    assert_eq!(r.files, vec!["Decca_09.wav", "Vla_09.wav"]);
}

#[test]
fn number_is_provisional_until_the_reference_file_appears() {
    let mut s = Sim::standard();
    s.run_to(1000);
    s.rec_on();
    let p = s.shown();
    assert_eq!((p.take, p.provisional), (Some(9), true));
    s.run_to(1300);
    s.file("Decca_09.wav", 1050);
    let c = s.shown();
    assert_eq!((c.take, c.provisional), (Some(9), false));
}

#[test]
fn no_file_on_reference_warns_after_two_seconds_and_flags_the_take() {
    let mut s = Sim::standard();
    s.run_to(1000);
    s.rec_on();
    s.run_to(2900);
    assert!(s.shown().warnings.is_empty());
    s.run_to(3100);
    assert_eq!(s.shown().warnings, vec![Warning::NoFileOnReference]);
    s.stop();
    let r = s.finalize(0);
    assert!(r.no_file);
    assert_eq!(r.take, None);
    // Between takes the display stays on the last real take.
    assert_eq!(s.shown().take, Some(8));
}

#[test]
fn false_start_is_a_take_and_raises_the_number() {
    let mut s = Sim::standard();
    s.run_to(1000);
    let r = s.take(&["Decca_09.wav"], 300);
    assert_eq!(r.take, Some(9));
    assert_eq!(s.shown().next, Some(10));
}

#[test]
fn late_reported_file_joins_its_take_by_birth_time() {
    let mut s = Sim::standard();
    s.run_to(1000);
    s.rec_on();
    s.run_to(4000);
    s.stop();
    s.run_to(4300);
    // FSEvents reports the file only after the stop.
    s.file("Decca_09.wav", 1020);
    let r = s.finalize(140_000);
    assert_eq!(r.take, Some(9));
    assert!(!r.no_file);
}

#[test]
fn quick_takes_with_short_pauses_keep_their_files_apart() {
    let mut s = Sim::standard();
    s.run_to(1000);
    s.play();
    s.file("Decca_09.wav", 1010);
    s.run_to(1100);
    s.rec_on();
    s.run_to(3000);
    s.stop();
    // Next take 600 ms later; its cue file is reported before the first take is finalized.
    s.run_to(3600);
    s.play();
    s.file("Decca_10.wav", 3610);
    s.run_to(3700);
    s.rec_on();
    // Late event of a third file of the first take.
    s.file("Vla_09.wav", 1012);
    s.run_to(5000);
    s.stop();

    s.run_to(s.now + 1100);
    let first = s.core.finalize_due(s.now).unwrap();
    assert_eq!(first.files, vec!["Decca_09.wav", "Vla_09.wav"]);
    let r1 = s.core.finalize(first.seq).unwrap();
    let second = s.core.finalize_due(s.now).unwrap();
    assert_eq!(second.files, vec!["Decca_10.wav"]);
    let r2 = s.core.finalize(second.seq).unwrap();
    assert_eq!((r1.take, r2.take), (Some(9), Some(10)));
}

#[test]
fn quick_punch_pass_with_two_punch_ins_is_one_take() {
    let mut s = Sim::standard();
    s.core.record_mode(true);
    s.run_to(1000);
    // QuickPunch: the file is born at Play, long before the first punch-in.
    s.play();
    s.file("Decca_09.wav", 1005);
    s.run_to(2000);
    s.rec_on();
    let first = s.shown();
    assert_eq!(first.take, Some(9));
    s.run_to(3400);
    s.play();
    let between = s.shown();
    assert_eq!((between.rec, between.take), (false, Some(9)));
    s.run_to(4900);
    s.rec_on();
    s.run_to(7500);
    let second = s.shown();
    assert_eq!(
        (second.rec, second.take, second.provisional),
        (true, Some(9), false)
    );
    assert!(
        second.warnings.is_empty(),
        "no 'No file' on the second punch-in"
    );
    assert_ne!(second.rec_since, first.rec_since);
    assert_eq!(second.take_started, first.take_started, "one take");
    s.play();
    s.run_to(8000);
    s.stop();
    let r = s.finalize(340_000);
    assert_eq!(r.take, Some(9));
    assert_eq!(r.punches, 2);
    assert_eq!(Some(r.recorded_at), first.take_started);
    assert_eq!(r.rec_ms, 1400 + 2600);
    assert!(
        s.core.finalize_due(s.now + 5000).is_none(),
        "only one log entry"
    );
}

#[test]
fn punch_in_outside_quick_punch_is_a_new_take() {
    let mut s = Sim::standard();
    s.run_to(1000);
    s.play();
    s.run_to(2000);
    s.file("Decca_09.wav", 1950);
    s.rec_on();
    s.run_to(3000);
    s.play(); // punch-out straight to Playing ends REC
    assert!(!s.shown().rec);
    s.run_to(4000);
    s.file("Decca_10.wav", 3950);
    s.rec_on();
    s.run_to(5000);
    s.stop();
    s.run_to(6200);
    let a = s.core.finalize_due(s.now).unwrap();
    let ra = s.core.finalize(a.seq).unwrap();
    let b = s.core.finalize_due(s.now).unwrap();
    let rb = s.core.finalize(b.seq).unwrap();
    assert_eq!((ra.take, rb.take), (Some(9), Some(10)));
}

#[test]
fn undo_removes_the_newest_file_and_the_number_goes_back() {
    // Undo after recording deletes the file; Pro Tools names the next take `_15` again.
    let mut s = Sim::new(&["Decca_14.wav", "Decca_15.wav"], &["Decca"], &["Decca"]);
    s.core.file_removed("Decca_15.wav");
    let d = s.shown();
    assert_eq!((d.take, d.next), (Some(14), Some(15)));
    s.run_to(1000);
    let r = s.take(&["Decca_15.wav"], 2000);
    assert_eq!(r.take, Some(15));
    // An older file going away changes nothing.
    s.core.file_removed("Decca_14.wav");
    assert_eq!(s.shown().next, Some(16));
}

#[test]
fn playlist_belongs_to_its_track() {
    let mut s = Sim::new(&["Decca_12.wav"], &["Decca"], &["Decca"]);
    s.run_to(1000);
    let r = s.take(&["Decca.01_14.wav"], 2000);
    assert_eq!(r.take, Some(14));
    assert!(!r.fallback);
    assert_eq!(s.shown().next, Some(15));
}

#[test]
fn new_playlist_renames_the_track_and_it_stays_the_reference() {
    // Pro Tools names the track after its playlist: `Decca` becomes `Decca.01`.
    let mut s = Sim::new(&["Decca_12.wav"], &["Decca", "Vla"], &["Decca", "Vla"]);
    s.run_to(1000);
    s.core.tracks(
        vec!["Decca.01".into(), "Vla".into()],
        vec!["Decca.01".into(), "Vla".into()],
    );
    assert_eq!(s.core.reference(), Some("Decca"));
    s.poll();
    let shown = s.shown();
    assert_eq!(
        (shown.take, shown.next),
        (Some(12), Some(13)),
        "old playlist counts"
    );
    assert!(shown.warnings.is_empty(), "{:?}", shown.warnings);
    let r = s.take(&["Decca.01_13.wav"], 2000);
    assert_eq!((r.take, r.fallback, r.no_file), (Some(13), false, false));
    // Back to the first playlist: still the same track.
    s.core
        .tracks(vec!["Decca".into(), "Vla".into()], vec!["Decca".into()]);
    s.poll();
    assert_eq!(s.shown().next, Some(14));
}

#[test]
fn playlist_lanes_are_one_track() {
    // Playlist lanes shown: PTSL lists the playlists as unarmed tracks next to the track.
    let mut s = Sim::new(
        &["Vla.01_01.wav", "Vla.04_04.wav"],
        &["Vla.05", "Vla", "Vla.01", "Vla.04"],
        &["Vla.05"],
    );
    s.core.set_reference(Some("Vla".into()));
    s.run_to(1000);
    let shown = s.shown();
    assert!(shown.warnings.is_empty(), "{:?}", shown.warnings);
    assert_eq!(shown.next, Some(5));
    let r = s.take(&["Vla.05_05.wav"], 2000);
    assert_eq!((r.take, r.fallback, r.no_file), (Some(5), false, false));
    assert!(r.mismatch.is_empty());
    // Choosing a lane by its playlist name is the same track.
    s.core.set_reference(Some("Vla.03".into()));
    assert_eq!(s.core.reference(), Some("Vla"));
    assert_eq!(
        tb_core::playlist_family("Mic.1"),
        "Mic.1",
        "one digit is a name"
    );
}

#[test]
fn unarmed_reference_uses_other_armed_tracks_and_says_so() {
    let mut s = Sim::new(&["Decca_08.wav", "Vla_03.wav"], &["Decca", "Vla"], &["Vla"]);
    // Between takes the reference track's own number stays, with the warning.
    let between = s.shown();
    assert_eq!(between.warnings, vec![Warning::ReferenceNotArmed]);
    assert_eq!((between.take, between.fallback), (Some(8), false));
    s.run_to(1000);
    s.rec_on();
    let p = s.shown();
    assert_eq!((p.take, p.provisional, p.fallback), (Some(4), true, true));
    s.file("Vla_04.wav", 1050);
    assert_eq!(s.shown().take, Some(4));
    s.run_to(3000);
    s.stop();
    let r = s.finalize(90_000);
    assert_eq!(r.take, Some(4));
    assert!(r.fallback && r.no_file);
    assert_eq!(
        s.shown().take,
        Some(8),
        "back to the reference number after the take"
    );
}

#[test]
fn nothing_armed_still_shows_the_reference_take() {
    let s = Sim::new(&["Decca_31.wav", "Vla_23.wav"], &["Decca", "Vla"], &[]);
    let d = s.shown();
    assert_eq!((d.take, d.next, d.fallback), (Some(31), Some(32), false));
    assert_eq!(d.warnings, vec![Warning::ReferenceNotArmed]);
}

#[test]
fn different_numbers_on_armed_tracks_are_listed() {
    let mut s = Sim::new(
        &["Decca_09.wav", "Vla_01.wav"],
        &["Decca", "Vla", "Vc"],
        &["Decca", "Vla", "Vc"],
    );
    s.run_to(1000);
    let r = s.take(&["Decca_10.wav", "Vla_02.wav", "Vc_01.wav"], 3000);
    assert_eq!(r.take, Some(10));
    assert_eq!(
        r.mismatch,
        vec![("Vc".to_string(), 1), ("Vla".to_string(), 2)]
    );
}

#[test]
fn stale_state_dims_then_shows_text_and_never_the_last_state() {
    let mut s = Sim::standard();
    s.run_to(1000);
    s.rec_on();
    s.file("Decca_09.wav", 1020);
    s.silent_to(1300);
    assert_eq!(s.display().status, Status::Ok);
    s.silent_to(1301);
    assert_eq!(
        s.display(),
        Display {
            status: Status::Dimmed,
            shown: None
        }
    );
    s.silent_to(3001);
    assert_eq!(s.display().status, Status::Message(MSG_NOT_CONNECTED));
    assert_eq!(s.display().shown, None);

    // Pro Tools answers again, still recording: the same take continues.
    s.run_to(3101);
    let back = s.shown();
    assert_eq!((back.rec, back.take), (true, Some(9)));
    s.run_to(5000);
    s.stop();
    let r = s.finalize(190_000);
    assert_eq!(r.take, Some(9));
    assert!(
        s.core.finalize_due(s.now + 5000).is_none(),
        "the outage did not split the take"
    );
}

#[test]
fn unknown_transport_value_is_never_shown() {
    let mut s = Sim::standard();
    s.run_to(1000);
    s.set(Rec::Unknown, false);
    assert_eq!(s.display().status, Status::Dimmed);
    assert_eq!(s.display().shown, None);
}

#[test]
fn nothing_is_shown_before_the_first_answer() {
    let core = Core::new(0);
    assert_eq!(core.display(100).status, Status::Dimmed);
    assert_eq!(
        core.display(2500).status,
        Status::Message(MSG_NOT_CONNECTED)
    );
}

#[test]
fn closed_session_says_no_session() {
    let mut s = Sim::standard();
    s.core.session_closed();
    s.run_to(500);
    assert_eq!(s.display().status, Status::Message(MSG_NO_SESSION));
    assert_eq!(s.display().shown, None);
}

#[test]
fn pro_tools_restart_continues_the_numbering() {
    let mut s = Sim::standard();
    s.run_to(1000);
    s.take(&["Decca_09.wav"], 2000);
    // Pro Tools quits: no answers for 20 s.
    s.silent_to(s.now + 20_000);
    assert_eq!(s.display().status, Status::Message(MSG_NOT_CONNECTED));
    // The agent reconnects and reads the session again.
    s.core.session_opened(
        TcRate::integer(25),
        &[
            ExistingFile::done("Decca_08.wav"),
            ExistingFile::done("Decca_09.wav"),
        ],
    );
    s.core.tracks(vec!["Decca".into()], vec!["Decca".into()]);
    s.run_to(s.now + 200);
    let d = s.shown();
    assert_eq!((d.take, d.next), (Some(9), Some(10)));
}

#[test]
fn reference_change_applies_from_the_next_take() {
    let mut s = Sim::standard();
    s.run_to(1000);
    s.rec_on();
    s.file("Decca_09.wav", 1020);
    s.file("Vla_09.wav", 1021);
    s.core.set_reference(Some("Vla".into()));
    s.run_to(3000);
    s.stop();
    let r = s.finalize(90_000);
    assert_eq!(r.ref_track.as_deref(), Some("Decca"));
    assert_eq!(s.core.reference(), Some("Vla"));
}

#[test]
fn no_reference_track_is_a_warning() {
    let mut s = Sim::standard();
    s.core.set_reference(Some("Gone".into()));
    let d = s.shown();
    assert_eq!(d.warnings, vec![Warning::NoReferenceTrack]);
    assert!(d.fallback);
}

#[test]
fn transport_error_dims_at_once_without_ending_the_take() {
    let mut s = Sim::standard();
    s.run_to(1000);
    s.file("Decca_09.wav", 1020);
    s.rec_on();
    s.run_to(1200);
    s.core.transport_error(1210);
    s.now = 1220;
    assert_eq!(s.display().status, Status::Dimmed);
    assert_eq!(s.display().shown, None);
    // The next valid answer: still recording, same take.
    s.now = 1300;
    s.poll();
    assert_eq!(shown_rec_take(&s), (true, Some(9)));
    s.run_to(3000);
    s.stop();
    let r = s.finalize(90_000);
    assert_eq!(r.take, Some(9));
    assert!(s.core.finalize_due(s.now + 5000).is_none());
}

#[test]
fn unknown_answers_lead_to_text_after_two_seconds() {
    let mut s = Sim::standard();
    s.run_to(1000);
    s.rec = Rec::Unknown;
    s.run_to(2900);
    assert_eq!(s.display().status, Status::Dimmed);
    s.run_to(3100);
    assert_eq!(s.display().status, Status::Message(MSG_NOT_CONNECTED));
}

#[test]
fn agent_started_during_rec_claims_the_file_being_written() {
    let mut core = Core::new(0);
    core.session_opened(
        TcRate::integer(25),
        &[
            ExistingFile::done("Decca_08.wav"),
            ExistingFile {
                name: "Decca_09.wav".into(),
                birth: Some(-60_000),
                being_recorded: true,
            },
        ],
    );
    core.tracks(vec!["Decca".into()], vec!["Decca".into()]);
    core.set_reference(Some("Decca".into()));
    // First answer the agent ever gets: already recording.
    core.transport(100, Rec::Recording, false);
    let d = core.display(150).shown.unwrap();
    assert_eq!((d.rec, d.take, d.provisional), (true, Some(9), false));
    core.transport(5000, Rec::NotRecording, true);
    let req = core.finalize_due(6100).unwrap();
    assert_eq!(req.files, vec!["Decca_09.wav"]);
    assert_eq!(core.finalize(req.seq).unwrap().take, Some(9));
}

fn shown_rec_take(s: &Sim) -> (bool, Option<u32>) {
    let d = s.shown();
    (d.rec, d.take)
}

#[test]
fn cue_file_born_just_before_the_last_stopped_answer_joins_the_next_take() {
    let mut s = Sim::standard();
    s.run_to(1000);
    s.file("Decca_09.wav", 1090);
    // The last `Stopped` answer lags the real state: Pro Tools was already cueing.
    s.now = 1100;
    s.poll();
    s.now = 1200;
    s.rec_on();
    let d = s.shown();
    assert_eq!((d.take, d.provisional), (Some(9), false));
    s.run_to(3000);
    s.stop();
    let r = s.finalize(90_000);
    assert_eq!(r.files, vec!["Decca_09.wav"]);
}

#[test]
fn file_born_before_a_stop_belongs_to_that_take_despite_the_tolerance() {
    let mut s = Sim::standard();
    s.run_to(1000);
    s.now = 1100;
    s.rec_on();
    s.now = 1200;
    s.stop();
    s.now = 1250;
    s.rec_on();
    // Late event of a file born 10 ms before the first take stopped.
    s.file("Decca_09.wav", 1190);
    s.file("Decca_10.wav", 1240);
    s.run_to(3000);
    s.stop();
    s.run_to(s.now + 1100);
    let a = s.core.finalize_due(s.now).unwrap();
    assert_eq!(a.files, vec!["Decca_09.wav"]);
    s.core.finalize(a.seq);
    let b = s.core.finalize_due(s.now).unwrap();
    assert_eq!(b.files, vec!["Decca_10.wav"]);
}

#[test]
fn last_take_is_the_newest_file_not_the_highest_number() {
    let mut core = Core::new(0);
    core.session_opened(
        TcRate::integer(25),
        &[
            ExistingFile {
                name: "Decca_07.wav".into(),
                birth: Some(1_000),
                being_recorded: false,
            },
            ExistingFile {
                name: "Decca_03.wav".into(),
                birth: Some(2_000),
                being_recorded: false,
            },
        ],
    );
    core.tracks(vec!["Decca".into()], vec!["Decca".into()]);
    core.set_reference(Some("Decca".into()));
    core.transport(3_000, Rec::NotRecording, true);
    let d = core.display(3_050).shown.unwrap();
    assert_eq!((d.take, d.next), (Some(3), Some(4)));
}

#[test]
fn deleting_a_file_before_the_take_is_logged_keeps_the_take() {
    let mut s = Sim::standard();
    s.run_to(1000);
    s.file("Decca_09.wav", 1020);
    s.rec_on();
    s.run_to(1400);
    s.stop();
    s.run_to(1600);
    // Clear → Delete right after the stop, before the take is finalized.
    s.core.file_removed("Decca_09.wav");
    let r = s.finalize(19_200);
    assert_eq!(r.take, Some(9));
    assert!(!r.no_file);
    assert_eq!(r.files, vec!["Decca_09.wav"]);
}

#[test]
fn fallback_number_uses_the_tracks_armed_when_the_take_started() {
    let mut s = Sim::new(
        &["Decca_08.wav", "Vla_03.wav", "Vc_02.wav"],
        &["Decca", "Vla", "Vc"],
        &["Vla", "Vc"],
    );
    s.run_to(1000);
    s.rec_on();
    s.file("Vla_04.wav", 1020);
    s.file("Vc_03.wav", 1021);
    assert_eq!(s.shown().take, Some(4));
    s.run_to(3000);
    s.stop();
    // Vla is disarmed before the take is finalized.
    s.core.tracks(
        vec!["Decca".into(), "Vla".into(), "Vc".into()],
        vec!["Vc".into()],
    );
    let r = s.finalize(90_000);
    assert_eq!(r.take, Some(4));
    assert_eq!(r.mismatch, vec![("Vc".to_string(), 3)]);
}

#[test]
fn take_started_before_the_track_list_gets_its_snapshot_later() {
    let mut core = Core::new(0);
    core.session_opened(
        TcRate::integer(25),
        &[
            ExistingFile::done("Decca_08.wav"),
            ExistingFile::done("Vla_03.wav"),
        ],
    );
    core.set_reference(Some("Decca".into()));
    // The agent starts during REC: the transport answers before the first track list.
    core.transport(100, Rec::Recording, false);
    core.tracks(vec!["Decca".into(), "Vla".into()], vec!["Vla".into()]);
    core.file_created("Vla_04.wav", 50);
    let d = core.display(200).shown.unwrap();
    assert_eq!((d.take, d.provisional, d.fallback), (Some(4), false, true));
    // Arming changes afterwards do not touch the snapshot.
    core.tracks(
        vec!["Decca".into(), "Vla".into()],
        vec!["Decca".into(), "Vla".into()],
    );
    core.transport(3000, Rec::NotRecording, true);
    let seq = core.finalize_due(4100).unwrap().seq;
    let r = core.finalize(seq).unwrap();
    assert_eq!((r.take, r.fallback), (Some(4), true));
}

#[test]
fn end_all_logs_takes_that_wait_or_still_record() {
    let mut s = Sim::standard();
    s.run_to(1000);
    s.file("Decca_09.wav", 1020);
    s.rec_on();
    s.run_to(2000);
    s.stop();
    s.run_to(2200);
    s.file("Decca_10.wav", 2220);
    s.rec_on();
    s.run_to(2500);
    let waiting = s.core.end_all(s.now);
    assert_eq!(waiting.len(), 2);
    let takes: Vec<Option<u32>> = waiting
        .into_iter()
        .map(|seq| s.core.finalize(seq).unwrap().take)
        .collect();
    assert_eq!(takes, vec![Some(9), Some(10)]);
}

#[test]
fn first_armed_track_becomes_the_reference() {
    let mut core = Core::new(0);
    core.session_opened(TcRate::integer(25), &[]);
    core.tracks(
        vec!["Click".into(), "Decca L".into(), "Vn1".into()],
        vec!["Vn1".into(), "Decca L".into()],
    );
    assert_eq!(core.reference(), Some("Decca L"));
    // Arming changes later never move it.
    core.tracks(
        vec!["Click".into(), "Decca L".into(), "Vn1".into()],
        vec!["Vn1".into()],
    );
    assert_eq!(core.reference(), Some("Decca L"));
}

#[test]
fn first_track_becomes_the_reference_when_nothing_is_armed() {
    let mut core = Core::new(0);
    core.tracks(vec!["Click".into(), "Vn1".into()], vec![]);
    assert_eq!(core.reference(), Some("Click"));
}
