//! Cabinets from impulse responses, as their users hear them.

use std::f64::consts::TAU;

use tonewood_dsp::{
    Band, BandKind, Cabinet, CabinetError, CabinetIr, CabinetSettings, ParametricEq, SampleRate,
    CAB_BLEND, CAB_OUTPUT_DB, MAX_CAB_IR_SECS,
};

const RATE: SampleRate = SampleRate::Hz48000;
const ON: CabinetSettings = CabinetSettings {
    on: true,
    blend: 1.0,
    output_db: 0.0,
};
const OFF: CabinetSettings = CabinetSettings { on: false, ..ON };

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

fn tone(hz: f64, height: f64, frames: usize, rate: SampleRate) -> Vec<f32> {
    (0..frames)
        .map(|i| (height * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32)
        .collect()
}

/// Something like a cabinet: noise that dies away.
fn response(seed: u32, frames: usize) -> Vec<f32> {
    let mut x = noise(seed, frames);
    for (i, x) in x.iter_mut().enumerate() {
        *x *= (-6.0 * i as f32 / frames as f32).exp();
    }
    x
}

fn prepared(rate: SampleRate, channels: &[Vec<f32>]) -> CabinetIr {
    CabinetIr::new(rate, rate, channels).unwrap()
}

fn loaded(settings: CabinetSettings, ir: CabinetIr) -> Cabinet {
    let mut cab = Cabinet::new(ir.rate(), settings);
    assert!(cab.load(Box::new(ir)).is_ok());
    cab.reset();
    cab
}

fn run(cab: &mut Cabinet, left: &[f32], right: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (left.to_vec(), right.to_vec());
    cab.process(&mut l, &mut r);
    [l, r]
}

/// The definition: every sample sets off its own copy of the response.
fn by_hand(x: &[f32], ir: &[f32], level_db: f64) -> Vec<f64> {
    let height = 10.0_f64.powf(-level_db / 20.0);
    (0..x.len())
        .map(|n| {
            let copies = ir.iter().take(n + 1).enumerate();
            let sum: f64 = copies
                .map(|(i, h)| f64::from(*h) * f64::from(x[n - i]))
                .sum();
            sum * height
        })
        .collect()
}

fn furthest(a: &[f32], b: &[f64]) -> f64 {
    assert_eq!(a.len(), b.len());
    let off = a.iter().zip(b).map(|(a, b)| (f64::from(*a) - b).abs());
    db(off.fold(0.0, f64::max))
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

#[test]
fn it_is_the_response_to_every_sample_added_up_at_once() {
    let (left, right) = (noise(1, 5000), noise(2, 5000));
    // Around the ends of the first block and the others, and long.
    for frames in [1, 63, 64, 65, 128, 129, 1000, 4000] {
        let [a, b] = [3, 4].map(|seed| response(seed, frames));
        let mono = prepared(RATE, std::slice::from_ref(&a));
        let level = mono.level_db();
        let [l, r] = run(&mut loaded(ON, mono), &left, &right);
        let stereo = prepared(RATE, &[a.clone(), b.clone()]);
        assert!(stereo.is_stereo());
        let both = stereo.level_db();
        let [sl, sr] = run(&mut loaded(ON, stereo), &left, &right);
        let off = [
            furthest(&l, &by_hand(&left, &a, level)),
            furthest(&r, &by_hand(&right, &a, level)),
            furthest(&sl, &by_hand(&left, &a, both)),
            furthest(&sr, &by_hand(&right, &b, both)),
        ];
        println!("{frames} frames: {off:.0?} dBFS off");
        assert!(off.iter().all(|x| *x < -130.0), "{frames}: {off:?}");
    }
}

#[test]
fn a_click_comes_out_as_the_response_without_delay() {
    for rate in SampleRate::ALL {
        let frames = (MAX_CAB_IR_SECS * rate.as_f64()) as usize;
        let ir = response(5, frames);
        let cab = prepared(rate, std::slice::from_ref(&ir));
        assert_eq!((cab.frames(), cab.is_cut_off()), (frames, false));
        let level = cab.level_db();
        for at in [0, 63, 64, 200] {
            let mut x = vec![0.0; frames + 500];
            x[at] = 1.0;
            let mut cab = loaded(ON, cab.clone());
            assert_eq!(cab.latency_frames(), 0);
            let y = &run(&mut cab, &x, &x)[0];
            assert!(y[..at].iter().all(|x| x.abs() < 1.0e-9));
            assert!(furthest(y, &by_hand(&x, &ir, level)) < -130.0);
        }
    }
}

#[test]
fn off_at_a_blend_of_zero_or_without_a_response_it_changes_nothing() {
    let (l, r) = (noise(6, 9000), noise(7, 9000));
    let before = [l.clone(), r.clone()];
    for rate in SampleRate::ALL {
        let ir = prepared(rate, &[response(8, 3000)]);
        for settings in [OFF, CabinetSettings { blend: 0.0, ..ON }] {
            assert!(run(&mut loaded(settings, ir.clone()), &l, &r) == before);
        }
        let settings = CabinetSettings {
            output_db: 9.0,
            ..ON
        };
        assert!(run(&mut Cabinet::new(rate, settings), &l, &r) == before);
        // A cabinet that does nothing.
        let mut nothing = loaded(ON, prepared(rate, &[vec![1.0]]));
        let y = run(&mut nothing, &l, &r)[0].clone();
        let x: Vec<f64> = l.iter().map(|x| f64::from(*x)).collect();
        assert!(furthest(&y, &x) < -140.0);
    }
}

#[test]
fn a_blend_is_exactly_the_mix() {
    let x = noise(9, 9000);
    let ir = prepared(RATE, &[response(10, 3000)]);
    let all = run(&mut loaded(ON, ir.clone()), &x, &x)[0].clone();
    let settings = CabinetSettings { blend: 0.3, ..ON };
    let some = run(&mut loaded(settings, ir), &x, &x)[0].clone();
    let mix: Vec<f64> = (x.iter().zip(&all))
        .map(|(x, y)| 0.7 * f64::from(*x) + 0.3 * f64::from(*y))
        .collect();
    assert!(furthest(&some, &mix) < -130.0);
}

#[test]
fn every_cabinet_is_as_loud_as_the_sound_that_goes_in() {
    let ir = response(11, 2000);
    let quiet: Vec<f32> = ir.iter().map(|x| x * 0.01).collect();
    let (loud, quiet) = (prepared(RATE, &[ir]), prepared(RATE, &[quiet]));
    assert!((loud.level_db() - quiet.level_db() - 40.0).abs() < 1.0e-3);
    // The mean power over the octaves from 80 Hz to 5 kHz stays.
    let mut click = vec![0.0; 2000];
    click[0] = 1.0;
    for ir in [loud, quiet] {
        let y = &run(&mut loaded(ON, ir), &click, &click)[0];
        let hz = (0..500).map(|i| 80.0 * (62.5_f64).powf((f64::from(i) + 0.5) / 500.0));
        let power: f64 = hz
            .map(|hz| 10.0_f64.powf(level_at(y, hz, RATE) / 10.0))
            .sum();
        let off = 10.0 * (power / 500.0).log10();
        println!("{off:.3} dB off");
        assert!(off.abs() < 0.2);
    }
}

/// The same recording has to sound the same in a song at another rate.
#[test]
fn a_response_sounds_the_same_at_every_rate() {
    for from in SampleRate::ALL {
        // Resonances at 100 Hz and 2.5 kHz, that begin at once.
        let ir: Vec<f32> = (0..from.as_hz() / 20)
            .map(|i| {
                let t = f64::from(i) / from.as_f64();
                let low = (-60.0 * t).exp() * (TAU * 100.0 * t).cos();
                let high = (-900.0 * t).exp() * (TAU * 2500.0 * t).cos();
                (0.2 * low + high) as f32
            })
            .collect();
        let respond = |to: SampleRate| {
            let mut click = vec![0.0; to.as_hz() as usize / 5];
            click[0] = 1.0;
            let ir = CabinetIr::new(to, from, std::slice::from_ref(&ir)).unwrap();
            let y = run(&mut loaded(ON, ir), &click, &click)[0].clone();
            [40.0, 100.0, 400.0, 2500.0, 6000.0, 12_000.0, 18_000.0].map(|hz| level_at(&y, hz, to))
        };
        let want = respond(from);
        for to in SampleRate::ALL {
            let got = respond(to);
            let off = (got.iter().zip(&want)).fold(0.0_f64, |p, (a, b)| p.max((a - b).abs()));
            println!("{from:?} in {to:?}: within {off:.4} dB");
            assert!(off < 0.05, "{from:?} in {to:?}: {off}");
        }
    }
}

#[test]
fn what_is_no_cabinet_is_refused_and_what_is_too_long_fades_out() {
    let new = |channels: &[Vec<f32>]| CabinetIr::new(RATE, RATE, channels);
    assert!(matches!(new(&[]), Err(CabinetError::Channels(0))));
    let four = vec![vec![1.0]; 4];
    assert!(matches!(new(&four), Err(CabinetError::Channels(4))));
    for silent in [vec![], vec![0.0; 500], vec![1.0e-9; 500]] {
        assert!(matches!(new(&[silent]), Err(CabinetError::Silent)));
    }
    for damaged in [
        &[vec![1.0, f32::NAN]][..],
        &[vec![1.0, f32::INFINITY]],
        &[vec![1.0], vec![1.0, 0.5]],
    ] {
        assert!(matches!(new(damaged), Err(CabinetError::Damaged)));
    }

    let long = new(&[vec![1.0; 30_000]]).unwrap();
    assert!(long.is_cut_off());
    assert_eq!(long.frames(), 9600);
    let mut click = vec![0.0; 12_000];
    click[0] = 1.0;
    let y = run(&mut loaded(ON, long), &click, &click)[0].clone();
    assert!((y[9110] / y[0] - 1.0).abs() < 1.0e-3);
    assert!((y[9359] / y[0] - 0.5).abs() < 0.01);
    assert!(y[9599..].iter().all(|x| x.abs() < 1.0e-4 * y[0]));

    let mut late = vec![0.0; 200];
    late.push(-1.0);
    assert_eq!(new(&[late]).unwrap().peak_frame(), 200);
}

#[test]
fn the_sides_do_not_touch_each_other() {
    let x = noise(12, 9600);
    let silence = vec![0.0; x.len()];
    let ir = prepared(RATE, &[response(13, 3000)]);
    let [l, r] = run(&mut loaded(ON, ir.clone()), &x, &silence);
    assert!(r == silence);
    let [both, other] = run(&mut loaded(ON, ir), &x, &x);
    assert!(l == both && both == other);
}

/// Changes everything there is to change, every 1537 frames.
fn automated(x: &[f32], block: usize) -> Vec<f32> {
    // Three resonances, with very different effects on a low tone.
    let mut waiting: Vec<Box<CabinetIr>> = [90.0, 300.0, 1000.0]
        .map(|hz| {
            let ir: Vec<f32> = (0..4000)
                .map(|i| {
                    let t = f64::from(i) / 48_000.0;
                    ((-80.0 * t).exp() * (TAU * hz * t).cos()) as f32
                })
                .collect();
            Box::new(prepared(RATE, &[ir]))
        })
        .into();
    let mut cab = Cabinet::new(RATE, ON);
    let mut out = Vec::new();
    for (i, part) in x.chunks(1537).enumerate() {
        cab.set(CabinetSettings {
            on: i % 5 != 4,
            blend: [1.0, 0.3, 0.0, 0.8][i % 4],
            output_db: [0.0, 12.0, -12.0][i / 2 % 3],
        });
        assert!(cab.load(waiting.remove(0)).is_ok(), "part {i}");
        for part in part.chunks(block) {
            out.extend(run(&mut cab, part, part)[0].iter());
        }
        waiting.extend(cab.take_retired());
    }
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
    let x = tone(200.0, 0.25, 96_000, RATE);
    let whole = automated(&x, 1537);
    for block in [1, 32, 64, 500] {
        assert!(automated(&x, block) == whole, "blocks of {block}");
    }
    let changing = above_8k(whole);
    println!("above 8 kHz: {changing:.1} dBFS while changing");
    assert!(changing < -70.0);
}

#[test]
fn the_next_cabinet_sounds_at_once_with_all_that_went_before() {
    let [a, b] = [14, 15].map(|seed| prepared(RATE, &[response(seed, 5000)]));
    let x = noise(16, 20_000);
    let want = run(&mut loaded(ON, b.clone()), &x, &x)[0].clone();
    // In the middle of a block.
    let mut cab = loaded(ON, a.clone());
    let mut got = run(&mut cab, &x[..7001], &x[..7001])[0].clone();
    assert!(cab.load(Box::new(b)).is_ok());
    assert!(cab.take_retired().is_none());
    got.extend(run(&mut cab, &x[7001..], &x[7001..])[0].iter());
    assert!(got[7001 + 961..] == want[7001 + 961..]);
    let old = cab.take_retired().unwrap();
    assert_eq!(old.level_db(), a.level_db());
}

#[test]
fn a_cabinet_that_cannot_be_taken_yet_comes_back() {
    let ir = |seed| Box::new(prepared(RATE, &[response(seed, 500)]));
    let x = noise(17, 9600);
    let mut cab = loaded(ON, *ir(18));
    let wrong = prepared(SampleRate::Hz44100, &[response(18, 500)]);
    assert!(cab.load(Box::new(wrong)).is_err());

    assert!(cab.load(ir(19)).is_ok());
    assert!(cab.load(ir(20)).is_err(), "one is on its way");
    run(&mut cab, &x, &x);
    assert!(cab.load(ir(20)).is_err(), "nobody took the old one");
    assert!(cab.take_retired().is_some());
    assert!(cab.load(ir(20)).is_ok());

    // It falls silent before the next one has arrived.
    run(&mut cab, &x, &x);
    assert!(cab.take_retired().is_some());
    cab.set(OFF);
    // Switching off takes about 50 ms, and changing cabinets 20.
    run(&mut cab, &x[..1920], &x[..1920]);
    assert!(cab.load(ir(22)).is_ok());
    run(&mut cab, &x, &x);
    assert!(cab.take_retired().is_some());
    assert!(cab.load(ir(21)).is_ok());
    assert!(cab.take_retired().is_some());
    cab.set(ON);
    run(&mut cab, &x, &x);
    let want = run(&mut loaded(ON, *ir(21)), &x, &x);
    assert!(run(&mut cab, &[0.0; 4800], &[0.0; 4800])[0][600] == 0.0);
    let got = run(&mut cab, &x, &x);
    // Blocks begin elsewhere now, which only rounds differently.
    let want = want[0].iter().map(|x| f64::from(*x)).collect::<Vec<_>>();
    assert!(furthest(&got[0], &want) < -130.0);
}

#[test]
fn reset_starts_afresh() {
    let [a, b] = [22, 23].map(|seed| prepared(RATE, &[response(seed, 3000)]));
    let x = noise(24, 5000);
    let mut cab = loaded(ON, a);
    run(&mut cab, &x, &x);
    let half = CabinetSettings { blend: 0.5, ..ON };
    cab.set(half);
    assert!(cab.load(Box::new(b.clone())).is_ok());
    cab.reset();
    assert!(run(&mut cab, &x, &x) == run(&mut loaded(half, b), &x, &x));
}

#[test]
fn it_survives_anything() {
    let ir = prepared(RATE, &[response(25, 3000)]);
    let settings = CabinetSettings {
        on: true,
        blend: f64::INFINITY,
        output_db: f64::NAN,
    };
    let mut cab = loaded(settings, ir.clone());
    assert_eq!(cab.settings().blend, CAB_BLEND[1]);
    assert_eq!(cab.settings().output_db, 0.0);
    cab.set(CabinetSettings {
        output_db: 99.0,
        ..ON
    });
    assert_eq!(cab.settings().output_db, CAB_OUTPUT_DB[1]);
    let bad = [f32::NAN, f32::INFINITY, f32::MAX, f32::MIN, 1.0e-40, 0.0];
    let [l, r] = run(&mut cab, &bad, &bad);
    assert!(l.iter().chain(&r).all(|x| x.is_finite()));
    cab.set(ON);
    let rest = [0.0; 64 * 300 - 6];
    let [l, _] = run(&mut cab, &rest, &rest);
    assert!(l.iter().all(|x| x.is_finite()));
    // Silence is silence again, and it works on as if nothing had happened.
    assert!(l[14_000..].iter().all(|x| *x == 0.0));
    let x = noise(26, 9600);
    assert!(run(&mut cab, &x, &x) == run(&mut loaded(ON, ir), &x, &x));
}

/// `cargo test --release -p tonewood-dsp --test cabinet -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn time_per_second_of_audio() {
    for rate in [SampleRate::Hz48000, SampleRate::Hz96000] {
        for ms in [20, 50, 200] {
            for settings in [ON, OFF] {
                let start = std::time::Instant::now();
                let ir = prepared(rate, &[response(27, rate.as_hz() as usize * ms / 1000)]);
                let ready = start.elapsed().as_secs_f64() * 1000.0;
                let mut cab = loaded(settings, ir);
                let x = noise(28, 10 * rate.as_hz() as usize);
                let mut audio = [x.clone(), x];
                let start = std::time::Instant::now();
                let [l, r] = &mut audio;
                cab.process(l, r);
                let share = start.elapsed().as_secs_f64() * 10.0;
                println!(
                    "{rate:?}, {ms} ms, on: {}: {share:.2}% of one core, ready in {ready:.0} ms",
                    settings.on
                );
            }
        }
    }
}
