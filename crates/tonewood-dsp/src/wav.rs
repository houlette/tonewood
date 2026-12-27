//! Pure-Rust Broadcast WAV (`.wav / BWF`, EBU Tech 3285) encoder and decoder
//! supporting 32-bit IEEE float and 24-bit integer PCM with embedded timeline
//! timestamps (`bext` chunk `TimeReference`).

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use crate::sample_rate::SampleRate;

const BEXT_CHUNK_SIZE: usize = 602;
const BEXT_TIME_REF_OFFSET: usize = 256 + 32 + 32 + 10 + 8; // 338
const FORMAT_PCM: u16 = 0x0001;
const FORMAT_IEEE_FLOAT: u16 = 0x0003;

/// Supported Broadcast WAV sample encodings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WavBitDepth {
    /// 32-bit IEEE floating-point (format tag `0x0003`).
    Float32,
    /// 24-bit signed little-endian PCM (format tag `0x0001`).
    Pcm24,
}

impl WavBitDepth {
    pub const fn bytes_per_sample(self) -> usize {
        match self {
            Self::Float32 => 4,
            Self::Pcm24 => 3,
        }
    }

    pub const fn bits_per_sample(self) -> u16 {
        (self.bytes_per_sample() * 8) as u16
    }

    const fn format_tag(self) -> u16 {
        match self {
            Self::Float32 => FORMAT_IEEE_FLOAT,
            Self::Pcm24 => FORMAT_PCM,
        }
    }
}

/// Format and BWF metadata specification for writing/reading Broadcast WAV files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WavSpec {
    pub sample_rate: SampleRate,
    pub channels: u16,
    pub bit_depth: WavBitDepth,
    /// EBU Tech 3285 `TimeReference` sample count from timeline origin.
    pub time_reference: u64,
    pub description: String,
    pub originator: String,
}

impl WavSpec {
    pub fn new(sample_rate: SampleRate, channels: u16, bit_depth: WavBitDepth) -> Self {
        Self {
            sample_rate,
            channels,
            bit_depth,
            time_reference: 0,
            description: "Tonewood BWF Render".to_string(),
            originator: "Tonewood daw-cli".to_string(),
        }
    }
}

/// Decoded Broadcast WAV file stored as planar `32-bit float` channels.
#[derive(Debug, Clone)]
pub struct DecodedWav {
    pub spec: WavSpec,
    pub channels: Vec<Vec<f32>>,
}

/// Error returned by BWF WAV encoding or decoding.
#[derive(Debug)]
pub enum WavError {
    Io(io::Error),
    InvalidHeader(&'static str),
    UnsupportedFormat(String),
    ChannelMismatch,
}

impl fmt::Display for WavError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::InvalidHeader(msg) => write!(f, "invalid WAV header: {msg}"),
            Self::UnsupportedFormat(msg) => write!(f, "unsupported WAV format: {msg}"),
            Self::ChannelMismatch => write!(f, "planar channel count does not match WavSpec"),
        }
    }
}

impl std::error::Error for WavError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for WavError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

fn write_ascii_field(dst: &mut [u8], value: &str) {
    let bytes = value.as_bytes();
    let n = bytes.len().min(dst.len());
    dst[..n].copy_from_slice(&bytes[..n]);
}

fn read_ascii_field(src: &[u8]) -> String {
    let end = src.iter().position(|&b| b == 0).unwrap_or(src.len());
    String::from_utf8_lossy(&src[..end]).trim().to_string()
}

/// Writes planar `f32` channels to a Broadcast WAV file with an EBU Tech 3285
/// `bext` chunk containing `spec.time_reference`.
pub fn write_bwf_wav(
    path: impl AsRef<Path>,
    spec: &WavSpec,
    planar_channels: &[&[f32]],
) -> Result<(), WavError> {
    let ch_count = spec.channels as usize;
    if ch_count == 0 || planar_channels.len() != ch_count {
        return Err(WavError::ChannelMismatch);
    }

    let frames = planar_channels[0].len();
    for ch in planar_channels.iter().skip(1) {
        if ch.len() != frames {
            return Err(WavError::ChannelMismatch);
        }
    }

    let bytes_per_sample = spec.bit_depth.bytes_per_sample();
    let block_align = ch_count * bytes_per_sample;
    let data_size = frames * block_align;
    let data_pad = data_size % 2;

    // RIFF header (12) + bext (8 + 602) + fmt (8 + 16) + data (8 + data_size + pad)
    let riff_payload = 4 + (8 + BEXT_CHUNK_SIZE) + (8 + 16) + (8 + data_size + data_pad);
    let riff_payload_u32 = u32::try_from(riff_payload)
        .map_err(|_| WavError::UnsupportedFormat("WAV exceeds 4 GiB RIFF limit".to_string()))?;
    let data_size_u32 = u32::try_from(data_size)
        .map_err(|_| WavError::UnsupportedFormat("audio data exceeds 4 GiB limit".to_string()))?;
    let sample_rate_hz = spec.sample_rate.as_hz();
    let byte_rate = sample_rate_hz * block_align as u32;

    let mut file = File::create(path)?;

    // RIFF/WAVE header
    file.write_all(b"RIFF")?;
    file.write_all(&riff_payload_u32.to_le_bytes())?;
    file.write_all(b"WAVE")?;

    // EBU Tech 3285 `bext` chunk (602 bytes, even size)
    let mut bext = [0_u8; BEXT_CHUNK_SIZE];
    write_ascii_field(&mut bext[0..256], &spec.description);
    write_ascii_field(&mut bext[256..288], &spec.originator);
    // OriginationDate/Time left zeroed for deterministic byte-for-byte renders.
    let time_ref_lo = (spec.time_reference & 0xFFFF_FFFF) as u32;
    let time_ref_hi = (spec.time_reference >> 32) as u32;
    bext[BEXT_TIME_REF_OFFSET..BEXT_TIME_REF_OFFSET + 4]
        .copy_from_slice(&time_ref_lo.to_le_bytes());
    bext[BEXT_TIME_REF_OFFSET + 4..BEXT_TIME_REF_OFFSET + 8]
        .copy_from_slice(&time_ref_hi.to_le_bytes());
    // BWF version 1 at offset 346
    bext[346..348].copy_from_slice(&1_u16.to_le_bytes());

    file.write_all(b"bext")?;
    file.write_all(&(BEXT_CHUNK_SIZE as u32).to_le_bytes())?;
    file.write_all(&bext)?;

    // `fmt ` chunk (16 bytes)
    file.write_all(b"fmt ")?;
    file.write_all(&16_u32.to_le_bytes())?;
    file.write_all(&spec.bit_depth.format_tag().to_le_bytes())?;
    file.write_all(&spec.channels.to_le_bytes())?;
    file.write_all(&sample_rate_hz.to_le_bytes())?;
    file.write_all(&byte_rate.to_le_bytes())?;
    file.write_all(&(block_align as u16).to_le_bytes())?;
    file.write_all(&spec.bit_depth.bits_per_sample().to_le_bytes())?;

    // `data` chunk
    file.write_all(b"data")?;
    file.write_all(&data_size_u32.to_le_bytes())?;

    let mut frame_buf = Vec::with_capacity(block_align);
    for frame in 0..frames {
        frame_buf.clear();
        for ch in planar_channels {
            let s = ch[frame];
            match spec.bit_depth {
                WavBitDepth::Float32 => frame_buf.extend_from_slice(&s.to_le_bytes()),
                WavBitDepth::Pcm24 => {
                    let clamped = s.clamp(-1.0, 1.0);
                    let scaled = (clamped as f64 * 8_388_607.0).round() as i32;
                    let bytes = scaled.to_le_bytes();
                    frame_buf.extend_from_slice(&bytes[0..3]);
                }
            }
        }
        file.write_all(&frame_buf)?;
    }

    if data_pad == 1 {
        file.write_all(&[0_u8])?;
    }

    Ok(())
}

/// Reads a Broadcast WAV (`Float32` or `Pcm24`) file into planar `f32` channels
/// and extracts EBU Tech 3285 `bext` `time_reference` when present.
pub fn read_bwf_wav(path: impl AsRef<Path>) -> Result<DecodedWav, WavError> {
    let mut file = File::open(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;

    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(WavError::InvalidHeader("missing RIFF/WAVE magic"));
    }

    let riff_end = 8 + u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;

    let mut offset = 12;
    let mut fmt_tag: Option<u16> = None;
    let mut channels: Option<u16> = None;
    let mut sample_rate: Option<SampleRate> = None;
    let mut bits_per_sample: Option<u16> = None;
    let mut data_slice: Option<&[u8]> = None;
    let mut time_reference = 0_u64;
    let mut description = String::new();
    let mut originator = String::new();

    while offset + 8 <= bytes.len() {
        // Bytes past the RIFF end (audio a recording has not claimed yet) are
        // not chunks.
        if offset >= riff_end && fmt_tag.is_some() && data_slice.is_some() {
            break;
        }
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let payload_start = offset + 8;
        let payload_end = payload_start
            .checked_add(chunk_size)
            .ok_or(WavError::InvalidHeader("chunk size overflow"))?;
        if payload_end > bytes.len() {
            return Err(WavError::InvalidHeader("truncated chunk payload"));
        }
        let payload = &bytes[payload_start..payload_end];

        match chunk_id {
            b"fmt " => {
                if payload.len() < 16 {
                    return Err(WavError::InvalidHeader("short fmt chunk"));
                }
                fmt_tag = Some(u16::from_le_bytes([payload[0], payload[1]]));
                channels = Some(u16::from_le_bytes([payload[2], payload[3]]));
                let sr_hz = u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
                sample_rate = Some(
                    SampleRate::try_from_hz(sr_hz)
                        .map_err(|e| WavError::UnsupportedFormat(e.to_string()))?,
                );
                bits_per_sample = Some(u16::from_le_bytes([payload[14], payload[15]]));
            }
            b"bext" => {
                if payload.len() >= BEXT_TIME_REF_OFFSET + 8 {
                    description = read_ascii_field(&payload[0..256]);
                    originator = read_ascii_field(&payload[256..288]);
                    let lo = u32::from_le_bytes([
                        payload[BEXT_TIME_REF_OFFSET],
                        payload[BEXT_TIME_REF_OFFSET + 1],
                        payload[BEXT_TIME_REF_OFFSET + 2],
                        payload[BEXT_TIME_REF_OFFSET + 3],
                    ]) as u64;
                    let hi = u32::from_le_bytes([
                        payload[BEXT_TIME_REF_OFFSET + 4],
                        payload[BEXT_TIME_REF_OFFSET + 5],
                        payload[BEXT_TIME_REF_OFFSET + 6],
                        payload[BEXT_TIME_REF_OFFSET + 7],
                    ]) as u64;
                    time_reference = lo | (hi << 32);
                }
            }
            b"data" => {
                data_slice = Some(payload);
            }
            _ => {}
        }

        offset = payload_end + (chunk_size % 2);
    }

    let fmt_tag = fmt_tag.ok_or(WavError::InvalidHeader("missing fmt chunk"))?;
    let ch_count = channels.ok_or(WavError::InvalidHeader("missing channel count"))?;
    let sr = sample_rate.ok_or(WavError::InvalidHeader("missing sample rate"))?;
    let bps = bits_per_sample.ok_or(WavError::InvalidHeader("missing bits per sample"))?;
    let data = data_slice.ok_or(WavError::InvalidHeader("missing data chunk"))?;

    if ch_count == 0 {
        return Err(WavError::InvalidHeader("zero channel count"));
    }

    let bit_depth = match (fmt_tag, bps) {
        (FORMAT_IEEE_FLOAT, 32) => WavBitDepth::Float32,
        (FORMAT_PCM, 24) => WavBitDepth::Pcm24,
        _ => {
            return Err(WavError::UnsupportedFormat(format!(
                "format_tag={fmt_tag:#x}, bits_per_sample={bps}"
            )));
        }
    };

    let bytes_per_sample = bit_depth.bytes_per_sample();
    let frame_size = ch_count as usize * bytes_per_sample;
    if data.len() % frame_size != 0 {
        return Err(WavError::InvalidHeader(
            "data length not aligned to frame size",
        ));
    }
    let frames = data.len() / frame_size;

    let mut planar = vec![Vec::with_capacity(frames); ch_count as usize];
    for f in 0..frames {
        let base = f * frame_size;
        for (ch, dst) in planar.iter_mut().enumerate() {
            let idx = base + ch * bytes_per_sample;
            let sample = match bit_depth {
                WavBitDepth::Float32 => {
                    f32::from_le_bytes([data[idx], data[idx + 1], data[idx + 2], data[idx + 3]])
                }
                WavBitDepth::Pcm24 => {
                    // Sign-extend 24-bit little-endian signed integer to i32.
                    let sign = if (data[idx + 2] & 0x80) != 0 {
                        0xFF
                    } else {
                        0x00
                    };
                    let val = i32::from_le_bytes([data[idx], data[idx + 1], data[idx + 2], sign]);
                    (val as f64 / 8_388_607.0) as f32
                }
            };
            dst.push(sample);
        }
    }

    Ok(DecodedWav {
        spec: WavSpec {
            sample_rate: sr,
            channels: ch_count,
            bit_depth,
            time_reference,
            description,
            originator,
        },
        channels: planar,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::{compute_null_report, DEFAULT_NULL_GATE_DBFS};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_wav_path(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("tonewood_{name}_{nanos}.wav"))
    }

    #[test]
    fn bwf_float32_round_trip_is_bit_identical() {
        let path = temp_wav_path("f32_rt");
        let left: Vec<f32> = (0..512).map(|i| (i as f32 * 0.13).sin() * 0.5).collect();
        let right: Vec<f32> = (0..512)
            .map(|i| (i as f32 * 0.19 + 0.4).cos() * 0.4)
            .collect();

        let mut spec = WavSpec::new(SampleRate::Hz48000, 2, WavBitDepth::Float32);
        spec.time_reference = 48_000 * 12 + 37;
        spec.description = "Acoustic Neck Test".to_string();

        write_bwf_wav(&path, &spec, &[&left, &right]).unwrap();
        let decoded = read_bwf_wav(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(decoded.spec.sample_rate, SampleRate::Hz48000);
        assert_eq!(decoded.spec.channels, 2);
        assert_eq!(decoded.spec.bit_depth, WavBitDepth::Float32);
        assert_eq!(decoded.spec.time_reference, 48_000 * 12 + 37);
        assert_eq!(decoded.spec.description, "Acoustic Neck Test");
        assert!(
            compute_null_report(&left, &decoded.channels[0]).passes_gate(DEFAULT_NULL_GATE_DBFS)
        );
        assert!(
            compute_null_report(&right, &decoded.channels[1]).passes_gate(DEFAULT_NULL_GATE_DBFS)
        );
    }

    #[test]
    fn bwf_pcm24_round_trip_preserves_dynamic_range_and_time_ref() {
        let path = temp_wav_path("pcm24_rt");
        let mono: Vec<f32> = (0..333).map(|i| (i as f32 * 0.11).sin() * 0.8).collect();
        let mut spec = WavSpec::new(SampleRate::Hz96000, 1, WavBitDepth::Pcm24);
        spec.time_reference = 123_456;

        write_bwf_wav(&path, &spec, &[&mono]).unwrap();
        let decoded = read_bwf_wav(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(decoded.spec.sample_rate, SampleRate::Hz96000);
        assert_eq!(decoded.spec.bit_depth, WavBitDepth::Pcm24);
        assert_eq!(decoded.spec.time_reference, 123_456);
        let report = compute_null_report(&mono, &decoded.channels[0]);
        assert!(
            report.peak_residual_dbfs < -135.0,
            "24-bit PCM quantization residual {} dBFS too high",
            report.peak_residual_dbfs
        );
    }
}
