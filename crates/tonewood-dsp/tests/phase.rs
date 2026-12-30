//! Two recordings of one performance, compared.

use tonewood_dsp::{PhaseMeter, PhaseReport, PhaseVerdict, SampleRate};

const RATE: SampleRate = SampleRate::Hz48000;
const SECS: usize = 12;

struct Random(u32);

impl Random {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 - 0.5
    }
}

/// Plucked strings, from low to high, a new one every fifth of a second.
fn plucked(seed: u32, rate: SampleRate) -> Vec<f32> {
    let hz = rate.as_f64();
    let mut random = Random(seed);
    let mut out = vec![0.0; SECS * hz as usize];
    let step = hz as usize / 5;
    for start in (0..out.len()).step_by(step) {
        let key = ((random.next() + 0.5) * 30.0).floor();
        let period = (hz / (82.4 * 2.0_f64.powf(f64::from(key) / 12.0))) as usize;
        let mut string: Vec<f32> = (0..period).map(|_| random.next()).collect();
        for i in 0..(hz as usize).min(out.len() - start) {
            let at = i % period;
            out[start + i] += string[at];
            string[at] = 0.498 * (string[at] + string[(at + 1) % period]);
        }
    }
    out
}

fn compare(a: &[f32], b: &[f32], rate: SampleRate) -> Option<PhaseReport> {
    let mut meter = PhaseMeter::new(rate);
    let size = meter.window();
    let windows = a.windows(size).zip(b.windows(size));
    for (a, b) in windows.step_by(size / 2) {
        meter.add(a, b);
    }
    meter.report()
}

fn late(x: &[f32], frames: usize) -> Vec<f32> {
    let kept = &x[..x.len() - frames];
    [&vec![0.0; frames], kept].concat()
}

fn scaled(x: &[f32], gain: f32) -> Vec<f32> {
    x.iter().map(|x| x * gain).collect()
}

/// A one-pole low-pass, as a darker microphone.
fn dark(x: &[f32], amount: f32) -> Vec<f32> {
    let mut held = 0.0;
    let each = x.iter().map(|x| {
        held += (x - held) * amount;
        held
    });
    each.collect()
}

#[test]
fn a_copy_at_any_level_is_in_step_and_a_flipped_one_is_gone() {
    let a = plucked(1, RATE);
    let same = compare(&a, &scaled(&a, 0.1), RATE).unwrap();
    assert!(same.alike > 0.999 && !same.flipped, "{same:?}");
    assert!(same.late.abs() < 0.01, "{same:?}");
    assert!(same.lost_db < 0.001 && same.lost_turned_db > 60.0);

    let over = compare(&a, &scaled(&a, -3.0), RATE).unwrap();
    assert!(over.alike > 0.999 && over.flipped, "{over:?}");
    assert!(over.lost_db > 60.0 && over.lost_turned_db < 0.001);
    assert!(over.lost_lined_up_db < 0.001, "{over:?}");
}

#[test]
fn it_finds_how_late_one_is_either_way_and_upside_down() {
    for rate in [SampleRate::Hz44100, RATE, SampleRate::Hz96000] {
        let a = plucked(2, rate);
        for frames in [1, 7, 44, 480, 1900] {
            for gain in [0.5, -0.5] {
                let b = late(&scaled(&a, gain), frames);
                let r = compare(&a, &b, rate).unwrap();
                let what = format!("{rate:?}, {frames} late, times {gain}: {r:?}");
                assert!((r.late - frames as f64).abs() < 0.1, "{what}");
                assert_eq!(r.flipped, gain < 0.0, "{what}");
                assert!(r.alike > 0.9 && r.lost_lined_up_db < 0.5, "{what}");
                let r = compare(&b, &a, rate).unwrap();
                assert!((r.late + frames as f64).abs() < 0.1, "other way, {what}");
            }
        }
    }
}

#[test]
fn what_is_lost_is_what_the_sum_measures() {
    let a = plucked(3, RATE);
    let power = |x: &[f32]| x.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
    for (frames, gain) in [(10, 1.0), (44, 1.0), (44, -1.0), (200, 1.0)] {
        let b = late(&scaled(&a, gain), frames);
        let sum: Vec<f32> = a.iter().zip(&b).map(|(a, b)| a + b).collect();
        let want = -10.0 * (power(&sum) / (4.0 * power(&a))).log10();
        let r = compare(&a, &b, RATE).unwrap();
        assert!((r.lost_db - want).abs() < 0.3, "{frames}: {want} {r:?}");
    }
}

#[test]
fn a_darker_microphone_in_a_noisy_room_is_still_the_same_guitar() {
    let a = plucked(4, RATE);
    let mut hiss = Random(9);
    let b = late(&scaled(&dark(&a, 0.2), -1.0), 50);
    let b: Vec<f32> = b.iter().map(|x| x + 0.02 * hiss.next()).collect();
    let r = compare(&a, &b, RATE).unwrap();
    assert!(r.alike > 0.8 && r.flipped, "{r:?}");
    // The filter itself is a few frames late.
    assert!((50.0..56.0).contains(&r.late), "{r:?}");
}

#[test]
fn two_performances_are_not_alike() {
    for seed in 0..10 {
        let (a, b) = (plucked(seed * 2 + 11, RATE), plucked(seed * 2 + 12, RATE));
        let r = compare(&a, &b, RATE).unwrap();
        assert!(r.alike < 0.35, "{r:?}");
        assert_eq!(r.verdict(), PhaseVerdict::Unrelated);
    }
    // Nor is one that is later than microphones ever are.
    let a = plucked(5, RATE);
    let r = compare(&a, &late(&a, 12_000), RATE).unwrap();
    assert!(r.alike < 0.35, "{r:?}");
}

#[test]
fn it_asks_for_no_more_than_it_takes() {
    let a = plucked(7, RATE);
    for (frames, gain, want) in [
        (0, 1.0, PhaseVerdict::InStep),
        // Too little to matter.
        (1, 1.0, PhaseVerdict::InStep),
        (0, -1.0, PhaseVerdict::TurnOver),
        (1, -1.0, PhaseVerdict::TurnOver),
        (60, 1.0, PhaseVerdict::LineUp),
        (300, -1.0, PhaseVerdict::TurnOverAndLineUp),
    ] {
        let r = compare(&a, &late(&scaled(&a, gain), frames), RATE).unwrap();
        assert_eq!(r.verdict(), want, "{frames}, {gain}: {r:?}");
    }
}

#[test]
fn silence_a_moment_and_broken_audio_say_nothing() {
    let a = plucked(6, RATE);
    let silent = vec![0.0; a.len()];
    assert_eq!(compare(&a, &silent, RATE), None);
    assert_eq!(compare(&silent, &silent, RATE), None);
    assert_eq!(compare(&a[..30_000], &a[..30_000], RATE), None);
    assert_eq!(PhaseMeter::new(RATE).report(), None);

    let mut broken = a.clone();
    broken[100_000] = f32::NAN;
    broken[200_000] = f32::INFINITY;
    let r = compare(&a, &broken, RATE).unwrap();
    assert!(r.alike > 0.999 && r.lost_db < 0.001, "{r:?}");
}
