//! The outline of a recording, for drawing it. Reads the disk: never call it
//! on the audio thread, nor on one that draws.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use tonewood_dsp::decode_interleaved;
use tonewood_project::model::Take;

use crate::schedule::{check_file, ProblemKind};

/// Frames decoded at a time.
const CHUNK: usize = 16_384;

/// The lowest and the highest sample, and at least from 0 to 0, in each run of
/// `frames_per_peak` frames of `take` from `first_frame` on, over the channels
/// that play. Past the end of
/// the take it is silent. Fails as playing the take would.
pub fn waveform(
    bundle: &Path,
    take: &Take,
    first_frame: u64,
    frames_per_peak: u32,
    peaks: &mut [[f32; 2]],
) -> Result<(), ProblemKind> {
    let audio = check_file(bundle, take)?;
    peaks.fill([0.0; 2]);
    let step = u64::from(frames_per_peak.max(1));
    let frame_bytes = audio.channels * audio.bit_depth.bytes_per_sample();
    let end = take
        .frames
        .min(first_frame.saturating_add(step.saturating_mul(peaks.len() as u64)));
    if first_frame >= end {
        return Ok(());
    }
    let failed = |e: io::Error| ProblemKind::Unreadable(e.to_string());
    let mut file = File::open(&audio.path).map_err(failed)?;
    file.seek(SeekFrom::Start(
        audio.data_offset + first_frame * frame_bytes as u64,
    ))
    .map_err(failed)?;
    let mut bytes = vec![0_u8; CHUNK * frame_bytes];
    let mut samples = vec![0.0_f32; CHUNK * audio.channels];
    let mut at = first_frame;
    while at < end {
        let frames = (end - at).min(CHUNK as u64) as usize;
        let bytes = &mut bytes[..frames * frame_bytes];
        file.read_exact(bytes).map_err(failed)?;
        let samples = &mut samples[..frames * audio.channels];
        decode_interleaved(bytes, audio.bit_depth, samples);
        for (i, frame) in samples.chunks_exact(audio.channels).enumerate() {
            let index = (at + i as u64 - first_frame) / step;
            let [low, high] = &mut peaks[index as usize];
            // Of more than two channels the first two play.
            for &sample in frame.iter().take(2).filter(|s| s.is_finite()) {
                *low = low.min(sample);
                *high = high.max(sample);
            }
        }
        at += frames as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tonewood_dsp::{write_bwf_wav, SampleRate, WavBitDepth, WavSpec};

    #[test]
    fn only_channels_that_play_and_real_numbers_count() {
        let name = format!("tonewood_waveform_{}.wav", std::process::id());
        let folder = std::env::temp_dir();
        let spec = WavSpec::new(SampleRate::Hz48000, 3, WavBitDepth::Float32);
        let mut odd = vec![0.25; 1_000];
        odd[0] = f32::NAN;
        odd[1] = f32::INFINITY;
        let channels: [&[f32]; 3] = [&odd, &[-0.5; 1_000], &[0.9; 1_000]];
        write_bwf_wav(folder.join(&name), &spec, &channels).expect("write");
        let take = Take {
            id: 1,
            file: name.clone(),
            name: String::new(),
            frames: 1_000,
            sample_rate: 48_000,
            channels: 3,
            home: None,
            more_homes: Vec::new(),
            extra: Default::default(),
        };
        let mut peaks = [[9.0; 2]; 10];
        waveform(&folder, &take, 0, 100, &mut peaks).expect("read");
        assert_eq!(peaks, [[-0.5, 0.25]; 10]);
        let _ = std::fs::remove_file(folder.join(name));
    }
}
