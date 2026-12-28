//! P2.5 headless coverage of the tempo map, its click and section cues, from a
//! song saved and reopened.

use std::path::Path;
use std::time::Duration;

use tonewood_dsp::{ClickConfig, SampleRate};
use tonewood_project::model::{SignatureChange, TempoPoint};
use tonewood_project::{Op, Project, Song, Timeline, PPQ};

use crate::graph_checks::GraphCheck;
use crate::headphones::Headphones;
use crate::project_checks::{ensure, run, text, Outcome};

const WAIT: Duration = Duration::from_secs(60);
const BAR: i64 = 4 * PPQ;

/// A verse with a 2/4 bar in the middle, a chorus lift cut to a short last
/// bar, and an ending that slows down.
fn song(dir: &Path) -> Result<Song, String> {
    let mut p = Project::create(dir.join("Tempo.songproj"), "Tempo").map_err(text)?;
    let arrangement = p.song().arrangements[0].id;
    let mut ids = Vec::new();
    let sections = [
        ("Verse", 4 * BAR),
        ("Chorus", 2 * BAR + PPQ),
        ("Ending", 2 * BAR),
    ];
    for (index, (name, length_ticks)) in sections.into_iter().enumerate() {
        let add = Op::AddSection {
            arrangement,
            index,
            name: name.into(),
            length_ticks,
            time_signature: None,
        };
        ids.push(p.apply("Section added", &[add]).map_err(text)?.created[0]);
    }
    p.apply(
        "Tempo",
        &[
            Op::SetSectionSignatures {
                section: ids[0],
                changes: vec![
                    SignatureChange::new(2 * BAR, 2, 4),
                    SignatureChange::new(2 * BAR + 2 * PPQ, 4, 4),
                ],
            },
            Op::SetSectionTempo {
                section: ids[1],
                points: vec![TempoPoint::new(0, 132_000, None)],
            },
            Op::SetSectionTempo {
                section: ids[2],
                points: vec![
                    TempoPoint::new(0, 120_000, Some(-600)),
                    TempoPoint::new(2 * BAR, 60_000, None),
                ],
            },
        ],
    )
    .map_err(text)?;
    let path = p.path().to_path_buf();
    let saved = p.song().clone();
    p.close(WAIT).map_err(text)?;
    let reopened = Project::open(&path).map_err(text)?.song().clone();
    ensure(reopened == saved, "tempo changed on reopening")?;
    Ok(reopened)
}

fn timeline(song: &Song, rate: SampleRate) -> Result<Timeline, String> {
    Timeline::new(song, song.header.active_arrangement, rate)
}

fn check_round_trip(dir: &Path) -> Outcome {
    let song = song(dir)?;
    let mut ticks = 0;
    for rate in SampleRate::ALL {
        let line = timeline(&song, rate)?;
        let map = line.map();
        for tick in -BAR..line.end_tick() + BAR {
            let sample = map.sample_of(tick);
            ensure(map.tick_at(sample) == tick, "a tick came back different")?;
            ensure(map.tick_at(sample - 1) == tick - 1, "a sample is off")?;
            ticks += 1;
        }
    }
    Ok(format!(
        "{ticks} ticks exact at all four rates, after reopening"
    ))
}

fn check_curves(dir: &Path) -> Outcome {
    let song = song(dir)?;
    let line = timeline(&song, SampleRate::Hz48000)?;
    let map = line.map();
    let ending = line.sections()[2].start_tick;
    let beats: Vec<i64> = (0..8)
        .map(|b| map.sample_of(ending + (b + 1) * PPQ) - map.sample_of(ending + b * PPQ))
        .collect();
    ensure(
        beats.windows(2).all(|w| w[1] > w[0]),
        "the ritardando does not keep slowing",
    )?;
    ensure(map.bpm_at(ending) == 120.0, "wrong tempo at its start")?;
    ensure(
        map.bpm_at(ending + 2 * BAR) == 60.0,
        "wrong tempo at its end",
    )?;
    // A straight line from 60 to 120 has a closed form: 192000 ln 2.
    let mut ramp = song.clone();
    let last = ramp.sections.len() - 1;
    ramp.sections[last].tempo = vec![
        TempoPoint::new(0, 60_000, Some(0)),
        TempoPoint::new(BAR, 120_000, None),
    ];
    let line = timeline(&ramp, SampleRate::Hz48000)?;
    let map = line.map();
    let at = line.sections()[2].start_tick;
    let got = map.sample_of(at + BAR) - map.sample_of(at);
    let exact = 192_000.0 * std::f64::consts::LN_2;
    let off = got as f64 - exact;
    ensure(off.abs() <= 1.0, "a linear ramp is mistimed")?;
    Ok(format!(
        "ritardando beats {}..{} spl; ramp {off:+.2} spl",
        beats[0], beats[7]
    ))
}

fn check_odd_bars(dir: &Path) -> Outcome {
    let song = song(dir)?;
    let phones = Headphones::new(&song, SampleRate::Hz48000, false)?;
    let map = phones.timeline.map();
    let verse_bar = |n: i64| (2 * BAR + 2 * PPQ + n * BAR, 4 + n);
    for (tick, bar) in [(2 * BAR, 3), verse_bar(0), verse_bar(1)] {
        let beat = map.beat_at(tick);
        ensure(
            (beat.bar, beat.beat) == (bar, 1),
            "a bar after the 2/4 is off its line",
        )?;
    }
    let accent = ClickConfig::default().accent_level;
    // Five bars of verse with the 2/4 and a half bar, three of chorus.
    let numbers: Vec<i64> = phones
        .timeline
        .sections()
        .iter()
        .map(|s| map.beat_at(s.start_tick).bar)
        .collect();
    ensure(numbers == [1, 6, 9], "a short bar is miscounted")?;
    for section in phones.timeline.sections() {
        let beat = map.beat_at(section.start_tick);
        ensure(
            beat.beat == 1 && beat.tick == section.start_tick,
            "a section does not start a bar",
        )?;
        let (mut left, mut right) = ([0.0_f32], [0.0_f32]);
        let frame = map.sample_of(section.start_tick);
        phones.mix(frame, &mut [], &mut [&mut left, &mut right]);
        ensure(left[0] == accent, "no accented click at a section start")?;
    }
    Ok("2/4 mid-section and a short last bar; every section on a downbeat".into())
}

/// Mains and cue of the whole song, rendered `block` frames at a time.
fn render(phones: &Headphones, block: usize) -> (Vec<f32>, Vec<f32>) {
    let frames = phones.frames() as usize;
    let mut mains = vec![0.0_f32; frames];
    let mut cue = vec![0.0_f32; frames];
    for (i, (m, c)) in mains
        .chunks_mut(block)
        .zip(cue.chunks_mut(block))
        .enumerate()
    {
        phones.mix((i * block) as i64, &mut [m], &mut [c]);
    }
    (mains, cue)
}

fn check_block_size(dir: &Path) -> Outcome {
    let song = song(dir)?;
    let phones = Headphones::new(&song, SampleRate::Hz44100, true)?;
    let whole = render(&phones, usize::MAX >> 1).1;
    for block in [1, 64, 333, 4096] {
        ensure(render(&phones, block).1 == whole, "block size changes it")?;
    }
    Ok(format!(
        "{} frames identical at 1/64/333/4096/whole",
        whole.len()
    ))
}

fn check_cues_off_mains(dir: &Path) -> Outcome {
    let song = song(dir)?;
    let with = Headphones::new(&song, SampleRate::Hz48000, true)?;
    let without = Headphones::new(&song, SampleRate::Hz48000, false)?;
    let (mains, cue) = render(&with, 64);
    ensure(cue != render(&without, 64).1, "no cues were heard")?;
    ensure(mains.iter().all(|&x| x == 0.0), "the mains are not silent")?;
    Ok("cues in the headphone bus; mains exactly zero".into())
}

pub fn run_tempo_checks() -> Vec<GraphCheck> {
    vec![
        run("tempo_round_trip", check_round_trip),
        run("tempo_curves", check_curves),
        run("tempo_odd_bars", check_odd_bars),
        run("tempo_block_size", check_block_size),
        run("tempo_cues_off_mains", check_cues_off_mains),
    ]
}
