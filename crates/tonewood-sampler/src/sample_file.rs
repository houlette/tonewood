//! The WAV files of sample libraries: more formats and sample rates than a
//! song's recordings have, and the loop and root note samplers store in them.
//! Only headers are read here, never audio that a header merely claims.

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const FORMAT_PCM: u16 = 1;
const FORMAT_FLOAT: u16 = 3;
/// The real format is further on in the `fmt ` chunk.
const FORMAT_EXTENSIBLE: u16 = 0xFFFE;
/// More chunks than this and it is not a real file.
const MOST_CHUNKS: usize = 4_096;
const RATES_HZ: std::ops::RangeInclusive<u32> = 4_000..=384_000;
/// A float file can hold anything. Louder than this (+36 dBFS) is broken.
const LOUDEST: f32 = 64.0;

/// How a file stores its samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Pcm8,
    Pcm16,
    Pcm24,
    Pcm32,
    Float32,
}

impl Encoding {
    pub const fn bytes(self) -> usize {
        match self {
            Self::Pcm8 => 1,
            Self::Pcm16 => 2,
            Self::Pcm24 => 3,
            Self::Pcm32 | Self::Float32 => 4,
        }
    }

    /// Decodes to between -1 and 1. Samples that are not numbers are silence.
    fn decode(self, bytes: &[u8], out: &mut [f32]) {
        let samples = out.iter_mut().zip(bytes.chunks_exact(self.bytes()));
        match self {
            Self::Pcm8 => samples.for_each(|(o, b)| *o = (f32::from(b[0]) - 128.0) / 128.0),
            Self::Pcm16 => samples
                .for_each(|(o, b)| *o = f32::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0),
            // The same scales as `read_bwf_wav`.
            Self::Pcm24 => samples.for_each(|(o, b)| {
                let value = i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8;
                *o = (f64::from(value) / 8_388_607.0) as f32;
            }),
            Self::Pcm32 => samples.for_each(|(o, b)| {
                let value = i32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                *o = (f64::from(value) / 2_147_483_648.0) as f32;
            }),
            Self::Float32 => samples.for_each(|(o, b)| {
                let value = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                *o = if value.is_finite() {
                    value.clamp(-LOUDEST, LOUDEST)
                } else {
                    0.0
                };
            }),
        }
    }
}

/// What the header of a sample says.
#[derive(Debug, Clone, PartialEq)]
pub struct SampleInfo {
    pub encoding: Encoding,
    pub channels: usize,
    pub rate_hz: u32,
    pub frames: u64,
    pub(crate) data_offset: u64,
    /// The first and last frame of the first loop, both included.
    pub loop_points: Option<(u64, u64)>,
    /// The MIDI note the sample was recorded at. Many programs write 60
    /// without knowing.
    pub root: Option<f64>,
}

/// Why a sample cannot be used.
#[derive(Debug)]
pub enum SampleError {
    Io(io::Error),
    /// Not a WAV file, or a broken one.
    Broken(&'static str),
    Unsupported(String),
}

impl fmt::Display for SampleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Broken(what) => write!(f, "not a usable WAV file: {what}"),
            Self::Unsupported(what) => write!(f, "{what} not supported"),
        }
    }
}

impl std::error::Error for SampleError {}

impl From<io::Error> for SampleError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

fn read_at<const N: usize>(file: &mut File, offset: u64) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// Reads the header of a WAV file.
pub fn read_sample_info(path: &Path) -> Result<SampleInfo, SampleError> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    if length < 12 {
        return Err(SampleError::Broken("it is too short"));
    }
    let header: [u8; 12] = read_at(&mut file, 0)?;
    if &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
        return Err(SampleError::Broken("no RIFF/WAVE header"));
    }

    let mut format = None;
    let mut data = None;
    let mut sampler = None;
    let mut offset = 12_u64;
    for chunk in 0.. {
        if offset + 8 > length {
            break;
        }
        let complete = format.is_some() && data.is_some();
        let head: [u8; 8] = read_at(&mut file, offset)?;
        let size = u64::from(u32_at(&head, 4));
        let start = offset + 8;
        if chunk >= MOST_CHUNKS || start + size > length {
            // Rubbish after the audio does not matter.
            if complete {
                break;
            }
            return Err(SampleError::Broken("a chunk is longer than the file"));
        }
        match &head[..4] {
            b"fmt " if size >= 16 => {
                let bytes: [u8; 16] = read_at(&mut file, start)?;
                let mut tag = u16_at(&bytes, 0);
                if tag == FORMAT_EXTENSIBLE && size >= 26 {
                    tag = u16::from_le_bytes(read_at(&mut file, start + 24)?);
                }
                format = Some((
                    tag,
                    u16_at(&bytes, 14),
                    u16_at(&bytes, 2),
                    u32_at(&bytes, 4),
                ));
            }
            b"fmt " => return Err(SampleError::Broken("a short fmt chunk")),
            b"data" => data = Some((start, size)),
            b"smpl" if size >= 36 => {
                let bytes: [u8; 36] = read_at(&mut file, start)?;
                let root = u32_at(&bytes, 12);
                // Sharp of the note, as a part of a semitone.
                let sharp = f64::from(u32_at(&bytes, 16)) / 4_294_967_296.0;
                let root = (root <= 127).then(|| f64::from(root) + sharp);
                let mut points = None;
                if u32_at(&bytes, 28) > 0 && size >= 60 {
                    let bytes: [u8; 24] = read_at(&mut file, start + 36)?;
                    points = Some((u64::from(u32_at(&bytes, 8)), u64::from(u32_at(&bytes, 12))));
                }
                sampler = Some((root, points));
            }
            _ => {}
        }
        offset = start + size + size % 2;
    }

    let (tag, bits, channels, rate_hz) = format.ok_or(SampleError::Broken("no fmt chunk"))?;
    let (data_offset, size) = data.ok_or(SampleError::Broken("no data chunk"))?;
    let encoding = match (tag, bits) {
        (FORMAT_PCM, 8) => Encoding::Pcm8,
        (FORMAT_PCM, 16) => Encoding::Pcm16,
        (FORMAT_PCM, 24) => Encoding::Pcm24,
        (FORMAT_PCM, 32) => Encoding::Pcm32,
        (FORMAT_FLOAT, 32) => Encoding::Float32,
        _ => {
            return Err(SampleError::Unsupported(format!(
                "WAV format {tag:#x} with {bits} bits is"
            )))
        }
    };
    if !(1..=2).contains(&channels) {
        return Err(SampleError::Unsupported(format!("{channels} channels are")));
    }
    if !RATES_HZ.contains(&rate_hz) {
        return Err(SampleError::Unsupported(format!("{rate_hz} Hz is")));
    }
    let channels = usize::from(channels);
    let frames = size / (channels * encoding.bytes()) as u64;
    if frames == 0 {
        return Err(SampleError::Broken("it holds no audio"));
    }
    let (root, loop_points) = sampler.unwrap_or((None, None));
    Ok(SampleInfo {
        encoding,
        channels,
        rate_hz,
        frames,
        data_offset,
        loop_points,
        root,
    })
}

impl SampleInfo {
    /// Reads whole frames from `first` on into `out`, interleaved. `bytes` is
    /// room for the file's own format.
    pub(crate) fn read(
        &self,
        file: &mut File,
        first: u64,
        out: &mut [f32],
        bytes: &mut [u8],
    ) -> io::Result<()> {
        let bytes = &mut bytes[..out.len() * self.encoding.bytes()];
        let frame_bytes = (self.channels * self.encoding.bytes()) as u64;
        file.seek(SeekFrom::Start(self.data_offset + first * frame_bytes))?;
        file.read_exact(bytes)?;
        self.encoding.decode(bytes, out);
        Ok(())
    }

    /// Opens the file and reads `frames` from `first` on.
    pub(crate) fn read_from(&self, path: &Path, first: u64, frames: usize) -> io::Result<Vec<f32>> {
        let mut out = vec![0.0; frames * self.channels];
        let mut bytes = vec![0; out.len() * self.encoding.bytes()];
        self.read(&mut File::open(path)?, first, &mut out, &mut bytes)?;
        Ok(out)
    }
}
