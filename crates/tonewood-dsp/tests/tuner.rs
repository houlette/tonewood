//! The tuner as a player sees it.

use std::f64::consts::TAU;

use tonewood_dsp::{SampleRate, Tuner, TunerReading, TUNER_A4_HZ};

const RATE: SampleRate = SampleRate::Hz48000;

fn note_hz(number: i32) -> f64 {
    440.0 * (f64::from(number - 69) / 12.0).exp2()
}

/// Partials as `(times the pitch, height)`, dying away like a string's.
fn string(hz: f64, partials: &[(f64, f64)], secs: f64, rate: SampleRate) -> Vec<f32> {
    let rate = rate.as_f64();
    (0..(secs * rate) as usize)
        .map(|i| {
            let t = i as f64 / rate;
            let sum: f64 = partials
                .iter()
                .enumerate()
                .filter(|(_, (times, _))| hz * times < 0.45 * rate)
                .map(|(k, (times, height))| {
                    let fall = (-t * (0.5 + 0.3 * k as f64)).exp();
                    height * fall * (TAU * hz * times * t + k as f64).sin()
                })
                .sum();
            (0.2 * sum) as f32
        })
        .collect()
}

fn whole(heights: &[f64]) -> Vec<(f64, f64)> {
    (1..).map(f64::from).zip(heights.iter().copied()).collect()
}

fn noise(frames: usize, height: f64) -> Vec<f32> {
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    (0..frames)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (height * (2.0 * (x >> 11) as f64 / (1_u64 << 53) as f64 - 1.0)) as f32
        })
        .collect()
}

/// Every reading there was. A block has to be shorter than 25 ms.
fn readings(tuner: &mut Tuner, audio: &[f32], block: usize) -> Vec<Option<TunerReading>> {
    let mut all = Vec::new();
    for block in audio.chunks(block) {
        if tuner.process(block) {
            all.push(tuner.reading());
        }
    }
    all
}

/// The readings once the note has filled the tuner's memory.
fn settled(audio: &[f32], rate: SampleRate) -> Vec<Option<TunerReading>> {
    let mut all = readings(&mut Tuner::new(rate), audio, 256);
    all.drain(..8);
    all
}

#[test]
fn every_note_is_found_and_measured_exactly() {
    let sounds: [(&str, Vec<(f64, f64)>); 6] = [
        ("pure", whole(&[1.0])),
        (
            "bright",
            whole(&[1.0, 0.5, 0.33, 0.25, 0.2, 0.17, 0.14, 0.12]),
        ),
        ("strong octave", whole(&[0.4, 1.0, 0.3, 0.4, 0.1, 0.1])),
        ("odd partials", whole(&[1.0, 0.0, 0.5, 0.0, 0.3, 0.0, 0.2])),
        ("weak fundamental", whole(&[0.05, 1.0, 0.6, 0.4])),
        ("no fundamental", whole(&[0.0, 1.0, 0.8, 0.5, 0.4, 0.2])),
    ];
    for rate in SampleRate::ALL {
        for (name, partials) in &sounds {
            let mut worst = 0.0_f64;
            // From the B of a five-string bass up; without its fundamental a
            // high note is another note.
            // The octave of a low B leaks a little into a weak fundamental.
            let (last, limit) = match *name {
                "no fundamental" => (64, 0.1),
                "weak fundamental" => (73, 0.2),
                _ => (91, 0.1),
            };
            for number in 23..=last {
                let off = f64::from(number * 37 % 91 - 45);
                let hz = note_hz(number) * (off / 1200.0).exp2();
                for reading in settled(&string(hz, partials, 0.6, rate), rate) {
                    let what = format!("{name}, {number} {off:+} at {rate:?}");
                    let reading = reading.unwrap_or_else(|| panic!("{what}: nothing"));
                    assert_eq!(reading.note.number, number, "{what}: {reading:?}");
                    worst = worst.max((reading.cents - off).abs());
                }
            }
            println!("{rate:?}, {name}: within {worst:.4} cents");
            assert!(worst < limit, "{name} at {rate:?}: {worst}");
        }
    }
}

#[test]
fn a_stiff_string_reads_as_its_fundamental() {
    // The partials of a wound guitar string, sharp of whole multiples.
    let partials: Vec<(f64, f64)> = (1..12)
        .map(f64::from)
        .map(|n| (n * (1.0 + 1.0e-4 * n * n).sqrt(), 1.0 / n))
        .collect();
    let fundamental = partials[0].0;
    for hz in [82.407, 110.0, 146.832, 195.998] {
        for reading in settled(&string(hz, &partials, 1.0, RATE), RATE) {
            let cents = 1200.0 * (reading.unwrap().hz / (hz * fundamental)).log2();
            assert!(cents.abs() < 0.1, "{hz} Hz: {cents:+.3} cents");
        }
    }
}

#[test]
fn noise_under_a_note_moves_it_little() {
    // 30 dB below it.
    let mut audio = string(110.0, &whole(&[1.0, 0.5, 0.3]), 1.0, RATE);
    let rms = |x: &[f32]| (x.iter().map(|x| x * x).sum::<f32>() / x.len() as f32).sqrt();
    let hiss = noise(audio.len(), 1.0);
    let height = 0.0316 * rms(&audio) / rms(&hiss);
    for (x, n) in audio.iter_mut().zip(hiss) {
        *x += height * n;
    }
    let mut worst = 0.0_f64;
    for reading in settled(&audio, RATE) {
        worst = worst.max(reading.expect("a note").cents.abs());
    }
    println!("within {worst:.3} cents");
    assert!(worst < 1.0, "{worst}");
}

#[test]
fn the_strobe_turns_with_the_string() {
    for off in [0.0, 0.1, -0.1, 3.0, -20.0] {
        let hz = note_hz(45) * (off / 1200.0_f64).exp2();
        let all = settled(&string(hz, &whole(&[1.0, 0.4]), 5.0, RATE), RATE);
        let mut turned = 0.0;
        for pair in all.windows(2) {
            let [a, b] = [pair[0].unwrap().strobe, pair[1].unwrap().strobe];
            assert!((0.0..1.0).contains(&b));
            turned += (b - a + 0.5).rem_euclid(1.0) - 0.5;
        }
        let secs = (all.len() - 1) as f64 / 40.0;
        let want = (hz - note_hz(45)) * secs;
        println!("{off:+} cents: {turned:+.4} turns in {secs:.1} s, not {want:+.4}");
        assert!((turned - want).abs() < 0.005);
    }
}

#[test]
fn a_new_note_shows_soon_and_never_a_third_one() {
    let mut audio = string(note_hz(40), &whole(&[1.0, 0.6, 0.4]), 1.0, RATE);
    audio.extend(string(note_hz(57), &whole(&[1.0, 0.6, 0.4]), 1.0, RATE));
    let all = readings(&mut Tuner::new(RATE), &audio, 256);
    let first = all.iter().position(|r| r.is_some()).unwrap();
    let second = all
        .iter()
        .position(|r| r.is_some_and(|r| r.note.number == 57))
        .unwrap();
    println!(
        "after {} and {} ms",
        25 * (first + 1),
        25 * (second + 1 - 40)
    );
    assert!(first < 6 && second < 40 + 8);
    for reading in all.iter().flatten() {
        assert!([40, 57].contains(&reading.note.number), "{reading:?}");
        assert!(reading.cents.abs() < 10.0, "{reading:?}");
    }
    assert!(all[second..].iter().all(|r| r.is_some()));
}

#[test]
fn a_pitch_between_two_notes_does_not_flicker() {
    // Slowly to and fro across the middle between A2 and A#2.
    let mut turn = 0.0;
    let audio: Vec<f32> = (0..8 * 48_000)
        .map(|i| {
            let cents = 50.0 + 4.0 * (TAU * 0.5 * f64::from(i) / 48_000.0).sin();
            turn += note_hz(45) * (cents / 1200.0).exp2() / 48_000.0;
            (0.2 * (TAU * turn).sin()) as f32
        })
        .collect();
    let all = settled(&audio, RATE);
    let first = all[0].unwrap().note;
    assert!(all.iter().all(|r| r.unwrap().note == first));
}

#[test]
fn another_a4_moves_the_notes() {
    let mut tuner = Tuner::new(RATE);
    tuner.set_a4_hz(432.0);
    let audio = string(432.0 / 4.0, &whole(&[1.0, 0.5]), 0.5, RATE);
    let reading = readings(&mut tuner, &audio, 256).pop().unwrap().unwrap();
    assert_eq!(reading.note.to_string(), "A2");
    assert!(reading.cents.abs() < 0.1);
    for (hz, want) in [
        (0.0, TUNER_A4_HZ[0]),
        (f64::INFINITY, TUNER_A4_HZ[1]),
        (f64::NAN, 440.0),
    ] {
        tuner.set_a4_hz(hz);
        assert_eq!(tuner.a4_hz(), want);
    }
}

#[test]
fn what_is_no_single_note_shows_nothing() {
    let chord = |hz: [f64; 3]| {
        let notes = hz.map(|hz| string(hz, &whole(&[1.0, 0.5, 0.3]), 1.0, RATE));
        (0..48_000)
            .map(|i| notes.iter().map(|n| n[i]).sum())
            .collect::<Vec<f32>>()
    };
    let sounds = [
        ("silence", vec![0.0; 48_000]),
        ("an offset", vec![0.3; 48_000]),
        ("noise", noise(48_000, 0.3)),
        ("too quiet", string(110.0, &[(1.0, 0.002)], 1.0, RATE)),
        ("too high", string(3000.0, &[(1.0, 1.0)], 1.0, RATE)),
        ("far too high", string(9000.0, &[(1.0, 1.0)], 1.0, RATE)),
        ("too low", string(18.0, &[(1.0, 1.0)], 1.0, RATE)),
        ("a minor chord", chord([110.0, 164.81, 261.63])),
    ];
    for (name, audio) in sounds {
        let all = settled(&audio, RATE);
        let heard = all.iter().flatten().count();
        assert_eq!(heard, 0, "{name}: {:?}", all.iter().flatten().next());
    }
}

#[test]
fn readings_do_not_depend_on_the_block_size_or_on_the_past() {
    let mut audio = string(98.3, &whole(&[1.0, 0.5, 0.3]), 1.0, RATE);
    audio.extend(string(147.0, &whole(&[1.0, 0.5, 0.3]), 1.0, RATE));
    let mut tuner = Tuner::new(RATE);
    let once = readings(&mut tuner, &audio, 1);
    for block in [64, 441, 1024] {
        tuner.reset();
        assert_eq!(tuner.reading(), None);
        assert!(readings(&mut tuner, &audio, block) == once, "{block}");
    }
}

#[test]
fn it_survives_anything() {
    let mut tuner = Tuner::new(RATE);
    let bad = [f32::NAN, f32::INFINITY, f32::MAX, f32::MIN, 1.0e-40, 0.0];
    for reading in readings(&mut tuner, &bad.repeat(4000), 100) {
        assert!(reading.is_none_or(|r| r.hz.is_finite() && r.strobe.is_finite()));
    }
    // Nothing of it stays behind.
    readings(&mut tuner, &vec![0.0; 48_000], 100);
    assert_eq!(tuner.reading(), None);
    let audio = string(110.0, &whole(&[1.0, 0.5]), 0.5, RATE);
    let last = readings(&mut tuner, &audio, 100).pop().unwrap().unwrap();
    assert!(last.cents.abs() < 0.1);
}

/// `cargo test --release -p tonewood-dsp --test tuner -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn time_per_second_of_audio() {
    for rate in [SampleRate::Hz48000, SampleRate::Hz96000] {
        let audio = string(82.4, &whole(&[1.0, 0.5, 0.3]), 10.0, rate);
        let mut tuner = Tuner::new(rate);
        let mut longest = 0.0_f64;
        let start = std::time::Instant::now();
        for block in audio.chunks(64) {
            let start = std::time::Instant::now();
            tuner.process(block);
            longest = longest.max(start.elapsed().as_secs_f64());
        }
        let share = start.elapsed().as_secs_f64() * 10.0;
        println!(
            "{rate:?}: {share:.2}% of one core, {:.0} us for the longest block of 64",
            1.0e6 * longest
        );
    }
}
