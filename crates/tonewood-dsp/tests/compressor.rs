//! The channel compressor as its users hear it.

use std::f64::consts::TAU;

use tonewood_dsp::{
    Band, BandKind, Character, Compression, Compressor, ParametricEq, SampleRate, COMP_RATIO,
    COMP_THRESHOLD_DB,
};

const RATE: SampleRate = SampleRate::Hz48000;

fn tone(hz: f64, db: f64, frames: usize, rate: SampleRate) -> Vec<f32> {
    let level = 10.0_f64.powf(db / 20.0);
    (0..frames)
        .map(|i| (level * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32)
        .collect()
}

fn noise(frames: usize, gain: f64) -> Vec<f32> {
    let mut state = 99_u64;
    (0..frames)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (gain * ((state >> 11) as f64 / (1_u64 << 52) as f64 - 1.0)) as f32
        })
        .collect()
}

fn run(comp: &mut Compressor, left: &[f32], right: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (left.to_vec(), right.to_vec());
    comp.process(&mut l, &mut r);
    [l, r]
}

/// Frames until `reached` says so.
fn frames_until(comp: &mut Compressor, x: &[f32], reached: impl Fn(f64) -> bool) -> usize {
    for (i, &x) in x.iter().enumerate() {
        comp.process(&mut [x], &mut [x]);
        if reached(-comp.reduction_db()) {
            return i + 1;
        }
    }
    panic!("never got there: {}", comp.reduction_db());
}

fn ms(frames: usize) -> f64 {
    frames as f64 * 1000.0 / RATE.as_f64()
}

/// How long it takes to get half of the way back after `loud_ms` of a tone.
fn half_back_ms(settings: Compression, loud_ms: usize) -> f64 {
    let mut comp = Compressor::new(RATE, settings);
    let loud = tone(997.0, 0.0, loud_ms * 48, RATE);
    run(&mut comp, &loud, &loud);
    let half = -comp.reduction_db() / 2.0;
    ms(frames_until(&mut comp, &[0.0; 480_000], |db| db < half))
}

#[test]
fn steady_levels_follow_the_curve() {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for character in Character::ALL {
            for ratio in [2.0, 4.0, 100.0] {
                let settings = Compression {
                    ratio,
                    release_ms: 200.0,
                    makeup_db: 3.0,
                    ..character.starting_point()
                };
                for db in [-40.0, -22.0, -20.0, -17.0, -8.0, 0.0] {
                    let x = tone(997.0, db, rate.as_hz() as usize * 2, rate);
                    let mut comp = Compressor::new(rate, settings);
                    let [y, _] = run(&mut comp, &x, &x);
                    let tail = x.len() * 3 / 4;
                    let power = |x: &[f32]| x.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
                    let got = db + 10.0 * (power(&y[tail..]) / power(&x[tail..])).log10();
                    let error = (got - settings.output_db(db)).abs();
                    worst = worst.max(error);
                    assert!(
                        error < 0.1,
                        "{character:?} {ratio}:1 at {db} dB, {rate:?}: {got} dB"
                    );
                }
            }
        }
    }
    println!("within {worst:.4} dB");
}

#[test]
fn the_curve_has_the_ratio_it_says() {
    for character in Character::ALL {
        let c = character.starting_point();
        let rise = c.output_db(0.0) - c.output_db(-8.0);
        assert!((rise - 8.0 / c.ratio).abs() < 1.0e-9);
        assert_eq!(c.output_db(-30.0), -30.0);
        let mut last = c.output_db(-60.0);
        for i in 1..600 {
            let next = c.output_db(-60.0 + f64::from(i) * 0.1);
            assert!(next >= last && next - last < 0.100_001);
            last = next;
        }
        assert_eq!(Compression { on: false, ..c }.output_db(-3.0), -3.0);
    }
}

#[test]
fn below_the_threshold_nothing_changes() {
    for rate in SampleRate::ALL {
        for character in Character::ALL {
            let quiet = noise(40_000, 0.03);
            let mut comp = Compressor::new(rate, character.starting_point());
            assert!(run(&mut comp, &quiet, &quiet) == [quiet.clone(), quiet]);
            assert_eq!(comp.take_reduction_db(), 0.0);
        }
    }
    // And switched off, nothing changes at any level.
    let loud = noise(40_000, 1.0);
    let off = Compression {
        on: false,
        makeup_db: 6.0,
        ..Character::Fet.starting_point()
    };
    assert!(run(&mut Compressor::new(RATE, off), &loud, &loud) == [loud.clone(), loud]);
}

#[test]
fn it_gets_out_of_the_way_completely() {
    for character in Character::ALL {
        let mut comp = Compressor::new(RATE, character.starting_point());
        let loud = noise(48_000, 1.0);
        run(&mut comp, &loud, &loud);
        assert!(comp.take_reduction_db() < -5.0);
        let quiet = noise(48_000 * 60, 0.03);
        let [out, _] = run(&mut comp, &quiet, &quiet);
        assert!(out[48_000 * 55..] == quiet[48_000 * 55..], "{character:?}");
    }
}

#[test]
fn attack_and_release_take_the_time_they_say() {
    // A square wave: every sample is a peak, so nothing but the settings counts.
    let square: Vec<f32> = (0..96_000)
        .map(|i| if i / 24 % 2 == 0 { 0.99 } else { -0.99 })
        .collect();
    for attack_ms in [0.1, 1.0, 10.0, 50.0] {
        for release_ms in [50.0, 400.0] {
            let settings = Compression {
                attack_ms,
                release_ms,
                ..Character::Fet.starting_point()
            };
            let mut comp = Compressor::new(RATE, settings);
            let full = 0.087 - settings.output_db(0.087);
            let part = full * (1.0 - (-1.0_f64).exp());
            // The key's low cut lets the level sag a little.
            let got = ms(frames_until(&mut comp, &square, |db| db > part));
            assert!(
                (got / attack_ms - 1.0).abs() < 0.1,
                "attack {got} not {attack_ms} ms"
            );
        }
    }
    for release_ms in [50.0, 400.0] {
        let settings = Compression {
            release_ms,
            ..Character::Fet.starting_point()
        };
        let got = half_back_ms(settings, 1000);
        let want = release_ms * 2.0_f64.ln();
        assert!((got / want - 1.0).abs() < 0.05, "release {got} not {want}");
    }
}

#[test]
fn characters_let_go_in_their_own_way() {
    let times = Character::ALL.map(|character| {
        let settings = Compression {
            release_ms: 100.0,
            attack_ms: 1.0,
            ..character.starting_point()
        };
        // Three quarters of the way back, after 60 ms and after 4 s of sound.
        [60, 4000].map(|loud_ms| {
            let mut comp = Compressor::new(RATE, settings);
            let loud = tone(997.0, 0.0, loud_ms * 48, RATE);
            run(&mut comp, &loud, &loud);
            let left = -comp.reduction_db() / 4.0;
            ms(frames_until(&mut comp, &[0.0; 960_000], |db| db < left))
        })
    });
    println!("{times:?}");
    let [vca, fet, opto, glue] = times;
    // Evenly, whatever came before.
    for [short, long] in [vca, fet] {
        assert!((long / short - 1.0).abs() < 0.1);
    }
    // Slowly at the end, and more slowly after a long passage.
    assert!(opto[0] > 2.0 * vca[0] && opto[1] > 2.0 * opto[0]);
    // Quickly after a peak, slowly after a long passage.
    assert!(glue[0] < 2.0 * vca[0] && glue[1] > 5.0 * vca[1]);
}

#[test]
fn only_the_fet_catches_the_front_of_a_hit() {
    let hit = tone(997.0, 0.0, 4800, RATE);
    let early = |character: Character| {
        let settings = Compression {
            attack_ms: 0.1,
            ..character.starting_point()
        };
        let mut comp = Compressor::new(RATE, settings);
        run(&mut comp, &hit[..36], &hit[..36]);
        comp.reduction_db()
    };
    assert!(early(Character::Fet) < -12.0);
    assert!(early(Character::Vca) > -6.0);
}

#[test]
fn both_sides_are_turned_down_alike() {
    for character in Character::ALL {
        let loud = noise(20_000, 0.9);
        let soft: Vec<f32> = loud.iter().map(|x| x * 0.25).collect();
        let mut comp = Compressor::new(RATE, character.starting_point());
        let [l, r] = run(&mut comp, &soft, &loud);
        for (l, r) in l.iter().zip(&r) {
            assert!((l - r * 0.25).abs() < 1.0e-7);
        }
    }
}

#[test]
fn a_kick_can_be_kept_out_of_the_key() {
    let kick = tone(50.0, 0.0, 48_000, RATE);
    let with = |key_low_cut_hz| {
        let mut comp = Compressor::new(
            RATE,
            Compression {
                key_low_cut_hz,
                ..Character::Vca.starting_point()
            },
        );
        let [y, _] = run(&mut comp, &kick, &kick);
        // Without the click it starts with.
        comp.take_reduction_db();
        run(&mut comp, &kick, &kick);
        (y, comp.take_reduction_db())
    };
    assert!(with(10.0).1 < -14.0);
    assert!(with(200.0).1 > -1.5);
    // The sound itself keeps its lows.
    let peak = with(200.0).0[24_000..]
        .iter()
        .fold(0.0_f32, |p, x| p.max(x.abs()));
    assert!(peak > 0.85, "{peak}");
}

/// Changes everything there is to change, every 1537 frames.
fn automated(x: &[f32], block: usize) -> Vec<f32> {
    let mut comp = Compressor::new(RATE, Character::Vca.starting_point());
    let mut out = Vec::new();
    for (i, part) in x.chunks(1537).enumerate() {
        comp.set(Compression {
            on: i % 5 != 4,
            character: Character::ALL[i % 4],
            threshold_db: [-30.0, -10.0, -20.0][i % 3],
            ratio: [2.0, 20.0][i % 2],
            attack_ms: 10.0,
            release_ms: 200.0,
            makeup_db: [0.0, 12.0, -6.0][i % 3],
            key_low_cut_hz: [10.0, 150.0][i / 2 % 2],
        });
        for part in part.chunks(block) {
            out.extend(run(&mut comp, part, part)[0].iter());
        }
    }
    out
}

#[test]
fn changes_do_not_depend_on_the_block_size_and_do_not_click() {
    let x = tone(200.0, -6.0, 96_000, RATE);
    let whole = automated(&x, 1537);
    for block in [1, 64, 500] {
        assert!(automated(&x, block) == whole, "blocks of {block}");
    }
    let mut eq = ParametricEq::new(RATE);
    let cut = BandKind::LowCut { slope: 96 };
    eq.set_band(0, Band::new(cut, 5000.0, 0.0, 0.707));
    eq.reset();
    let mut high = whole.clone();
    eq.process(&mut high, &mut whole.clone());
    let click = high[2400..].iter().fold(0.0_f32, |p, x| p.max(x.abs()));
    let click = 20.0 * click.log10();
    println!("{click:.1} dBFS above 5 kHz");
    assert!(click < -65.0, "{click} dBFS");
}

#[test]
fn another_character_fades_in_even_with_the_fastest_attack() {
    // Right at the threshold, where their knees differ the most.
    let x = tone(200.0, -20.0, 96_000, RATE);
    let quickest = |character: Character| Compression {
        attack_ms: 0.02,
        release_ms: 3000.0,
        ..character.starting_point()
    };
    let mut comp = Compressor::new(RATE, quickest(Character::Vca));
    run(&mut comp, &x[..48_000], &x[..48_000]);
    let before = comp.reduction_db();
    comp.set(quickest(Character::Opto));
    let (mut last, mut step) = (before, 0.0_f64);
    for &x in &x[48_000..] {
        comp.process(&mut [x], &mut [x]);
        step = step.max((comp.reduction_db() - last).abs());
        last = comp.reduction_db();
    }
    assert!((last - before).abs() > 0.5, "{before} to {last} dB");
    assert!(step < 0.01, "a step of {step} dB");
}

#[test]
fn quick_changes_of_character_end_at_the_last_one() {
    let loud = tone(997.0, 0.0, 96_000, RATE);
    let mut comp = Compressor::new(RATE, Character::Vca.starting_point());
    for character in [Character::Opto, Character::BusGlue, Character::Fet] {
        comp.set(character.starting_point());
        run(&mut comp, &loud[..50], &loud[..50]);
    }
    run(&mut comp, &loud, &loud);
    let mut fresh = Compressor::new(RATE, Character::Fet.starting_point());
    run(&mut fresh, &loud, &loud);
    assert!((comp.reduction_db() - fresh.reduction_db()).abs() < 0.2);
}

#[test]
fn reset_starts_afresh() {
    let loud = noise(20_000, 1.0);
    for character in Character::ALL {
        let settings = character.starting_point();
        let mut comp = Compressor::new(RATE, Character::Vca.starting_point());
        run(&mut comp, &loud, &loud);
        comp.set(settings);
        comp.reset();
        let again = run(&mut comp, &loud, &loud);
        assert!(again == run(&mut Compressor::new(RATE, settings), &loud, &loud));
    }
}

#[test]
fn it_survives_anything() {
    for character in Character::ALL {
        let mut comp = Compressor::new(
            RATE,
            Compression {
                threshold_db: f64::NAN,
                ratio: f64::INFINITY,
                attack_ms: -1.0,
                release_ms: f64::NAN,
                makeup_db: f64::NEG_INFINITY,
                key_low_cut_hz: 1.0e9,
                ..character.starting_point()
            },
        );
        assert_eq!(comp.settings().ratio, COMP_RATIO[1]);
        assert_eq!(comp.settings().threshold_db, COMP_THRESHOLD_DB[1]);
        let bad = [f32::NAN, f32::INFINITY, f32::MAX, f32::MIN, 1.0e-40, 0.0];
        let [l, r] = run(&mut comp, &bad, &bad);
        assert!(l.iter().chain(&r).all(|x| x.is_finite()));
        // And works on as if nothing had happened.
        comp.set(character.starting_point());
        let quiet = noise(48_000 * 200, 0.03);
        let [out, _] = run(&mut comp, &quiet, &quiet);
        assert!(
            out[48_000 * 190..] == quiet[48_000 * 190..],
            "{character:?}"
        );
    }
}

/// `cargo test --release -p tonewood-dsp --test compressor -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn time_per_second_of_audio() {
    for on in [true, false] {
        for character in Character::ALL {
            let settings = Compression {
                on,
                ..character.starting_point()
            };
            let mut comp = Compressor::new(RATE, settings);
            let mut audio = [noise(480_000, 1.0), noise(480_000, 1.0)];
            let start = std::time::Instant::now();
            let [l, r] = &mut audio;
            comp.process(l, r);
            let share = start.elapsed().as_secs_f64() * 10.0;
            println!("{character:?}, on: {on}: {share:.2}% of one core");
        }
    }
}
