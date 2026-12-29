//! Tape and tube saturation as its users hear it.

use std::f64::consts::TAU;

use tonewood_dsp::{
    Band, BandKind, ParametricEq, SampleRate, Saturation, Saturator, Warmth, SAT_BLEND,
    SAT_DRIVE_DB,
};

const RATE: SampleRate = SampleRate::Hz48000;
const TAPE: Saturation = Saturation {
    on: true,
    character: Warmth::Tape,
    drive_db: 12.0,
    blend: 1.0,
    output_db: 0.0,
};
const TUBE: Saturation = Saturation {
    character: Warmth::Tube,
    ..TAPE
};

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

fn run(sat: &mut Saturator, left: &[f32], right: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (left.to_vec(), right.to_vec());
    sat.process(&mut l, &mut r);
    [l, r]
}

fn mono(rate: SampleRate, settings: Saturation, x: &[f32]) -> Vec<f32> {
    let [l, r] = run(&mut Saturator::new(rate, settings), x, x);
    assert!(l == r);
    l
}

/// A tenth of a second of a tone, after four to settle. Whole waves of every
/// multiple of 10 Hz fit in it.
fn steady(rate: SampleRate, settings: Saturation, hz: f64, level_db: f64) -> Vec<f32> {
    let tenth = rate.as_hz() as usize / 10;
    let x = tone(hz, level_db, 5 * tenth, rate);
    mono(rate, settings, &x)[4 * tenth..].to_vec()
}

/// Sine and cosine part of what is at `hz` in whole waves of it.
fn part(x: &[f32], hz: f64, rate: SampleRate) -> [f64; 2] {
    let mut sums = [0.0; 2];
    for (i, &x) in x.iter().enumerate() {
        let (sin, cos) = (TAU * hz * i as f64 / rate.as_f64()).sin_cos();
        sums[0] += f64::from(x) * sin;
        sums[1] += f64::from(x) * cos;
    }
    sums.map(|s| 2.0 * s / x.len() as f64)
}

fn height(x: &[f32], hz: f64, rate: SampleRate) -> f64 {
    let [s, c] = part(x, hz, rate);
    s.hypot(c)
}

/// What the curve itself makes of a tone, worked out on paper: the levels of
/// its first harmonics. A digital filter reaches half the sample rate where one
/// on paper would reach infinity, so tape's highs differ a little by rate.
fn on_paper(rate: SampleRate, settings: Saturation, hz: f64, level_db: f64) -> [f64; 5] {
    let stretched = |hz: f64| (std::f64::consts::PI * hz / rate.as_f64()).tan();
    let above = |hz: f64, corner: f64| 1.0 + (stretched(hz) / stretched(corner)).powi(2);
    let shelf = |hz: f64| match settings.character {
        Warmth::Tape => (above(hz, 3180.0) / above(hz, 9540.0)).sqrt(),
        Warmth::Tube => 1.0,
    };
    let drive = level(settings.drive_db);
    let steps = 4096;
    std::array::from_fn(|n| {
        let n = (n + 1) as f64;
        let mut sums = [0.0; 2];
        for i in 0..steps {
            let angle = TAU * f64::from(i) / f64::from(steps);
            let t = (drive * shelf(hz) * level(level_db) * angle.sin()).tanh();
            let y = match settings.character {
                Warmth::Tape => t,
                Warmth::Tube => t / (1.0 + 0.2 * t),
            };
            sums[0] += y * (n * angle).sin();
            sums[1] += y * (n * angle).cos();
        }
        2.0 * sums[0].hypot(sums[1]) / f64::from(steps) / drive / shelf(n * hz)
    })
}

#[test]
fn harmonics_are_those_of_the_curve() {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for settings in [TAPE, TUBE] {
            for hz in [100.0, 1000.0, 3000.0] {
                for level_db in [-30.0, -18.0, -6.0] {
                    let y = steady(rate, settings, hz, level_db);
                    let want = on_paper(rate, settings, hz, level_db);
                    for (n, want) in want.iter().enumerate() {
                        let got = height(&y, hz * (n + 1) as f64, rate);
                        let what = format!(
                            "{rate:?} {:?} {hz} Hz at {level_db}: harmonic {} at {:.2}, not {:.2}",
                            settings.character,
                            n + 1,
                            db(got),
                            db(*want)
                        );
                        if db(*want) > -100.0 {
                            let off = (db(got) - db(*want)).abs();
                            worst = worst.max(off);
                            assert!(off < 0.05, "{what}");
                        } else {
                            assert!(db(got) < -99.0, "{what}");
                        }
                    }
                }
            }
        }
    }
    println!("harmonics within {worst:.3} dB");
}

/// Everything in it that is neither the tone nor one of its harmonics, below
/// 18 kHz.
fn wrong_notes(y: &[f32], hz: f64, rate: SampleRate) -> f64 {
    // The tone is at a multiple of 100 Hz, and so are all of its wrong notes.
    (1..180)
        .map(|k| f64::from(k) * 100.0)
        .filter(|f| f % hz != 0.0)
        .map(|f| height(y, f, rate))
        .fold(0.0, f64::max)
}

#[test]
fn there_are_no_wrong_notes() {
    for rate in SampleRate::ALL {
        for character in Warmth::ALL {
            for (drive_db, limit) in [(6.0, -90.0), (12.0, -90.0), (24.0, -40.0)] {
                let settings = Saturation {
                    character,
                    drive_db,
                    ..TAPE
                };
                let mut line = String::new();
                for hz in [1100.0, 4700.0, 7900.0] {
                    let y = steady(rate, settings, hz, -6.0);
                    let below = db(wrong_notes(&y, hz, rate)) - db(height(&y, hz, rate));
                    line += &format!(" {below:.0}");
                    assert!(below < limit, "{rate:?} {settings:?} {hz}: {below}");
                }
                println!("{rate:?} {character:?} drive {drive_db}:{line} dB");
            }
        }
    }
}

#[test]
fn off_or_at_a_blend_of_zero_it_changes_nothing() {
    for rate in SampleRate::ALL {
        let x = tone(180.0, 0.0, 9000, rate);
        for settings in [
            Saturation { on: false, ..TAPE },
            Saturation {
                on: false,
                output_db: 9.0,
                ..TUBE
            },
            Saturation { blend: 0.0, ..TAPE },
        ] {
            let late = Saturator::new(rate, settings).latency_frames();
            let y = mono(rate, settings, &x);
            assert!(y[..late].iter().all(|x| *x == 0.0));
            assert!(y[late..] == x[..x.len() - late]);
        }
    }
}

#[test]
fn quiet_sounds_stay_as_they_are() {
    for (settings, limit) in [(TAPE, -160.0), (TUBE, -130.0)] {
        let x = tone(1000.0, -70.0, 48_000, RATE);
        let y = mono(RATE, settings, &x);
        let off = y[31..]
            .iter()
            .zip(&x)
            .fold(0.0_f32, |p, (y, x)| p.max((y - x).abs()));
        let off = db(f64::from(off));
        println!("{:?}: {off:.0} dBFS", settings.character);
        assert!(off < limit, "{off}");
    }
}

/// A blend that is not exactly in time would hollow out the highs.
#[test]
fn a_blend_is_exactly_the_mix_and_in_time() {
    for rate in SampleRate::ALL {
        for settings in [TAPE, TUBE] {
            let x = tone(1000.0, -6.0, 48_000, rate);
            let wet = mono(rate, settings, &x);
            let half = mono(
                rate,
                Saturation {
                    blend: 0.5,
                    ..settings
                },
                &x,
            );
            let off = (31..x.len()).fold(0.0_f64, |p, i| {
                let mix = 0.5 * (f64::from(x[i - 31]) + f64::from(wet[i]));
                p.max((f64::from(half[i]) - mix).abs())
            });
            assert!(db(off) < -130.0, "{}", db(off));

            for hz in [100.0, 1000.0, 10_000.0] {
                let y = steady(rate, settings, hz, 0.0);
                let dry = steady(
                    rate,
                    Saturation {
                        on: false,
                        ..settings
                    },
                    hz,
                    0.0,
                );
                let angle = |x: &[f32]| {
                    let [s, c] = part(x, hz, rate);
                    c.atan2(s)
                };
                let turned = (angle(&y) - angle(&dry)).to_degrees();
                println!(
                    "{rate:?} {:?} {hz} Hz: turned by {turned:.3} degrees",
                    settings.character
                );
                assert!(turned.abs() < 1.0, "{hz} Hz: {turned}");
            }
        }
    }
}

#[test]
fn tape_softens_loud_highs_and_tube_treats_all_alike() {
    let down = |settings, hz| -6.0 - db(height(&steady(RATE, settings, hz, -6.0), hz, RATE));
    let [tape_low, tape_high] = [200.0, 10_000.0].map(|hz| down(TAPE, hz));
    let [tube_low, tube_high] = [200.0, 10_000.0].map(|hz| down(TUBE, hz));
    println!("tape -{tape_low:.1}, -{tape_high:.1} dB; tube -{tube_low:.1}, -{tube_high:.1} dB");
    assert!(tape_high > tape_low + 4.0);
    assert!((tube_high - tube_low).abs() < 0.1);
}

#[test]
fn tube_leaves_no_offset() {
    for hz in [40.0, 1000.0] {
        let y = steady(
            RATE,
            Saturation {
                drive_db: 24.0,
                ..TUBE
            },
            hz,
            0.0,
        );
        let mean = y.iter().map(|&x| f64::from(x)).sum::<f64>() / y.len() as f64;
        println!("{hz} Hz: offset {:.0} dBFS", db(mean.abs()));
        assert!(db(mean.abs()) < -70.0);
    }
}

#[test]
fn the_sides_do_not_touch_each_other() {
    let x = tone(300.0, -3.0, 9600, RATE);
    let silence = vec![0.0; x.len()];
    for settings in [TAPE, TUBE] {
        let [l, r] = run(&mut Saturator::new(RATE, settings), &x, &silence);
        assert!(r == silence);
        assert!(l == mono(RATE, settings, &x));
    }
}

/// Changes everything there is to change, every 1537 frames.
fn automated(x: &[f32], block: usize) -> Vec<f32> {
    let mut sat = Saturator::new(RATE, Saturation::default());
    let mut out = Vec::new();
    for (i, part) in x.chunks(1537).enumerate() {
        sat.set(Saturation {
            on: i % 5 != 4,
            character: Warmth::ALL[i / 2 % 2],
            drive_db: [24.0, 0.0, 12.0][i % 3],
            blend: [1.0, 0.3, 0.0, 0.8][i % 4],
            output_db: [0.0, 12.0, -12.0][i / 2 % 3],
        });
        for part in part.chunks(block) {
            out.extend(run(&mut sat, part, part)[0].iter());
        }
    }
    out
}

fn high_passed(mut x: Vec<f32>, hz: f64) -> Vec<f32> {
    let mut eq = ParametricEq::new(RATE);
    eq.set_band(0, Band::new(BandKind::LowCut { slope: 96 }, hz, 0.0, 0.707));
    eq.reset();
    let mut other = x.clone();
    eq.process(&mut x, &mut other);
    x
}

#[test]
fn changes_do_not_depend_on_the_block_size_and_do_not_click() {
    let x = tone(200.0, -12.0, 96_000, RATE);
    let whole = automated(&x, 1537);
    for block in [1, 64, 500] {
        assert!(automated(&x, block) == whole, "blocks of {block}");
    }
    let above_8k = |y: Vec<f32>| {
        let peak = high_passed(y, 8000.0)[2400..]
            .iter()
            .fold(0.0_f32, |p, x| p.max(x.abs()));
        db(f64::from(peak))
    };
    // Its own harmonics are up there too, the most at the highest drive.
    let still = Warmth::ALL.map(|character| {
        let settings = Saturation {
            character,
            drive_db: 24.0,
            output_db: 12.0,
            ..TAPE
        };
        above_8k(mono(RATE, settings, &x))
    });
    let changing = above_8k(whole);
    println!("above 8 kHz: {still:.1?} dBFS at the highest settings, {changing:.1} changing");
    assert!(changing < -60.0);
}

#[test]
fn switching_does_not_bump() {
    let x = tone(1000.0, 0.0, 9600, RATE);
    let peak = |x: &[f32]| x.iter().fold(0.0_f32, |p, x| p.max(x.abs()));
    // Bent flat, and turned up to about the height that it had.
    let tape = Saturation {
        drive_db: 24.0,
        output_db: 24.0,
        ..TAPE
    };
    let tube = Saturation {
        character: Warmth::Tube,
        ..tape
    };
    let off = Saturation { on: false, ..tape };
    let mut sat = Saturator::new(RATE, tape);
    let mut before = peak(&run(&mut sat, &x, &x)[0]);
    for settings in [tube, tape, off, tube, off, tape] {
        sat.set(settings);
        let y = &run(&mut sat, &x, &x)[0];
        let (most, after) = (peak(y), peak(&y[4800..]));
        println!("{before:.3} to {after:.3}: at most {most:.3}");
        // The tube starts out lopsided, as after any loud start, for the few
        // hundredths of a second that it takes to find the middle.
        let most_allowed = if settings == tube { 1.2 } else { 1.01 };
        assert!(most < before.max(after) * most_allowed);
        before = after;
    }
}

#[test]
fn reset_starts_afresh() {
    let x = tone(180.0, -6.0, 20_000, RATE);
    let mut sat = Saturator::new(RATE, TAPE);
    run(&mut sat, &x, &x);
    sat.set(TUBE);
    sat.reset();
    assert!(run(&mut sat, &x, &x)[0] == mono(RATE, TUBE, &x));
}

#[test]
fn it_survives_anything() {
    for settings in [TAPE, TUBE] {
        let mut sat = Saturator::new(
            RATE,
            Saturation {
                drive_db: f64::INFINITY,
                blend: 7.0,
                output_db: f64::NAN,
                ..settings
            },
        );
        assert_eq!(sat.settings().drive_db, SAT_DRIVE_DB[1]);
        assert_eq!(sat.settings().blend, SAT_BLEND[1]);
        assert_eq!(sat.settings().output_db, 0.0);
        let bad = [f32::NAN, f32::INFINITY, f32::MAX, f32::MIN, 1.0e-40, 0.0];
        let [l, r] = run(&mut sat, &bad, &bad);
        assert!(l.iter().chain(&r).all(|x| x.is_finite()));
        sat.set(settings);
        let rest = [0.0; 32 * 6000 - 6];
        let [l, _] = run(&mut sat, &rest, &rest);
        assert!(l.iter().all(|x| x.is_finite()));
        // Silence is silence again, and it works on as if nothing had happened.
        assert!(l[190_000..].iter().all(|x| *x == 0.0));
        let x = tone(180.0, -10.0, 9600, RATE);
        assert!(run(&mut sat, &x, &x)[0] == mono(RATE, settings, &x));
    }
}

/// `cargo test --release -p tonewood-dsp --test saturation -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn time_per_second_of_audio() {
    for rate in [SampleRate::Hz48000, SampleRate::Hz96000] {
        for settings in [TAPE, TUBE, Saturation { on: false, ..TAPE }] {
            let x = tone(180.0, -6.0, 10 * rate.as_hz() as usize, rate);
            let mut audio = [x.clone(), x];
            let mut sat = Saturator::new(rate, settings);
            let start = std::time::Instant::now();
            let [l, r] = &mut audio;
            sat.process(l, r);
            let share = start.elapsed().as_secs_f64() * 10.0;
            println!(
                "{rate:?} {:?}, on: {}: {share:.2}% of one core",
                settings.character, settings.on
            );
        }
    }
}
