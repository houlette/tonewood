//! P3.4 headless checks of the electric piano and the synth.

use std::f64::consts::TAU;
use std::path::Path;
use std::time::Instant;

use tonewood_dsp::{
    ElectricPiano, KeyEvent, PianoKind, PianoSettings, SampleRate, Synth, SynthPreset,
    SynthSettings, TimedKeyEvent, MOST_UNISON, SYNTH_VOICES,
};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

const FRAMES: usize = 96_000;

fn on(key: u8, velocity: u8, offset: u32) -> TimedKeyEvent {
    TimedKeyEvent {
        offset,
        event: KeyEvent::NoteOn { key, velocity },
    }
}

/// Height of the tone at `hz`, through a Hann window.
fn height(x: &[f32], hz: f64, sr: f64) -> f64 {
    let n = x.len() as f64;
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &x) in x.iter().enumerate() {
        let w = 1.0 - (TAU * i as f64 / n).cos();
        let (sin, cos) = (TAU * hz * i as f64 / sr).sin_cos();
        re += w * f64::from(x) * cos;
        im += w * f64::from(x) * sin;
    }
    2.0 * re.hypot(im) / n
}

/// A second of A4 is at 440 Hz: as loud a tone a little below as a little above.
fn in_tune(x: &[f32], sr: f64) -> Result<(), String> {
    let x = &x[x.len() / 2..];
    let [low, mid, high] = [439.0, 440.0, 441.0].map(|hz| height(x, hz, sr));
    ensure(mid > 0.01 && mid > low && mid > high, "no tone at 440 Hz")?;
    ensure(
        (low / high - 1.0).abs() < 0.01,
        &format!("off pitch: {low} at 439 Hz, {high} at 441 Hz"),
    )
}

fn check_pitch(_: &Path) -> Outcome {
    for rate in SampleRate::ALL {
        let (mut l, mut r) = (vec![0.0; rate.as_hz() as usize], Vec::new());
        r.clone_from(&l);
        for kind in [PianoKind::Tine, PianoKind::Reed] {
            ElectricPiano::new(rate, PianoSettings::of(kind)).process(
                &mut l,
                &mut r,
                &[on(69, 100, 0)],
            );
            in_tune(&l, rate.as_f64())?;
        }
        let mut settings = SynthSettings::default();
        settings.oscillators[1].level = 0.0;
        Synth::new(rate, settings).process(&mut l, &mut r, &[on(69, 100, 0)]);
        in_tune(&l, rate.as_f64())?;
    }
    Ok("A4 at 440 Hz on tines, reeds and the synth, at every rate".to_string())
}

fn check_silence(_: &Path) -> Outcome {
    for rate in SampleRate::ALL {
        for kind in [PianoKind::Tine, PianoKind::Reed] {
            let (mut l, mut r) = (vec![1.0; 9600], vec![1.0; 9600]);
            ElectricPiano::new(rate, PianoSettings::of(kind)).process(&mut l, &mut r, &[]);
            ensure(l.iter().chain(&r).all(|&x| x == 0.0), "no key, but a sound")?;
        }
        let (mut l, mut r) = (vec![1.0; 9600], vec![1.0; 9600]);
        Synth::new(rate, SynthSettings::default()).process(&mut l, &mut r, &[]);
        ensure(l.iter().chain(&r).all(|&x| x == 0.0), "no key, but a sound")?;
    }
    Ok("no key down: silence".to_string())
}

/// Every key of the piano with the pedal down.
fn all_keys(kind: PianoKind) -> Vec<TimedKeyEvent> {
    let [low, high] = kind.keys();
    let pedal = TimedKeyEvent {
        offset: 0,
        event: KeyEvent::Sustain(true),
    };
    std::iter::once(pedal)
        .chain((low..=high).map(|k| on(k, 110, u32::from(k))))
        .collect()
}

fn in_blocks(
    block: usize,
    events: &[TimedKeyEvent],
    mut play: impl FnMut(&mut [f32], &mut [f32], &[TimedKeyEvent]),
) -> Vec<f32> {
    let (mut l, mut r) = (vec![0.0; FRAMES], vec![0.0; FRAMES]);
    let mut rest = events;
    for (i, (l, r)) in l.chunks_mut(block).zip(r.chunks_mut(block)).enumerate() {
        let at = (i * block) as u32;
        let end = at as usize + l.len();
        let (now, later) = rest.split_at(rest.partition_point(|e| (e.offset as usize) < end));
        rest = later;
        let mut now = now.to_vec();
        for e in &mut now {
            e.offset -= at;
        }
        play(l, r, &now);
    }
    l.extend(r);
    l
}

fn worst_piano(block: usize) -> Vec<f32> {
    let settings = PianoSettings {
        tremolo: 0.5,
        ..PianoSettings::of(PianoKind::Tine)
    };
    let mut piano = ElectricPiano::new(SampleRate::Hz48000, settings);
    in_blocks(block, &all_keys(PianoKind::Tine), |l, r, e| {
        piano.process(l, r, e)
    })
}

fn synth(settings: SynthSettings, events: &[TimedKeyEvent], block: usize) -> Vec<f32> {
    let mut synth = Synth::new(SampleRate::Hz48000, settings);
    in_blocks(block, events, |l, r, e| synth.process(l, r, e))
}

/// Twice as many notes as there are voices, with all the copies there are.
fn worst_synth(block: usize) -> Vec<f32> {
    let settings = SynthSettings {
        unison: MOST_UNISON,
        ..SynthSettings::of(SynthPreset::Pad)
    };
    let events: Vec<_> = (0..2 * SYNTH_VOICES as u32)
        .map(|i| on(30 + 2 * i as u8, 110, i * 301))
        .collect();
    synth(settings, &events, block)
}

fn check_blocks(_: &Path) -> Outcome {
    for play in [worst_piano, worst_synth] {
        let whole = play(FRAMES);
        ensure(whole.iter().all(|x| x.is_finite()), "not a number")?;
        ensure(whole == play(FRAMES), "two renders differ")?;
        for block in [1, 64, 977] {
            ensure(
                play(block) == whole,
                &format!("depends on blocks of {block}"),
            )?;
        }
    }
    Ok("every key, and notes taking voices: the same every time, at any block size".to_string())
}

fn check_velocity(_: &Path) -> Outcome {
    let mut told = Vec::new();
    for kind in [PianoKind::Tine, PianoKind::Reed] {
        let bark = |velocity| {
            let mut piano = ElectricPiano::new(SampleRate::Hz48000, PianoSettings::of(kind));
            let x = in_blocks(256, &[on(48, velocity, 0)], |l, r, e| {
                piano.process(l, r, e)
            });
            let hz = 440.0 * (-21.0_f64 / 12.0).exp2();
            let tone = |n: f64| height(&x[4800..28_800], n * hz, 48_000.0);
            20.0 * ((2..=8)
                .map(|n| tone(f64::from(n)).powi(2))
                .sum::<f64>()
                .sqrt()
                / tone(1.0))
            .log10()
        };
        let (soft, hard) = (bark(30), bark(120));
        ensure(
            hard > soft + 12.0,
            &format!("{kind:?}: {soft} to {hard} dB"),
        )?;
        told.push(format!("{kind:?} {soft:.0} to {hard:.0} dB"));
    }
    Ok(format!(
        "C3's overtones from soft to hard: {}",
        told.join(", ")
    ))
}

/// Percent of real time, the fastest of three, which is the least disturbed by
/// whatever else is running.
fn cost(play: impl Fn(usize) -> Vec<f32>) -> f64 {
    let secs = (0..3)
        .map(|_| {
            let start = Instant::now();
            std::hint::black_box(play(64));
            start.elapsed().as_secs_f64()
        })
        .fold(f64::MAX, f64::min);
    100.0 * secs / (FRAMES as f64 / 48_000.0)
}

fn check_cost(_: &Path) -> Outcome {
    // Works out the waves first.
    let plain: Vec<_> = (0..8).map(|i| on(48 + 3 * i, 100, 0)).collect();
    let chord = |block| synth(SynthSettings::default(), &plain, block);
    chord(64);
    let [piano, most, eight] = [cost(worst_piano), cost(worst_synth), cost(chord)];
    // Unoptimised builds say nothing about the cost.
    ensure(
        cfg!(debug_assertions) || piano.max(most) < 50.0,
        &format!("{piano:.1}% and {most:.1}% of real time"),
    )?;
    Ok(format!(
        "of one core at 48 kHz: 73 tines {piano:.1}%, synth with 16 voices of 5 copies {most:.1}%, with 8 of one {eight:.1}%{}",
        if cfg!(debug_assertions) {
            " (debug build)"
        } else {
            ""
        }
    ))
}

pub fn run_keys_checks() -> Vec<GraphCheck> {
    vec![
        run("keys_pitch", check_pitch),
        run("keys_silence", check_silence),
        run("keys_velocity", check_velocity),
        run("keys_determinism", check_blocks),
        run("keys_cost", check_cost),
    ]
}
