//! P4.1 headless coverage of playing a song, from a song saved and reopened.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use tonewood_dsp::{
    compute_null_report, read_bwf_wav, write_bwf_wav, ClearBand, ExportResampler, SampleRate,
    StudioRoom, WavBitDepth, WavSpec, DEFAULT_NULL_GATE_DBFS,
};
use tonewood_playback::{distance_gains, Loop, Player, PlayerAudio, PlayerConfig, FADE_MS};
use tonewood_project::model::{Extra, TempoPoint};
use tonewood_project::{Id, Op, Position, Project, Shape, Song, Stretch, PPQ};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, text, Outcome};

const WAIT: Duration = Duration::from_secs(60);
const BAR: i64 = 4 * PPQ;

/// Writes `audio` straight into the pool, as a finished recording there.
fn record(bundle: &Path, name: &str, audio: &[Vec<f32>]) -> Result<Op, String> {
    let file = format!("Audio/{name}.wav");
    let spec = WavSpec::new(
        SampleRate::Hz48000,
        audio.len() as u16,
        WavBitDepth::Float32,
    );
    let planar: Vec<&[f32]> = audio.iter().map(Vec::as_slice).collect();
    write_bwf_wav(bundle.join(&file), &spec, &planar).map_err(text)?;
    Ok(Op::AddTake {
        file,
        name: name.into(),
        frames: audio[0].len() as u64,
        sample_rate: 48_000,
        channels: audio.len() as u16,
    })
}

pub(crate) fn new_song(dir: &Path) -> Result<(Project, PathBuf), String> {
    let bundle = dir.join("Play.songproj");
    let project = Project::create(&bundle, "Play").map_err(text)?;
    Ok((project, bundle))
}

pub(crate) fn take(p: &mut Project, name: &str, audio: &[Vec<f32>]) -> Result<Id, String> {
    let op = record(p.path(), name, audio)?;
    Ok(p.apply("Take", &[op]).map_err(text)?.created[0])
}

pub(crate) fn add_clip(part: Id, take: Id, at: Position, frames: u64) -> Op {
    Op::AddClip {
        part,
        lane: None,
        take,
        at,
        source_offset_frames: 0,
        length_frames: frames,
    }
}

pub(crate) fn section(p: &mut Project, name: &str, length_ticks: i64) -> Result<Id, String> {
    let arrangement = p.song().arrangements[0].id;
    let index = p.song().arrangements[0].order.len();
    let add = Op::AddSection {
        arrangement,
        index,
        name: name.into(),
        length_ticks,
        time_signature: None,
    };
    Ok(p.apply("Section", &[add]).map_err(text)?.created[0])
}

/// Saves, closes and reads the song back.
pub(crate) fn saved(p: Project) -> Result<Song, String> {
    let path = p.path().to_path_buf();
    p.close(WAIT).map_err(text)?;
    Ok(Project::open(&path).map_err(text)?.song().clone())
}

pub(crate) fn open(
    bundle: &Path,
    song: &Song,
    workers: usize,
) -> Result<(Player, PlayerAudio), String> {
    let config = PlayerConfig {
        worker_threads: workers,
        ..PlayerConfig::default()
    };
    Player::open(bundle, song, config).map_err(text)
}

pub(crate) fn render(
    player: &mut Player,
    audio: &mut PlayerAudio,
    block: usize,
) -> Result<[Vec<f32>; 2], String> {
    let (from, to) = player.extent();
    let mut out = [Vec::new(), Vec::new()];
    player.render(audio, from, to, block, |l, r| -> Result<(), String> {
        out[0].extend_from_slice(l);
        out[1].extend_from_slice(r);
        Ok(())
    })?;
    ensure(audio.underrun_frames() == 0, "an offline render underran")?;
    ensure(player.problems().is_empty(), "audio was not played")?;
    Ok(out)
}

pub(crate) fn noise(seed: u32, frames: usize) -> Vec<f32> {
    let mut x = seed.wrapping_mul(2_654_435_761) | 1;
    (0..frames)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x as f32 / u32::MAX as f32 - 0.5) * 0.5
        })
        .collect()
}

/// A song made at 48 kHz on a device that runs at 44.1.
fn check_other_rate(dir: &Path) -> Outcome {
    let (made, played) = (SampleRate::Hz48000, SampleRate::Hz44100);
    let (mut p, bundle) = new_song(dir)?;
    let part = p.song().parts[0].id;
    let seconds = 20;
    let frames = seconds * made.as_hz() as usize;
    let audio = [noise(8, frames), noise(9, frames)];
    let id = take(&mut p, "Take", &audio)?;
    let clip = add_clip(part, id, Position::in_song(0), frames as u64);
    p.apply("Clip", &[clip]).map_err(text)?;
    let song = saved(p)?;
    let config = PlayerConfig {
        sample_rate: Some(played),
        ..PlayerConfig::default()
    };
    let (mut player, mut sound) = Player::open(&bundle, &song, config).map_err(text)?;
    let start = Instant::now();
    let got = render(&mut player, &mut sound, 512)?;
    let taken = start.elapsed().as_secs_f64();

    let mut converter = ExportResampler::new(made, played, 2);
    let mut want = vec![Vec::new(), Vec::new()];
    converter.push(&[&audio[0], &audio[1]], &mut want);
    converter.finish(&mut want);
    let mut worst = f64::NEG_INFINITY;
    for (got, want) in got.iter().zip(&want) {
        ensure(got.len() == want.len(), "wrong length")?;
        let report = compute_null_report(got, want);
        worst = worst.max(report.peak_residual_dbfs);
    }
    ensure(
        worst < DEFAULT_NULL_GATE_DBFS,
        &format!("{worst:.1} dBFS from the take converted first"),
    )?;
    Ok(format!(
        "48 kHz stereo take at 44.1: {worst:.1} dBFS from converting it first, {:.0} times as fast \
         as it sounds",
        seconds as f64 / taken
    ))
}

fn check_null(dir: &Path) -> Outcome {
    let (mut p, bundle) = new_song(dir)?;
    let audio = [noise(1, 100_000), noise(2, 100_000)];
    let t = take(&mut p, "One", &audio)?;
    let part = p.song().parts[1].id;
    p.apply("Clip", &[add_clip(part, t, Position::in_song(0), 100_000)])
        .map_err(text)?;
    let song = saved(p)?;
    let (mut player, mut half) = open(&bundle, &song, 0)?;
    let out = render(&mut player, &mut half, 512)?;
    let source = read_bwf_wav(bundle.join("Audio/One.wav")).map_err(text)?;
    for (got, want) in out.iter().zip(&source.channels) {
        ensure(got == want, "not the take, bit for bit")?;
        let report = compute_null_report(want, got);
        ensure(report.passes_gate(DEFAULT_NULL_GATE_DBFS), "no null")?;
    }
    Ok("100000 stereo frames identical to the take".into())
}

fn check_placement(dir: &Path) -> Outcome {
    let (mut p, bundle) = new_song(dir)?;
    let t = take(&mut p, "Tick", &[vec![0.5, 0.0]])?;
    let intro = section(&mut p, "Intro", BAR)?;
    let half = section(&mut p, "Half time", BAR)?;
    let lift = section(&mut p, "Lift", BAR)?;
    let part = p.song().parts[0].id;
    p.apply(
        "Tempo",
        &[
            Op::SetSectionTempo {
                section: half,
                points: vec![TempoPoint {
                    tick: 0,
                    milli_bpm: 60_000,
                    bend: None,
                    extra: Extra::new(),
                }],
            },
            add_clip(part, t, Position::in_section(intro, -PPQ), 2),
            add_clip(part, t, Position::in_section(half, PPQ), 2),
            add_clip(part, t, Position::in_section(lift, 2 * PPQ), 2),
        ],
    )
    .map_err(text)?;
    let song = saved(p)?;
    let (mut player, mut audio) = open(&bundle, &song, 0)?;
    let from = player.extent().0;
    let out = render(&mut player, &mut audio, 4096)?;
    let heard: Vec<i64> = (0..out[0].len())
        .filter(|&i| out[0][i] != 0.0)
        .map(|i| from + i as i64)
        .collect();
    // 24000 frames a beat at 120 BPM and 48000 at 60: the second section
    // starts at 96000 and the third at 288000.
    ensure(
        heard == [-24_000, 144_000, 336_000],
        &format!("clips sound at {heard:?}"),
    )?;
    Ok("pickup, half-time and lift clips at -24000, 144000, 336000".into())
}

fn check_crossfade(dir: &Path) -> Outcome {
    let (mut p, bundle) = new_song(dir)?;
    // Outgoing on the left alone and incoming on the right alone, so that the
    // two gains can be read apart.
    let out_take = take(&mut p, "Out", &[vec![0.5; 48_000], vec![0.0; 48_000]])?;
    let in_take = take(&mut p, "In", &[vec![0.0; 48_000], vec![0.5; 48_000]])?;
    let part = p.song().parts[0].id;
    let fade = 24_000_u64;
    // 24000 frames are 960 ticks at 120 BPM.
    let clips = p
        .apply(
            "Clips",
            &[
                add_clip(part, out_take, Position::in_song(0), 48_000),
                add_clip(part, in_take, Position::in_song(960), 48_000),
            ],
        )
        .map_err(text)?
        .created;
    p.apply(
        "Fades",
        &[
            Op::SetClipFades {
                clip: clips[0],
                fade_in_frames: 0,
                fade_out_frames: fade,
            },
            Op::SetClipFades {
                clip: clips[1],
                fade_in_frames: fade,
                fade_out_frames: 0,
            },
        ],
    )
    .map_err(text)?;
    let song = saved(p)?;
    let (mut player, mut audio) = open(&bundle, &song, 0)?;
    let out = render(&mut player, &mut audio, 333)?;
    let worst = (0..72_000)
        .map(|i| (out[0][i].powi(2) + out[1][i].powi(2) - 0.25).abs())
        .fold(0.0, f32::max);
    ensure(worst < 1e-6, &format!("power is off by {worst}"))?;
    Ok(format!("power within {worst:.1e} of constant"))
}

/// Faded, overlapping clips in two parts, with level and pan away from unity.
fn mixed(dir: &Path) -> Result<(Song, PathBuf), String> {
    let (mut p, bundle) = new_song(dir)?;
    let parts = [p.song().parts[0].id, p.song().parts[1].id];
    for i in 0..6_u32 {
        let t = take(&mut p, &format!("Take{i}"), &[noise(3 + i, 30_000)])?;
        let at = Position::in_song(i64::from(i) * 400);
        let part = parts[i as usize % 2];
        let clip = p
            .apply("Clip", &[add_clip(part, t, at, 30_000)])
            .map_err(text)?
            .created[0];
        p.apply(
            "Shape",
            &[
                Op::SetClipFades {
                    clip,
                    fade_in_frames: 4000,
                    fade_out_frames: 9000,
                },
                Op::SetClipGain {
                    clip,
                    centi_db: -250,
                },
            ],
        )
        .map_err(text)?;
    }
    p.apply(
        "Mix",
        &[
            Op::SetLevel {
                part: parts[0],
                centi_db: -310,
            },
            Op::SetPan {
                part: parts[1],
                pan: 420,
            },
        ],
    )
    .map_err(text)?;
    Ok((saved(p)?, bundle))
}

fn check_blocks(dir: &Path) -> Outcome {
    let (song, bundle) = mixed(dir)?;
    let (mut player, mut audio) = open(&bundle, &song, 0)?;
    let whole = render(&mut player, &mut audio, 4096)?;
    for (block, workers) in [(1, 0), (64, 1), (333, 3), (8192, 2)] {
        let (mut player, mut audio) = open(&bundle, &song, workers)?;
        ensure(
            render(&mut player, &mut audio, block)? == whole,
            &format!("blocks of {block} with {workers} worker(s) differ"),
        )?;
    }
    Ok(format!(
        "{} frames identical at 1/64/333/4096/8192 frames and 0-3 workers",
        whole[0].len()
    ))
}

fn check_locate(dir: &Path) -> Outcome {
    let (song, bundle) = mixed(dir)?;
    let (mut player, mut audio) = open(&bundle, &song, 0)?;
    let whole = render(&mut player, &mut audio, 4096)?;
    let fade = (48.0 * FADE_MS) as usize;
    audio.play();
    play(&mut player, &mut audio, fade);
    for at in [40_000_usize, 0, 9_999, 10_000, 55_000, 123, 123] {
        audio.locate(at as i64);
        // The end of the last place, then the fade into this one.
        play(&mut player, &mut audio, fade);
        play(&mut player, &mut audio, fade);
        let at = at + fade;
        player.fill();
        let mut out = [[0.0_f32; 700], [0.0_f32; 700]];
        let [left, right] = &mut out;
        audio.process(&mut [left, right], 700);
        for (got, want) in out.iter().zip(&whole) {
            let same = got[..] == want[at..at + 700];
            ensure(same, &format!("locating to {at} differs"))?;
        }
    }
    ensure(audio.underrun_frames() == 0, "underran after a locate")?;
    Ok("7 locates, back and forth, match playing through".into())
}

/// Plays on for `frames` and returns the left side.
fn play(player: &mut Player, audio: &mut PlayerAudio, frames: usize) -> Vec<f32> {
    let (mut left, mut right) = (vec![0.0; frames], vec![0.0; frames]);
    player.fill();
    audio.process(&mut [&mut left, &mut right], frames);
    left
}

fn check_transport_fades(dir: &Path) -> Outcome {
    let (mut p, bundle) = new_song(dir)?;
    let t = take(&mut p, "Steady", &[vec![1.0; 200_000]])?;
    let part = p.song().parts[0].id;
    p.apply("Clip", &[add_clip(part, t, Position::in_song(0), 200_000)])
        .map_err(text)?;
    let song = saved(p)?;
    let allowed = 1.5 / (48.0 * FADE_MS) as f32;
    let mut largest = 0.0_f32;
    for block in [1, 128, 1000] {
        let (mut player, mut audio) = open(&bundle, &song, 0)?;
        let mut out = Vec::new();
        for turn in 0..6 {
            match turn {
                0 | 2 => audio.play(),
                1 | 5 => audio.stop(),
                _ => audio.locate(turn * 20_000),
            }
            let held = audio.position();
            for _ in 0..3000 / block {
                out.extend(play(&mut player, &mut audio, block));
            }
            if !audio.is_playing() {
                ensure(audio.position() == held, "the playhead moved after a stop")?;
                ensure(out.last() == Some(&0.0), "still sounding after a stop")?;
            } else {
                ensure(out.last() == Some(&1.0), "not at full level")?;
            }
        }
        let steps = out.windows(2).map(|w| (w[1] - w[0]).abs());
        largest = steps.fold(largest.max(out[0].abs()), f32::max);
        ensure(audio.underrun_frames() == 0, "underran")?;
    }
    ensure(
        largest <= allowed * 1.001,
        &format!("a step of {largest}, more than {allowed}"),
    )?;
    Ok(format!(
        "largest step {largest:.5} of full scale over play, stop and locate"
    ))
}

/// `takes` in parts of their own from the start of the song, all in `room`
/// at `distance`.
fn in_room(
    dir: &Path,
    takes: &[Vec<f32>],
    room: StudioRoom,
    distance: i32,
) -> Result<[Vec<f32>; 2], String> {
    let dir = dir.join(format!("{}-{distance}", room.name()));
    std::fs::create_dir_all(&dir).map_err(text)?;
    let (mut p, bundle) = new_song(&dir)?;
    for (i, audio) in takes.iter().enumerate() {
        let t = take(&mut p, &format!("T{i}"), std::slice::from_ref(audio))?;
        let part = p.song().parts[i].id;
        let clip = add_clip(part, t, Position::in_song(0), audio.len() as u64);
        p.apply("In the room", &[clip, Op::SetDistance { part, distance }])
            .map_err(text)?;
    }
    p.apply("Room", &[Op::SetStudioRoom(room)]).map_err(text)?;
    let song = saved(p)?;
    let (mut player, mut audio) = open(&bundle, &song, 0)?;
    let out = render(&mut player, &mut audio, 512)?;
    for (block, workers) in [(64, 2), (333, 1)] {
        let (mut player, mut audio) = open(&bundle, &song, workers)?;
        let same = render(&mut player, &mut audio, block)? == out;
        ensure(same, &format!("blocks of {block} differ"))?;
    }
    Ok(out)
}

fn check_distance_null(dir: &Path) -> Outcome {
    let takes = [noise(20, 20_000), noise(21, 20_000)];
    let sum: Vec<f32> = takes[0].iter().zip(&takes[1]).map(|(a, b)| a + b).collect();
    for room in StudioRoom::ALL {
        for side in in_room(dir, &takes, room, 0)? {
            ensure(side == sum, &format!("{room:?} is heard with parts close"))?;
        }
    }
    Ok("parts at distance 0 are the dry sum, bit for bit, in every room".into())
}

fn check_distance_alignment(dir: &Path) -> Outcome {
    let mut hit = vec![0.0; 1000];
    hit[500] = 1.0;
    for room in StudioRoom::ALL {
        for distance in [250, 1000] {
            let out = in_room(dir, &[hit.clone()], room, distance)?;
            let first = out[0].iter().position(|&x| x != 0.0);
            ensure(
                first == Some(500) && out[0][500] == distance_gains(distance)[0],
                &format!("{room:?} at {distance}: direct sound at {first:?}"),
            )?;
            let wet = out[0][501..].iter().any(|&x| x != 0.0);
            ensure(wet, &format!("{room:?} at {distance}: no room"))?;
        }
    }
    Ok("direct impulse on its own frame (0 samples of drift) in every room".into())
}

/// Reads the feed filter off the finished render: the spectrum of the room's
/// answer to an impulse, without the direct sound.
fn check_room_bands(dir: &Path) -> Outcome {
    let mut hit = vec![0.0; 100];
    hit[0] = 1.0;
    // The mean power in a band, from Goertzel bins 10 Hz apart.
    let band = |x: &[f32], from: usize, to: usize| {
        let bins = (from..to).step_by(10).map(|hz| {
            let c = 2.0 * (std::f64::consts::TAU * hz as f64 / 48_000.0).cos();
            let (a, b) = x.iter().fold((0.0_f64, 0.0_f64), |(a, b), &x| {
                (f64::from(x) + c * a - b, a)
            });
            a * a + b * b - c * a * b
        });
        bins.sum::<f64>() / ((to - from) / 10) as f64
    };
    let mut worst = [f64::MIN; 2];
    for room in StudioRoom::ALL {
        let out = in_room(dir, &[hit.clone()], room, 1000)?;
        let wet = &out[0][1..];
        let middle = band(wet, 500, 1500);
        for (worst, (from, to)) in worst.iter_mut().zip([(40, 90), (10_000, 11_000)]) {
            *worst = worst.max(10.0 * (band(wet, from, to) / middle).log10());
        }
    }
    let [mud, sibilance] = worst;
    ensure(mud < -24.0, &format!("40-90 Hz only {mud:.1} dB down"))?;
    ensure(
        sibilance < -12.0,
        &format!("10-11 kHz only {sibilance:.1} dB down"),
    )?;
    Ok(format!(
        "against 0.5-1.5 kHz, 40-90 Hz is {mud:.1} dB and 10-11 kHz {sibilance:.1} dB or less"
    ))
}

/// A song with `sound` in the first part and `key` on a lane of the last, as
/// rendered without and with the first making `amount` of room for the lane.
/// `sound` plays on the left only and `key` on the right only.
fn making_room(
    dir: &Path,
    band: ClearBand,
    amount: i32,
    sound: Vec<f32>,
    key: Vec<f32>,
) -> Result<[[Vec<f32>; 2]; 2], String> {
    let name = format!("{}-{amount}-{}", band.name(), sound.len());
    let bundle = dir.join(format!("{name}.songproj"));
    let mut p = Project::create(&bundle, &name).map_err(text)?;
    let frames = sound.len() as u64;
    let silent = vec![0.0; sound.len()];
    let sound = take(&mut p, "Sound", &[sound, silent.clone()])?;
    let key = take(&mut p, "Key", &[silent, key])?;
    let (first, last) = (p.song().parts[0].id, p.song().parts[5].id);
    let add = Op::AddLane {
        part: last,
        name: "Key".into(),
    };
    let lane = p.apply("Lane", &[add]).map_err(text)?.created[0];
    let mut clip = add_clip(last, key, Position::in_song(0), frames);
    if let Op::AddClip { lane: on, .. } = &mut clip {
        *on = Some(lane);
    }
    let clips = [add_clip(first, sound, Position::in_song(0), frames), clip];
    p.apply("Clips", &clips).map_err(text)?;
    let plain = p.song().clone();
    let room = Op::SetMakeRoom {
        part: first,
        key: lane,
        band,
        amount: Some(amount),
    };
    p.apply("Make room", &[room]).map_err(text)?;
    let song = saved(p)?;
    let play = |song: &Song, workers, block| {
        let (mut player, mut half) = open(&bundle, song, workers)?;
        render(&mut player, &mut half, block)
    };
    let made = play(&song, 0, 512)?;
    ensure(
        made == play(&song, 3, 77)?,
        "block size or workers changed the render",
    )?;
    Ok([play(&plain, 0, 512)?, made])
}

fn centre_tone(band: ClearBand, level: f64, frames: usize) -> Vec<f32> {
    let [low, high] = band.range_hz();
    let step = std::f64::consts::TAU * (low * high).sqrt() / 48_000.0;
    (0..frames)
        .map(|i| (level * (step * i as f64).sin()) as f32)
        .collect()
}

/// The cut in dB while the key sounds, and whether it is gone afterwards.
fn check_make_room_cut(dir: &Path) -> Outcome {
    let mut found = Vec::new();
    for band in ClearBand::ALL {
        for amount in [200, 600] {
            let sound = centre_tone(band, 0.25, 4 * 48_000);
            let mut key = centre_tone(band, 0.5, 48_000);
            key.resize(sound.len(), 0.0);
            let [plain, made] = making_room(dir, band, amount, sound, key)?;
            let power = |x: &[f32]| x.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
            let during = 24_000..48_000;
            let cut = 10.0 * (power(&made[0][during.clone()]) / power(&plain[0][during])).log10();
            let want = 20.0 * (1.0 - f64::from(amount) / 1000.0).log10();
            ensure(
                (cut - want).abs() < 0.1,
                &format!("{band:?} at {amount}: {cut:.2} dB, not {want:.2}"),
            )?;
            ensure(
                made[0][3 * 48_000 + 24_000..] == plain[0][3 * 48_000 + 24_000..],
                &format!("{band:?} at {amount}: never let go"),
            )?;
            ensure(made[1] == plain[1], "the key itself changed")?;
            found.push(format!("{} {amount}: {cut:.2} dB", band.name()));
        }
    }
    Ok(format!("{}, and none once the key stops", found.join(", ")))
}

fn check_make_room_null(dir: &Path) -> Outcome {
    for band in ClearBand::ALL {
        let sound = noise(7, 48_000);
        let loud = centre_tone(band, 0.5, 48_000);
        let [plain, off] = making_room(dir, band, 0, sound.clone(), loud)?;
        ensure(off == plain, &format!("{band:?}: amount 0 is heard"))?;
        let [plain, idle] = making_room(dir, band, 600, sound, vec![0.0; 48_000])?;
        ensure(idle == plain, &format!("{band:?}: cut with a silent key"))?;
    }
    Ok("at amount 0, or with a silent key, the mix is the same bit for bit".into())
}

fn check_make_room_alignment(dir: &Path) -> Outcome {
    for band in ClearBand::ALL {
        let mut hit = vec![0.0; 24_000];
        hit[20_000] = 1.0;
        let key = centre_tone(band, 0.5, 24_000);
        let [_, made] = making_room(dir, band, 600, hit, key)?;
        let first = made[0].iter().position(|&x| x != 0.0);
        let largest = (0..made[0].len()).max_by(|&a, &b| {
            let [a, b] = [a, b].map(|i| made[0][i].abs());
            a.total_cmp(&b)
        });
        ensure(
            first == Some(20_000) && largest == first,
            &format!("{band:?}: impulse at {first:?}, largest at {largest:?}"),
        )?;
        ensure(made[0][20_000] < 1.0, "the cut was not working")?;
    }
    Ok("a carved impulse stays on its own frame (0 samples of drift)".into())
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

/// Runs `project render` in a process allowed `limit` open files.
fn render_limited(bundle: &Path, out: &Path, limit: u32) -> Result<(), String> {
    let mut command = Command::new(std::env::current_exe().map_err(text)?);
    let output = limit_open_files(&mut command, limit)
        .args(["project", "render"])
        .arg(bundle)
        .arg("--out")
        .arg(out)
        .output()
        .map_err(text)?;
    ensure(
        output.status.success(),
        &String::from_utf8_lossy(&output.stderr),
    )
}

fn check_many_clips(dir: &Path) -> Outcome {
    let (mut p, bundle) = new_song(dir)?;
    let mut takes = Vec::new();
    for i in 0..100 {
        takes.push(record(
            &bundle,
            &format!("T{i}"),
            &[vec![1.0 / 4096.0; 2400]],
        )?);
    }
    let ids = p.apply("Takes", &takes).map_err(text)?.created;
    let parts: Vec<Id> = p.song().parts.iter().map(|x| x.id).collect();
    // Ten groups of a hundred clips of a hundred files, each group all at
    // once, one after another.
    let clips: Vec<Op> = (0..1000)
        .map(|i| {
            let at = Position::in_song(96 * (i / 100) as i64);
            add_clip(parts[i % 6], ids[i % 100], at, 2400)
        })
        .collect();
    p.apply("Clips", &clips).map_err(text)?;
    let song = saved(p)?;
    ensure(song.clips.len() == 1000, "clips are missing")?;
    let out = dir.join("many.wav");
    render_limited(&bundle, &out, 32)?;
    let wav = read_bwf_wav(&out).map_err(text)?;
    ensure(wav.channels[0].len() == 24_000, "wrong length")?;
    let want = 100.0 / 4096.0;
    ensure(
        wav.channels.iter().flatten().all(|&x| x == want),
        "a clip is missing from the render",
    )?;
    Ok("1000 clips of 100 files rendered with 32 open files allowed".into())
}

/// A take punched into another is heard from the first frame of its stretch to
/// the last, sample for sample, and the other everywhere else.
fn check_punch(dir: &Path) -> Outcome {
    const FRAMES: usize = 200_000;
    const FADE: usize = 480;
    // More than a tick at 120 beats a minute.
    const TICK: usize = 30;
    let (mut p, bundle) = new_song(dir)?;
    let part = p.song().parts[1].id;
    let sounds = [noise(1, FRAMES), noise(2, FRAMES)];
    let stretch = Stretch {
        from: 80_000,
        to: 130_000,
    };
    let mut takes = Vec::new();
    for (i, sound) in sounds.iter().enumerate() {
        let path = p.take_path("Take").map_err(text)?;
        let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
        write_bwf_wav(&path, &spec, &[sound]).map_err(text)?;
        let name = format!("Take {i}");
        takes.push(match i {
            0 => p.place_take(&path, part, &name, "Recorded", 0, WAIT),
            _ => p.punch_take(&path, part, &name, "Punched in", 0, stretch, WAIT),
        });
    }
    let first = takes.swap_remove(0).map_err(text)?;
    takes.swap_remove(0).map_err(text)?;
    let play = |song: &Song| -> Result<Vec<f32>, String> {
        let (mut player, mut audio) = open(&bundle, song, 0)?;
        let [left, _] = render(&mut player, &mut audio, 256)?;
        Ok(left)
    };
    let out = play(p.song())?;
    ensure(out.len() >= FRAMES, "the render is too short")?;
    let (from, to) = (stretch.from as usize, stretch.to as usize);
    let others = [0..from - FADE - TICK, to + TICK..FRAMES];
    ensure(
        others.into_iter().all(|r| out[r.clone()] == sounds[0][r]),
        "the first take changed outside the stretch",
    )?;
    let inside = from + TICK..to - FADE - TICK;
    ensure(
        out[inside.clone()] == sounds[1][inside],
        "the punched take is not what was recorded",
    )?;
    // Choosing the first take there again leaves it as if never cut.
    p.choose_take("Chosen", first, stretch).map_err(text)?;
    ensure(
        play(p.song())?[..FRAMES] == sounds[0],
        "a take put back together is not what was recorded",
    )?;
    Ok("null outside, inside and once undone by choice".to_string())
}

/// Some bars repeated: every pass is the song's own frames, whatever the size
/// of the blocks. A recording of that is as many takes, and each lies where it
/// was played.
fn check_loop(dir: &Path) -> Outcome {
    const PASSES: usize = 3;
    // The recording goes on across both ends, so it is faded there.
    const EDGE: usize = 96;
    const LATENCY: usize = 100;
    let (mut p, bundle) = new_song(dir)?;
    let (from, to) = (48_000_usize, 144_000_usize);
    let long = to - from;
    let sound = noise(5, to + PASSES * long);
    let record = |start: usize, sound: &[f32]| -> Result<PathBuf, String> {
        let path = p.take_path("Take").map_err(text)?;
        let mut spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
        spec.time_reference = start as u64;
        write_bwf_wav(&path, &spec, &[sound]).map_err(text)?;
        Ok(path)
    };
    let band = record(0, &sound)?;
    // From one beat before the bars, and heard late.
    let start = from - 24_000;
    let sung = noise(6, LATENCY + 24_000 + PASSES * long);
    let looped = record(start, &sung)?;
    let parts = [p.song().parts[1].id, p.song().parts[2].id];
    p.place_take(&band, parts[0], "Band", "Recorded", 0, WAIT)
        .map_err(text)?;

    let config = PlayerConfig {
        looped: Loop::new(from as i64, to as i64),
        ..PlayerConfig::default()
    };
    let mut first: Option<Vec<f32>> = None;
    for block in [64, 333, 4096] {
        let (mut player, mut audio) = Player::open(&bundle, p.song(), config).map_err(text)?;
        audio.play();
        let mut left = Vec::new();
        while left.len() < from + PASSES * long {
            player.fill();
            let (mut l, mut r) = (vec![0.0_f32; block], vec![0.0_f32; block]);
            audio.process(&mut [&mut l, &mut r], block);
            left.append(&mut l);
        }
        left.truncate(from + PASSES * long);
        // Once it has faded in.
        for (n, &x) in left.iter().enumerate().skip(512) {
            let place = match n.checked_sub(to) {
                None => n,
                Some(over) => from + over % long,
            };
            let cut = n + EDGE >= to && (place + EDGE >= to || place < from + EDGE);
            ensure(
                cut || x == sound[place],
                &format!("block {block}: frame {n} is not the song's {place}"),
            )?;
        }
        ensure(
            *first.get_or_insert_with(|| left.clone()) == left,
            "the passes depend on the size of the blocks",
        )?;
    }

    let stretch = Stretch {
        from: from as u64,
        to: to as u64,
    };
    let late = LATENCY as u64;
    let takes = p
        .loop_take(&looped, parts[1], "Sung", "Recorded", late, stretch, WAIT)
        .map_err(text)?;
    ensure(takes.len() == PASSES, "not a take for every pass")?;
    let both = |song: &Song| -> Result<Vec<f32>, String> {
        let (mut player, mut audio) = open(&bundle, song, 0)?;
        let [left, _] = render(&mut player, &mut audio, 256)?;
        Ok(left)
    };
    let mut alone = p.song().clone();
    alone.clips.retain(|c| c.part == parts[1]);
    // The last one is heard, until another is chosen.
    for pass in [PASSES - 1, 0, 1] {
        if pass != PASSES - 1 {
            p.choose_take("Chosen", takes[pass], stretch)
                .map_err(text)?;
            alone = p.song().clone();
            alone.clips.retain(|c| c.part == parts[1]);
        }
        let out = both(&alone)?;
        let source = LATENCY + 24_000 + pass * long;
        ensure(
            out[from + 30..to - 600] == sung[source + 30..source + long - 600],
            &format!("pass {} is not where it was played", pass + 1),
        )?;
    }
    Ok(format!(
        "{PASSES} passes, null in blocks of 64, 333 and 4096"
    ))
}

/// Sections in another order play the very frames that were recorded in them,
/// but for a short crossfade before each new neighbour; back in the first
/// order, and in the other arrangement, the song is as it was.
fn check_moved_sections(dir: &Path) -> Outcome {
    /// 10 ms, and what a tick can be off.
    const FADE: usize = 520;
    const BARS: [usize; 3] = [1, 2, 1];
    let (mut p, bundle) = new_song(dir)?;
    let bar = 96_000;
    let sound = noise(9, 4 * bar);
    let part = p.song().parts[1].id;
    let whole = take(&mut p, "Whole", std::slice::from_ref(&sound))?;
    let clip = add_clip(part, whole, Position::in_song(0), sound.len() as u64);
    p.apply("Clip", &[clip]).map_err(text)?;
    let mut ids = Vec::new();
    for (i, bars) in BARS.iter().enumerate() {
        ids.push(section(&mut p, &format!("S{i}"), *bars as i64 * BAR)?);
    }
    let copy_of = p.song().header.active_arrangement;
    let name = "B".to_string();
    let other = p.apply("B", &[Op::AddArrangement { name, copy_of }]);
    let other = other.map_err(text)?.created[0];
    let play = |song: &Song| -> Result<Vec<f32>, String> {
        let (mut player, mut audio) = open(&bundle, song, 0)?;
        let [left, _] = render(&mut player, &mut audio, 256)?;
        Ok(left)
    };
    let before = play(p.song())?;
    let move_to = |p: &mut Project, section, to_index| {
        let edit = Op::MoveSection {
            arrangement: copy_of,
            section,
            to_index,
        };
        p.arrange("Moved", &[edit]).map(|_| ()).map_err(text)
    };
    // One of two bars to the front: 1, 0, 2.
    move_to(&mut p, ids[1], 0)?;
    let moved = play(p.song())?;
    for (to, from, bars) in [(0, 1, 2), (2, 0, 1), (3, 3, 1)] {
        let (to, from, long) = (to * bar, from * bar, bars * bar);
        // The first frames of all fade in, as the song starts there.
        let skip = if to == 0 { FADE } else { 0 };
        ensure(
            moved[to + skip..to + long - FADE] == sound[from + skip..from + long - FADE],
            &format!("bar {} is not the one that was recorded", to / bar + 1),
        )?;
    }
    for arrangement in [other, copy_of] {
        let edit = Op::SetActiveArrangement { arrangement };
        p.arrange("Switched", &[edit]).map_err(text)?;
        let expected = if arrangement == other {
            &before
        } else {
            &moved
        };
        ensure(play(p.song())? == *expected, "an arrangement has changed")?;
    }
    move_to(&mut p, ids[1], 1)?;
    ensure(play(p.song())? == before, "moving it back is not the same")?;
    Ok("null in every section, and once moved back".to_string())
}

/// A recording that is split sounds the same to the last bit; so it does once
/// a piece that was moved is back. Moved, each piece is what was recorded.
fn check_shaped_recording(dir: &Path) -> Outcome {
    const FADE: usize = 520;
    let (mut p, bundle) = new_song(dir)?;
    let beat = 24_000;
    let sound = noise(11, 16 * beat);
    let part = p.song().parts[1].id;
    let whole = take(&mut p, "Whole", std::slice::from_ref(&sound))?;
    let at = Position::in_song(0);
    let clip = add_clip(part, whole, at, sound.len() as u64);
    p.apply("Clip", &[clip]).map_err(text)?;
    let first = p.song().clips[0].id;
    let play = |song: &Song| -> Result<Vec<f32>, String> {
        let (mut player, mut audio) = open(&bundle, song, 0)?;
        let [left, _] = render(&mut player, &mut audio, 256)?;
        Ok(left)
    };
    let shape = |p: &mut Project, clip, shape| {
        let done = p.shape(None, "Shaped", &[clip], shape, SampleRate::Hz48000);
        done.map(|_| ()).map_err(text)
    };
    let before = play(p.song())?;
    shape(&mut p, first, Shape::Split(8 * beat as u64))?;
    ensure(play(p.song())? == before, "a split is heard")?;
    let second = p.song().clips[1].id;
    let (from, to) = (8 * beat as u64, 10 * beat as u64);
    shape(&mut p, second, Shape::Move { from, to })?;
    let moved = play(p.song())?;
    ensure(
        moved[FADE..8 * beat - FADE] == sound[FADE..8 * beat - FADE],
        "the piece that stayed has changed",
    )?;
    ensure(
        moved[8 * beat + FADE..10 * beat - FADE]
            .iter()
            .all(|&x| x == 0.0),
        "there is sound between the pieces",
    )?;
    ensure(
        moved[10 * beat..18 * beat - FADE] == sound[8 * beat..16 * beat - FADE],
        "the piece that was moved is not whole from the beat on",
    )?;
    shape(&mut p, second, Shape::Move { from: to, to: from })?;
    ensure(play(p.song())? == before, "moving it back is not the same")?;
    Ok("null when split, and once moved back".to_string())
}

pub fn run_playback_checks() -> Vec<GraphCheck> {
    vec![
        run("playback_one_clip_null", check_null),
        run("playback_placement", check_placement),
        run("playback_other_rate", check_other_rate),
        run("playback_crossfade_power", check_crossfade),
        run("playback_punch_and_comp", check_punch),
        run("playback_loop", check_loop),
        run("playback_moved_sections", check_moved_sections),
        run("playback_shaped_recording", check_shaped_recording),
        run("playback_block_and_workers", check_blocks),
        run("playback_locate", check_locate),
        run("playback_transport_fades", check_transport_fades),
        run("playback_1000_clips", check_many_clips),
        run("room_close_parts_null", check_distance_null),
        run("room_direct_alignment", check_distance_alignment),
        run("room_mud_and_sibilance", check_room_bands),
        run("make_room_cut", check_make_room_cut),
        run("make_room_null", check_make_room_null),
        run("make_room_alignment", check_make_room_alignment),
    ]
}
