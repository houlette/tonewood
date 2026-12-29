//! P4.3 headless checks of the guitar and bass amps.

use std::path::Path;

use tonewood_dsp::{Amp, AmpKind, AmpSettings, SampleRate};

use crate::amp_cmd::amped;
use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};
use crate::saturate_checks::{db, height, tone};

fn amp(kind: AmpKind, gain: f64) -> AmpSettings {
    AmpSettings {
        kind,
        gain,
        ..AmpSettings::default()
    }
}

fn mono(rate: SampleRate, settings: AmpSettings, x: &[f32]) -> Vec<f32> {
    let [left, _] = amped(rate, settings, &[x.to_vec(), x.to_vec()]);
    left
}

/// A tenth of a second of a tone, after three to settle. It holds whole waves
/// of every multiple of 10 Hz.
fn steady(rate: SampleRate, settings: AmpSettings, hz: f64, height: f64) -> Vec<f32> {
    let tenth = rate.as_hz() as usize / 10;
    let mut y = mono(rate, settings, &tone(rate, hz, height, 5 * tenth));
    y.truncate(4 * tenth);
    y.split_off(3 * tenth)
}

/// Sounds too quiet to be bent: the tone controls do what they say, and each
/// amp sounds the same at every rate.
fn check_tone(_: &Path) -> Outcome {
    const QUIET: f64 = 1.0e-5;
    let mut worst = 0.0_f64;
    for kind in AmpKind::ALL {
        let level = |rate, settings, hz| db(height(&steady(rate, settings, hz, QUIET), hz, rate));
        let flat = amp(kind, 5.0);
        for hz in [50.0, 200.0, 800.0, 3000.0] {
            let levels = SampleRate::ALL.map(|rate| level(rate, flat, hz));
            for other in levels {
                worst = worst.max((other - levels[0]).abs());
            }
        }
        for (settings, hz) in [
            (
                AmpSettings {
                    bass_db: 9.0,
                    ..flat
                },
                10.0,
            ),
            (
                AmpSettings {
                    treble_db: 9.0,
                    ..flat
                },
                18_000.0,
            ),
        ] {
            let rate = SampleRate::Hz48000;
            let more = level(rate, settings, hz) - level(rate, flat, hz);
            ensure(
                (8.0..9.1).contains(&more),
                &format!("{kind:?}: 9 dB more at {hz} Hz made {more:.1}"),
            )?;
        }
    }
    ensure(worst < 0.1, &format!("{worst:.2} dB apart by rate"))?;
    Ok(format!(
        "four amps within {worst:.3} dB at every rate; bass and treble do as set"
    ))
}

fn check_overdrive(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(rate, 220.0, 0.9, 20_000);
    let mut shares = Vec::new();
    for kind in AmpKind::ALL {
        let off = AmpSettings {
            on: false,
            ..amp(kind, 8.0)
        };
        ensure(
            mono(rate, off, &x) == x,
            "switched off, it changed the sound",
        )?;
        let mut last = 0.0;
        for gain in [0.0, 5.0, 10.0] {
            let y = steady(rate, amp(kind, gain), 200.0, 0.1);
            let third = height(&y, 600.0, rate) / height(&y, 200.0, rate);
            ensure(
                third > last,
                &format!("{kind:?}: no more at a gain of {gain}"),
            )?;
            last = third;
            let peak = y.iter().fold(0.0_f32, |p, x| p.max(x.abs()));
            ensure(peak < 0.75, &format!("{kind:?}: peaks at {peak:.2}"))?;
            if gain == 5.0 {
                shares.push(format!("{:.1}%", 100.0 * third));
            }
        }
    }
    Ok(format!(
        "off: bit-identical; third harmonic at a gain of 5, clean to bass: {}",
        shares.join(", ")
    ))
}

/// What is neither a high tone nor one of its harmonics.
fn check_wrong_notes(_: &Path) -> Outcome {
    let hz = 1900.0;
    let mut most = f64::NEG_INFINITY;
    for rate in SampleRate::ALL {
        for kind in AmpKind::ALL {
            let y = steady(rate, amp(kind, 10.0), hz, 0.25);
            let tone = height(&y, hz, rate);
            for f in (1..180).map(|k| f64::from(k) * 100.0) {
                if f % hz != 0.0 {
                    most = most.max(db(height(&y, f, rate)) - db(tone));
                }
            }
        }
    }
    ensure(most < -80.0, &format!("wrong notes at {most:.0} dB"))?;
    Ok(format!(
        "1.9 kHz at -12 dBFS, full gain: wrong notes {most:.0} dB or less"
    ))
}

fn check_moving(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let render = |x: &[f32], block: usize| {
        let mut amp = Amp::new(rate, AmpSettings::default());
        let mut out = Vec::new();
        for (i, part) in x.chunks(1537).enumerate() {
            amp.set(AmpSettings {
                on: i % 5 != 4,
                kind: AmpKind::ALL[i / 2 % 4],
                gain: [10.0, 0.0, 6.0][i % 3],
                bass_db: [12.0, -12.0][i % 2],
                mid_db: [0.0, 12.0, -12.0][i % 3],
                treble_db: [-12.0, 12.0, 0.0][i / 2 % 3],
                output_db: [0.0, -6.0, -12.0][i / 2 % 3],
            });
            for part in part.chunks(block) {
                let (mut l, mut r) = (part.to_vec(), part.to_vec());
                amp.process(&mut l, &mut r);
                out.extend(l);
            }
        }
        out
    };
    let x = tone(rate, 200.0, 0.25, 48_000);
    let whole = render(&x, 1537);
    for block in [1, 64, 500] {
        ensure(
            render(&x, block) == whole,
            &format!("depends on blocks of {block}"),
        )?;
    }
    // Too quiet to be bent, so that anything steep is a click. A tone is never
    // steeper than this for its height.
    let y = render(&tone(rate, 200.0, 1.0e-5, 48_000), 64);
    let height = y.iter().fold(0.0_f32, |p, x| p.max(x.abs()));
    let steepest = y
        .windows(2)
        .fold(0.0_f32, |p, w| p.max((w[1] - w[0]).abs()));
    let ratio = f64::from(steepest / height) / (std::f64::consts::TAU * 200.0 / rate.as_f64());
    ensure(ratio < 1.1, &format!("{ratio:.2} times as steep"))?;
    Ok("31 jumps of every setting: no steps, and the same at any block size".to_string())
}

pub fn run_amp_checks() -> Vec<GraphCheck> {
    vec![
        run("amp_tone", check_tone),
        run("amp_overdrive", check_overdrive),
        run("amp_wrong_notes", check_wrong_notes),
        run("amp_automation", check_moving),
    ]
}
