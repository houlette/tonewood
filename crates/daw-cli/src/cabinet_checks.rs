//! P4.3 headless checks of speaker cabinets from impulse responses.

use std::f64::consts::TAU;
use std::path::Path;

use tonewood_dsp::{
    write_bwf_wav, Cabinet, CabinetIr, CabinetSettings, SampleRate, WavBitDepth, WavSpec,
};

use crate::cabinet_cmd::{render, through_cabinet};
use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

fn db(level: f64) -> f64 {
    20.0 * level.max(1.0e-12).log10()
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn tone(rate: SampleRate, hz: f64, height: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| (height * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32)
        .collect()
}

/// A low resonance and a higher, shorter one: 50 ms of something like a
/// speaker.
fn speaker(rate: SampleRate, low: f64) -> Vec<f32> {
    (0..rate.as_hz() / 20)
        .map(|i| {
            let t = f64::from(i) / rate.as_f64();
            let low = 0.2 * (-60.0 * t).exp() * (TAU * low * t).cos();
            (low + 0.5 * (-900.0 * t).exp() * (TAU * 2500.0 * t).cos()) as f32
        })
        .collect()
}

fn mono(ir: &CabinetIr, settings: CabinetSettings, x: &[f32]) -> Vec<f32> {
    let [left, _] = through_cabinet(ir, settings, &[x.to_vec(), x.to_vec()]);
    left
}

fn furthest(a: &[f32], b: impl Iterator<Item = f64>) -> f64 {
    let off = a.iter().zip(b).map(|(a, b)| (f64::from(*a) - b).abs());
    db(off.fold(0.0, f64::max))
}

fn check_null(_: &Path) -> Outcome {
    let on = CabinetSettings::default();
    let mut worst = f64::NEG_INFINITY;
    for rate in SampleRate::ALL {
        let response = speaker(rate, 110.0);
        let ir = CabinetIr::new(rate, rate, std::slice::from_ref(&response)).map_err(text)?;
        let x = tone(rate, 220.0, 0.9, 6000);
        for settings in [
            CabinetSettings { on: false, ..on },
            CabinetSettings { blend: 0.0, ..on },
        ] {
            ensure(
                mono(&ir, settings, &x) == x,
                "switched off or at a blend of 0, it changed the sound",
            )?;
        }
        // The definition: a copy of the response for every sample.
        let height = 10.0_f64.powf(-ir.level_db() / 20.0);
        let y = mono(&ir, on, &x);
        let by_hand = (0..x.len()).map(|n| {
            let copies = response.iter().take(n + 1).enumerate();
            let sum: f64 = copies
                .map(|(i, h)| f64::from(*h) * f64::from(x[n - i]))
                .sum();
            sum * height
        });
        worst = worst.max(furthest(&y, by_hand));
        let some = mono(&ir, CabinetSettings { blend: 0.3, ..on }, &x);
        let mix = (x.iter().zip(&y)).map(|(x, y)| 0.7 * f64::from(*x) + 0.3 * f64::from(*y));
        worst = worst.max(furthest(&some, mix));
    }
    ensure(worst < -130.0, &format!("{worst:.0} dBFS off"))?;
    Ok(format!(
        "off and at a blend of 0: bit-identical; the sum of all copies, and a blend, to {worst:.0} dBFS"
    ))
}

fn check_timing(_: &Path) -> Outcome {
    for rate in SampleRate::ALL {
        let mut response = vec![0.0; 400];
        response[0] = 1.0;
        response[300] = -0.5;
        let ir = CabinetIr::new(rate, rate, &[response]).map_err(text)?;
        let mut x = vec![0.0; 1000];
        x[100] = 1.0;
        let y = mono(&ir, CabinetSettings::default(), &x);
        let sounding: Vec<usize> = (0..y.len()).filter(|&i| y[i].abs() > 1.0e-6).collect();
        ensure(
            sounding == [100, 400],
            &format!("{rate:?}: a click at 100 came out at {sounding:?}"),
        )?;
    }
    Ok("a click comes out on the very same frame at every rate".to_string())
}

fn level_at(x: &[f32], hz: f64, rate: SampleRate) -> f64 {
    let mut sums = [0.0; 2];
    for (i, &x) in x.iter().enumerate() {
        let (sin, cos) = (TAU * hz * i as f64 / rate.as_f64()).sin_cos();
        sums[0] += f64::from(x) * sin;
        sums[1] += f64::from(x) * cos;
    }
    db(sums[0].hypot(sums[1]))
}

fn check_rates(_: &Path) -> Outcome {
    let from = SampleRate::Hz48000;
    let response = speaker(from, 110.0);
    let levels = |to: SampleRate| -> Result<[f64; 6], String> {
        let ir = CabinetIr::new(to, from, std::slice::from_ref(&response)).map_err(text)?;
        let mut click = vec![0.0; to.as_hz() as usize / 10];
        click[0] = 1.0;
        let y = mono(&ir, CabinetSettings::default(), &click);
        Ok([50.0, 110.0, 600.0, 2500.0, 8000.0, 18_000.0].map(|hz| level_at(&y, hz, to)))
    };
    let want = levels(from)?;
    let mut worst = 0.0_f64;
    for to in SampleRate::ALL {
        for (got, want) in levels(to)?.iter().zip(want) {
            worst = worst.max((got - want).abs());
        }
    }
    ensure(worst < 0.05, &format!("{worst:.2} dB off at another rate"))?;
    Ok(format!(
        "a 48 kHz response is the same within {worst:.3} dB up to 18 kHz at every rate"
    ))
}

/// The command itself: a mono guitar at 44.1 kHz and a stereo cabinet at 96.
fn check_files(folder: &Path) -> Outcome {
    let path = |name: &str| folder.join(name).display().to_string();
    let write = |name: &str, rate, channels: &[&[f32]]| {
        let spec = WavSpec::new(rate, channels.len() as u16, WavBitDepth::Pcm24);
        write_bwf_wav(path(name), &spec, channels).map_err(text)
    };
    let guitar = tone(SampleRate::Hz44100, 196.0, 0.5, 44_100);
    write("guitar.wav", SampleRate::Hz44100, &[&guitar])?;
    let [near, far] = [110.0, 180.0].map(|hz| speaker(SampleRate::Hz96000, hz));
    write("cab.wav", SampleRate::Hz96000, &[&near, &far])?;
    let command = |ir: &str| {
        let line = [
            ("--input", "guitar.wav"),
            ("--ir", ir),
            ("--output", "out.wav"),
        ];
        let args = line.map(|(flag, name)| [flag.to_string(), path(name)]);
        render([args.concat(), vec!["--match".to_string()]].concat())
    };
    command("cab.wav")?;
    let out = tonewood_dsp::read_bwf_wav(path("out.wav")).map_err(text)?;
    ensure(
        out.channels.len() == 2 && out.channels[0].len() == guitar.len(),
        "the output is not as long as the input, or not stereo",
    )?;
    ensure(
        out.channels[0] != out.channels[1],
        "both sides of a stereo cabinet are alike",
    )?;
    write("silent.wav", SampleRate::Hz96000, &[&[0.0; 100]])?;
    ensure(
        command("silent.wav").is_err(),
        "it took a silent impulse response",
    )?;
    Ok("mono at 44.1 kHz through a stereo cabinet at 96 kHz; a silent one refused".to_string())
}

fn check_moving(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(rate, 200.0, 0.25, 48_000);
    let irs = [90.0, 300.0]
        .map(|hz| CabinetIr::new(rate, rate, &[speaker(rate, hz)]))
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .map_err(text)?;
    let play = |block: usize| -> Result<Vec<f32>, String> {
        let mut cab = Cabinet::new(rate, CabinetSettings::default());
        let mut waiting: Vec<Box<CabinetIr>> = irs.iter().cloned().map(Box::new).collect();
        waiting.push(waiting[0].clone());
        let mut out = Vec::new();
        for (i, part) in x.chunks(1537).enumerate() {
            cab.set(CabinetSettings {
                on: i % 5 != 4,
                blend: [1.0, 0.3, 0.0, 0.8][i % 4],
                output_db: [0.0, -6.0, -12.0][i / 2 % 3],
            });
            cab.load(waiting.remove(0))
                .map_err(|_| "it did not take the next cabinet")?;
            for part in part.chunks(block) {
                let (mut l, mut r) = (part.to_vec(), part.to_vec());
                cab.process(&mut l, &mut r);
                out.extend(l);
            }
            waiting.extend(cab.take_retired());
        }
        Ok(out)
    };
    let whole = play(1537)?;
    for block in [1, 64, 500] {
        ensure(
            play(block)? == whole,
            &format!("depends on blocks of {block}"),
        )?;
    }
    // A step stands out in how much the slope changes from frame to frame.
    let most = |x: &[f32]| {
        x.windows(3)
            .fold(0.0_f32, |p, w| p.max((w[2] - 2.0 * w[1] + w[0]).abs()))
    };
    let bend = db(f64::from(most(&whole)));
    ensure(bend < -50.0, &format!("a step of {bend:.0} dBFS"))?;
    Ok(format!(
        "32 changes of every setting and the cabinet: no step above {bend:.0} dBFS, and the same at any block size"
    ))
}

pub fn run_cabinet_checks() -> Vec<GraphCheck> {
    vec![
        run("cabinet_null", check_null),
        run("cabinet_timing", check_timing),
        run("cabinet_sample_rates", check_rates),
        run("cabinet_files", check_files),
        run("cabinet_automation", check_moving),
    ]
}
