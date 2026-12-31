//! Streaming many clips with few files open, and files that are gone or
//! changed when they are opened again (issue #31).

use std::fs;
use std::path::PathBuf;

use tonewood_dsp::{write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_kernel::{
    open_stream, DiskStreamer, StreamConfig, StreamVoice, DEFAULT_MAX_OPEN_FILES,
};

const BLOCK: usize = 256;
/// The resident head of a mono clip at the smallest preload, in frames.
const HEAD: usize = 16_384;
const FRAMES: usize = HEAD + 20_000;

/// Small rings, so that every clip goes back to the disk many times.
fn config() -> StreamConfig {
    StreamConfig {
        preload_bytes: 64 * 1024,
        ring_frames: 2_048,
        read_chunk_frames: 512,
        max_block_frames: BLOCK,
    }
}

/// A folder of clips, deleted at the end.
struct Clips(PathBuf);

impl Clips {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("tonewood_open_files_{tag}_{}", std::process::id()));
        fs::create_dir_all(&dir).expect("folder");
        Self(dir)
    }

    fn path(&self, clip: usize) -> PathBuf {
        self.0.join(format!("{clip}.wav"))
    }

    /// A real file's header with this clip's samples. The WAV writer waits for
    /// the disk to have each file, which a thousand of them need not do.
    fn write(&self, clip: usize, frames: usize) {
        let template = self.0.join(format!("template_{frames}"));
        if !template.exists() {
            let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
            write_bwf_wav(&template, &spec, &[&vec![0.0; frames]]).expect("write");
        }
        let mut bytes = fs::read(&template).expect("template");
        let data = bytes.len() - 4 * frames;
        for (f, sample) in bytes[data..].chunks_exact_mut(4).enumerate() {
            sample.copy_from_slice(&value(clip, f as u64).to_le_bytes());
        }
        fs::write(self.path(clip), bytes).expect("write");
    }

    /// Opens clips `0..count`, written here, at the top and playing.
    fn open(&self, count: usize, streamer: &mut DiskStreamer) -> Vec<StreamVoice> {
        (0..count)
            .map(|clip| {
                self.write(clip, FRAMES);
                let (mut voice, disk) = open_stream(self.path(clip), config()).expect("open");
                assert!(!disk.is_open(), "a loaded clip needs no file");
                assert_eq!(voice.head_frames(), HEAD);
                streamer.add(disk);
                voice.play_from_start();
                voice
            })
            .collect()
    }
}

impl Drop for Clips {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Never zero, and different in every clip.
fn value(clip: usize, frame: u64) -> f32 {
    (clip as u64 * 4_001 + frame + 1) as f32
}

fn render(voice: &mut StreamVoice) -> [f32; BLOCK] {
    let mut block = [0.0; BLOCK];
    voice.render(&mut [&mut block], BLOCK);
    block
}

fn assert_plays(clip: usize, voice: &mut StreamVoice) {
    let at = voice.position();
    for (i, x) in render(voice).into_iter().enumerate() {
        let frame = at + i as u64;
        let want = if frame < FRAMES as u64 {
            value(clip, frame)
        } else {
            0.0
        };
        assert_eq!(x, want, "clip {clip}, frame {frame}");
    }
}

#[test]
fn more_clips_than_files_play_exactly() {
    for (count, limit) in [(12, 3), (12, 1), (3, 8)] {
        let clips = Clips::new(&format!("limit_{count}_{limit}"));
        let mut streamer = DiskStreamer::with_max_open_files(limit);
        let mut voices = clips.open(count, &mut streamer);
        for _ in 0..FRAMES.div_ceil(BLOCK) {
            streamer.fill_all();
            for (clip, voice) in voices.iter_mut().enumerate() {
                assert_plays(clip, voice);
            }
        }
        assert_eq!(streamer.peak_open_files(), limit.min(count));
        assert_eq!(streamer.open_files(), 0, "finished clips need no file");
        for voice in &voices {
            let t = voice.telemetry().snapshot();
            assert_eq!((t.underrun_frames, t.io_errors), (0, 0));
        }
        // Again from the top: the closed files open once more.
        for voice in &mut voices {
            voice.play_from_start();
        }
        for _ in 0..FRAMES.div_ceil(BLOCK) {
            streamer.fill_all();
            for (clip, voice) in voices.iter_mut().enumerate() {
                assert_plays(clip, voice);
            }
        }
        assert_eq!(voices[0].telemetry().snapshot().underrun_frames, 0);
    }
}

#[test]
fn a_clip_held_in_memory_never_opens_its_file() {
    let clips = Clips::new("short");
    clips.write(0, HEAD);
    let (mut voice, disk) = open_stream(clips.path(0), config()).expect("open");
    fs::remove_file(clips.path(0)).expect("remove");
    let mut streamer = DiskStreamer::new();
    streamer.add(disk);
    voice.play_from_start();
    for _ in 0..HEAD / BLOCK {
        streamer.fill_all();
        assert_plays(0, &mut voice);
    }
    assert_eq!(streamer.peak_open_files(), 0);
    assert_eq!(voice.telemetry().snapshot().io_errors, 0);
}

#[test]
fn a_file_deleted_or_replaced_is_silent_and_counted_until_the_next_locate() {
    for replaced in [false, true] {
        let clips = Clips::new(if replaced { "replaced" } else { "deleted" });
        let mut streamer = DiskStreamer::new();
        let mut voices = clips.open(2, &mut streamer);
        let kept = clips.0.join("kept.wav");
        fs::rename(clips.path(0), &kept).expect("move away");
        if replaced {
            fs::copy(clips.path(1), clips.path(0)).expect("replace");
        }
        while voices[0].position() < FRAMES as u64 {
            streamer.fill_all();
            let at = voices[0].position();
            let got = render(&mut voices[0]);
            if at < HEAD as u64 {
                assert_eq!(got[0], value(0, at), "the head is in memory");
            } else {
                assert_eq!(got, [0.0; BLOCK], "never another file's sound");
            }
            assert_plays(1, &mut voices[1]);
        }
        let t = voices[0].telemetry().snapshot();
        assert_eq!(t.io_errors, 1, "tried once, not on every pass");
        assert!(t.underrun_frames >= (FRAMES - HEAD) as u64);
        assert_eq!(voices[1].telemetry().snapshot().io_errors, 0);

        // The file comes back, and a locate tries again.
        fs::rename(&kept, clips.path(0)).expect("move back");
        voices[0].locate(HEAD as u64 + 5_000);
        voices[0].resume();
        streamer.fill_all();
        render(&mut voices[0]); // confirms the handshake
        for _ in 0..20 {
            streamer.fill_all();
            assert_plays(0, &mut voices[0]);
        }
        assert_eq!(voices[0].telemetry().snapshot().io_errors, 1);
    }
}

#[cfg(unix)]
mod under_a_low_limit {
    use super::*;
    use std::process::Command;

    const CHILD: &str = "TONEWOOD_KERNEL_MANY_CLIPS";
    const COUNT: usize = 1000;

    #[test]
    #[ignore = "run in a child process by a_thousand_clips_play_under_low_file_limits"]
    fn many_clips_child() {
        let Ok(cap) = std::env::var(CHILD) else {
            return;
        };
        let cap: usize = cap.parse().expect("a number");
        let clips = Clips::new("many");
        let mut streamer = DiskStreamer::with_max_open_files(cap);
        let mut voices = clips.open(COUNT, &mut streamer);
        // From just before the end of the heads, for four rings.
        for voice in &mut voices {
            voice.locate((HEAD - BLOCK) as u64);
        }
        for _ in 0..4 * 2_048 / BLOCK {
            streamer.fill_all();
            for (clip, voice) in voices.iter_mut().enumerate() {
                assert_plays(clip, voice);
            }
        }
        for voice in &voices {
            let t = voice.telemetry().snapshot();
            assert_eq!((t.underrun_frames, t.io_errors), (0, 0));
        }
        let peak = streamer.peak_open_files();
        assert!(peak > 16 && peak <= cap, "{peak}");
        println!("child played {COUNT} clips");
    }

    /// Lets the process that `command` starts have only `limit` files open. Not by
    /// way of a shell: macOS clears `DYLD_*` for `/bin/sh`, and with
    /// `RTSAN_ENABLE=1` the process needs it to find the sanitizer's library.
    fn limit_open_files(command: &mut Command, limit: u32) -> &mut Command {
        use std::os::unix::process::CommandExt;

        let limit = libc::rlimit {
            rlim_cur: limit.into(),
            rlim_max: limit.into(),
        };
        // SAFETY: setrlimit may be called between fork and exec, and the closure
        // neither allocates nor locks.
        unsafe {
            command.pre_exec(move || match libc::setrlimit(libc::RLIMIT_NOFILE, &limit) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            })
        }
    }

    #[test]
    fn a_thousand_clips_play_under_low_file_limits() {
        // The default under the macOS limit, and one the process cannot reach.
        for limit in [256, 64] {
            let mut command = Command::new(std::env::current_exe().expect("this test"));
            let output = limit_open_files(&mut command, limit)
                .args(["--exact", "under_a_low_limit::many_clips_child"])
                .args(["--ignored", "--nocapture"])
                .env(CHILD, DEFAULT_MAX_OPEN_FILES.to_string())
                .output()
                .expect("run");
            let out = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && out.contains("child played"),
                "limit {limit}:\n{out}\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
