//! Reverbs from impulse responses, as their users hear them.

use std::f64::consts::TAU;

use tonewood_dsp::{
    Band, BandKind, ConvolutionError, ConvolutionIr, ConvolutionReverb, ConvolutionSettings,
    LoudnessMeter, ParametricEq, SampleRate, CONV_BLEND, CONV_LOW_CUT_HZ, CONV_PREDELAY_MS,
};

const RATE: SampleRate = SampleRate::Hz48000;
/// Nothing but the reverb.
const WET: ConvolutionSettings = ConvolutionSettings {
    on: true,
    predelay_ms: 0.0,
    low_cut_hz: 20.0,
    blend: 1.0,
};
const OFF: ConvolutionSettings = ConvolutionSettings { on: false, ..WET };

fn db(level: f64) -> f64 {
    20.0 * level.max(1.0e-12).log10()
}

fn noise(seed: u32, frames: usize) -> Vec<f32> {
    let mut state = seed;
    (0..frames)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (f64::from(state) / f64::from(u32::MAX) - 0.5) as f32
        })
        .collect()
}

/// Something like a room: noise that falls by 60 dB.
fn room(seed: u32, frames: usize) -> Vec<f32> {
    let mut x = noise(seed, frames);
    for (i, x) in x.iter_mut().enumerate() {
        *x *= (-6.9 * i as f32 / frames as f32).exp();
    }
    x
}

fn prepared(rate: SampleRate, channels: &[Vec<f32>]) -> ConvolutionIr {
    ConvolutionIr::new(rate, rate, channels).unwrap()
}

fn loaded(settings: ConvolutionSettings, ir: ConvolutionIr) -> ConvolutionReverb {
    let mut reverb = ConvolutionReverb::new(ir.rate(), settings);
    assert!(reverb.load(Box::new(ir)).is_ok());
    reverb.reset();
    reverb
}

fn run(reverb: &mut ConvolutionReverb, left: &[f32], right: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (left.to_vec(), right.to_vec());
    reverb.process(&mut l, &mut r);
    [l, r]
}

fn furthest(a: &[f32], b: impl IntoIterator<Item = f64>) -> f64 {
    let off = a.iter().zip(b).map(|(a, b)| (f64::from(*a) - b).abs());
    db(off.fold(0.0, f64::max))
}

fn wide(x: &[f32]) -> impl Iterator<Item = f64> + '_ {
    x.iter().map(|x| f64::from(*x))
}

fn click(at: usize, frames: usize) -> Vec<f32> {
    let mut x = vec![0.0; frames];
    x[at] = 1.0;
    x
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

/// The exact sums are tested where they are made, in `convolve.rs`.
#[test]
fn a_click_comes_out_as_the_response_without_delay() {
    for rate in SampleRate::ALL {
        let ir = room(1, 60_000);
        let ready = prepared(rate, std::slice::from_ref(&ir));
        assert_eq!((ready.frames(), ready.is_cut_off()), (60_000, false));
        let height = 10.0_f64.powf(-ready.level_db() / 20.0);
        for at in [0, 5000] {
            let x = click(at, 70_000);
            // The low cut on its own: a response that does nothing.
            let mut cut = loaded(WET, prepared(rate, &[vec![1.0]]));
            let cut = run(&mut cut, &x, &x)[0].clone();
            // The low cut's own tail is short. Put it on every sample.
            let mut want = vec![0.0; x.len()];
            for (n, c) in cut.iter().enumerate().skip(at).take(9000) {
                for (to, h) in want[n..].iter_mut().zip(&ir) {
                    *to += f64::from(*c) * f64::from(*h) * height;
                }
            }
            let mut reverb = loaded(WET, ready.clone());
            assert_eq!(reverb.latency_frames(), 0);
            let y = &run(&mut reverb, &x, &x)[0];
            assert!(y[..at].iter().all(|x| *x == 0.0));
            assert!(y[at] != 0.0);
            let off = furthest(y, want);
            println!("{rate:?}, click at {at}: {off:.0} dBFS off");
            assert!(off < -130.0, "{rate:?}, {at}: {off}");
        }
    }
}

#[test]
fn off_at_a_blend_of_zero_or_without_a_response_it_changes_nothing() {
    let (l, r) = (noise(2, 40_000), noise(3, 40_000));
    let before = [l.clone(), r.clone()];
    for rate in SampleRate::ALL {
        let ir = prepared(rate, &[room(4, 30_000)]);
        for settings in [OFF, ConvolutionSettings { blend: 0.0, ..WET }] {
            assert!(run(&mut loaded(settings, ir.clone()), &l, &r) == before);
        }
        assert!(run(&mut ConvolutionReverb::new(rate, WET), &l, &r) == before);
    }
}

#[test]
fn a_blend_is_exactly_the_mix() {
    let x = noise(5, 40_000);
    let ir = prepared(RATE, &[room(6, 30_000)]);
    let all = run(&mut loaded(WET, ir.clone()), &x, &x)[0].clone();
    let settings = ConvolutionSettings { blend: 0.3, ..WET };
    let some = run(&mut loaded(settings, ir), &x, &x)[0].clone();
    let mix = wide(&x).zip(wide(&all)).map(|(x, y)| 0.7 * x + 0.3 * y);
    assert!(furthest(&some, mix) < -130.0);
}

#[test]
fn the_predelay_moves_only_the_reverb() {
    let ir = prepared(RATE, &[room(7, 20_000)]);
    let x = noise(8, 40_000);
    let at_once = run(&mut loaded(WET, ir.clone()), &x, &x)[0].clone();
    let settings = ConvolutionSettings {
        predelay_ms: 25.0,
        ..WET
    };
    let late = run(&mut loaded(settings, ir.clone()), &x, &x)[0].clone();
    assert!(late[..1200].iter().all(|x| *x == 0.0));
    assert!(furthest(&late[1200..], wide(&at_once)) < -130.0);
    let half = ConvolutionSettings {
        blend: 0.5,
        ..settings
    };
    let both = run(&mut loaded(half, ir), &x, &x)[0].clone();
    assert!(furthest(&both[..1200], wide(&x).map(|x| 0.5 * x)) < -140.0);
}

#[test]
fn the_low_cut_keeps_lows_out_of_the_reverb() {
    let ir = prepared(RATE, &[vec![1.0]]);
    let x = click(0, 48_000);
    let settings = ConvolutionSettings {
        low_cut_hz: 200.0,
        ..WET
    };
    let y = run(&mut loaded(settings, ir), &x, &x)[0].clone();
    for (hz, want) in [(50.0, -24.1), (200.0, -3.0), (2000.0, 0.0)] {
        let got = level_at(&y, hz, RATE);
        assert!((got - want).abs() < 0.2, "{hz} Hz: {got:.2} dB");
    }
}

/// Pink noise, by adding up slower and slower noise.
fn pink(frames: usize) -> Vec<f32> {
    let rows: Vec<Vec<f32>> = (0..14).map(|i| noise(100 + i, (frames >> i) + 1)).collect();
    (0..frames)
        .map(|n| 0.1 * rows.iter().enumerate().map(|(i, r)| r[n >> i]).sum::<f32>())
        .collect()
}

#[test]
fn every_response_is_about_as_loud_as_the_sound_that_goes_in() {
    let loudness = |[l, r]: &[Vec<f32>; 2]| {
        let mut meter = LoudnessMeter::new(RATE);
        meter.process(&l[96_000..], &r[96_000..]);
        meter.finish().integrated
    };
    let x = pink(480_000);
    let before = loudness(&[x.clone(), x.clone()]);
    for (secs, height) in [(0.3, 1.0), (1.0, 0.01), (2.0, 0.3)] {
        let frames = (secs * 48_000.0) as usize;
        let sides = [9, 10].map(|seed| -> Vec<f32> {
            let x = room(seed, frames);
            x.iter().map(|x| x * height).collect()
        });
        let y = run(&mut loaded(WET, prepared(RATE, &sides)), &x, &x);
        let off = loudness(&y) - before;
        println!("{secs} s at {height}: {off:+.2} LU");
        assert!(off.abs() < 1.5, "{secs} s: {off}");
    }
}

/// The same recording has to sound the same in a song at another rate.
#[test]
fn a_response_sounds_the_same_at_every_rate() {
    let from = SampleRate::Hz44100;
    // Resonances that begin at once, one of them long.
    let ir: Vec<f32> = (0..from.as_hz())
        .map(|i| {
            let t = f64::from(i) / from.as_f64();
            let low = (-6.0 * t).exp() * (TAU * 300.0 * t).cos();
            let high = (-900.0 * t).exp() * (TAU * 2500.0 * t).cos();
            (0.02 * low + high) as f32
        })
        .collect();
    let respond = |to: SampleRate| {
        let x = click(0, to.as_hz() as usize * 5 / 4);
        let ir = ConvolutionIr::new(to, from, std::slice::from_ref(&ir)).unwrap();
        let y = run(&mut loaded(WET, ir), &x, &x)[0].clone();
        [100.0, 300.0, 1000.0, 2500.0, 6000.0, 12_000.0, 18_000.0].map(|hz| level_at(&y, hz, to))
    };
    let want = respond(from);
    for to in SampleRate::ALL {
        let off = (respond(to).iter().zip(&want)).fold(0.0_f64, |p, (a, b)| p.max((a - b).abs()));
        println!("in {to:?}: within {off:.4} dB");
        assert!(off < 0.05, "in {to:?}: {off}");
    }
}

#[test]
fn what_is_no_response_is_refused_and_what_is_too_long_fades_out() {
    let new = |channels: &[Vec<f32>]| ConvolutionIr::new(RATE, RATE, channels);
    assert!(matches!(new(&[]), Err(ConvolutionError::Channels(0))));
    let four = vec![vec![1.0]; 4];
    assert!(matches!(new(&four), Err(ConvolutionError::Channels(4))));
    for silent in [vec![], vec![0.0; 500], vec![1.0e-9; 500]] {
        assert!(matches!(new(&[silent]), Err(ConvolutionError::Silent)));
    }
    for damaged in [
        &[vec![1.0, f32::NAN]][..],
        &[vec![1.0, f32::INFINITY]],
        &[vec![1.0], vec![1.0, 0.5]],
    ] {
        assert!(matches!(new(damaged), Err(ConvolutionError::Damaged)));
    }

    // Clicks a second apart, for 12 s.
    let mut long = vec![0.0; 12 * 48_000 + 1];
    long.iter_mut().step_by(48_000).for_each(|x| *x = 1.0);
    long[479_999 - 12_000] = 1.0;
    let ir = new(&[long]).unwrap();
    assert!(ir.is_cut_off());
    assert_eq!(ir.frames(), 480_000);
    let x = click(0, 500_000);
    let y = run(&mut loaded(WET, ir), &x, &x)[0].clone();
    assert!((y[9 * 48_000] / y[0] - 1.0).abs() < 0.01);
    assert!((y[479_999 - 12_000] / y[0] - 0.5).abs() < 0.01);
    assert!(y[480_000..].iter().all(|x| x.abs() < 0.01 * y[0]));

    let mut late = vec![0.0; 200];
    late.push(-1.0);
    assert_eq!(new(&[late]).unwrap().peak_frame(), 200);
}

#[test]
fn the_sides_do_not_touch_each_other() {
    let x = noise(12, 50_000);
    let silence = vec![0.0; x.len()];
    let ir = prepared(RATE, &[room(13, 40_000)]);
    let [l, r] = run(&mut loaded(WET, ir.clone()), &x, &silence);
    assert!(r == silence);
    let [both, other] = run(&mut loaded(WET, ir), &x, &x);
    assert!(furthest(&l, wide(&both)) < -135.0);
    assert!(furthest(&other, wide(&both)) < -135.0);
}

/// Changes everything there is to change.
fn automated(x: &[f32], block: usize) -> Vec<f32> {
    // Three resonances, with very different effects on a low tone.
    let mut waiting: Vec<Box<ConvolutionIr>> = [90.0, 300.0, 1000.0]
        .map(|hz| {
            let ir: Vec<f32> = (0..30_000)
                .map(|i| {
                    let t = f64::from(i) / 48_000.0;
                    ((-12.0 * t).exp() * (TAU * hz * t).cos()) as f32
                })
                .collect();
            Box::new(prepared(RATE, &[ir]))
        })
        .into();
    let mut reverb = ConvolutionReverb::new(RATE, WET);
    let mut out = Vec::new();
    let mut swaps = 0;
    for (i, part) in x.chunks(5003).enumerate() {
        reverb.set(ConvolutionSettings {
            on: i % 13 != 12,
            predelay_ms: [0.0, 30.0, 7.0][i % 3],
            low_cut_hz: [20.0, 400.0][i / 2 % 2],
            blend: [1.0, 0.3, 0.0, 0.8][i % 4],
        });
        match reverb.load(waiting.remove(0)) {
            Ok(()) => swaps += 1,
            Err(ir) => waiting.insert(0, ir),
        }
        for part in part.chunks(block) {
            out.extend(run(&mut reverb, part, part)[0].iter());
        }
        waiting.extend(reverb.take_retired());
    }
    assert!(swaps >= 6, "only {swaps} swaps");
    out
}

fn above_8k(mut x: Vec<f32>) -> f64 {
    let mut eq = ParametricEq::new(RATE);
    let cut = BandKind::LowCut { slope: 96 };
    eq.set_band(0, Band::new(cut, 8000.0, 0.0, 0.707));
    eq.reset();
    let mut other = x.clone();
    eq.process(&mut x, &mut other);
    db(f64::from(
        x[2400..].iter().fold(0.0_f32, |p, x| p.max(x.abs())),
    ))
}

#[test]
fn changes_do_not_depend_on_the_block_size_and_do_not_click() {
    let x: Vec<f32> = (0..240_000)
        .map(|i| (0.25 * (TAU * 200.0 * f64::from(i) / 48_000.0).sin()) as f32)
        .collect();
    let whole = automated(&x, 5003);
    for block in [1, 64, 500] {
        assert!(automated(&x, block) == whole, "blocks of {block}");
    }
    let changing = above_8k(whole);
    println!("above 8 kHz: {changing:.1} dBFS while changing");
    assert!(changing < -70.0);
}

#[test]
fn the_next_response_comes_with_all_that_went_before() {
    let [a, b] = [14, 15].map(|seed| prepared(RATE, &[room(seed, 50_000)]));
    let x = noise(16, 100_000);
    let want = run(&mut loaded(WET, b.clone()), &x, &x)[0].clone();
    let old = run(&mut loaded(WET, a.clone()), &x, &x)[0].clone();
    // In the middle of a block.
    let mut reverb = loaded(WET, a.clone());
    let mut got = run(&mut reverb, &x[..40_001], &x[..40_001])[0].clone();
    assert!(reverb.load(Box::new(b)).is_ok());
    assert!(reverb.take_retired().is_none());
    got.extend(run(&mut reverb, &x[40_001..], &x[40_001..])[0].iter());
    // It has caught up after 16384 frames, and fades in for 50 ms.
    let [start, end] = [40_001 + 16_384, 40_001 + 16_384 + 2401];
    assert!(got[..start] == old[..start]);
    assert!(got[end..] == want[end..]);
    assert_eq!(reverb.take_retired().unwrap().level_db(), a.level_db());
}

#[test]
fn a_response_that_cannot_be_taken_yet_comes_back() {
    let ir = |seed| Box::new(prepared(RATE, &[room(seed, 5000)]));
    let x = noise(17, 24_000);
    let mut reverb = loaded(WET, *ir(18));
    let wrong = prepared(SampleRate::Hz44100, &[room(18, 500)]);
    assert!(reverb.load(Box::new(wrong)).is_err());

    assert!(reverb.load(ir(19)).is_ok());
    assert!(reverb.load(ir(20)).is_err(), "one is on its way");
    run(&mut reverb, &x, &x);
    assert!(reverb.load(ir(20)).is_err(), "nobody took the old one");
    assert!(reverb.take_retired().is_some());

    // It is switched off before the next one has arrived.
    assert!(reverb.load(ir(20)).is_ok());
    reverb.set(OFF);
    run(&mut reverb, &x[..4800], &x[..4800]);
    assert!(reverb.take_retired().is_some());
    assert!(reverb.load(ir(21)).is_ok());
    assert!(reverb.take_retired().is_some());

    // Switched on again, nothing is left of what went before.
    reverb.set(WET);
    let silence = [0.0; 4800];
    assert!(run(&mut reverb, &silence, &silence)[0] == silence);
    let want = run(&mut loaded(WET, *ir(21)), &x, &x);
    let got = run(&mut reverb, &x, &x);
    // Blocks begin elsewhere now, which only rounds differently.
    assert!(furthest(&got[0], wide(&want[0])) < -130.0);
}

#[test]
fn reset_starts_afresh() {
    let [a, b] = [22, 23].map(|seed| prepared(RATE, &[room(seed, 30_000)]));
    let x = noise(24, 50_000);
    let mut reverb = loaded(WET, a);
    run(&mut reverb, &x, &x);
    let other = ConvolutionSettings {
        blend: 0.5,
        predelay_ms: 12.0,
        ..WET
    };
    reverb.set(other);
    assert!(reverb.load(Box::new(b.clone())).is_ok());
    reverb.reset();
    assert!(run(&mut reverb, &x, &x) == run(&mut loaded(other, b), &x, &x));
}

#[test]
fn it_survives_anything_and_rings_out_to_silence() {
    let ir = prepared(RATE, &[room(25, 30_000)]);
    let bad = ConvolutionSettings {
        on: true,
        predelay_ms: 1.0e9,
        low_cut_hz: f64::NAN,
        blend: f64::INFINITY,
    };
    let mut reverb = loaded(bad, ir.clone());
    let sane = reverb.settings();
    assert_eq!(sane.predelay_ms, CONV_PREDELAY_MS[1]);
    assert!((CONV_LOW_CUT_HZ[0]..=CONV_LOW_CUT_HZ[1]).contains(&sane.low_cut_hz));
    assert_eq!(sane.blend, CONV_BLEND[1]);
    let bad = [f32::NAN, f32::INFINITY, f32::MAX, f32::MIN, 1.0e-40, 0.0];
    let [l, r] = run(&mut reverb, &bad, &bad);
    assert!(l.iter().chain(&r).all(|x| x.is_finite()));
    // The low cut takes a while to forget the loudest sound there is.
    let rest = vec![0.0; 144_000];
    let [l, _] = run(&mut reverb, &rest, &rest);
    assert!(l.iter().all(|x| x.is_finite()));
    assert!(l[120_000..].iter().all(|x| *x == 0.0));
    // It works on as if nothing had happened.
    reverb.set(WET);
    run(&mut reverb, &rest, &rest);
    let x = noise(26, 50_000);
    let want = run(&mut loaded(WET, ir), &x, &x);
    assert!(furthest(&run(&mut reverb, &x, &x)[0], wide(&want[0])) < -130.0);
}

/// `cargo test --release -p tonewood-dsp --test convolution_reverb -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn time_per_second_of_audio() {
    for rate in [SampleRate::Hz48000, SampleRate::Hz96000] {
        for secs in [0.5, 2.0, 10.0] {
            let frames = (secs * rate.as_f64()) as usize;
            let start = std::time::Instant::now();
            let ir = prepared(rate, &[room(27, frames), room(28, frames)]);
            let ready = start.elapsed().as_secs_f64() * 1000.0;
            let mut reverb = loaded(WET, ir.clone());
            let x = noise(29, (15 * rate.as_hz() as usize) / 64 * 64);
            let mut measure = |what: &str, x: &[f32]| {
                let mut each = Vec::new();
                for part in x.chunks(64) {
                    let (mut l, mut r) = (part.to_vec(), part.to_vec());
                    let start = std::time::Instant::now();
                    reverb.process(&mut l, &mut r);
                    each.push(start.elapsed().as_secs_f64());
                }
                let time = x.len() as f64 / rate.as_f64();
                let share = 100.0 * each.iter().sum::<f64>() / time;
                // The work repeats every 8192 frames. The median of each place
                // in that leaves out what interrupted it.
                let median = |place: usize| {
                    let mut times: Vec<f64> =
                        each.iter().skip(place).step_by(128).copied().collect();
                    times.sort_by(f64::total_cmp);
                    times[times.len() / 2]
                };
                let high = (0..128).map(median).fold(0.0, f64::max) * 1.0e6;
                println!(
                    "{rate:?}, {secs} s, {what}: {share:.2}% of one core, 64 frames in up to {high:.0} us, ready in {ready:.0} ms"
                );
            };
            measure("sound", &x);
            measure("silence", &vec![0.0; x.len()]);
        }
    }
}
