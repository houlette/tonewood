//! Guitar and bass amps as their users hear them.

use std::f64::consts::TAU;

use tonewood_dsp::{
    Amp, AmpKind, AmpSettings, Band, BandKind, ParametricEq, SampleRate, AMP_GAIN, AMP_TONE_DB,
};

const RATE: SampleRate = SampleRate::Hz48000;
const LATE: usize = 31;

fn amp(kind: AmpKind, gain: f64) -> AmpSettings {
    AmpSettings {
        kind,
        gain,
        ..AmpSettings::default()
    }
}

fn level(db: f64) -> f64 {
    10.0_f64.powf(db / 20.0)
}

fn db(level: f64) -> f64 {
    20.0 * level.max(1.0e-12).log10()
}

fn tone(hz: f64, level_db: f64, frames: usize, rate: SampleRate) -> Vec<f32> {
    (0..frames)
        .map(|i| (level(level_db) * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32)
        .collect()
}

fn run(amp: &mut Amp, left: &[f32], right: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (left.to_vec(), right.to_vec());
    amp.process(&mut l, &mut r);
    [l, r]
}

fn mono(rate: SampleRate, settings: AmpSettings, x: &[f32]) -> Vec<f32> {
    let [l, r] = run(&mut Amp::new(rate, settings), x, x);
    assert!(l == r);
    l
}

/// A tenth of a second of a tone, after four to settle. Whole waves of every
/// multiple of 10 Hz fit in it.
fn steady(rate: SampleRate, settings: AmpSettings, hz: f64, level_db: f64) -> Vec<f32> {
    let tenth = rate.as_hz() as usize / 10;
    let x = tone(hz, level_db, 5 * tenth, rate);
    mono(rate, settings, &x)[4 * tenth..].to_vec()
}

fn height(x: &[f32], hz: f64, rate: SampleRate) -> f64 {
    let mut sums = [0.0; 2];
    for (i, &x) in x.iter().enumerate() {
        let (sin, cos) = (TAU * hz * i as f64 / rate.as_f64()).sin_cos();
        sums[0] += f64::from(x) * sin;
        sums[1] += f64::from(x) * cos;
    }
    2.0 * sums[0].hypot(sums[1]) / x.len() as f64
}

/// Everything but the tone itself, as a share of it.
fn distortion(x: &[f32], hz: f64, rate: SampleRate) -> f64 {
    let all = x.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>() / x.len() as f64;
    let tone = height(x, hz, rate).powi(2) / 2.0;
    ((all - tone).max(0.0) / tone).sqrt()
}

/// How loud an amp makes a sound too quiet to be bent, worked out on paper:
/// stages, their gain, low cut, coupling, high cut, then where the tone
/// controls are and by how much they are off when set to 0.
fn on_paper(settings: AmpSettings, hz: f64) -> f64 {
    type Row = (f64, [f64; 2], [f64; 3], [f64; 3], [f64; 3]);
    let (stages, range, [cut, coupling, high], at, own): Row = match settings.kind {
        AmpKind::Clean => (
            1.0,
            [0.0, 24.0],
            [60.0, 20.0, 10_000.0],
            [160.0, 500.0, 2500.0],
            [2.0, -5.0, 3.0],
        ),
        AmpKind::Crunch => (
            2.0,
            [12.0, 40.0],
            [110.0, 30.0, 7000.0],
            [160.0, 700.0, 2200.0],
            [0.0, 3.0, 1.0],
        ),
        AmpKind::Lead => (
            3.0,
            [30.0, 60.0],
            [180.0, 40.0, 6000.0],
            [140.0, 800.0, 2200.0],
            [3.0, 2.0, 1.0],
        ),
        AmpKind::Bass => (
            2.0,
            [0.0, 30.0],
            [20.0, 8.0, 5000.0],
            [90.0, 450.0, 1800.0],
            [2.0, -2.0, 1.0],
        ),
    };
    let low_pass = |corner: f64| 1.0 / (1.0 + (hz / corner).powi(2)).sqrt();
    let low_cut = |corner: f64| 1.0 / (1.0 + (corner / hz).powi(2)).sqrt();
    let [bass, mid, treble] = [
        own[0] + settings.bass_db,
        own[1] + settings.mid_db,
        own[2] + settings.treble_db,
    ]
    .map(level);
    let shelf = |a: f64, b: f64| ((1.0 + a * a) / (1.0 + b * b)).sqrt();
    let (b, t) = (hz / at[0], hz / at[2]);
    // (g + jb) / (1 + jb), and (1 + jgt) / (1 + jt).
    let bass = bass * shelf(b / bass, b);
    let treble = shelf(treble * t, t);
    let m = 1.6 * hz / at[1] / (1.0 - (hz / at[1]).powi(2));
    let mid = shelf(mid * m, m);
    let gain = range[0] + (range[1] - range[0]) * settings.gain / 10.0;
    db(low_cut(cut) * low_cut(coupling).powf(stages) * low_pass(high).powf(stages))
        + db(bass * mid * treble * low_cut(8.0))
        + gain
        // The last stage drives by 6 dB and gives 0.5.
        + 6.0
        + db(0.5)
        + settings.output_db
}

#[test]
fn quiet_sounds_follow_the_curves() {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for kind in AmpKind::ALL {
            for [bass_db, mid_db, treble_db] in [[0.0; 3], [12.0, -12.0, 6.0], [-12.0, 9.0, -12.0]]
            {
                let settings = AmpSettings {
                    bass_db,
                    mid_db,
                    treble_db,
                    output_db: 3.0,
                    ..amp(kind, 5.0)
                };
                for hz in [40.0, 80.0, 160.0, 400.0, 900.0, 2000.0, 5000.0, 10_000.0] {
                    let got = db(height(&steady(rate, settings, hz, -100.0), hz, rate)) + 100.0;
                    let want = on_paper(settings, hz);
                    let off = (got - want).abs();
                    worst = worst.max(off);
                    // Digital filters part from those on paper up high.
                    assert!(
                        off < if hz > 5000.0 { 0.6 } else { 0.15 },
                        "{rate:?} {kind:?} {hz} Hz: {got:.2}, not {want:.2}"
                    );
                }
            }
        }
    }
    println!("within {worst:.3} dB");
}

#[test]
fn more_gain_is_more_overdrive_and_none_is_too_loud() {
    for kind in AmpKind::ALL {
        for level_db in [-24.0, -12.0] {
            let mut line = String::new();
            let mut last = 0.0;
            for gain in [0.0, 2.5, 5.0, 7.5, 10.0] {
                let y = steady(RATE, amp(kind, gain), 200.0, level_db);
                let share = distortion(&y, 200.0, RATE);
                let peak = y.iter().fold(0.0_f32, |p, x| p.max(x.abs()));
                line += &format!(
                    "  {:.1}% {:.1} dB",
                    100.0 * share,
                    db(height(&y, 200.0, RATE))
                );
                assert!(share > 0.9 * last, "{kind:?} {gain}: {share}");
                assert!(peak < 0.75, "{kind:?} {gain}: {peak}");
                last = share;
            }
            println!("{kind:?} at {level_db}:{line}");
        }
    }
    let share = |kind, gain| distortion(&steady(RATE, amp(kind, gain), 200.0, -18.0), 200.0, RATE);
    assert!(share(AmpKind::Clean, 0.0) < 0.02);
    assert!(share(AmpKind::Clean, 4.0) < share(AmpKind::Crunch, 4.0));
    assert!(share(AmpKind::Lead, 0.0) > share(AmpKind::Clean, 10.0));
}

/// The same amp at every sample rate.
#[test]
fn harmonics_do_not_depend_on_the_sample_rate() {
    let mut worst = 0.0_f64;
    for kind in AmpKind::ALL {
        for gain in [3.0, 8.0] {
            let harmonics = SampleRate::ALL.map(|rate| {
                let y = steady(rate, amp(kind, gain), 200.0, -15.0);
                [1.0, 2.0, 3.0, 4.0, 5.0, 9.0, 15.0].map(|n| db(height(&y, n * 200.0, rate)))
            });
            for other in &harmonics[1..] {
                for (a, b) in harmonics[0].iter().zip(other) {
                    if *a > -70.0 {
                        worst = worst.max((a - b).abs());
                    }
                }
            }
        }
    }
    println!("within {worst:.3} dB");
    assert!(worst < 0.2);
}

/// Everything in it that is neither the tone nor one of its harmonics, below
/// 18 kHz.
fn wrong_notes(y: &[f32], hz: f64, rate: SampleRate) -> f64 {
    (1..180)
        .map(|k| f64::from(k) * 100.0)
        .filter(|f| f % hz != 0.0)
        .map(|f| height(y, f, rate))
        .fold(0.0, f64::max)
}

#[test]
fn there_are_hardly_any_wrong_notes() {
    for rate in SampleRate::ALL {
        for kind in AmpKind::ALL {
            for gain in [5.0, 10.0] {
                let mut line = String::new();
                // About the highest note of a guitar, then overtones. None of
                // them divides a sample rate, or wrong notes would hide
                // behind the harmonics.
                for (hz, limit) in [(1100.0, -90.0), (1900.0, -80.0), (4700.0, -80.0)] {
                    let y = steady(rate, amp(kind, gain), hz, -12.0);
                    let below = db(wrong_notes(&y, hz, rate)) - db(height(&y, hz, rate));
                    line += &format!(" {below:.0}");
                    assert!(below < limit, "{rate:?} {kind:?} {gain} {hz}: {below}");
                }
                println!("{rate:?} {kind:?} gain {gain}:{line} dB");
            }
        }
    }
}

#[test]
fn off_it_changes_nothing() {
    for rate in SampleRate::ALL {
        let x = tone(180.0, 0.0, 9000, rate);
        for kind in AmpKind::ALL {
            let settings = AmpSettings {
                on: false,
                output_db: 9.0,
                ..amp(kind, 8.0)
            };
            assert_eq!(Amp::new(rate, settings).latency_frames(), LATE);
            let y = mono(rate, settings, &x);
            assert!(y[..LATE].iter().all(|x| *x == 0.0));
            assert!(y[LATE..] == x[..x.len() - LATE]);
        }
    }
}

/// An amp comes out as late as it says: a click is highest there, but for what
/// its own filters smear.
#[test]
fn it_is_as_late_as_it_says() {
    for rate in SampleRate::ALL {
        for kind in AmpKind::ALL {
            let mut x = vec![0.0; 1000];
            x[100] = 1.0e-4;
            let y = mono(rate, amp(kind, 0.0), &x);
            let (at, _) = y
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
                .unwrap();
            let after = at as f64 - (100 + LATE) as f64;
            println!("{rate:?} {kind:?}: {after} frames after");
            assert!((0.0..=0.0001 * rate.as_f64()).contains(&after));
        }
    }
}

#[test]
fn there_is_no_offset() {
    for kind in AmpKind::ALL {
        let y = steady(RATE, amp(kind, 8.0), 100.0, -6.0);
        let mean = y.iter().map(|&x| f64::from(x)).sum::<f64>() / y.len() as f64;
        println!("{kind:?}: offset {:.0} dBFS", db(mean.abs()));
        assert!(db(mean.abs()) < -70.0);
    }
}

#[test]
fn the_sides_do_not_touch_each_other() {
    let x = tone(300.0, -3.0, 9600, RATE);
    let silence = vec![0.0; x.len()];
    for kind in AmpKind::ALL {
        let [l, r] = run(&mut Amp::new(RATE, amp(kind, 10.0)), &x, &silence);
        assert!(r == silence);
        assert!(l == mono(RATE, amp(kind, 10.0), &x));
    }
}

/// Changes everything there is to change, every 1537 frames.
fn automated(x: &[f32], block: usize) -> Vec<f32> {
    let mut amp = Amp::new(RATE, AmpSettings::default());
    let mut out = Vec::new();
    for (i, part) in x.chunks(1537).enumerate() {
        amp.set(AmpSettings {
            on: i % 5 != 4,
            kind: AmpKind::ALL[i / 2 % 4],
            gain: [10.0, 0.0, 6.0][i % 3],
            bass_db: [12.0, -12.0][i % 2],
            mid_db: [0.0, 12.0, -12.0][i % 3],
            treble_db: [-12.0, 12.0, 0.0][i / 2 % 3],
            output_db: [0.0, 6.0, -12.0][i / 2 % 3],
        });
        for part in part.chunks(block) {
            out.extend(run(&mut amp, part, part)[0].iter());
        }
    }
    out
}

fn above(mut x: Vec<f32>, hz: f64) -> f64 {
    let mut eq = ParametricEq::new(RATE);
    eq.set_band(0, Band::new(BandKind::LowCut { slope: 96 }, hz, 0.0, 0.707));
    eq.reset();
    let mut other = x.clone();
    eq.process(&mut x, &mut other);
    db(x[2400..]
        .iter()
        .fold(0.0_f64, |p, x| p.max(f64::from(x.abs()))))
}

#[test]
fn changes_do_not_depend_on_the_block_size() {
    let x = tone(200.0, -12.0, 96_000, RATE);
    let whole = automated(&x, 1537);
    for block in [1, 64, 500] {
        assert!(automated(&x, block) == whole, "blocks of {block}");
    }
}

/// With a sound too quiet to be bent there are no harmonics to hide a click.
#[test]
fn changes_do_not_click() {
    let x = tone(100.0, -100.0, 96_000, RATE);
    let y = automated(&x, 64);
    let peak = db(y.iter().fold(0.0_f64, |p, x| p.max(f64::from(x.abs()))));
    let click = above(y, 8000.0);
    println!("peak {peak:.1} dBFS, above 8 kHz {click:.1}");
    assert!(click < peak - 70.0);
}

#[test]
fn switching_does_not_bump() {
    let x = tone(200.0, -12.0, 9600, RATE);
    let peak = |x: &[f32]| x.iter().fold(0.0_f32, |p, x| p.max(x.abs()));
    let mut now = amp(AmpKind::Clean, 5.0);
    let mut unit = Amp::new(RATE, now);
    let mut before = peak(&run(&mut unit, &x, &x)[0][4800..]);
    for kind in [1, 3, 2, 0, 2, 1, 0, 3].map(|i| AmpKind::ALL[i]) {
        for on in [true, false, true] {
            now = AmpSettings {
                on,
                ..amp(kind, 5.0)
            };
            unit.set(now);
            let y = &run(&mut unit, &x, &x)[0];
            let (most, after) = (peak(y), peak(&y[4800..]));
            println!("{kind:?} {on}: {before:.3} to {after:.3}, at most {most:.3}");
            assert!(most < before.max(after) * 1.25);
            before = after;
        }
    }
    // And it ends up as if it had always been like this.
    let y = &run(&mut unit, &x, &x)[0][4800..];
    let want = &mono(RATE, now, &[&x[..], &x[..]].concat())[14_400..];
    let off = y
        .iter()
        .zip(want)
        .fold(0.0_f32, |p, (a, b)| p.max((a - b).abs()));
    assert!(off < 1.0e-4, "{off}");
}

#[test]
fn reset_starts_afresh() {
    let x = tone(180.0, -6.0, 20_000, RATE);
    let mut unit = Amp::new(RATE, amp(AmpKind::Lead, 7.0));
    run(&mut unit, &x, &x);
    unit.set(amp(AmpKind::Bass, 3.0));
    unit.reset();
    assert!(run(&mut unit, &x, &x)[0] == mono(RATE, amp(AmpKind::Bass, 3.0), &x));
}

#[test]
fn it_survives_anything() {
    for kind in AmpKind::ALL {
        let mut unit = Amp::new(
            RATE,
            AmpSettings {
                gain: f64::INFINITY,
                bass_db: 99.0,
                mid_db: f64::NEG_INFINITY,
                treble_db: f64::NAN,
                output_db: f64::NAN,
                ..amp(kind, 0.0)
            },
        );
        let got = unit.settings();
        assert_eq!(got.gain, AMP_GAIN[1]);
        assert_eq!([got.bass_db, got.mid_db], [AMP_TONE_DB[1], AMP_TONE_DB[0]]);
        assert_eq!([got.treble_db, got.output_db], [0.0; 2]);
        let bad = [f32::NAN, f32::INFINITY, f32::MAX, f32::MIN, 1.0e-40, 0.0];
        let [l, r] = run(&mut unit, &bad, &bad);
        assert!(l.iter().chain(&r).all(|x| x.is_finite()));
        unit.set(amp(kind, 5.0));
        let rest = [0.0; 32 * 6000 - 6];
        let [l, _] = run(&mut unit, &rest, &rest);
        assert!(l.iter().all(|x| x.is_finite()));
        // Silence is silence again, and it works on as if nothing had happened.
        assert!(l[150_000..].iter().all(|x| *x == 0.0));
        let x = tone(180.0, -10.0, 9600, RATE);
        assert!(run(&mut unit, &x, &x)[0] == mono(RATE, amp(kind, 5.0), &x));
    }
}

/// `cargo test --release -p tonewood-dsp --test amp -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn time_per_second_of_audio() {
    for rate in [SampleRate::Hz48000, SampleRate::Hz96000] {
        for kind in AmpKind::ALL {
            for on in [true, false] {
                let x = tone(180.0, -6.0, 10 * rate.as_hz() as usize, rate);
                let mut audio = [x.clone(), x];
                let mut unit = Amp::new(
                    rate,
                    AmpSettings {
                        on,
                        ..amp(kind, 5.0)
                    },
                );
                let start = std::time::Instant::now();
                let [l, r] = &mut audio;
                unit.process(l, r);
                let share = start.elapsed().as_secs_f64() * 10.0;
                println!("{rate:?} {kind:?}, on: {on}: {share:.2}% of one core");
            }
        }
    }
}
