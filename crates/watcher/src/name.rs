//! Parser for Pro Tools audio file names: `<track>_<take>[.<channel>].wav`.
//!
//! The assumptions below come from the bible and are verified in phase 1 against a real
//! session (fixtures in `tests/fixtures/file_names.csv`):
//! - a recorded file is `<track name>_<take number>` (`Housle1_01.wav`);
//! - the track name may itself contain spaces, dots, underscores and digits; the take is
//!   whatever follows the **last** underscore;
//! - a playlist adds `.NN` to the track name (`Housle1.01_03.wav`, to be verified);
//! - non-interleaved multichannel files end with a channel label (`Decca_05.L.wav`);
//! - clips created by editing get `-NN` after the take (`Housle1_01-01`) and are not takes.

/// Audio file extensions Pro Tools records to.
const AUDIO_EXTENSIONS: &[&str] = &["wav", "bwf", "aif", "aiff"];

/// Channel labels Pro Tools appends to non-interleaved files (to be verified for > stereo).
const CHANNEL_LABELS: &[&str] = &[
    "L", "R", "C", "Ls", "Rs", "LFE", "Lc", "Rc", "S", "Cs", "Lss", "Rss", "Lsr", "Rsr", "Lrs",
    "Rrs", "Lts", "Rts", "Ltf", "Rtf", "Ltr", "Rtr", "Ltm", "Rtm", "Lw", "Rw", "M",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TakeName {
    pub track: String,
    pub take: u32,
    /// Channel label of a non-interleaved file (`L`, `R`, …).
    pub channel: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedName {
    /// A recorded file: a new take on `track`.
    Take(TakeName),
    /// A clip made by editing a take (`Housle1_01-01`). Not a new take.
    EditClip {
        track: String,
        take: u32,
        clip: u32,
        channel: Option<String>,
    },
    /// Anything else (no take number, not audio, …).
    Other,
}

impl ParsedName {
    pub fn take(&self) -> Option<&TakeName> {
        match self {
            Self::Take(t) => Some(t),
            _ => None,
        }
    }
}

/// Parses a file name (no directory). Extension is optional; when present it must be audio.
pub fn parse(file_name: &str) -> ParsedName {
    let mut stem = file_name.trim();
    if let Some((base, ext)) = stem.rsplit_once('.')
        && AUDIO_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext))
    {
        stem = base;
    } else if has_non_audio_extension(stem) {
        return ParsedName::Other;
    }

    let mut channel = None;
    if let Some((base, label)) = stem.rsplit_once('.')
        && CHANNEL_LABELS.contains(&label)
        && ends_with_take(base)
    {
        channel = Some(label.to_string());
        stem = base;
    }

    let Some((track, suffix)) = stem.rsplit_once('_') else {
        return ParsedName::Other;
    };
    if track.is_empty() {
        return ParsedName::Other;
    }
    let track = track.to_string();

    if let Some(take) = parse_digits(suffix) {
        return ParsedName::Take(TakeName {
            track,
            take,
            channel,
        });
    }
    if let Some((take, clip)) = suffix.split_once('-')
        && let (Some(take), Some(clip)) = (parse_digits(take), parse_digits(clip))
    {
        return ParsedName::EditClip {
            track,
            take,
            clip,
            channel,
        };
    }
    ParsedName::Other
}

fn parse_digits(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// `true` if `s` ends with `_<digits>` or `_<digits>-<digits>`.
fn ends_with_take(s: &str) -> bool {
    s.rsplit_once('_').is_some_and(|(t, suffix)| {
        !t.is_empty()
            && (parse_digits(suffix).is_some()
                || suffix
                    .split_once('-')
                    .is_some_and(|(a, b)| parse_digits(a).is_some() && parse_digits(b).is_some()))
    })
}

/// Extensions that are clearly not audio (`.pkf` peak files, `.DS_Store`, …).
fn has_non_audio_extension(s: &str) -> bool {
    const OTHER: &[&str] = &[
        "pkf", "wfm", "ptx", "ptf", "txt", "ds_store", "tmp", "mp4", "mov",
    ];
    s.rsplit_once('.')
        .is_some_and(|(_, ext)| OTHER.iter().any(|e| e.eq_ignore_ascii_case(ext)))
        || s.starts_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take(track: &str, take: u32, channel: Option<&str>) -> ParsedName {
        ParsedName::Take(TakeName {
            track: track.into(),
            take,
            channel: channel.map(Into::into),
        })
    }

    #[test]
    fn basic_takes() {
        assert_eq!(parse("Housle1_01.wav"), take("Housle1", 1, None));
        assert_eq!(parse("Housle1_12.wav"), take("Housle1", 12, None));
        assert_eq!(parse("Housle1_123.WAV"), take("Housle1", 123, None));
    }

    #[test]
    fn edit_clip_is_not_a_take() {
        assert_eq!(
            parse("Housle1_01-01"),
            ParsedName::EditClip {
                track: "Housle1".into(),
                take: 1,
                clip: 1,
                channel: None
            }
        );
        assert_eq!(parse("Housle1_01-01").take(), None);
    }

    #[test]
    fn playlist_and_channels() {
        assert_eq!(parse("Housle1.01_03.wav"), take("Housle1.01", 3, None));
        assert_eq!(parse("Decca_05.L.wav"), take("Decca", 5, Some("L")));
        assert_eq!(parse("Decca_05.R.wav"), take("Decca", 5, Some("R")));
    }

    #[test]
    fn tricky_track_names() {
        assert_eq!(parse("Audio 1_01.wav"), take("Audio 1", 1, None));
        assert_eq!(parse("Vn 1_A_02.wav"), take("Vn 1_A", 2, None));
        assert_eq!(parse("Decca.L_04.wav"), take("Decca.L", 4, None));
        assert_eq!(parse("Decca.L_04.R.wav"), take("Decca.L", 4, Some("R")));
    }

    #[test]
    fn non_takes() {
        for name in [
            "Housle1.wav",
            "_01.wav",
            "Housle1_.wav",
            "Housle1_01.pkf",
            ".DS_Store",
            "Housle1_ab.wav",
        ] {
            assert_eq!(parse(name), ParsedName::Other, "{name}");
        }
    }
}
