//! Samples-since-midnight → SMPTE timecode.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TcRate {
    /// Frames per TC second in labels (24, 25, 30, …).
    pub nominal_fps: u32,
    /// Real frame rate (e.g. 29.97).
    pub fps: f64,
    pub drop_frame: bool,
}

impl TcRate {
    pub const fn integer(fps: u32) -> Self {
        Self {
            nominal_fps: fps,
            fps: fps as f64,
            drop_frame: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timecode {
    pub hours: u32,
    pub minutes: u32,
    pub seconds: u32,
    pub frames: u32,
    pub drop_frame: bool,
}

impl fmt::Display for Timecode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sep = if self.drop_frame { ';' } else { ':' };
        write!(
            f,
            "{:02}:{:02}:{:02}{sep}{:02}",
            self.hours, self.minutes, self.seconds, self.frames
        )
    }
}

/// Converts a sample position to timecode. Wraps at 24 h.
pub fn from_samples(samples: u64, sample_rate: u32, rate: TcRate) -> Timecode {
    let total_frames = (samples as f64 * rate.fps / f64::from(sample_rate.max(1))).floor() as u64;
    from_frames(total_frames, rate)
}

pub fn from_frames(total_frames: u64, rate: TcRate) -> Timecode {
    let fps = u64::from(rate.nominal_fps.max(1));
    let mut frames = total_frames;
    if rate.drop_frame {
        // Drop 2 (30 fps) or 4 (60 fps) frame numbers each minute except every 10th.
        let drop = fps / 15;
        let per_10min = fps * 600 - drop * 9;
        let per_min = fps * 60 - drop;
        let d = frames / per_10min;
        let m = frames % per_10min;
        frames += drop * 9 * d
            + if m > drop {
                drop * ((m - drop) / per_min)
            } else {
                0
            };
    }
    let per_day = fps * 86_400;
    let frames = frames % per_day;
    Timecode {
        hours: (frames / (fps * 3600)) as u32,
        minutes: ((frames / (fps * 60)) % 60) as u32,
        seconds: ((frames / fps) % 60) as u32,
        frames: (frames % fps) as u32,
        drop_frame: rate.drop_frame,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_rates() {
        let tc = from_samples(36_000 * 48_000, 48_000, TcRate::integer(25));
        assert_eq!(tc.to_string(), "10:00:00:00");
        let tc = from_samples(48_000 * 3661 + 48_000 / 25 * 7, 48_000, TcRate::integer(25));
        assert_eq!(tc.to_string(), "01:01:01:07");
    }

    #[test]
    fn drop_frame_2997() {
        let df = TcRate {
            nominal_fps: 30,
            fps: 30_000.0 / 1001.0,
            drop_frame: true,
        };
        // Frame 1800 at 29.97 DF is 00:01:00;02.
        assert_eq!(from_frames(1800, df).to_string(), "00:01:00;02");
        // 17982 frames = 10 minutes exactly.
        assert_eq!(from_frames(17_982, df).to_string(), "00:10:00;00");
        assert_eq!(from_frames(1799, df).to_string(), "00:00:59;29");
    }

    #[test]
    fn wraps_at_midnight() {
        let tc = from_samples(86_400 * 48_000 + 48_000, 48_000, TcRate::integer(25));
        assert_eq!(tc.to_string(), "00:00:01:00");
    }
}
