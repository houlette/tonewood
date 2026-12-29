//! Locating a streamed voice: inside and past the resident head, repeatedly,
//! and with a disk thread racing it.

use std::path::PathBuf;

use tonewood_dsp::{write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_kernel::{open_stream, DiskStreamer, StreamConfig, StreamVoice};

const FRAMES: usize = 100_000;

fn value(frame: u64) -> f32 {
    (frame + 1) as f32
}

fn clip(tag: &str) -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("tonewood_locate_{tag}_{}.wav", std::process::id()));
    let samples: Vec<f32> = (0..FRAMES as u64).map(value).collect();
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    write_bwf_wav(&path, &spec, &[&samples]).expect("write");
    path
}

fn config() -> StreamConfig {
    StreamConfig {
        ring_frames: 4_096,
        read_chunk_frames: 1_024,
        max_block_frames: 256,
        ..StreamConfig::default()
    }
}

fn render(voice: &mut StreamVoice) -> Vec<f32> {
    let mut block = [0.0_f32; 256];
    voice.render(&mut [&mut block], 256);
    block.to_vec()
}

#[test]
fn locate_anywhere_stays_on_the_timeline() {
    let path = clip("exact");
    let (mut voice, disk) = open_stream(&path, config()).expect("open");
    let mut streamer = DiskStreamer::new();
    streamer.add(disk);
    streamer.fill_all();
    voice.resume();
    let head = voice.head_frames() as u64;
    let mut state = 5_u64;
    for round in 0..200 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let target = match round % 4 {
            0 => state % head,
            1 => head - 100,
            _ => head + state % (FRAMES as u64 - head - 1_000),
        };
        // Sometimes move twice before the disk thread notices.
        if round % 3 == 0 {
            voice.locate(state % FRAMES as u64);
        }
        voice.locate(target);
        voice.resume();
        // Let the handshake finish: the audio side confirms during a block.
        let mut heard = 0;
        for _ in 0..8 {
            streamer.fill_all();
            let at = voice.position();
            for (i, s) in render(&mut voice).into_iter().enumerate() {
                if s != 0.0 {
                    assert_eq!(s, value(at + i as u64), "round {round} frame {i}");
                    heard += 1;
                }
            }
        }
        assert!(heard >= 4 * 256, "round {round}: {heard}");
    }
    // Back to the top after having been far into the clip.
    voice.play_from_start();
    streamer.fill_all();
    for _ in 0..(head as usize / 256 + 8) {
        let at = voice.position();
        for (i, s) in render(&mut voice).into_iter().enumerate() {
            assert_eq!(s, value(at + i as u64));
        }
        streamer.fill_all();
    }
    let _ = std::fs::remove_file(path);
}

#[test]
fn locating_while_the_disk_thread_runs_never_plays_the_wrong_frames() {
    let path = clip("threaded");
    let (mut voice, disk) = open_stream(&path, config()).expect("open");
    let mut streamer = DiskStreamer::new();
    streamer.add(disk);
    let thread = streamer.spawn();
    let head = voice.head_frames() as u64;
    for round in 0..500_u64 {
        voice.locate((head + round * 7_919) % (FRAMES as u64 - 2_000));
        voice.resume();
        for _ in 0..(round % 5) {
            let at = voice.position();
            for (i, s) in render(&mut voice).into_iter().enumerate() {
                assert!(s == 0.0 || s == value(at + i as u64), "round {round}");
            }
            std::thread::yield_now();
        }
    }
    drop(thread.stop());
    let _ = std::fs::remove_file(path);
}
