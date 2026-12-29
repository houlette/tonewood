//! P4.3 headless checks of the chorus, phaser and tremolo.

use std::f64::consts::{PI, TAU};
use std::path::Path;

use tonewood_dsp::{
    ModKind, ModRate, Modulation, ModulationSettings, NoteFeel, NoteLength, SampleRate,
};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

const KINDS: [ModKind; 3] = [ModKind::Chorus, ModKind::Phaser, ModKind::Tremolo];
const EIGHTH: ModRate = ModRate::Note(NoteLength::Eighth, NoteFeel::Straight);

fn through(effect: &mut Modulation, audio: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (audio.to_vec(), audio.to_vec());
    effect.process(&mut l, &mut r);
    [l, r]
}

fn tone(hz: f64, frames: usize, rate: SampleRate) -> Vec<f32> {
    (0..frames)
        .map(|i| {
            let start = 0.5 - 0.5 * (PI * (i as f64 / 2400.0).min(1.0)).cos();
            (0.25 * start * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32
        })
        .collect()
}

fn rms_db(x: &[f32]) -> f64 {
    let sum: f64 = x.iter().map(|&x| f64::from(x).powi(2)).sum();
    10.0 * (sum / x.len() as f64).log10()
}

/// Taking differences four times leaves little of a low tone, but a click.
fn click_db(x: &[f32]) -> f64 {
    let mut rest: Vec<f64> = x.iter().map(|&x| f64::from(x)).collect();
    for _ in 0..4 {
        rest = rest.windows(2).map(|w| (w[1] - w[0]) / 2.0).collect();
    }
    20.0 * rest.iter().fold(0.0_f64, |p, x| p.max(x.abs())).log10()
}

/// The gain of a tremolo in eighths, against the wave it should be, from the
/// middle of a song and through a change of tempo.
fn check_tremolo_beat(_: &Path) -> Outcome {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        let settings = ModulationSettings {
            rate: EIGHTH,
            depth: 0.8,
            ..ModulationSettings::of(ModKind::Tremolo)
        };
        let mut effect = Modulation::new(rate, settings, 90.0);
        let mut beat = 33.3;
        effect.set_beat(beat);
        for block in 0..1500 {
            let bpm = 90.0 + 0.04 * f64::from(block);
            effect.set_bpm(bpm);
            let [y, _] = through(&mut effect, &[1.0; 128]);
            for y in y {
                let want = 1.0 - 0.8 * (0.5 - 0.5 * (TAU * beat / 0.5).cos());
                // It first glides to its place in the song.
                if block > 100 {
                    worst = worst.max((f64::from(y) - want).abs());
                }
                beat += bpm / 60.0 / rate.as_f64();
            }
        }
    }
    let db = 20.0 * worst.log10();
    // The glide after each new tempo leaves it a hair behind.
    ensure(db < -80.0, &format!("{db:.0} dB off"))?;
    Ok(format!(
        "from 90 to 150 BPM the wave tops on every eighth, and its depth is right, to {db:.0} dB"
    ))
}

fn check_tremolo_depth(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(300.0, 96_000, rate);
    let render = |block: usize| {
        let settings = |depth: f64| ModulationSettings {
            rate: EIGHTH,
            depth,
            ..ModulationSettings::of(ModKind::Tremolo)
        };
        let mut effect = Modulation::new(rate, settings(0.0), 120.0);
        let mut out: Vec<f32> = Vec::new();
        for (i, part) in x.chunks(4801).enumerate() {
            effect.set(settings([0.0, 1.0, 0.3][i % 3]));
            for part in part.chunks(block) {
                out.extend(&through(&mut effect, part)[0]);
            }
        }
        out
    };
    let whole = render(4801);
    ensure(whole != x, "it did nothing")?;
    for block in [1, 64, 500] {
        ensure(
            render(block) == whole,
            &format!("depends on blocks of {block}"),
        )?;
    }
    let click = click_db(&whole);
    ensure(click < -95.0, &format!("a click of {click:.0} dBFS"))?;
    Ok(format!(
        "19 jumps of the depth: clicks below {click:.0} dBFS, and the same at any block size"
    ))
}

/// The two notches of a phaser that stands still, and the most it lets through.
fn check_phaser(_: &Path) -> Outcome {
    let mut deepest = f64::NEG_INFINITY;
    let mut most = f64::NEG_INFINITY;
    for rate in SampleRate::ALL {
        let sr = rate.as_f64();
        for feedback in [0.0, 0.9] {
            let settings = ModulationSettings {
                depth: 0.0,
                feedback,
                ..ModulationSettings::of(ModKind::Phaser)
            };
            let mut x = vec![0.0; 32_768];
            x[0] = 1.0;
            let [y, _] = through(&mut Modulation::new(rate, settings, 120.0), &x);
            let gain_db = |hz: f64| {
                let (re, im) = y.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, &y)| {
                    let (sin, cos) = (TAU * hz * i as f64 / sr).sin_cos();
                    (re + f64::from(y) * cos, im + f64::from(y) * sin)
                });
                20.0 * f64::hypot(re, im).max(1.0e-10).log10()
            };
            for eighth in [1.0, 3.0] {
                let corner = (PI * 800.0 / sr).tan();
                let notch = ((eighth * PI / 8.0).tan() * corner).atan() * sr / PI;
                deepest = deepest.max(gain_db(notch));
            }
            for step in 0..100 {
                most = most.max(gain_db(20.0 * 1.07_f64.powi(step)));
            }
        }
    }
    ensure(deepest < -80.0, &format!("a notch of only {deepest:.0} dB"))?;
    ensure(most < 0.001, &format!("{most:.2} dB louder"))?;
    Ok(format!(
        "notches where four stages put them, below {deepest:.0} dB, and never louder than before"
    ))
}

fn check_null(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(700.0, 48_000, rate);
    let mut worst = f64::NEG_INFINITY;
    for kind in KINDS {
        let with = |on: bool, blend: f64| {
            let settings = ModulationSettings {
                on,
                blend,
                ..ModulationSettings::of(kind)
            };
            through(&mut Modulation::new(rate, settings, 120.0), &x)
        };
        for (on, blend) in [(false, 1.0), (true, 0.0)] {
            let same = with(on, blend) == [x.clone(), x.clone()];
            ensure(same, &format!("{kind:?} changed the sound while off"))?;
        }
        for (y, wet) in with(true, 0.4).iter().zip(&with(true, 1.0)) {
            let rest: Vec<f32> = (0..x.len())
                .map(|i| {
                    let want = 0.6 * f64::from(x[i]) + 0.4 * f64::from(wet[i]);
                    (f64::from(y[i]) - want) as f32
                })
                .collect();
            worst = worst.max(rms_db(&rest));
        }
    }
    ensure(worst < -130.0, &format!("{worst:.0} dBFS left"))?;
    Ok(format!(
        "off and blended out: bit-identical; at 40% the direct sound nulls to {worst:.0} dBFS"
    ))
}

fn check_moving(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(300.0, 96_000, rate);
    let render = |block: usize| {
        let settings = ModulationSettings::of(ModKind::Chorus);
        let mut effect = Modulation::new(rate, settings, 120.0);
        let mut out: Vec<f32> = Vec::new();
        for (i, part) in x.chunks(1537).enumerate() {
            effect.set(ModulationSettings {
                on: i % 11 != 10,
                kind: KINDS[i / 5 % 3],
                rate: [ModRate::Hz(0.3), EIGHTH, ModRate::Hz(12.0)][i % 3],
                depth: [1.0, 0.0, 0.4, 0.9][i % 4],
                width: [0.0, 1.0, 0.3][i % 3],
                feedback: [0.0, 0.9][i % 2],
                shape: [0.0, 1.0, 0.5, 0.0, 0.8][i % 5],
                blend: [1.0, 0.1, 1.0, 0.6, 0.0, 0.8, 1.0][i % 7],
            });
            effect.set_bpm(100.0 + i as f64);
            if i % 6 == 5 {
                effect.set_beat(1.37 * i as f64);
            }
            for part in part.chunks(block) {
                out.extend(&through(&mut effect, part)[1]);
            }
        }
        out
    };
    let whole = render(1537);
    for block in [1, 64, 500] {
        ensure(
            render(block) == whole,
            &format!("depends on blocks of {block}"),
        )?;
    }
    let click = click_db(&whole);
    ensure(click < -95.0, &format!("a click of {click:.0} dBFS"))?;

    for kind in KINDS {
        let settings = ModulationSettings {
            feedback: 0.9,
            ..ModulationSettings::of(kind)
        };
        let bad = [f32::NAN, f32::INFINITY, f32::MAX, -1.0];
        let [y, _] = through(
            &mut Modulation::new(rate, settings, 120.0),
            &bad.repeat(5000),
        );
        ensure(y.iter().all(|y| y.is_finite()), "bad input got through")?;
    }
    Ok(format!(
        "62 jumps of every setting, the effect and the tempo: clicks below {click:.0} dBFS, and the same at any block size"
    ))
}

pub fn run_modulate_checks() -> Vec<GraphCheck> {
    vec![
        run("tremolo_beat", check_tremolo_beat),
        run("tremolo_depth", check_tremolo_depth),
        run("phaser_notches", check_phaser),
        run("modulation_null", check_null),
        run("modulation_automation", check_moving),
    ]
}
