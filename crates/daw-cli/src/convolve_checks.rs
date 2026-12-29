//! P4.3 headless checks of reverbs from impulse responses.

use std::f64::consts::TAU;
use std::path::Path;

use tonewood_dsp::{
    write_bwf_wav, ConvolutionIr, ConvolutionReverb, ConvolutionSettings, SampleRate, WavBitDepth,
    WavSpec,
};

use crate::convolve_cmd::{render, through_reverb};
use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

const WET: ConvolutionSettings = ConvolutionSettings {
    on: true,
    predelay_ms: 0.0,
    low_cut_hz: 20.0,
    blend: 1.0,
};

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

/// Something like a room: noise that falls by 60 dB.
fn room(seed: u32, frames: usize) -> Vec<f32> {
    let mut state = seed;
    (0..frames)
        .map(|i| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = f64::from(state) / f64::from(u32::MAX) - 0.5;
            (noise * (-6.9 * i as f64 / frames as f64).exp()) as f32
        })
        .collect()
}

fn mono(ir: &ConvolutionIr, settings: ConvolutionSettings, x: &[f32]) -> Vec<f32> {
    let [left, _] = through_reverb(ir, settings, &[x.to_vec(), x.to_vec()]);
    left
}

fn furthest(a: &[f32], b: impl Iterator<Item = f64>) -> f64 {
    let off = a.iter().zip(b).map(|(a, b)| (f64::from(*a) - b).abs());
    db(off.fold(0.0, f64::max))
}

fn check_null(_: &Path) -> Outcome {
    // A high cut dies away fast, so there is less to add up by hand.
    let wet = ConvolutionSettings {
        low_cut_hz: 1000.0,
        ..WET
    };
    let mut worst = f64::NEG_INFINITY;
    for rate in SampleRate::ALL {
        let response = room(1, 40_000);
        let ir = ConvolutionIr::new(rate, rate, std::slice::from_ref(&response)).map_err(text)?;
        let mut x = tone(rate, 1500.0, 0.9, 300);
        x.resize(45_000, 0.0);
        for settings in [
            ConvolutionSettings { on: false, ..wet },
            ConvolutionSettings { blend: 0.0, ..wet },
        ] {
            ensure(
                mono(&ir, settings, &x) == x,
                "switched off or at a blend of 0, it changed the sound",
            )?;
        }
        // The definition: a copy of the response for every sample, here of
        // what the low cut leaves.
        let nothing = ConvolutionIr::new(rate, rate, &[vec![1.0]]).map_err(text)?;
        let cut = mono(&nothing, wet, &x);
        let height = 10.0_f64.powf(-ir.level_db() / 20.0);
        let mut by_hand = vec![0.0; x.len()];
        for (n, x) in cut.iter().enumerate().filter(|(_, x)| x.abs() > 1.0e-10) {
            for (to, h) in by_hand[n..].iter_mut().zip(&response) {
                *to += f64::from(*x) * f64::from(*h) * height;
            }
        }
        let y = mono(&ir, wet, &x);
        worst = worst.max(furthest(&y, by_hand.into_iter()));
        let some = mono(&ir, ConvolutionSettings { blend: 0.3, ..wet }, &x);
        let mix = (x.iter().zip(&y)).map(|(x, y)| 0.7 * f64::from(*x) + 0.3 * f64::from(*y));
        worst = worst.max(furthest(&some, mix));
    }
    ensure(worst < -130.0, &format!("{worst:.0} dBFS off"))?;
    Ok(format!(
        "off and at a blend of 0: bit-identical; the sum of all copies, and a blend, to {worst:.0} dBFS"
    ))
}

/// A click has to come back from every part of a response at its very frame.
fn check_timing(_: &Path) -> Outcome {
    let echoes = [0, 63, 64, 2047, 2048, 16_383, 16_384, 24_576, 90_000];
    for rate in SampleRate::ALL {
        let mut response = vec![0.0; 90_001];
        for at in echoes {
            response[at] = 1.0;
        }
        let ir = ConvolutionIr::new(rate, rate, &[response]).map_err(text)?;
        let mut x = vec![0.0; 91_000];
        x[100] = 1.0;
        for (predelay_ms, late) in [(0.0, 0), (5.0, (0.005 * rate.as_f64()).round() as usize)] {
            let settings = ConvolutionSettings { predelay_ms, ..WET };
            let y = mono(&ir, settings, &x);
            // What the low cut adds after a click is far smaller.
            let most = y.iter().fold(0.0_f32, |p, y| p.max(y.abs()));
            let sounding: Vec<usize> = (0..y.len()).filter(|&i| y[i].abs() > most / 2.0).collect();
            let want = echoes.map(|at| 100 + at + late);
            ensure(
                sounding == want,
                &format!("{rate:?}: echoes at {sounding:?} instead of {want:?}"),
            )?;
        }
    }
    Ok("nine echoes over 90000 frames, each on its very frame at every rate".to_string())
}

/// The command itself: a mono voice at 44.1 kHz and a stereo space at 96.
fn check_files(folder: &Path) -> Outcome {
    let path = |name: &str| folder.join(name).display().to_string();
    let write = |name: &str, rate, channels: &[&[f32]]| {
        let spec = WavSpec::new(rate, channels.len() as u16, WavBitDepth::Pcm24);
        write_bwf_wav(path(name), &spec, channels).map_err(text)
    };
    let voice = tone(SampleRate::Hz44100, 196.0, 0.5, 44_100);
    write("voice.wav", SampleRate::Hz44100, &[&voice])?;
    let [near, far] = [2, 3].map(|seed| room(seed, 96_000));
    write("space.wav", SampleRate::Hz96000, &[&near, &far])?;
    let command = |ir: &str| {
        let line = [
            ("--input", "voice.wav"),
            ("--ir", ir),
            ("--output", "out.wav"),
        ];
        render(
            line.map(|(flag, name)| [flag.to_string(), path(name)])
                .concat(),
        )
    };
    command("space.wav")?;
    let out = tonewood_dsp::read_bwf_wav(path("out.wav")).map_err(text)?;
    let [left, right] = &out.channels[..] else {
        return Err("a stereo space did not make it stereo".to_string());
    };
    let tail = left.len() - voice.len();
    ensure(
        (44_000..44_400).contains(&tail),
        &format!("a tail of {tail} frames instead of a second"),
    )?;
    ensure(left != right, "both sides of a stereo space are alike")?;
    write("silent.wav", SampleRate::Hz96000, &[&[0.0; 100]])?;
    ensure(
        command("silent.wav").is_err(),
        "it took a silent impulse response",
    )?;
    Ok("mono at 44.1 kHz in a stereo space at 96 kHz, rung out; a silent one refused".to_string())
}

fn check_moving(_: &Path) -> Outcome {
    let rate = SampleRate::Hz48000;
    let x = tone(rate, 200.0, 0.25, 160_000);
    let irs = [90.0, 300.0]
        .map(|hz| {
            let ring = |i: u32| {
                let t = f64::from(i) / rate.as_f64();
                ((-12.0 * t).exp() * (TAU * hz * t).cos()) as f32
            };
            ConvolutionIr::new(rate, rate, &[(0..30_000).map(ring).collect()])
        })
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .map_err(text)?;
    let play = |block: usize| -> Result<Vec<f32>, String> {
        let mut reverb = ConvolutionReverb::new(rate, WET);
        let mut waiting: Vec<Box<ConvolutionIr>> = irs.iter().cloned().map(Box::new).collect();
        waiting.push(waiting[0].clone());
        let mut out = Vec::new();
        // Another response takes 18784 frames to arrive.
        for (i, part) in x.chunks(5003).enumerate() {
            reverb.set(ConvolutionSettings {
                on: i % 13 != 12,
                predelay_ms: [0.0, 30.0, 7.0][i % 3],
                low_cut_hz: [20.0, 400.0][i / 2 % 2],
                blend: [1.0, 0.3, 0.0, 0.8][i % 4],
            });
            if i % 4 == 0 {
                reverb
                    .load(waiting.remove(0))
                    .map_err(|_| "it did not take the next response")?;
            }
            for part in part.chunks(block) {
                let (mut l, mut r) = (part.to_vec(), part.to_vec());
                reverb.process(&mut l, &mut r);
                out.extend(l);
            }
            waiting.extend(reverb.take_retired());
        }
        Ok(out)
    };
    let whole = play(5003)?;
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
        "32 changes of every setting and 8 of the response: no step above {bend:.0} dBFS, and the same at any block size"
    ))
}

pub fn run_convolve_checks() -> Vec<GraphCheck> {
    vec![
        run("convolution_null", check_null),
        run("convolution_timing", check_timing),
        run("convolution_files", check_files),
        run("convolution_automation", check_moving),
    ]
}
