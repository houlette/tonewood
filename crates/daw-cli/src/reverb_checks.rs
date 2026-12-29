//! P4.3 headless checks of the channel reverb.

use std::f64::consts::TAU;
use std::path::Path;

use tonewood_dsp::{ChannelReverb, ReverbKind, ReverbSettings, SampleRate};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

fn through(verb: &mut ChannelReverb, audio: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (audio.to_vec(), audio.to_vec());
    verb.process(&mut l, &mut r);
    [l, r]
}

fn tone(hz: f64, frames: usize, rate: SampleRate) -> Vec<f32> {
    let fade = frames as f64 / 20.0;
    (0..frames)
        .map(|i| {
            let start = 0.5 - 0.5 * (TAU / 2.0 * (i as f64 / fade).min(1.0)).cos();
            (0.25 * start * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32
        })
        .collect()
}

/// Only the reverb, without a predelay.
fn wet(kind: ReverbKind) -> ReverbSettings {
    ReverbSettings {
        predelay_ms: 0.0,
        blend: 1.0,
        ..kind.starting_point()
    }
}

fn rms_db(x: &[f32]) -> f64 {
    let sum: f64 = x.iter().map(|&x| f64::from(x).powi(2)).sum();
    10.0 * (sum / x.len() as f64).log10()
}

/// Short bursts around a frequency, and how fast their tails fall.
fn check_decay(_: &Path) -> Outcome {
    let mut worst = [0.0_f64; 2];
    for (i, rate) in SampleRate::ALL.into_iter().enumerate() {
        for (j, kind) in ReverbKind::ALL.into_iter().enumerate() {
            // Every kind at two of the rates, as this takes a while.
            if (i + j) % 2 == 1 {
                continue;
            }
            let settings = ReverbSettings {
                decay_secs: 1.0,
                damping_hz: 2500.0,
                ..wet(kind)
            };
            for (which, share) in [(0, 1.0), (1, 0.5)] {
                // Tones next to each other, so that no single one decides.
                let burst = rate.as_hz() as usize / 20;
                let mut x = vec![0.0; rate.as_hz() as usize * 8 / 10];
                for n in 0..7 {
                    let hz = [300.0, 2380.0][which] + 40.0 * f64::from(n);
                    let part = tone(hz, burst, rate);
                    for (i, (x, y)) in x.iter_mut().zip(part).enumerate() {
                        let window = 0.5 - 0.5 * (TAU * i as f64 / burst as f64).cos();
                        *x += y * window as f32;
                    }
                }
                let out = through(&mut ChannelReverb::new(rate, settings), &x);
                // The energy that is still to come, from 0.2 s on.
                let left = |secs: f64| -> f64 {
                    let from = (secs * rate.as_f64()) as usize;
                    let sides = out.iter().flat_map(|y| &y[from..]);
                    10.0 * sides.map(|&y| f64::from(y).powi(2)).sum::<f64>().log10()
                };
                let to = 0.2 + 0.4 * share;
                let secs = 60.0 * (to - 0.2) / (left(0.2) - left(to));
                let off = secs / share - 1.0;
                worst[which] = worst[which].max(off.abs());
                let most = [0.15, 0.25][which];
                let what = format!("{kind:?} at {rate:?}: {secs:.2} s instead of {share}");
                ensure(off.abs() < most, &what)?;
            }
        }
    }
    Ok(format!(
        "60 dB in the time that is set, within {:.0}%, and in half of it at the damping, within {:.0}%",
        100.0 * worst[0],
        100.0 * worst[1]
    ))
}

fn check_null(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(700.0, 24_000, rate);
    let mut worst = f64::NEG_INFINITY;
    for kind in ReverbKind::ALL {
        let with = |on: bool, blend: f64| {
            let settings = ReverbSettings {
                on,
                blend,
                ..kind.starting_point()
            };
            through(&mut ChannelReverb::new(rate, settings), &x)
        };
        for (on, blend) in [(false, 1.0), (true, 0.0)] {
            let same = with(on, blend) == [x.clone(), x.clone()];
            ensure(same, &format!("{kind:?}, off, changed the sound"))?;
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

fn check_silence(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(500.0, 9600, rate);
    for kind in ReverbKind::ALL {
        let settings = ReverbSettings {
            decay_secs: 0.3,
            ..wet(kind)
        };
        let mut verb = ChannelReverb::new(rate, settings);
        let mut bad = x.clone();
        bad[100] = f32::NAN;
        bad[200] = f32::INFINITY;
        let [y, _] = through(&mut verb, &bad);
        ensure(y.iter().all(|y| y.is_finite()), "bad input got through")?;
        ensure(rms_db(&y) > -40.0, "no reverb")?;
        let sides = through(&mut verb, &vec![0.0; 96_000]);
        let silent = sides.iter().all(|y| y[86_400..].iter().all(|&y| y == 0.0));
        ensure(silent, &format!("{kind:?} never falls silent"))?;
    }
    Ok("every kind rings out to exact silence, also after bad samples".to_string())
}

fn check_moving(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(300.0, 36_000, rate);
    let render = |block: usize| {
        let mut verb = ChannelReverb::new(rate, ReverbSettings::default());
        let mut out: Vec<f32> = Vec::new();
        for (i, part) in x.chunks(1537).enumerate() {
            verb.set(ReverbSettings {
                on: i % 9 != 8,
                kind: ReverbKind::ALL[i / 2 % 4],
                decay_secs: [0.3, 8.0, 1.0][i % 3],
                predelay_ms: [0.0, 35.0, 120.0, 7.0][i % 4],
                damping_hz: [1000.0, 16_000.0][i % 2],
                low_cut_hz: [20.0, 1000.0, 200.0][i % 3],
                blend: [1.0, 0.1, 0.6, 0.0, 0.8][i % 5],
            });
            for part in part.chunks(block) {
                out.extend(&through(&mut verb, part)[0]);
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
    // Taking differences four times leaves little of a low tone, but a click.
    let mut rest: Vec<f64> = whole.iter().map(|&x| f64::from(x)).collect();
    for _ in 0..4 {
        rest = rest.windows(2).map(|w| (w[1] - w[0]) / 2.0).collect();
    }
    let click = 20.0 * rest.iter().fold(0.0_f64, |p, x| p.max(x.abs())).log10();
    ensure(click < -75.0, &format!("a click of {click:.0} dBFS"))?;
    Ok(format!(
        "23 jumps of every setting and kind: clicks below {click:.0} dBFS, and the same at any block size"
    ))
}

pub fn run_reverb_checks() -> Vec<GraphCheck> {
    vec![
        run("reverb_decay", check_decay),
        run("reverb_null", check_null),
        run("reverb_silence", check_silence),
        run("reverb_automation", check_moving),
    ]
}
