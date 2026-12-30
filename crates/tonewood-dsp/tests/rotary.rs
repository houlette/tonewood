//! The rotary speaker measured from its output: how fast each rotor turns, how
//! long it takes to change, and that switched off it is not there.

use std::f64::consts::TAU;

use tonewood_dsp::{RotarySpeaker, RotarySpeed, SampleRate};

const SR: f64 = 48_000.0;
/// Far above the crossover, and far below it.
const HORN_TONE: f64 = 4000.0;
const DRUM_TONE: f64 = 200.0;

fn sine(hz: f64, secs: f64) -> Vec<f32> {
    (0..(secs * SR) as usize)
        .map(|i| (0.5 * (TAU * hz * i as f64 / SR).sin()) as f32)
        .collect()
}

/// Both sides, with the speed changed at the given times.
fn through(x: &[f32], changes: &[(f64, RotarySpeed)]) -> [Vec<f32>; 2] {
    let mut rotary = RotarySpeaker::new(SampleRate::Hz48000);
    let (mut l, mut r) = (x.to_vec(), x.to_vec());
    let mut from = 0;
    for &(secs, speed) in changes {
        let to = (secs * SR) as usize;
        rotary.process(&mut l[from..to], &mut r[from..to]);
        rotary.set_speed(speed);
        from = to;
    }
    rotary.process(&mut l[from..], &mut r[from..]);
    [l, r]
}

/// The level of the tone at `hz`, a value every millisecond, over two periods
/// around it.
fn envelope(x: &[f32], hz: f64) -> Vec<f64> {
    let half = (SR / hz).round() as usize;
    (half..x.len() - half)
        .step_by(48)
        .map(|at| {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, &x) in x[at - half..at + half].iter().enumerate() {
                let (sin, cos) = (TAU * hz * (at - half + i) as f64 / SR).sin_cos();
                re += f64::from(x) * cos;
                im += f64::from(x) * sin;
            }
            re.hypot(im) / half as f64
        })
        .collect()
}

/// Each pass of a rotor before the left microphone: when the level rose through
/// a line above the middle of its swing, and when it fell back through it.
fn passes(x: &[f32], hz: f64) -> Vec<(f64, f64)> {
    // Past the start, where the delay is still filling.
    let skip = 100;
    let env = envelope(x, hz).split_off(skip);
    let (low, high) = env
        .iter()
        .fold((f64::MAX, 0.0_f64), |(l, h), &e| (l.min(e), h.max(e)));
    let span = high - low;
    let (line, arm) = (low + 0.6 * span, low + 0.4 * span);
    let start = (SR / hz).round() / SR + skip as f64 * 0.001;
    let mut passes = Vec::new();
    let (mut armed, mut rose, mut fell) = (false, None, None);
    for (i, w) in env.windows(2).enumerate() {
        let cross = start + (i as f64 + (line - w[0]) / (w[1] - w[0])) * 0.001;
        if armed && w[0] < line && w[1] >= line {
            (armed, rose) = (false, Some(cross));
        } else if w[0] >= line && w[1] < line {
            fell = Some(cross);
        }
        // Over only once well below, so that a ripple on the line is not two.
        if w[1] < arm {
            if let (Some(rose), Some(fell)) = (rose.take(), fell) {
                passes.push((rose, fell));
            }
            armed = true;
        }
    }
    passes
}

/// When the rotor faced the microphone, at a steady speed.
fn facing(x: &[f32], hz: f64) -> Vec<f64> {
    passes(x, hz).iter().map(|(a, b)| 0.5 * (a + b)).collect()
}

fn turns_a_second(times: &[f64]) -> f64 {
    (times.len() - 1) as f64 / (times[times.len() - 1] - times[0])
}

#[test]
fn each_rotor_turns_at_its_own_speed() {
    for (tone, slow, fast) in [(HORN_TONE, 0.8, 6.7), (DRUM_TONE, 0.7, 5.7)] {
        let x = sine(tone, 8.0);
        let [l, _] = through(&x, &[]);
        let got = turns_a_second(&facing(&l, tone));
        println!("{tone} Hz slow: {got:.3} turns a second");
        assert!((got / slow - 1.0).abs() < 0.01, "{got}");
        // Asked at once, and measured when it has settled.
        let [l, _] = through(&x, &[(0.0, RotarySpeed::Fast)]);
        let settled: Vec<f64> = facing(&l, tone).into_iter().filter(|&t| t > 6.0).collect();
        let got = turns_a_second(&settled);
        println!("{tone} Hz fast: {got:.3} turns a second");
        assert!((got / fast - 1.0).abs() < 0.01, "{got}");
    }
}

/// The turns made by `t` when the speed starts towards `to` at time 0 with time
/// constant `secs`.
fn turned(from: f64, to: f64, secs: f64, t: f64) -> f64 {
    to * t - (to - from) * secs * (1.0 - (-t / secs).exp())
}

#[test]
fn the_rotors_take_their_time_to_speed_up_and_slow_down() {
    // Tone, way round, slow, fast, seconds up and down.
    for (tone, way, slow, fast, up, down) in [
        (HORN_TONE, 1.0, 0.8, 6.7, 0.25, 0.35),
        (DRUM_TONE, -1.0, 0.7, 5.7, 1.2, 1.6),
    ] {
        let x = sine(tone, 22.0);
        let changes = [(2.0, RotarySpeed::Fast), (12.0, RotarySpeed::Slow)];
        let [l, _] = through(&x, &changes);
        // The speed it had when told to slow down.
        let reached = fast - (fast - slow) * (-10.0_f64 / up).exp();
        // Turns since the start, by the figures above.
        let at = |t: f64| {
            let early = slow * t.min(2.0);
            let rising = turned(slow, fast, up, (t - 2.0).clamp(0.0, 10.0));
            let falling = turned(reached, slow, down, (t - 12.0).max(0.0));
            early + rising + falling
        };
        let passes = passes(&l, tone);
        let mut worst = 0.0_f64;
        for &(rose, fell) in &passes {
            // Half way round between the two is where it faced the left
            // microphone, an eighth of a turn back, however its speed changed.
            let off = way * 0.5 * (at(rose) + at(fell)) + 0.125;
            let off = off - off.round();
            let middle = 0.5 * (rose + fell);
            let speed = (at(middle + 0.001) - at(middle - 0.001)) / 0.002;
            worst = worst.max((off / speed).abs());
        }
        println!("{tone} Hz: every pass within {:.1} ms", 1000.0 * worst);
        assert!(passes.len() > 40);
        // A time constant 10% off would miss by 30 ms or more.
        assert!(worst < 0.012, "{worst}");
    }
}

#[test]
fn the_brake_stops_the_rotors() {
    for tone in [HORN_TONE, DRUM_TONE] {
        let x = sine(tone, 20.0);
        let [l, r] = through(&x, &[(1.0, RotarySpeed::Brake)]);
        for side in [l, r] {
            let env = envelope(&side[(17.0 * SR) as usize..], tone);
            let (low, high) = env
                .iter()
                .fold((f64::MAX, 0.0_f64), |(l, h), &e| (l.min(e), h.max(e)));
            assert!(high / low < 1.001, "{tone}: {}", high / low);
        }
    }
}

#[test]
fn the_horn_bends_the_pitch_and_the_sides_hear_it_in_turn() {
    let x = sine(HORN_TONE, 4.0);
    let [l, r] = through(&x, &[(0.0, RotarySpeed::Fast)]);
    let mut ups = Vec::new();
    for (i, w) in l[96_000..].windows(2).enumerate() {
        if w[0] < 0.0 && w[1] >= 0.0 {
            ups.push(i as f64 + f64::from(w[0] / (w[0] - w[1])));
        }
    }
    let (low, high) = ups
        .windows(9)
        .map(|w| 8.0 * SR / (w[8] - w[0]))
        .fold((f64::MAX, 0.0_f64), |(l, h), f| (l.min(f), h.max(f)));
    // A source 0.55 ms of sound from its centre, 6.7 times round a second.
    let want = HORN_TONE * TAU * 6.7 * 0.000_55;
    let got = (high - low) / 2.0;
    println!("Doppler: {got:.1} Hz to either side of {HORN_TONE} Hz");
    assert!((got / want - 1.0).abs() < 0.1, "{got} not {want}");
    // The right microphone stands a quarter turn further on.
    let (left, right) = (facing(&l, HORN_TONE), facing(&r, HORN_TONE));
    let at = left[left.len() - 2];
    let next = right.iter().find(|&&t| t > at).unwrap();
    assert!(((next - at) * 6.7 - 0.25).abs() < 0.02, "{}", next - at);
}

#[test]
fn switched_off_it_is_bit_exact() {
    let mut x = sine(440.0, 0.5);
    (x[10], x[20], x[30]) = (f32::NAN, f32::MAX, -0.0);
    let y: Vec<f32> = x.iter().rev().copied().collect();
    let mut rotary = RotarySpeaker::new(SampleRate::Hz48000);
    rotary.set_on(false);
    rotary.reset();
    let (mut l, mut r) = (x.clone(), y.clone());
    rotary.process(&mut l, &mut r);
    let bits = |x: &[f32]| x.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&l), bits(&x));
    assert_eq!(bits(&r), bits(&y));
    // Switched off while running, it is gone once it has faded out.
    let mut rotary = RotarySpeaker::new(SampleRate::Hz48000);
    let (mut l, mut r) = (x.clone(), y.clone());
    rotary.process(&mut l[..4800], &mut r[..4800]);
    rotary.set_on(false);
    rotary.process(&mut l[4800..], &mut r[4800..]);
    assert_ne!(bits(&l[..4800]), bits(&x[..4800]));
    assert_eq!(bits(&l[5800..]), bits(&x[5800..]));
    assert_eq!(bits(&r[5800..]), bits(&y[5800..]));
}

/// The largest second difference.
fn roughest(x: &[f32]) -> f64 {
    x.windows(3)
        .map(|w| f64::from(w[2] - 2.0 * w[1] + w[0]).abs())
        .fold(0.0, f64::max)
}

#[test]
fn switching_does_not_click() {
    let x = sine(300.0, 4.0);
    let mut rotary = RotarySpeaker::new(SampleRate::Hz48000);
    let (mut l, mut r) = (x.clone(), x.clone());
    for (i, (l, r)) in l.chunks_mut(7001).zip(r.chunks_mut(7001)).enumerate() {
        rotary.set_on(i % 3 != 1);
        rotary.set_speed([RotarySpeed::Slow, RotarySpeed::Fast, RotarySpeed::Brake][i % 4 % 3]);
        rotary.process(l, r);
    }
    for side in [l, r] {
        // The two rotors together can add to a bit more than went in. Past the
        // start, where the sound arrives out of nothing.
        let ratio = roughest(&side[2000..]) / roughest(&x);
        assert!(ratio < 2.0, "{ratio}");
    }
}

#[test]
fn the_same_at_any_block_size_after_a_reset_and_after_bad_input() {
    let mut x = sine(1100.0, 1.0);
    x[100] = f32::NAN;
    x[200] = f32::INFINITY;
    for rate in SampleRate::ALL {
        let run = |rotary: &mut RotarySpeaker, block: usize| {
            rotary.reset();
            let (mut l, mut r) = (x.clone(), x.clone());
            for (l, r) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
                rotary.process(l, r);
            }
            assert!(l.iter().chain(&r).all(|x| x.is_finite()));
            (l, r)
        };
        let mut rotary = RotarySpeaker::new(rate);
        rotary.set_speed(RotarySpeed::Fast);
        let whole = run(&mut rotary, x.len());
        for block in [1, 64, 999] {
            assert!(run(&mut rotary, block) == whole, "{rate:?} {block}");
        }
        assert!(run(&mut RotarySpeaker::new(rate), 64) != whole);
    }
}
