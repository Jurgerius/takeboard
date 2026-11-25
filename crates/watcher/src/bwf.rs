//! Minimal Broadcast WAV reader: `fmt `, `bext` (TimeReference) and `data` length.
//!
//! No audio library: only the chunk headers are read, never the audio. Handles `RIFF` and
//! `RF64` (with `ds64`), and files that are still being recorded (sizes in the header not
//! final yet).

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum BwfError {
    #[error("file too short, header not written yet")]
    TooShort,
    #[error("I/O error: {0}")]
    Io(io::Error),
    #[error("not a WAV file (no RIFF/RF64 WAVE header)")]
    NotWave,
    #[error("no fmt chunk before the data chunk")]
    NoFormat,
}

impl From<io::Error> for BwfError {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            Self::TooShort
        } else {
            Self::Io(e)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BwfInfo {
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    pub block_align: u16,
    /// `bext` TimeReference: samples since midnight. `None` without a `bext` chunk.
    pub time_reference: Option<u64>,
    pub bext_version: Option<u16>,
    pub description: String,
    pub originator: String,
    pub origination_date: String,
    pub origination_time: String,
    /// Audio length in sample frames.
    pub frames: u64,
    /// `false` when the data size in the header disagrees with the file (still recording,
    /// or the header was never updated). `frames` then comes from the file size.
    pub header_finalized: bool,
    pub is_rf64: bool,
}

impl BwfInfo {
    pub fn duration_secs(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.frames as f64 / f64::from(self.sample_rate)
        }
    }
}

pub fn read(path: &Path) -> Result<BwfInfo, BwfError> {
    let mut f = File::open(path)?;
    let file_len = f.metadata()?.len();
    read_from(&mut f, file_len)
}

pub fn read_from<R: Read + Seek>(r: &mut R, file_len: u64) -> Result<BwfInfo, BwfError> {
    let mut hdr = [0u8; 12];
    r.read_exact(&mut hdr)?;
    let is_rf64 = match &hdr[0..4] {
        b"RIFF" => false,
        b"RF64" | b"BW64" => true,
        _ => return Err(BwfError::NotWave),
    };
    if &hdr[8..12] != b"WAVE" {
        return Err(BwfError::NotWave);
    }

    let mut info = BwfInfo {
        is_rf64,
        ..Default::default()
    };
    let mut ds64_data_size: Option<u64> = None;
    let mut have_fmt = false;
    let mut pos = 12u64;

    while pos + 8 <= file_len {
        r.seek(SeekFrom::Start(pos))?;
        let mut ch = [0u8; 8];
        if r.read_exact(&mut ch).is_err() {
            break;
        }
        let id = [ch[0], ch[1], ch[2], ch[3]];
        let size32 = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]);
        let body = pos + 8;

        match &id {
            b"ds64" => {
                let mut b = [0u8; 24];
                r.read_exact(&mut b)?;
                ds64_data_size = Some(u64::from_le_bytes(b[8..16].try_into().expect("8 bytes")));
            }
            b"fmt " => {
                let mut b = [0u8; 16];
                r.read_exact(&mut b)?;
                info.channels = u16::from_le_bytes([b[2], b[3]]);
                info.sample_rate = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
                info.block_align = u16::from_le_bytes([b[12], b[13]]);
                info.bits_per_sample = u16::from_le_bytes([b[14], b[15]]);
                have_fmt = true;
            }
            b"bext" => read_bext(r, size32, &mut info)?,
            b"data" => {
                if !have_fmt || info.block_align == 0 {
                    return Err(BwfError::NoFormat);
                }
                let available = file_len.saturating_sub(body);
                let declared = match (size32, ds64_data_size) {
                    (0xFFFF_FFFF, Some(s)) => s,
                    (s, _) => u64::from(s),
                };
                info.header_finalized = declared != 0 && declared <= available;
                let bytes = if info.header_finalized {
                    declared
                } else {
                    available
                };
                info.frames = bytes / u64::from(info.block_align);
                // The data chunk is normally last; chunks after it don't matter here.
                return Ok(info);
            }
            _ => {}
        }

        let size = u64::from(size32);
        pos = body + size + (size & 1);
    }

    if !have_fmt {
        return Err(BwfError::NoFormat);
    }
    // No data chunk yet (file just created).
    Ok(info)
}

fn read_bext<R: Read>(r: &mut R, size: u32, info: &mut BwfInfo) -> Result<(), BwfError> {
    // Description(256) Originator(32) OriginatorReference(32) OriginationDate(10)
    // OriginationTime(8) TimeReferenceLow(4) TimeReferenceHigh(4) Version(2) …
    const MIN: usize = 256 + 32 + 32 + 10 + 8 + 4 + 4 + 2;
    if (size as usize) < MIN - 2 {
        return Ok(());
    }
    let mut b = vec![0u8; MIN.min(size as usize)];
    r.read_exact(&mut b)?;
    info.description = ascii(&b[0..256]);
    info.originator = ascii(&b[256..288]);
    info.origination_date = ascii(&b[320..330]);
    info.origination_time = ascii(&b[330..338]);
    let lo = u32::from_le_bytes(b[338..342].try_into().expect("4 bytes"));
    let hi = u32::from_le_bytes(b[342..346].try_into().expect("4 bytes"));
    info.time_reference = Some((u64::from(hi) << 32) | u64::from(lo));
    if b.len() >= MIN {
        info.bext_version = Some(u16::from_le_bytes([b[346], b[347]]));
    }
    Ok(())
}

fn ascii(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim().to_string()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Cursor;

    /// Builds a small BWF file in memory.
    pub(crate) fn make_bwf(
        channels: u16,
        rate: u32,
        time_ref: u64,
        frames: u32,
        finalized: bool,
    ) -> Vec<u8> {
        let block_align = channels * 3;
        let mut fmt = Vec::new();
        fmt.extend(1u16.to_le_bytes()); // PCM
        fmt.extend(channels.to_le_bytes());
        fmt.extend(rate.to_le_bytes());
        fmt.extend((rate * u32::from(block_align)).to_le_bytes());
        fmt.extend(block_align.to_le_bytes());
        fmt.extend(24u16.to_le_bytes());

        let mut bext = vec![0u8; 602];
        bext[..9].copy_from_slice(b"Take test");
        bext[256..264].copy_from_slice(b"ProTools");
        bext[320..330].copy_from_slice(b"2026-11-22");
        bext[330..338].copy_from_slice(b"17:30:00");
        bext[338..342].copy_from_slice(&(time_ref as u32).to_le_bytes());
        bext[342..346].copy_from_slice(&((time_ref >> 32) as u32).to_le_bytes());
        bext[346..348].copy_from_slice(&1u16.to_le_bytes());

        let data_len = frames * u32::from(block_align);
        let mut out = Vec::new();
        out.extend(b"RIFF");
        out.extend(0u32.to_le_bytes()); // patched below
        out.extend(b"WAVE");
        for (id, body) in [(b"bext", &bext), (b"fmt ", &fmt)] {
            out.extend(id);
            out.extend((body.len() as u32).to_le_bytes());
            out.extend(body.iter());
        }
        out.extend(b"data");
        out.extend((if finalized { data_len } else { 0 }).to_le_bytes());
        out.extend(std::iter::repeat_n(0u8, data_len as usize));
        let riff = (out.len() - 8) as u32;
        out[4..8].copy_from_slice(&riff.to_le_bytes());
        out
    }

    fn parse(bytes: &[u8]) -> BwfInfo {
        read_from(&mut Cursor::new(bytes), bytes.len() as u64).unwrap()
    }

    #[test]
    fn reads_fmt_bext_and_length() {
        // 10:00:00:00 at 48 kHz = 36000 s * 48000
        let tr = 36_000u64 * 48_000;
        let info = parse(&make_bwf(2, 48_000, tr, 4_800, true));
        assert_eq!(info.channels, 2);
        assert_eq!(info.sample_rate, 48_000);
        assert_eq!(info.bits_per_sample, 24);
        assert_eq!(info.time_reference, Some(tr));
        assert_eq!(info.bext_version, Some(1));
        assert_eq!(info.frames, 4_800);
        assert!(info.header_finalized);
        assert_eq!(info.originator, "ProTools");
        assert!((info.duration_secs() - 0.1).abs() < 1e-9);
    }

    #[test]
    fn large_time_reference_uses_high_word() {
        let tr = (1u64 << 32) + 5;
        assert_eq!(
            parse(&make_bwf(1, 48_000, tr, 10, true)).time_reference,
            Some(tr)
        );
    }

    #[test]
    fn file_still_recording() {
        let info = parse(&make_bwf(1, 48_000, 0, 480, false));
        assert!(!info.header_finalized);
        assert_eq!(info.frames, 480);
    }

    #[test]
    fn empty_file_is_too_short() {
        let mut c = Cursor::new(Vec::new());
        assert!(matches!(read_from(&mut c, 0), Err(BwfError::TooShort)));
    }

    #[test]
    fn rejects_non_wave() {
        let mut c = Cursor::new(b"FORM\0\0\0\0AIFF".to_vec());
        assert!(matches!(read_from(&mut c, 12), Err(BwfError::NotWave)));
    }

    #[test]
    fn truncated_header_only() {
        let full = make_bwf(1, 48_000, 0, 0, false);
        // Cut right after fmt: no data chunk yet.
        let cut = 12 + 8 + 602 + 8 + 16;
        let info = parse(&full[..cut]);
        assert_eq!(info.sample_rate, 48_000);
        assert_eq!(info.frames, 0);
    }
}
