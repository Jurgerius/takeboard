//! Exports of the take log. Only CSV (Juraj, 30. 11. 2026: no Excel, no PDF).
//!
//! CSV is UTF-8 with a BOM so Excel shows diacritics (bible), comma separated, CRLF line
//! ends and quoting as in RFC 4180. Hidden and undone takes are left out (bible). Written
//! by hand: the format is a few lines and a library would only add size.

use tb_core::log::LoggedTake;

const HEADER: [&str; 12] = [
    "Take",
    "File take",
    "TC start",
    "TC end",
    "Length (s)",
    "Work",
    "Movement",
    "Bars",
    "Notes",
    "Recorded",
    "Reference track",
    "Files",
];

/// The log as CSV, oldest take first. `utc_offset_at(ms)` gives the local time zone
/// (minutes east of UTC) that applied at that moment, for the "Recorded" column: a take
/// recorded in summer keeps its summer time when the export runs in winter.
pub fn csv(takes: &[LoggedTake], utc_offset_at: &dyn Fn(i64) -> i32) -> String {
    let mut out = String::from("\u{feff}");
    row(&mut out, HEADER);
    let mut shown: Vec<&LoggedTake> = takes.iter().filter(|t| !t.hidden && !t.deleted).collect();
    shown.sort_by_key(|t| (t.record.recorded_at, t.id));
    for t in shown {
        let r = &t.record;
        row(
            &mut out,
            [
                &num(t.board_take()),
                &num(t.file_take()),
                t.tc_start.as_deref().unwrap_or(""),
                t.tc_end.as_deref().unwrap_or(""),
                &r.duration_secs()
                    .map(|d| format!("{d:.2}"))
                    .unwrap_or_default(),
                &t.label.work,
                &t.label.movement,
                &t.label.bars,
                &t.notes().join("; "),
                &local_time(r.recorded_at, utc_offset_at(r.recorded_at)),
                r.ref_track.as_deref().unwrap_or(""),
                &r.files.join("; "),
            ],
        );
    }
    out
}

/// File name from the bible, `<project>_<session>_<YYYY-MM-DD>_takes.csv`; the project is
/// left out when it is not set.
pub fn file_name(project: Option<&str>, session: &str, now_ms: i64, utc_offset_min: i32) -> String {
    let date = &local_time(now_ms, utc_offset_min)[..10];
    let parts: Vec<String> = [project.unwrap_or(""), session]
        .iter()
        .map(|p| safe(p))
        .filter(|p| !p.is_empty())
        .collect();
    let stem = if parts.is_empty() {
        "TakeBoard".to_string()
    } else {
        parts.join("_")
    };
    format!("{stem}_{date}_takes.csv")
}

fn row<const N: usize>(out: &mut String, cells: [&str; N]) {
    for (i, c) in cells.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if c.contains([',', '"', '\n', '\r']) {
            out.push('"');
            out.push_str(&c.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(c);
        }
    }
    out.push_str("\r\n");
}

fn num(n: Option<u32>) -> String {
    n.map(|n| n.to_string()).unwrap_or_default()
}

/// Characters a file name on macOS or Windows must not contain, and control characters.
fn safe(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| {
            if c.is_control() || r#"/\:*?"<>|"#.contains(c) {
                '-'
            } else {
                c
            }
        })
        .collect()
}

/// `YYYY-MM-DD HH:MM:SS` in local time.
fn local_time(ms: i64, utc_offset_min: i32) -> String {
    let secs = ms.div_euclid(1000) + i64::from(utc_offset_min) * 60;
    let (days, day_secs) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = civil(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        day_secs / 3600,
        day_secs % 3600 / 60,
        day_secs % 60
    )
}

/// Date from days since 1970-01-01 (H. Hinnant, "chrono-compatible low-level date
/// algorithms").
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tb_core::TakeRecord;
    use tb_core::log::Label;

    fn take(id: i64, n: u32, at: i64) -> LoggedTake {
        LoggedTake {
            id,
            record: TakeRecord {
                seq: 0,
                take: Some(n),
                ref_track: Some("Vla".into()),
                fallback: false,
                no_file: false,
                tc_start_samples: Some(0),
                sample_rate: Some(48_000),
                frames: Some(72_000),
                rec_ms: 0,
                punches: 1,
                recorded_at: at,
                mismatch: Vec::new(),
                files: vec![format!("Vla_{n:02}.wav")],
            },
            label: Label::default(),
            hidden: false,
            recovered: false,
            tc_start: Some("10:00:00:00".into()),
            tc_end: Some("10:00:01:12".into()),
            offset: 0,
            deleted: false,
        }
    }

    fn lines(csv: &str) -> Vec<&str> {
        csv.split("\r\n").filter(|l| !l.is_empty()).collect()
    }

    #[test]
    fn starts_with_a_bom_and_the_header() {
        let csv = csv(&[], &|_| 0);
        assert!(csv.starts_with('\u{feff}'));
        assert_eq!(
            lines(&csv),
            [
                "\u{feff}Take,File take,TC start,TC end,Length (s),Work,Movement,Bars,Notes,Recorded,Reference track,Files"
            ]
        );
    }

    #[test]
    fn one_row_per_shown_take_oldest_first_without_hidden_and_undone() {
        let mut t = vec![
            take(1, 1, 3_000),
            take(2, 2, 1_000),
            take(3, 3, 2_000),
            take(4, 4, 4_000),
        ];
        t[2].hidden = true;
        t[3].deleted = true;
        let csv = csv(&t, &|_| 60);
        let rows = lines(&csv);
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[1],
            "2,,10:00:00:00,10:00:01:12,1.50,,,,,1970-01-01 01:00:01,Vla,Vla_02.wav"
        );
        assert!(rows[2].starts_with("1,"));
    }

    #[test]
    fn offset_keeps_the_file_number_and_labels_and_notes_are_quoted() {
        let mut t = take(1, 49, 0);
        t.offset = 51;
        t.label = Label {
            work: "Dvořák 9, \"New World\"".into(),
            movement: "II".into(),
            bars: "1–24".into(),
        };
        t.record.punches = 2;
        t.record.mismatch = vec![("Vc".into(), 48)];
        let csv = csv(&[t], &|_| 0);
        assert_eq!(
            lines(&csv)[1],
            "100,49,10:00:00:00,10:00:01:12,1.50,\"Dvořák 9, \"\"New World\"\"\",II,1–24,2 punch-ins; other numbers: Vc 48,1970-01-01 00:00:00,Vla,Vla_49.wav"
        );
    }

    #[test]
    fn line_breaks_in_a_label_stay_in_one_cell() {
        let mut t = take(1, 1, 0);
        t.label.work = "a\nb".into();
        assert!(csv(&[t], &|_| 0).contains(",\"a\nb\","));
    }

    #[test]
    fn each_take_gets_the_time_zone_of_its_own_moment() {
        // Codex review, PR #4: Prague, a take in July (UTC+2) exported in November (UTC+1).
        let summer = take(1, 1, 1_783_000_800_000); // 2026-07-02 14:00 UTC
        let winter = take(2, 2, 1_796_074_200_000); // 2026-11-30 21:30 UTC
        let prague = |ms: i64| if ms < 1_792_976_400_000 { 120 } else { 60 };
        let csv = csv(&[summer, winter], &prague);
        let rows = lines(&csv);
        assert!(rows[1].contains(",2026-07-02 16:00:00,"), "{}", rows[1]);
        assert!(rows[2].contains(",2026-11-30 22:30:00,"), "{}", rows[2]);
    }

    #[test]
    fn file_name_follows_the_bible() {
        // 2026-11-30 21:30 UTC = 22:30 in Prague (UTC+1).
        let ms = 1_796_074_200_000;
        assert_eq!(
            file_name(Some("Supraphon"), "Dvorak 9", ms, 60),
            "Supraphon_Dvorak 9_2026-11-30_takes.csv"
        );
        assert_eq!(
            file_name(None, "A/B: C", ms, 60),
            "A-B- C_2026-11-30_takes.csv"
        );
        assert_eq!(file_name(None, "", ms, 0), "TakeBoard_2026-11-30_takes.csv");
        // After midnight local time the date moves on.
        assert_eq!(
            file_name(None, "S", ms + 3 * 3_600_000, 60),
            "S_2026-12-01_takes.csv"
        );
    }

    #[test]
    fn local_time_handles_leap_years_and_negative_offsets() {
        assert_eq!(local_time(951_782_400_000, 0), "2000-02-29 00:00:00");
        assert_eq!(local_time(0, -300), "1969-12-31 19:00:00");
    }
}
