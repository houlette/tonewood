//! A small FLAC encoder for 16 and 24-bit audio (RFC 9639), so that an export
//! needs no other program. Each block of 4096 frames takes, per channel, the
//! best of a constant, the samples as they are, or a fixed predictor with Rice
//! coded errors, and stereo takes the best of left/right, left/side,
//! right/side and mid/side. No linear prediction: files are a few percent
//! larger than the reference encoder's, and just as lossless.

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

use crate::sample_rate::SampleRate;

const BLOCK: usize = 4096;
const INFO_BYTES: usize = 34;

/// Most significant bit first.
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    pending: u64,
    count: u32,
}

impl Bits {
    /// The low `bits` of `value`, at most 32 of them.
    fn put(&mut self, value: u64, bits: u32) {
        if bits == 0 {
            return;
        }
        self.pending = (self.pending << bits) | (value & (u64::MAX >> (64 - bits)));
        self.count += bits;
        while self.count >= 8 {
            self.count -= 8;
            self.out.push((self.pending >> self.count) as u8);
        }
    }

    fn put_signed(&mut self, value: i64, bits: u32) {
        self.put(value as u64, bits);
    }

    fn rice(&mut self, value: u64, k: u32) {
        let mut zeros = value >> k;
        while zeros >= 32 {
            self.put(0, 32);
            zeros -= 32;
        }
        self.put(1, zeros as u32 + 1);
        self.put(value, k);
    }

    fn align(&mut self) {
        if self.count > 0 {
            self.put(0, 8 - self.count);
        }
    }
}

fn crc8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |crc, &b| {
        (0..8).fold(crc ^ b, |c, _| (c << 1) ^ (0x07 * (c >> 7)))
    })
}

fn crc16(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0, |crc, &b| {
        (0..8).fold(crc ^ (u16::from(b) << 8), |c, _| {
            (c << 1) ^ (0x8005 * (c >> 15))
        })
    })
}

/// What one channel of a block is written as.
struct Subframe {
    /// Bits it takes.
    size: u64,
    kind: Kind,
}

enum Kind {
    Constant,
    Verbatim,
    Fixed {
        order: usize,
        errors: Vec<u64>,
        partition_order: u32,
        ks: Vec<u32>,
    },
}

/// Negative and positive numbers as 0, 1, 2, ...: 0, -1, 1, -2, ...
fn fold(x: i64) -> u64 {
    ((x << 1) ^ (x >> 63)) as u64
}

/// The best Rice parameter for `values` and the bits they then take.
fn rice_parameter(values: &[u64]) -> (u32, u64) {
    let n = values.len() as u64;
    let sum: u64 = values.iter().sum();
    let mean = sum.checked_div(n).unwrap_or(0);
    let guess = 64 - mean.leading_zeros();
    (guess.saturating_sub(2)..=(guess + 1).min(30))
        .map(|k| {
            let size = values.iter().map(|v| (v >> k) + 1 + u64::from(k)).sum();
            (k, size)
        })
        .min_by_key(|&(_, size)| size)
        .unwrap_or((0, 0))
}

fn best_subframe(samples: &[i64], bits: u32) -> Subframe {
    let n = samples.len();
    if samples.iter().all(|&x| x == samples[0]) {
        return Subframe {
            size: 8 + u64::from(bits),
            kind: Kind::Constant,
        };
    }
    let mut best = Subframe {
        size: 8 + n as u64 * u64::from(bits),
        kind: Kind::Verbatim,
    };
    let mut difference = samples.to_vec();
    for order in 0..=4.min(n - 1) {
        if order > 0 {
            for i in (order..n).rev() {
                difference[i] -= difference[i - 1];
            }
        }
        let errors: Vec<u64> = difference[order..].iter().map(|&x| fold(x)).collect();
        for partition_order in 0..=6_u32 {
            let partition = n >> partition_order;
            if partition << partition_order != n || partition <= order {
                break;
            }
            let mut size = 8 + order as u64 * u64::from(bits) + 6;
            let mut ks = Vec::with_capacity(1 << partition_order);
            let mut from = 0;
            for i in 0..1 << partition_order {
                let count = partition - if i == 0 { order } else { 0 };
                let (k, taken) = rice_parameter(&errors[from..from + count]);
                from += count;
                ks.push(k);
                size += 5 + taken;
            }
            if size < best.size {
                best = Subframe {
                    size,
                    kind: Kind::Fixed {
                        order,
                        errors: errors.clone(),
                        partition_order,
                        ks,
                    },
                };
            }
        }
    }
    best
}

fn write_subframe(out: &mut Bits, subframe: &Subframe, samples: &[i64], bits: u32) {
    match &subframe.kind {
        Kind::Constant => {
            out.put(0, 8);
            out.put_signed(samples[0], bits);
        }
        Kind::Verbatim => {
            out.put(0b0000_0010, 8);
            for &x in samples {
                out.put_signed(x, bits);
            }
        }
        Kind::Fixed {
            order,
            errors,
            partition_order,
            ks,
        } => {
            out.put(0b0001_0000 | (*order as u64) << 1, 8);
            for &x in &samples[..*order] {
                out.put_signed(x, bits);
            }
            // Rice parameters of five bits.
            out.put(1, 2);
            out.put(u64::from(*partition_order), 4);
            let partition = samples.len() >> partition_order;
            let mut from = 0;
            for (i, &k) in ks.iter().enumerate() {
                let count = partition - if i == 0 { *order } else { 0 };
                out.put(u64::from(k), 5);
                for &e in &errors[from..from + count] {
                    out.rice(e, k);
                }
                from += count;
            }
        }
    }
}

/// Writes a FLAC file as the audio arrives.
pub struct FlacWriter {
    file: BufWriter<File>,
    channels: usize,
    bits: u32,
    rate: u32,
    rate_code: u64,
    /// Interleaved samples short of a block.
    waiting: Vec<i32>,
    blocks: u64,
    frames: u64,
    frame_bytes: Option<(u32, u32)>,
    md5: Md5,
}

impl FlacWriter {
    /// Mono or stereo, 16 or 24 bits.
    pub fn create(
        path: impl AsRef<Path>,
        rate: SampleRate,
        channels: u16,
        bits: u16,
    ) -> io::Result<Self> {
        if !matches!(channels, 1 | 2) || !matches!(bits, 16 | 24) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "FLAC is written as mono or stereo, 16 or 24 bits",
            ));
        }
        let rate_code = match rate {
            SampleRate::Hz44100 => 0b1001,
            SampleRate::Hz48000 => 0b1010,
            SampleRate::Hz88200 => 0b0001,
            SampleRate::Hz96000 => 0b1011,
        };
        let mut file = BufWriter::new(File::create(path)?);
        // The stream information is filled in at the end.
        file.write_all(b"fLaC\x80\0\0")?;
        file.write_all(&[INFO_BYTES as u8])?;
        file.write_all(&[0; INFO_BYTES])?;
        Ok(Self {
            file,
            channels: usize::from(channels),
            bits: u32::from(bits),
            rate: rate.as_hz(),
            rate_code,
            waiting: Vec::with_capacity(2 * BLOCK),
            blocks: 0,
            frames: 0,
            frame_bytes: None,
            md5: Md5::new(),
        })
    }

    /// Appends whole frames of samples that fit in the bit depth.
    pub fn write(&mut self, mut interleaved: &[i32]) -> io::Result<()> {
        for &x in interleaved {
            self.md5
                .update(&x.to_le_bytes()[..self.bits as usize / 8]);
        }
        let block = BLOCK * self.channels;
        while !interleaved.is_empty() {
            let take = (block - self.waiting.len()).min(interleaved.len());
            self.waiting.extend_from_slice(&interleaved[..take]);
            interleaved = &interleaved[take..];
            if self.waiting.len() == block {
                self.block()?;
            }
        }
        Ok(())
    }

    fn block(&mut self) -> io::Result<()> {
        let n = self.waiting.len() / self.channels;
        if n == 0 {
            return Ok(());
        }
        let channel = |c: usize| -> Vec<i64> {
            let samples = self.waiting.iter().skip(c).step_by(self.channels);
            samples.map(|&x| i64::from(x)).collect()
        };
        let bits = self.bits;
        // The channel assignment and what is written for each channel.
        let (assignment, coded) = if self.channels == 2 {
            let (left, right) = (channel(0), channel(1));
            let side: Vec<i64> = left.iter().zip(&right).map(|(l, r)| l - r).collect();
            let mid: Vec<i64> = left.iter().zip(&right).map(|(l, r)| (l + r) >> 1).collect();
            let [l, r, m, s] = [(left, bits), (right, bits), (mid, bits), (side, bits + 1)]
                .map(|(x, b)| (best_subframe(&x, b), x, b));
            let sizes = [
                l.0.size + r.0.size,
                l.0.size + s.0.size,
                s.0.size + r.0.size,
                m.0.size + s.0.size,
            ];
            match (0..4).min_by_key(|&i| sizes[i]) {
                Some(1) => (0b1000, vec![l, s]),
                Some(2) => (0b1001, vec![s, r]),
                Some(3) => (0b1010, vec![m, s]),
                _ => (0b0001, vec![l, r]),
            }
        } else {
            let mono = channel(0);
            (0, vec![(best_subframe(&mono, bits), mono, bits)])
        };

        let mut out = Bits::default();
        // Sync code, blocks of one size.
        out.put(0xFFF8, 16);
        let size_code = if n == BLOCK { 0b1100 } else { 0b0111 };
        out.put(size_code, 4);
        out.put(self.rate_code, 4);
        out.put(assignment, 4);
        out.put(if bits == 16 { 0b100 } else { 0b110 }, 3);
        out.put(0, 1);
        // The block's number, coded as UTF-8 codes characters.
        let number = self.blocks;
        if number < 0x80 {
            out.put(number, 8);
        } else {
            let mut more = 1;
            while number >= 1 << (5 * more + 6) {
                more += 1;
            }
            let lead = (0xFF_u64 << (7 - more)) & 0xFF;
            out.put(lead | number >> (6 * more), 8);
            for i in (0..more).rev() {
                out.put(0x80 | (number >> (6 * i)) & 0x3F, 8);
            }
        }
        if n != BLOCK {
            out.put(n as u64 - 1, 16);
        }
        let header = crc8(&out.out);
        out.put(u64::from(header), 8);
        for (subframe, samples, bits) in &coded {
            write_subframe(&mut out, subframe, samples, *bits);
        }
        out.align();
        let whole = crc16(&out.out);
        out.put(u64::from(whole), 16);

        let bytes = out.out.len() as u32;
        let (least, most) = self.frame_bytes.unwrap_or((bytes, bytes));
        self.frame_bytes = Some((least.min(bytes), most.max(bytes)));
        self.file.write_all(&out.out)?;
        self.blocks += 1;
        self.frames += n as u64;
        self.waiting.clear();
        Ok(())
    }

    /// Writes the last block and the stream information, and syncs.
    pub fn finalize(mut self) -> io::Result<()> {
        self.block()?;
        let (least, most) = self.frame_bytes.unwrap_or((0, 0));
        let mut info = Bits::default();
        info.put(BLOCK as u64, 16);
        info.put(BLOCK as u64, 16);
        info.put(u64::from(least), 24);
        info.put(u64::from(most), 24);
        info.put(u64::from(self.rate), 20);
        info.put(self.channels as u64 - 1, 3);
        info.put(u64::from(self.bits) - 1, 5);
        info.put(self.frames >> 32, 4);
        info.put(self.frames, 32);
        let mut info = info.out;
        info.extend(self.md5.finish());
        self.file.seek(SeekFrom::Start(8))?;
        self.file.write_all(&info)?;
        self.file.flush()?;
        self.file.get_ref().sync_all()
    }
}

/// MD5 (RFC 1321), which FLAC files carry to check the decoded audio.
struct Md5 {
    state: [u32; 4],
    block: [u8; 64],
    filled: usize,
    length: u64,
}

impl Md5 {
    fn new() -> Self {
        Self {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            block: [0; 64],
            filled: 0,
            length: 0,
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.block[self.filled] = b;
            self.filled += 1;
            if self.filled == 64 {
                self.compress();
                self.filled = 0;
            }
        }
        self.length += bytes.len() as u64;
    }

    fn compress(&mut self) {
        const SHIFTS: [[u32; 4]; 4] = [
            [7, 12, 17, 22],
            [5, 9, 14, 20],
            [4, 11, 16, 23],
            [6, 10, 15, 21],
        ];
        let [mut a, mut b, mut c, mut d] = self.state;
        for i in 0..64 {
            let (mix, word) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let constant = (((i + 1) as f64).sin().abs() * 4_294_967_296.0) as u32;
            let at = 4 * word;
            let word = u32::from_le_bytes([
                self.block[at],
                self.block[at + 1],
                self.block[at + 2],
                self.block[at + 3],
            ]);
            let sum = a
                .wrapping_add(mix)
                .wrapping_add(constant)
                .wrapping_add(word);
            (a, d, c) = (d, c, b);
            b = b.wrapping_add(sum.rotate_left(SHIFTS[i / 16][i % 4]));
        }
        for (state, x) in self.state.iter_mut().zip([a, b, c, d]) {
            *state = state.wrapping_add(x);
        }
    }

    fn finish(mut self) -> [u8; 16] {
        let bits = self.length * 8;
        self.update(&[0x80]);
        while self.filled != 56 {
            self.update(&[0]);
        }
        self.update(&bits.to_le_bytes());
        let mut out = [0; 16];
        for (out, word) in out.chunks_exact_mut(4).zip(self.state) {
            out.copy_from_slice(&word.to_le_bytes());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksums_are_the_published_ones() {
        let hex = |x: [u8; 16]| x.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let md5 = |text: &[u8]| {
            let mut md5 = Md5::new();
            md5.update(text);
            hex(md5.finish())
        };
        assert_eq!(md5(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(md5(&[b'a'; 1000]), "cabe45dcc9ae5b66ba86600cca6b8ba8");
        assert_eq!(crc8(b"123456789"), 0xF4);
        assert_eq!(crc16(b"123456789"), 0xFEE8);
    }
}
