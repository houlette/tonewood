//! Integer audio files for a finished export: 16-bit WAV, and 16 and 24-bit
//! AIFF. They take the integers a [`crate::Quantizer`] gives, so nothing
//! rounds them again. 24-bit and float WAV are [`crate::BwfStreamWriter`]'s.

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

use crate::sample_rate::SampleRate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcmContainer {
    /// Little-endian, `fmt ` and `data` only, as CD software expects.
    Wav,
    /// Big-endian AIFF.
    Aiff,
}

/// Writes mono or stereo as it arrives; the sizes are filled in at the end.
pub struct PcmWriter {
    file: BufWriter<File>,
    container: PcmContainer,
    channels: u16,
    bytes: usize,
    data: u64,
}

const WAV_HEADER: u64 = 44;
const AIFF_HEADER: u64 = 54;

/// The rate as the 80-bit floating-point number AIFF has it.
fn extended(hz: u32) -> [u8; 10] {
    let shift = hz.leading_zeros();
    let exponent = 16_383 + 31 - shift as u16;
    let mut out = [0; 10];
    out[..2].copy_from_slice(&exponent.to_be_bytes());
    out[2..6].copy_from_slice(&(hz << shift).to_be_bytes());
    out
}

impl PcmWriter {
    /// Creates the file, replacing one that is there.
    pub fn create(
        path: impl AsRef<Path>,
        container: PcmContainer,
        rate: SampleRate,
        channels: u16,
        bits: u16,
    ) -> io::Result<Self> {
        let known = matches!(channels, 1 | 2) && matches!(bits, 16 | 24);
        if !known || (container == PcmContainer::Wav && bits != 16) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a format this writer has",
            ));
        }
        let mut file = BufWriter::new(File::create(path)?);
        let bytes = usize::from(bits / 8);
        let frame = channels * bits / 8;
        let hz = rate.as_hz();
        match container {
            PcmContainer::Wav => {
                file.write_all(b"RIFF\0\0\0\0WAVEfmt ")?;
                file.write_all(&16_u32.to_le_bytes())?;
                file.write_all(&1_u16.to_le_bytes())?;
                file.write_all(&channels.to_le_bytes())?;
                file.write_all(&hz.to_le_bytes())?;
                file.write_all(&(hz * u32::from(frame)).to_le_bytes())?;
                file.write_all(&frame.to_le_bytes())?;
                file.write_all(&bits.to_le_bytes())?;
                file.write_all(b"data\0\0\0\0")?;
            }
            PcmContainer::Aiff => {
                file.write_all(b"FORM\0\0\0\0AIFFCOMM")?;
                file.write_all(&18_u32.to_be_bytes())?;
                file.write_all(&channels.to_be_bytes())?;
                // Frames, filled in at the end.
                file.write_all(&[0; 4])?;
                file.write_all(&bits.to_be_bytes())?;
                file.write_all(&extended(hz))?;
                // Size, offset and block size.
                file.write_all(b"SSND\0\0\0\0\0\0\0\0\0\0\0\0")?;
            }
        }
        Ok(Self {
            file,
            container,
            channels,
            bytes,
            data: 0,
        })
    }

    /// Appends whole frames of samples that fit in the bit depth. Fails when
    /// the file would pass 4 GiB.
    pub fn write(&mut self, interleaved: &[i32]) -> io::Result<()> {
        let data = self.data + (interleaved.len() * self.bytes) as u64;
        if data > u64::from(u32::MAX) - 64 {
            return Err(io::Error::other("the file would pass 4 GiB"));
        }
        for &x in interleaved {
            match self.container {
                PcmContainer::Wav => self.file.write_all(&x.to_le_bytes()[..self.bytes])?,
                PcmContainer::Aiff => self.file.write_all(&x.to_be_bytes()[4 - self.bytes..])?,
            }
        }
        self.data = data;
        Ok(())
    }

    /// Fills in the sizes and syncs.
    pub fn finalize(mut self) -> io::Result<()> {
        let data = self.data as u32;
        let pad = data % 2;
        if pad == 1 {
            self.file.write_all(&[0])?;
        }
        let file = &mut self.file;
        let mut patch = |at: u64, bytes: [u8; 4]| -> io::Result<()> {
            file.seek(SeekFrom::Start(at))?;
            file.write_all(&bytes)
        };
        match self.container {
            PcmContainer::Wav => {
                patch(4, (WAV_HEADER as u32 - 8 + data + pad).to_le_bytes())?;
                patch(40, data.to_le_bytes())?;
            }
            PcmContainer::Aiff => {
                let frames = data / (u32::from(self.channels) * self.bytes as u32);
                patch(4, (AIFF_HEADER as u32 - 8 + data + pad).to_be_bytes())?;
                patch(22, frames.to_be_bytes())?;
                patch(42, (8 + data).to_be_bytes())?;
            }
        }
        self.file.flush()?;
        self.file.get_ref().sync_all()
    }
}
