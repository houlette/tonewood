//! P4.3 headless checks of the channel delay.

use std::f64::consts::TAU;
use std::path::Path;

use tonewood_dsp::{ChannelDelay, DelaySettings, DelayTime, NoteFeel, NoteLength, SampleRate};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

fn through(delay: &mut ChannelDelay, audio: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (audio.to_vec(), audio.to_vec());
    delay.process(&mut l, &mut r);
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

/// Only the echoes, as open as possible and never turned down.
fn wet(time: DelayTime) -> DelaySettings {
    DelaySettings {
        time,
        low_cut_hz: 20.0,
        high_cut_hz: 16_000.0,
        duck_db: 0.0,
        blend: 1.0,
        ..DelaySettings::default()
    }
}

fn rms_db(x: &[f32]) -> f64 {
    let sum: f64 = x.iter().map(|&x| f64::from(x).powi(2)).sum();
    10.0 * (sum / x.len() as f64).log10()
}

/// A click, and where its first three echoes are.
fn check_timing(_: &Path) -> Outcome {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for bpm in [62.0, 97.3, 180.0] {
            for feel in [NoteFeel::Straight, NoteFeel::Dotted, NoteFeel::Triplet] {
                let time = DelayTime::Note(NoteLength::Eighth, feel);
                let every = time.secs(bpm) * rate.as_f64();
                let mut x = vec![0.0; (every * 3.5) as usize];
                x[0] = 1.0;
                let [y, _] = through(&mut ChannelDelay::new(rate, wet(time), bpm), &x);
                for n in 1..=3 {
                    let from = (every * (f64::from(n) - 0.5)) as usize;
                    let echo = &y[from..(every * (f64::from(n) + 0.5)) as usize];
                    let loudest = (0..echo.len())
                        .max_by(|&a, &b| echo[a].abs().total_cmp(&echo[b].abs()))
                        .unwrap_or(0);
                    ensure(echo[loudest] != 0.0, "no echo")?;
                    let late = (from + loudest) as f64 - every * f64::from(n);
                    worst = worst.max(late.abs() / rate.as_f64());
                }
            }
        }
    }
    let us = worst * 1.0e6;
    ensure(us < 100.0, &format!("an echo is {us:.0} us off"))?;
    Ok(format!(
        "straight, dotted and triplet echoes are within {us:.0} us of the beat, at three tempos"
    ))
}

fn check_null(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(700.0, 48_000, rate);
    let with = |on: bool, blend: f64| {
        let settings = DelaySettings {
            on,
            blend,
            ..DelaySettings::default()
        };
        through(&mut ChannelDelay::new(rate, settings, 120.0), &x)
    };
    for (on, blend) in [(false, 1.0), (true, 0.0)] {
        let same = with(on, blend) == [x.clone(), x.clone()];
        ensure(same, "it changed the sound while off")?;
    }
    let mut worst = f64::NEG_INFINITY;
    for (y, wet) in with(true, 0.4).iter().zip(&with(true, 1.0)) {
        let rest: Vec<f32> = (0..x.len())
            .map(|i| {
                let want = 0.6 * f64::from(x[i]) + 0.4 * f64::from(wet[i]);
                (f64::from(y[i]) - want) as f32
            })
            .collect();
        worst = worst.max(rms_db(&rest));
    }
    ensure(worst < -130.0, &format!("{worst:.0} dBFS left"))?;
    Ok(format!(
        "off and blended out: bit-identical; at 40% the direct sound nulls to {worst:.0} dBFS"
    ))
}

/// Echoes under a part and after it, against the same ones without ducking.
fn check_ducking(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let open = DelaySettings {
        feedback: 0.9,
        ..wet(DelayTime::Ms(150.0))
    };
    let ducked = DelaySettings {
        duck_db: 12.0,
        duck_threshold_db: -36.0,
        duck_release_ms: 100.0,
        ..open
    };
    let mut x = tone(500.0, 48_000, rate);
    x.resize(96_000, 0.0);
    let [open, _] = through(&mut ChannelDelay::new(rate, open, 120.0), &x);
    let mut delay = ChannelDelay::new(rate, ducked, 120.0);
    let [y, _] = through(&mut delay, &x);
    let down = |at: usize| rms_db(&open[at..at + 4800]) - rms_db(&y[at..at + 4800]);
    let (under, after) = (down(40_000), down(90_000));
    ensure((under - 12.0).abs() < 0.1, &format!("{under:.2} dB down"))?;
    ensure(after.abs() < 0.1, &format!("still {after:.2} dB down"))?;

    let bad = [f32::NAN, f32::INFINITY, f32::MAX, -1.0];
    let [y, _] = through(&mut delay, &bad.repeat(5000));
    ensure(y.iter().all(|y| y.is_finite()), "bad input got through")?;
    Ok(format!(
        "{under:.1} dB down while the part plays, {after:.1} dB after it; bad samples do no harm"
    ))
}

fn check_moving(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(300.0, 72_000, rate);
    let render = |block: usize| {
        let mut delay = ChannelDelay::new(rate, DelaySettings::default(), 120.0);
        let mut out: Vec<f32> = Vec::new();
        for (i, part) in x.chunks(1537).enumerate() {
            delay.set(DelaySettings {
                on: i % 9 != 8,
                time: [
                    DelayTime::Ms(80.0),
                    DelayTime::Ms(83.0),
                    DelayTime::Note(NoteLength::Sixteenth, NoteFeel::Straight),
                    DelayTime::Ms(5.0),
                ][i % 4],
                feedback: [0.95, 0.0, 0.5][i % 3],
                low_cut_hz: [20.0, 1000.0, 200.0][i % 3],
                high_cut_hz: [1000.0, 16_000.0][i % 2],
                ping_pong: i % 5 < 2,
                duck_db: [0.0, 24.0, 6.0][i % 3],
                duck_threshold_db: [-60.0, -20.0][i % 2],
                duck_release_ms: [20.0, 400.0][i % 2],
                blend: [1.0, 0.1, 0.6, 0.0, 0.8][i % 5],
            });
            delay.set_bpm(100.0 + 3.0 * i as f64);
            for part in part.chunks(block) {
                out.extend(&through(&mut delay, part)[0]);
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
        "46 jumps of every setting and the tempo: clicks below {click:.0} dBFS, and the same at any block size"
    ))
}

pub fn run_delay_checks() -> Vec<GraphCheck> {
    vec![
        run("delay_timing", check_timing),
        run("delay_null", check_null),
        run("delay_ducking", check_ducking),
        run("delay_automation", check_moving),
    ]
}
