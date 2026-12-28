//! Builds a web page for comparing the studio rooms by ear: a short synthetic
//! band, played through the real engine in every room and at three distances.
//!
//! ```bash
//! cargo run --release -p tonewood-playback --example room_listening_test
//! ```
//!
//! writes `test-renders/studio-rooms.html`, or the path given. The page holds
//! its own audio, so it can be opened or sent anywhere.

use std::error::Error;
use std::f64::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tonewood_dsp::{write_bwf_wav, SampleRate, StudioRoom, WavBitDepth, WavSpec};
use tonewood_playback::{Player, PlayerConfig};
use tonewood_project::{Op, Position, Project};

const RATE: f64 = 48_000.0;
/// Four bars at 96 BPM, then silence for the room to ring in.
const FRAMES: usize = 48_000 * 11;
const PAGE_FRAMES: i64 = 48_000 * 12;
const BEAT: f64 = 60.0 / 96.0;
/// The Band Part of a new song and the pan of each track.
const PLACES: [(usize, i32); 4] = [(0, 0), (1, -250), (4, 0), (5, 100)];
/// Vocal, guitar, bass and drums. The page names these distances.
const DISTANCES: [(&str, [i32; 4]); 3] = [
    ("close", [0; 4]),
    ("mix", [180, 360, 100, 500]),
    ("back", [1000; 4]),
];

struct Noise(u32);

impl Noise {
    /// From -1 to 1.
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        f64::from(self.0) / f64::from(u32::MAX) * 2.0 - 1.0
    }
}

fn hz(midi: f64) -> f64 {
    440.0 * 2.0_f64.powf((midi - 69.0) / 12.0)
}

fn frame(beats: f64) -> usize {
    (beats * BEAT * RATE) as usize
}

/// A plucked string (Karplus-Strong).
fn pluck(out: &mut [f64], beat: f64, midi: f64, level: f64, bright: f64, noise: &mut Noise) {
    let length = 3.0 * RATE;
    let period = (RATE / hz(midi)).round() as usize;
    let mut low = 0.0;
    let mut string: Vec<f64> = (0..period)
        .map(|_| {
            low += bright * (noise.next() - low);
            low
        })
        .collect();
    let notes = out[frame(beat)..].iter_mut().take(length as usize);
    for (i, out) in notes.enumerate() {
        let at = i % period;
        let y = string[at];
        string[at] = 0.4985 * (y + string[(at + 1) % period]);
        *out += level * y * (1.0 - i as f64 / length);
    }
}

/// A sung "ah" with a little vibrato, each note opening on an "s".
fn vocal(noise: &mut Noise) -> Vec<f64> {
    // Beat, length in beats, note.
    const TUNE: [(f64, f64, f64); 12] = [
        (0.0, 1.5, 62.0),
        (1.5, 0.5, 64.0),
        (2.0, 1.8, 66.0),
        (4.0, 1.5, 67.0),
        (5.5, 0.5, 66.0),
        (6.0, 1.8, 62.0),
        (8.0, 1.5, 66.0),
        (9.5, 0.5, 64.0),
        (10.0, 1.8, 62.0),
        (12.0, 1.0, 61.0),
        (13.0, 1.0, 64.0),
        (14.0, 1.7, 62.0),
    ];
    // Centre, width and level of each formant.
    const FORMANTS: [(f64, f64, f64); 3] = [
        (650.0, 220.0, 1.0),
        (1150.0, 260.0, 0.6),
        (2700.0, 400.0, 0.25),
    ];
    let mut out = vec![0.0; FRAMES];
    for (beat, length, note) in TUNE {
        let frames = frame(length);
        let mut phase = 0.0;
        for i in 0..frames {
            let t = i as f64 / RATE;
            let left = (frames - i) as f64 / RATE;
            let vibrato = 0.006 * (TAU * 5.3 * t).sin() * (t * 3.0).min(1.0);
            let pitch = hz(note) * (1.0 + vibrato);
            phase += TAU * pitch / RATE;
            let voice: f64 = (1..24)
                .map(f64::from)
                .map(|h| {
                    let mouth: f64 = FORMANTS
                        .iter()
                        .map(|(centre, width, level)| {
                            level * (-((h * pitch - centre) / width).powi(2)).exp()
                        })
                        .sum();
                    (mouth + 0.04) / h.sqrt() * (phase * h).sin()
                })
                .sum();
            let mut y = 0.22 * voice * (t / 0.05).min(1.0) * (left / 0.06).min(1.0);
            if t < 0.07 {
                y += 0.1 * noise.next() * (t / 0.01).min(1.0);
            }
            out[frame(beat) + i] += y;
        }
    }
    out
}

fn strings(noise: &mut Noise) -> [Vec<f64>; 2] {
    const CHORDS: [[f64; 6]; 4] = [
        [43.0, 50.0, 55.0, 59.0, 62.0, 67.0],
        [48.0, 52.0, 55.0, 60.0, 64.0, 67.0],
        [40.0, 47.0, 52.0, 55.0, 59.0, 64.0],
        [38.0, 50.0, 57.0, 62.0, 66.0, 69.0],
    ];
    const PICKING: [usize; 8] = [0, 3, 4, 2, 1, 3, 5, 4];
    let mut guitar = vec![0.0; FRAMES];
    let mut bass = vec![0.0; FRAMES];
    for (bar, chord) in CHORDS.iter().enumerate() {
        let bar = 4.0 * bar as f64;
        for (i, string) in PICKING.into_iter().enumerate() {
            let beat = bar + i as f64 / 2.0;
            pluck(&mut guitar, beat, chord[string], 0.5, 0.55, noise);
        }
        let root = if chord[0] > 42.0 {
            chord[0] - 12.0
        } else {
            chord[0]
        };
        for beat in [0.0, 1.5, 2.0] {
            pluck(&mut bass, bar + beat, root, 0.7, 0.12, noise);
        }
    }
    [guitar, bass]
}

fn drums(noise: &mut Noise) -> Vec<f64> {
    let mut out = vec![0.0; FRAMES];
    for eighth in 0..32 {
        let start = frame(f64::from(eighth) / 2.0);
        for i in 0..(0.35 * RATE) as usize {
            let t = i as f64 / RATE;
            // Hi-hat, then kick or snare.
            let mut y = 0.04 * noise.next() * (-t * 60.0).exp();
            if matches!(eighth % 8, 0 | 5) {
                let sweep = 50.0 * t - 3.0 * (-t * 30.0).exp();
                y += 0.55 * (TAU * sweep).sin() * (-t * 12.0).exp();
            }
            if eighth % 4 == 2 {
                y += 0.22 * noise.next() * (-t * 18.0).exp();
                y += 0.25 * (TAU * 190.0 * t).sin() * (-t * 22.0).exp();
            }
            out[start + i] += y * (t / 0.0005).min(1.0);
        }
    }
    out
}

/// The tracks in `room`, as interleaved stereo.
fn render(
    bundle: &Path,
    tracks: &[Vec<f32>],
    room: StudioRoom,
    distances: [i32; 4],
) -> Result<Vec<f32>, Box<dyn Error>> {
    let mut project = Project::create(bundle, "Listening test")?;
    let mut ops = vec![Op::SetStudioRoom(room)];
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    for (i, track) in tracks.iter().enumerate() {
        let file = format!("Audio/{i}.wav");
        write_bwf_wav(bundle.join(&file), &spec, &[track])?;
        let add = Op::AddTake {
            file,
            name: format!("Track {i}"),
            frames: track.len() as u64,
            sample_rate: 48_000,
            channels: 1,
        };
        let take = project.apply("Take", &[add])?.created[0];
        let (part, pan) = PLACES[i];
        let part = project.song().parts[part].id;
        ops.push(Op::AddClip {
            part,
            lane: None,
            take,
            at: Position::in_song(0),
            source_offset_frames: 0,
            length_frames: track.len() as u64,
        });
        ops.push(Op::SetPan { part, pan });
        ops.push(Op::SetDistance {
            part,
            distance: distances[i],
        });
    }
    project.apply("Mix", &ops)?;
    let (mut player, mut audio) = Player::open(bundle, project.song(), PlayerConfig::default())?;
    let mut out = Vec::new();
    player.render(&mut audio, 0, PAGE_FRAMES, 4096, |left, right| {
        out.extend(left.iter().zip(right).flat_map(|(&l, &r)| [l, r]));
        Ok::<_, Box<dyn Error>>(())
    })?;
    if let Some(problem) = player.problems().first() {
        return Err(problem.to_string().into());
    }
    project.close(Duration::from_secs(30))?;
    Ok(out)
}

/// A plain 16-bit WAV, which every browser decodes.
fn wav(interleaved: &[f32]) -> Vec<u8> {
    let bytes = 2 * interleaved.len() as u32;
    let mut out = Vec::with_capacity(44 + bytes as usize);
    out.extend(b"RIFF");
    out.extend((36 + bytes).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16_u32.to_le_bytes());
    out.extend([1, 0, 2, 0]); // PCM, stereo
    out.extend(48_000_u32.to_le_bytes());
    out.extend((48_000_u32 * 4).to_le_bytes());
    out.extend([4, 0, 16, 0]); // bytes a frame, bits a sample
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    for x in interleaved {
        out.extend(((x.clamp(-1.0, 1.0) * 32_767.0).round() as i16).to_le_bytes());
    }
    out
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let at = |i: usize| u32::from(group.get(i).copied().unwrap_or(0));
        let bits = at(0) << 16 | at(1) << 8 | at(2);
        for i in 0..4 {
            out.push(if i <= group.len() {
                char::from(DIGITS[(bits >> (18 - 6 * i) & 63) as usize])
            } else {
                '='
            });
        }
    }
    out
}

fn main() -> Result<(), Box<dyn Error>> {
    let out = std::env::args_os().nth(1).map_or_else(
        || PathBuf::from("test-renders/studio-rooms.html"),
        PathBuf::from,
    );
    let noise = &mut Noise(77);
    let voice = vocal(noise);
    let [guitar, bass] = strings(noise);
    let tracks = [voice, guitar, bass, drums(noise)]
        .map(|track| track.iter().map(|&x| (0.6 * x) as f32).collect::<Vec<_>>());

    let dir = std::env::temp_dir().join(format!("tonewood_listening_{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let clips = || -> Result<String, Box<dyn Error>> {
        let mut clips = Vec::new();
        for room in StudioRoom::ALL {
            for (name, distances) in DISTANCES {
                // Close up, no room is heard, so one will do for all.
                let clip = match (name, room) {
                    ("close", StudioRoom::Barn) => name.to_string(),
                    ("close", _) => continue,
                    _ => format!("{}-{name}", room.name()),
                };
                let bundle = dir.join(format!("{clip}.songproj"));
                let audio = render(&bundle, &tracks, room, distances)?;
                clips.push(format!("\"{clip}\":\"{}\"", base64(&wav(&audio))));
            }
        }
        Ok(format!("{{{}}}", clips.join(",")))
    }();
    let _ = fs::remove_dir_all(&dir);
    let page = include_str!("page.html").replace("/*CLIPS*/", &clips?);

    if let Some(folder) = out.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(&out, page)?;
    println!("Wrote {}", out.display());
    Ok(())
}
