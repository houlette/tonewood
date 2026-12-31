//! P3.4 headless coverage of instruments played live: MIDI bytes go through the
//! same merger, session and live player as from a keyboard, and what comes out
//! of the speakers is held against the same notes in the song.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tonewood_dsp::{write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_kernel::session::{build_session, BlockTime, HalBuffer, SessionConfig};
use tonewood_kernel::{midi_input, MonitorSettings, OutputRole};
use tonewood_playback::{LiveKeys, LivePart};
use tonewood_project::effects::Settings;
use tonewood_project::model::{ControlChange, Note, Song, SUSTAIN_PEDAL};
use tonewood_project::{EffectKind, InstrumentKind, Op, Position, PPQ};

use crate::graph_checks::GraphCheck;
use crate::playback_checks::{new_song, open, render};
use crate::project_checks::{ensure, run, text, Outcome};

const RATE: SampleRate = SampleRate::Hz48000;
/// Frames per tick at 120 beats per minute.
const TICK: usize = 25;
const AT: usize = PPQ as usize * TICK;
/// Until the speakers have opened.
const OPENING: usize = 24_000;

/// Tick, length, key and velocity.
const NOTES: [(i64, i64, u8, u8); 4] = [
    (0, 960, 60, 100),
    (333, 1200, 64, 60),
    (700, 300, 67, 110),
    (4800, 480, 55, 80),
];
const PEDAL: [(i64, u8); 2] = [(500, 127), (1700, 0)];

/// The song's notes as MIDI bytes, in order, by frame.
fn by_hand() -> Vec<(usize, [u8; 3])> {
    let mut bytes = Vec::new();
    for (tick, length, key, velocity) in NOTES {
        bytes.push((tick, 2, [0x90, key, velocity]));
        bytes.push((tick + length, 0, [0x80, key, 0]));
    }
    for (tick, value) in PEDAL {
        bytes.push((tick, 1, [0xb0, SUSTAIN_PEDAL, value]));
    }
    bytes.sort_by_key(|b| (b.0, b.1));
    let frame = |tick: i64| AT + tick as usize * TICK;
    bytes.into_iter().map(|b| (frame(b.0), b.2)).collect()
}

/// What the speakers get in `frames` of playing by hand, with the transport
/// stopped.
fn play(song: &Song, part: u64, frames: usize, block: usize) -> Result<[Vec<f32>; 2], String> {
    let (mut ports, merger) = midi_input(1, 1_024, 4_096, RATE.as_hz());
    let port = ports.first_mut().ok_or("no port")?;
    let mut settings = MonitorSettings::new(1, 2);
    settings.outputs = vec![OutputRole::Mains, OutputRole::Mains];
    let config = SessionConfig {
        chunk_frames: block,
        ..SessionConfig::new(RATE, 1, 2)
    };
    let session = build_session(config, settings, Vec::new(), Some(merger));
    let (mut callback, mut controller) = session.map_err(text)?;
    let (mut keys, live) = LiveKeys::new(RATE);
    controller.set_live(Some(Box::new(live))).map_err(text)?;
    let live = Some(LivePart {
        part,
        or_piano: false,
    });
    keys.set(Some(song), live, None).map_err(text)?;
    let kind = song.instrument(part).map(|i| i.known_kind());
    if kind == Some(Ok(InstrumentKind::Sampler)) {
        let start = Instant::now();
        while !keys.maintain() {
            ensure(start.elapsed().as_secs() < 20, "the samples were not read")?;
            std::thread::sleep(Duration::from_millis(1));
        }
        keys.set(Some(song), live, None).map_err(text)?;
    }
    // Rounded up, so that a frame's time is not before it.
    let ns = |frame: usize| (frame as u64 * 1_000_000_000).div_ceil(48_000);
    let played = by_hand();
    let mut played = played.iter().map(|p| (OPENING + p.0, p.1)).peekable();
    let mut out = [Vec::new(), Vec::new()];
    let mut at = 0;
    while at < OPENING + frames {
        while let Some((frame, bytes)) = played.next_if(|p| p.0 < at + block) {
            port.push_bytes(ns(frame), &bytes);
        }
        let (mut input, mut output) = (vec![0.0_f32; block], vec![0.0_f32; 2 * block]);
        let buffer = |data: &mut Vec<f32>, channels| HalBuffer {
            channels,
            byte_size: (4 * data.len()) as u32,
            data: data.as_mut_ptr().cast(),
        };
        let time = BlockTime {
            host_ns: ns(at),
            sleep_offset_ns: 0,
        };
        let ins = [buffer(&mut input, 1)];
        let mut outs = [buffer(&mut output, 2)];
        // SAFETY: the buffers are live and do not overlap.
        unsafe { callback.render(&ins, &mut outs, time) };
        for frame in output.chunks_exact(2) {
            out[0].push(frame[0]);
            out[1].push(frame[1]);
        }
        at += block;
    }
    for side in &mut out {
        side.drain(..OPENING);
        side.truncate(frames);
    }
    Ok(out)
}

/// A song with these notes on one of its parts.
struct Written {
    song: Song,
    part: u64,
    /// How many frames late it is played by hand.
    late: usize,
    /// The song's own playing.
    want: [Vec<f32>; 2],
}

/// A looped sample with a noise at the end of each note, both short enough to
/// stay in memory: these checks run faster than a disk.
fn library(dir: &Path) -> Result<PathBuf, String> {
    let write = |name: &str, frames: usize, turn: f32| {
        let audio: Vec<f32> = (0..frames).map(|i| 0.2 * (i as f32 * turn).sin()).collect();
        let spec = WavSpec::new(RATE, 1, WavBitDepth::Float32);
        write_bwf_wav(dir.join(name), &spec, &[&audio]).map_err(text)
    };
    write("tone.wav", 6_000, 0.03)?;
    write("off.wav", 2_000, 0.9)?;
    let sfz = "<region> sample=tone.wav loop_mode=loop_continuous loop_start=1000 loop_end=5000
               ampeg_release=0.3 <region> sample=off.wav trigger=release";
    let path = dir.join("tone.sfz");
    std::fs::write(&path, sfz).map_err(text)?;
    Ok(path)
}

/// The notes on `kind`, with effects or bare.
fn written(dir: &Path, kind: InstrumentKind, bare: bool) -> Result<Written, String> {
    let dir = dir.join(format!("{}{bare}", kind.name()));
    std::fs::create_dir_all(&dir).map_err(text)?;
    let (mut p, bundle) = new_song(&dir)?;
    let part = p.song().parts[3].id;
    let mut settings = Settings::new();
    if kind == InstrumentKind::Sampler {
        let path = library(&dir)?;
        let path = path.to_str().ok_or("not in UTF-8")?;
        settings.insert("library".into(), path.into());
    }
    let mut ops = vec![
        Op::SetInstrument {
            owner: part,
            kind,
            preset: None,
            settings,
        },
        Op::AddNoteClip {
            part,
            lane: None,
            at: Position::in_song(PPQ),
            length_ticks: 6 * PPQ,
            notes: NOTES
                .map(|(tick, length, key, velocity)| Note::new(tick, length, key, velocity))
                .to_vec(),
            controls: PEDAL
                .map(|(tick, value)| ControlChange::new(tick, SUSTAIN_PEDAL, value))
                .to_vec(),
        },
    ];
    let mut late = match kind {
        InstrumentKind::Organ => 31,
        InstrumentKind::ElectricPiano => 15,
        InstrumentKind::Synth | InstrumentKind::Sampler => 0,
    };
    if !bare {
        for kind in [
            EffectKind::Compressor,
            EffectKind::Saturation,
            EffectKind::Delay,
        ] {
            ops.push(Op::AddEffect {
                owner: part,
                kind,
                index: None,
                settings: Default::default(),
            });
        }
        ops.push(Op::SetLevel {
            part,
            centi_db: -350,
        });
        ops.push(Op::SetDistance {
            part,
            distance: 500,
        });
        late += 31;
    }
    p.apply("Notes", &ops).map_err(text)?;
    let (mut player, mut half) = open(&bundle, p.song(), 0)?;
    let want = render(&mut player, &mut half, 512)?;
    let song = p.song().clone();
    Ok(Written {
        song,
        part,
        late,
        want,
    })
}

fn check_same(dir: &Path) -> Outcome {
    let mut worst = f64::NEG_INFINITY;
    for kind in InstrumentKind::ALL {
        for bare in [true, false] {
            let Written {
                song,
                part,
                late,
                want,
            } = written(dir, kind, bare)?;
            let frames = want[0].len();
            let got = play(&song, part, frames + late, 128)?;
            let mut most = 0.0_f64;
            for (got, want) in got.iter().zip(&want) {
                ensure(want.iter().any(|x| x.abs() > 0.01), "the song is silent")?;
                for (g, w) in got[late..].iter().zip(want) {
                    most = most.max((f64::from(*g) - f64::from(*w)).abs());
                }
            }
            let db = 20.0 * most.max(1.0e-20).log10();
            ensure(db < -130.0, &format!("{} is {db:.1} dBFS off", kind.name()))?;
            worst = worst.max(db);
        }
    }
    Ok(format!(
        "organ, electric piano, synth and sampler played by hand null with the same notes in the song, \
         each on its frame, bare and through effects, level and room: {worst:.0} dBFS at most"
    ))
}

fn check_blocks(dir: &Path) -> Outcome {
    for kind in InstrumentKind::ALL {
        let Written { song, part, .. } = written(dir, kind, false)?;
        let frames = 48_000;
        let want = play(&song, part, frames, 512)?;
        for block in [32, 64, 77] {
            // The speakers open for the same frames in any block.
            let same = play(&song, part, frames, block)? == want;
            ensure(same, &format!("{} differs in {block}", kind.name()))?;
        }
    }
    Ok("the same bit for bit in blocks of 32, 64, 77 and 512".into())
}

pub fn run_live_checks() -> Vec<GraphCheck> {
    vec![
        run("live_keys_null_with_the_song", check_same),
        run("live_keys_block", check_blocks),
    ]
}
