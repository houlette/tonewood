//! Streaming Broadcast WAV (BWF) I/O for direct-from-disk playback and
//! long-running capture (Spec Sections 3 and 4).
//!
//! * [`read_bwf_layout`] parses only the chunk headers (seeking past audio
//!   data) so clips of any length can be opened without reading them into
//!   memory.
//! * [`decode_interleaved`] / [`encode_interleaved`] convert raw sample bytes
//!   to and from interleaved `f32`, bit-compatible with [`crate::read_bwf_wav`]
//!   and [`crate::write_bwf_wav`].
//! * [`BwfStreamWriter`] appends audio incrementally. About every second of
//!   audio it flushes and patches the RIFF / `data` sizes and the `bext`
//!   `TimeReference`, so an interrupted recording stays readable; about every
//!   five seconds it also syncs the data to disk.
//!   [`BwfStreamWriter::finalize`] writes the final values.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::sample_rate::SampleRate;
use crate::wav::{WavBitDepth, WavError, WavSpec};

const BEXT_CHUNK_SIZE: usize = 602;
const BEXT_TIME_REF_OFFSET: usize = 338;
const FORMAT_PCM: u16 = 0x0001;
const FORMAT_IEEE_FLOAT: u16 = 0x0003;
const PCM24_SCALE: f64 = 8_388_607.0;
/// RIFF payload of a [`BwfStreamWriter`] file before any audio:
/// `WAVE` + `bext` + `fmt ` + the `data` chunk header.
const HEADER_RIFF_PAYLOAD: u64 = 4 + (8 + BEXT_CHUNK_SIZE as u64) + (8 + 16) + 8;
const CHECKPOINT_SECS: u64 = 1;
const SYNC_SECS: u64 = 5;

/// Location and format of the audio payload inside a BWF/WAV file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WavLayout {
    pub spec: WavSpec,
    /// Absolute byte offset of the first sample in the `data` chunk.
    pub data_offset: u64,
    /// Length of the `data` payload in bytes.
    pub data_len: u64,
    /// Number of sample frames.
    pub frames: u64,
}

impl WavLayout {
    #[inline]
    pub fn frame_bytes(&self) -> usize {
        self.spec.channels as usize * self.spec.bit_depth.bytes_per_sample()
    }
}

fn read_exact_at(file: &mut File, offset: u64, buf: &mut [u8]) -> Result<(), WavError> {
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(buf)?;
    Ok(())
}

fn ascii_field(src: &[u8]) -> String {
    let end = src.iter().position(|&b| b == 0).unwrap_or(src.len());
    String::from_utf8_lossy(&src[..end]).trim().to_string()
}

/// Parses the chunk structure of a BWF/WAV file without reading audio data.
pub fn read_bwf_layout(path: impl AsRef<Path>) -> Result<WavLayout, WavError> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut header = [0_u8; 12];
    read_exact_at(&mut file, 0, &mut header)?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return Err(WavError::InvalidHeader("missing RIFF/WAVE magic"));
    }

    let riff_end = 8 + u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as u64;

    let mut offset = 12_u64;
    let mut fmt: Option<(u16, u16, SampleRate, u16)> = None;
    let mut data: Option<(u64, u64)> = None;
    let mut time_reference = 0_u64;
    let mut description = String::new();
    let mut originator = String::new();

    while offset + 8 <= file_len {
        // Bytes past the RIFF end (audio a recording has not claimed yet) are
        // not chunks.
        if offset >= riff_end && fmt.is_some() && data.is_some() {
            break;
        }
        let mut ch = [0_u8; 8];
        read_exact_at(&mut file, offset, &mut ch)?;
        let size = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]) as u64;
        let payload = offset + 8;
        if payload + size > file_len {
            return Err(WavError::InvalidHeader("truncated chunk payload"));
        }
        match &ch[0..4] {
            b"fmt " => {
                if size < 16 {
                    return Err(WavError::InvalidHeader("short fmt chunk"));
                }
                let mut p = [0_u8; 16];
                read_exact_at(&mut file, payload, &mut p)?;
                let tag = u16::from_le_bytes([p[0], p[1]]);
                let channels = u16::from_le_bytes([p[2], p[3]]);
                let hz = u32::from_le_bytes([p[4], p[5], p[6], p[7]]);
                let rate = SampleRate::try_from_hz(hz)
                    .map_err(|e| WavError::UnsupportedFormat(e.to_string()))?;
                let bps = u16::from_le_bytes([p[14], p[15]]);
                fmt = Some((tag, channels, rate, bps));
            }
            b"bext" => {
                if size as usize >= BEXT_TIME_REF_OFFSET + 8 {
                    let mut p = vec![0_u8; BEXT_TIME_REF_OFFSET + 8];
                    read_exact_at(&mut file, payload, &mut p)?;
                    description = ascii_field(&p[0..256]);
                    originator = ascii_field(&p[256..288]);
                    let t = &p[BEXT_TIME_REF_OFFSET..BEXT_TIME_REF_OFFSET + 8];
                    time_reference =
                        u64::from_le_bytes([t[0], t[1], t[2], t[3], t[4], t[5], t[6], t[7]]);
                }
            }
            b"data" => data = Some((payload, size)),
            _ => {}
        }
        offset = payload + size + (size % 2);
    }

    let (tag, channels, sample_rate, bps) =
        fmt.ok_or(WavError::InvalidHeader("missing fmt chunk"))?;
    let (data_offset, data_len) = data.ok_or(WavError::InvalidHeader("missing data chunk"))?;
    if channels == 0 {
        return Err(WavError::InvalidHeader("zero channel count"));
    }
    let bit_depth = match (tag, bps) {
        (FORMAT_IEEE_FLOAT, 32) => WavBitDepth::Float32,
        (FORMAT_PCM, 24) => WavBitDepth::Pcm24,
        _ => {
            return Err(WavError::UnsupportedFormat(format!(
                "format_tag={tag:#x}, bits_per_sample={bps}"
            )))
        }
    };
    let frame_bytes = channels as u64 * bit_depth.bytes_per_sample() as u64;
    Ok(WavLayout {
        spec: WavSpec {
            sample_rate,
            channels,
            bit_depth,
            time_reference,
            description,
            originator,
        },
        data_offset,
        data_len,
        frames: data_len / frame_bytes,
    })
}

/// Decodes raw little-endian sample bytes into interleaved `f32`.
/// Returns the number of samples written (`min(bytes / bps, out.len())`).
pub fn decode_interleaved(bytes: &[u8], bit_depth: WavBitDepth, out: &mut [f32]) -> usize {
    let bps = bit_depth.bytes_per_sample();
    let n = (bytes.len() / bps).min(out.len());
    match bit_depth {
        WavBitDepth::Float32 => {
            for (i, o) in out[..n].iter_mut().enumerate() {
                let b = &bytes[i * 4..i * 4 + 4];
                *o = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
        }
        WavBitDepth::Pcm24 => {
            for (i, o) in out[..n].iter_mut().enumerate() {
                let b = &bytes[i * 3..i * 3 + 3];
                let sign = if b[2] & 0x80 != 0 { 0xFF } else { 0x00 };
                let v = i32::from_le_bytes([b[0], b[1], b[2], sign]);
                *o = (v as f64 / PCM24_SCALE) as f32;
            }
        }
    }
    n
}

/// Encodes interleaved `f32` samples into raw little-endian bytes, appending
/// to `out`. 24-bit PCM is clamped to `[-1, 1]` (identical to `write_bwf_wav`).
pub fn encode_interleaved(samples: &[f32], bit_depth: WavBitDepth, out: &mut Vec<u8>) {
    match bit_depth {
        WavBitDepth::Float32 => {
            for &s in samples {
                out.extend_from_slice(&s.to_le_bytes());
            }
        }
        WavBitDepth::Pcm24 => {
            for &s in samples {
                let v = (s.clamp(-1.0, 1.0) as f64 * PCM24_SCALE).round() as i32;
                out.extend_from_slice(&v.to_le_bytes()[0..3]);
            }
        }
    }
}

/// Incremental BWF writer used by the capture thread.
pub struct BwfStreamWriter {
    file: BufWriter<File>,
    path: PathBuf,
    spec: WavSpec,
    data_bytes: u64,
    scratch: Vec<u8>,
    /// Largest RIFF payload allowed (the 32-bit size field).
    riff_limit: u64,
    checkpointed_frames: u64,
    synced_frames: u64,
    /// Makes `finalize`'s flush fail after writing this much of the buffer.
    #[cfg(test)]
    fail_flush_after: Option<usize>,
}

/// Byte offset of the `bext` `TimeReference` field in files written by
/// [`BwfStreamWriter`] and [`crate::write_bwf_wav`].
const FILE_TIME_REF_OFFSET: u64 = 12 + 8 + BEXT_TIME_REF_OFFSET as u64;
const FILE_DATA_SIZE_OFFSET: u64 = 12 + 8 + BEXT_CHUNK_SIZE as u64 + 8 + 16 + 4;
const FILE_DATA_OFFSET: u64 = FILE_DATA_SIZE_OFFSET + 4;

/// Patches the header fields that depend on the recording so far. The `data`
/// size goes first so the RIFF size never claims audio `data` does not.
fn patch_header(f: &mut File, data_bytes: u64, time_reference: u64) -> std::io::Result<()> {
    f.seek(SeekFrom::Start(FILE_TIME_REF_OFFSET))?;
    f.write_all(&time_reference.to_le_bytes())?;
    f.seek(SeekFrom::Start(FILE_DATA_SIZE_OFFSET))?;
    f.write_all(&(data_bytes as u32).to_le_bytes())?;
    let riff_payload = HEADER_RIFF_PAYLOAD + data_bytes + data_bytes % 2;
    f.seek(SeekFrom::Start(4))?;
    f.write_all(&(riff_payload as u32).to_le_bytes())
}

impl BwfStreamWriter {
    /// Creates the file, replacing one that is there, and writes a complete
    /// header with zero-length data.
    pub fn create(path: impl AsRef<Path>, spec: &WavSpec) -> Result<Self, WavError> {
        Self::open(
            path.as_ref(),
            spec,
            File::options().create(true).truncate(true),
        )
    }

    /// Like [`Self::create`], but fails if anything is at `path`, even if it
    /// appeared a moment ago.
    pub fn create_new(path: impl AsRef<Path>, spec: &WavSpec) -> Result<Self, WavError> {
        Self::open(path.as_ref(), spec, File::options().create_new(true))
    }

    fn open(path: &Path, spec: &WavSpec, options: &mut OpenOptions) -> Result<Self, WavError> {
        if spec.channels == 0 {
            return Err(WavError::ChannelMismatch);
        }
        let path = path.to_path_buf();
        let mut file = BufWriter::with_capacity(256 * 1024, options.write(true).open(&path)?);
        let block_align = spec.channels as u32 * spec.bit_depth.bytes_per_sample() as u32;
        let hz = spec.sample_rate.as_hz();

        file.write_all(b"RIFF")?;
        file.write_all(&(HEADER_RIFF_PAYLOAD as u32).to_le_bytes())?;
        file.write_all(b"WAVE")?;

        let mut bext = [0_u8; BEXT_CHUNK_SIZE];
        let d = spec.description.as_bytes();
        bext[..d.len().min(256)].copy_from_slice(&d[..d.len().min(256)]);
        let o = spec.originator.as_bytes();
        bext[256..256 + o.len().min(32)].copy_from_slice(&o[..o.len().min(32)]);
        bext[BEXT_TIME_REF_OFFSET..BEXT_TIME_REF_OFFSET + 8]
            .copy_from_slice(&spec.time_reference.to_le_bytes());
        bext[346..348].copy_from_slice(&1_u16.to_le_bytes());
        file.write_all(b"bext")?;
        file.write_all(&(BEXT_CHUNK_SIZE as u32).to_le_bytes())?;
        file.write_all(&bext)?;

        let tag = match spec.bit_depth {
            WavBitDepth::Float32 => FORMAT_IEEE_FLOAT,
            WavBitDepth::Pcm24 => FORMAT_PCM,
        };
        file.write_all(b"fmt ")?;
        file.write_all(&16_u32.to_le_bytes())?;
        file.write_all(&tag.to_le_bytes())?;
        file.write_all(&spec.channels.to_le_bytes())?;
        file.write_all(&hz.to_le_bytes())?;
        file.write_all(&(hz * block_align).to_le_bytes())?;
        file.write_all(&(block_align as u16).to_le_bytes())?;
        file.write_all(&spec.bit_depth.bits_per_sample().to_le_bytes())?;

        file.write_all(b"data")?;
        file.write_all(&0_u32.to_le_bytes())?; // patched as audio arrives
        file.flush()?;

        Ok(Self {
            file,
            path,
            spec: spec.clone(),
            data_bytes: 0,
            scratch: Vec::with_capacity(64 * 1024),
            riff_limit: u32::MAX as u64,
            checkpointed_frames: 0,
            synced_frames: 0,
            #[cfg(test)]
            fail_flush_after: None,
        })
    }

    pub fn spec(&self) -> &WavSpec {
        &self.spec
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Frames written so far.
    pub fn frames_written(&self) -> u64 {
        self.data_bytes
            / (self.spec.channels as u64 * self.spec.bit_depth.bytes_per_sample() as u64)
    }

    /// Sets the `bext` `TimeReference` written by the next checkpoint or
    /// finalize (e.g. once the audio thread reports the exact punch-in
    /// transport frame).
    pub fn set_time_reference(&mut self, time_reference: u64) {
        self.spec.time_reference = time_reference;
    }

    /// Appends interleaved samples (length must be a multiple of channels).
    pub fn write_interleaved(&mut self, samples: &[f32]) -> Result<(), WavError> {
        if samples.len() % self.spec.channels as usize != 0 {
            return Err(WavError::ChannelMismatch);
        }
        self.scratch.clear();
        encode_interleaved(samples, self.spec.bit_depth, &mut self.scratch);
        let new_total = self.data_bytes + self.scratch.len() as u64;
        if HEADER_RIFF_PAYLOAD + new_total + 1 > self.riff_limit {
            return Err(WavError::UnsupportedFormat(
                "capture exceeds 4 GiB RIFF limit".to_string(),
            ));
        }
        self.file.write_all(&self.scratch)?;
        self.data_bytes = new_total;

        let frames = self.frames_written();
        let hz = self.spec.sample_rate.as_hz() as u64;
        if frames - self.checkpointed_frames >= CHECKPOINT_SECS * hz {
            self.checkpoint()?;
            if frames - self.synced_frames >= SYNC_SECS * hz {
                self.file.get_ref().sync_data()?;
                self.synced_frames = frames;
            }
        }
        Ok(())
    }

    /// Flushes the audio written so far, then patches the header to claim it,
    /// leaving a readable file should recording never be finalized.
    pub fn checkpoint(&mut self) -> Result<(), WavError> {
        self.file.flush()?;
        let f = self.file.get_mut();
        patch_header(f, self.data_bytes, self.spec.time_reference)?;
        f.seek(SeekFrom::Start(FILE_DATA_OFFSET + self.data_bytes))?;
        self.checkpointed_frames = self.frames_written();
        Ok(())
    }

    fn flush_buffer(&mut self) -> std::io::Result<()> {
        #[cfg(test)]
        if let Some(n) = self.fail_flush_after {
            let n = n.min(self.file.buffer().len());
            let partial = self.file.buffer()[..n].to_vec();
            self.file.get_mut().write_all(&partial)?;
            return Err(std::io::Error::other("injected flush failure"));
        }
        self.file.flush()
    }

    /// Pads, patches sizes and `TimeReference`, flushes and closes the file.
    ///
    /// If flushing fails (e.g. disk full) the header is still patched to the
    /// whole frames that did reach the disk, and the error is returned.
    pub fn finalize(mut self) -> Result<WavLayout, WavError> {
        let flushed = self.flush_buffer();
        // Drops whatever could not be flushed instead of retrying it.
        let (mut f, _unflushed) = self.file.into_parts();
        let frame_bytes = self.spec.channels as u64 * self.spec.bit_depth.bytes_per_sample() as u64;
        let on_disk = f.metadata()?.len().saturating_sub(FILE_DATA_OFFSET);
        let data_bytes = self.data_bytes.min(on_disk) / frame_bytes * frame_bytes;
        // Writes the pad byte and cuts off any partial frame.
        let sized = f.set_len(FILE_DATA_OFFSET + data_bytes + data_bytes % 2);
        patch_header(&mut f, data_bytes, self.spec.time_reference)?;
        flushed?;
        sized?;
        f.sync_all()?;
        Ok(WavLayout {
            spec: self.spec,
            data_offset: FILE_DATA_OFFSET,
            data_len: data_bytes,
            frames: data_bytes / frame_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{read_bwf_wav, write_bwf_wav};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp(name: &str) -> PathBuf {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("tonewood_ws_{name}_{n}.wav"))
    }

    #[test]
    fn layout_matches_whole_file_reader() {
        let path = tmp("layout");
        let l: Vec<f32> = (0..1001).map(|i| (i as f32 * 0.01).sin()).collect();
        let r: Vec<f32> = l.iter().map(|x| -x * 0.5).collect();
        let mut spec = WavSpec::new(SampleRate::Hz44100, 2, WavBitDepth::Pcm24);
        spec.time_reference = 9_876_543_210;
        write_bwf_wav(&path, &spec, &[&l, &r]).unwrap();
        let layout = read_bwf_layout(&path).unwrap();
        assert_eq!(layout.frames, 1001);
        assert_eq!(layout.spec.time_reference, 9_876_543_210);
        let bytes = std::fs::read(&path).unwrap();
        let start = layout.data_offset as usize;
        let mut inter = vec![0.0_f32; 2002];
        decode_interleaved(
            &bytes[start..start + layout.data_len as usize],
            WavBitDepth::Pcm24,
            &mut inter,
        );
        let whole = read_bwf_wav(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        for f in 0..1001 {
            assert_eq!(inter[2 * f], whole.channels[0][f]);
            assert_eq!(inter[2 * f + 1], whole.channels[1][f]);
        }
    }

    #[test]
    fn stream_writer_round_trips_and_patches_time_reference() {
        for depth in [WavBitDepth::Float32, WavBitDepth::Pcm24] {
            let path = tmp("writer");
            let spec = WavSpec::new(SampleRate::Hz48000, 2, depth);
            let mut w = BwfStreamWriter::create(&path, &spec).unwrap();
            let mut all = Vec::new();
            for blk in 0..10 {
                let s: Vec<f32> = (0..2 * 77)
                    .map(|i| ((blk * 154 + i) as f32 * 0.003).sin() * 0.9)
                    .collect();
                w.write_interleaved(&s).unwrap();
                all.extend_from_slice(&s);
            }
            w.set_time_reference(48_000 * 3 + 11);
            let layout = w.finalize().unwrap();
            assert_eq!(layout.frames, 770);
            let dec = read_bwf_wav(&path).unwrap();
            let _ = std::fs::remove_file(&path);
            assert_eq!(dec.spec.time_reference, 48_000 * 3 + 11);
            assert_eq!(dec.channels[0].len(), 770);
            let mut bytes = Vec::new();
            encode_interleaved(&all, depth, &mut bytes);
            let mut expect = vec![0.0_f32; all.len()];
            decode_interleaved(&bytes, depth, &mut expect);
            for f in 0..770 {
                assert_eq!(dec.channels[0][f], expect[2 * f]);
                assert_eq!(dec.channels[1][f], expect[2 * f + 1]);
            }
        }
    }

    #[test]
    fn riff_limit_rejects_the_write_and_finalizes_what_fits() {
        let path = tmp("limit");
        let spec = WavSpec::new(SampleRate::Hz48000, 2, WavBitDepth::Float32);
        let mut w = BwfStreamWriter::create(&path, &spec).unwrap();
        w.riff_limit = HEADER_RIFF_PAYLOAD + 100 * 8 + 1;
        w.write_interleaved(&[0.25; 200]).unwrap();
        let error = w.write_interleaved(&[0.5; 2]).unwrap_err();
        assert!(error.to_string().contains("4 GiB"));
        w.set_time_reference(42);
        assert_eq!(w.finalize().unwrap().frames, 100);
        let decoded = read_bwf_wav(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(decoded.channels[0], vec![0.25; 100]);
        assert_eq!(decoded.spec.time_reference, 42);
    }

    #[test]
    fn failed_flush_still_patches_the_header_to_whole_frames_on_disk() {
        let path = tmp("flush");
        let spec = WavSpec::new(SampleRate::Hz48000, 2, WavBitDepth::Float32);
        let mut w = BwfStreamWriter::create(&path, &spec).unwrap();
        w.set_time_reference(99);
        w.write_interleaved(&[0.25; 200]).unwrap();
        w.fail_flush_after = Some(10 * 8 + 5); // ten frames and a bit
        let error = w.finalize().unwrap_err();
        assert!(error.to_string().contains("injected flush failure"));
        let layout = read_bwf_layout(&path).unwrap();
        assert_eq!(layout.frames, 10);
        assert_eq!(layout.spec.time_reference, 99);
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            layout.data_offset + 80
        );
        let decoded = read_bwf_wav(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(decoded.channels[1], vec![0.25; 10]);
    }
}
