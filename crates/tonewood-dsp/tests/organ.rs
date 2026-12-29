//! The tonewheel organ against figures from outside it: the published wheel
//! frequencies, 3 dB drawbar steps, and measurements of its own output.

use std::f64::consts::{PI, TAU};

use tonewood_dsp::{
    Manual, Organ, OrganEvent, OrganSettings, Percussion, SampleRate, TimedOrganEvent, Vibrato,
};

const RATE: SampleRate = SampleRate::Hz48000;
const SR: f64 = 48_000.0;
/// A drawbar at 8: -22 dBFS.
const FULL: f64 = 0.08;

/// Wheels 1 to 12 as published for the instrument, C1 to B1. Each octave up
/// doubles them, up to wheel 84.
const LOWEST: [f64; 12] = [
    32.692, 34.634, 36.712, 38.889, 41.200, 43.636, 46.250, 49.000, 51.892, 55.000, 58.261, 61.714,
];
/// Wheels 85 to 91 as published.
const TOP: [f64; 7] = [
    4189.09, 4440.00, 4704.00, 4981.62, 5280.00, 5593.04, 5924.57,
];

fn published(wheel: usize) -> f64 {
    if wheel > 84 {
        TOP[wheel - 85]
    } else {
        LOWEST[(wheel - 1) % 12] * f64::from(1_u32 << ((wheel - 1) / 12))
    }
}

fn silent() -> OrganSettings {
    OrganSettings {
        upper: [0; 9],
        lower: [0; 9],
        pedals: [0; 2],
        ..OrganSettings::default()
    }
}

/// Only one upper drawbar, pulled to `level`.
fn one_bar(bar: usize, level: u8) -> OrganSettings {
    let mut settings = silent();
    settings.upper[bar] = level;
    settings
}

fn on(manual: Manual, key: u8, offset: u32) -> TimedOrganEvent {
    let event = OrganEvent::NoteOn { manual, key };
    TimedOrganEvent { offset, event }
}

fn off(manual: Manual, key: u8, offset: u32) -> TimedOrganEvent {
    let event = OrganEvent::NoteOff { manual, key };
    TimedOrganEvent { offset, event }
}

fn render(organ: &mut Organ, frames: usize, events: &[TimedOrganEvent]) -> Vec<f32> {
    let (mut l, mut r) = (vec![0.0; frames], vec![0.0; frames]);
    organ.process(&mut l, &mut r, events);
    assert_eq!(l, r);
    l
}

fn keys(settings: OrganSettings, manual: Manual, down: &[u8], secs: f64) -> Vec<f32> {
    let events: Vec<_> = down.iter().map(|&k| on(manual, k, 0)).collect();
    let mut organ = Organ::new(RATE, settings);
    render(&mut organ, (secs * SR) as usize, &events)
}

/// Height and phase of a tone at `hz`, through a Hann window.
fn tone(x: &[f32], hz: f64) -> (f64, f64) {
    let n = x.len() as f64;
    let (mut re, mut im, mut all) = (0.0, 0.0, 0.0);
    for (i, &x) in x.iter().enumerate() {
        let w = 0.5 - 0.5 * (TAU * i as f64 / n).cos();
        let (sin, cos) = (TAU * hz * i as f64 / SR).sin_cos();
        re += w * f64::from(x) * cos;
        im -= w * f64::from(x) * sin;
        all += w;
    }
    (2.0 * re.hypot(im) / all, im.atan2(re))
}

fn height(x: &[f32], hz: f64) -> f64 {
    tone(x, hz).0
}

/// The frequency of the tone near `about`, from how its phase runs on between
/// two stretches.
fn frequency(x: &[f32], about: f64) -> f64 {
    let (window, hop) = (x.len() / 2, x.len() / 4);
    let apart = hop as f64 / SR;
    let ran = tone(&x[hop..hop + window], about).1 - tone(&x[..window], about).1;
    let extra = ran - TAU * about * apart;
    about + (extra - TAU * (extra / TAU).round()) / (TAU * apart)
}

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
}

#[test]
fn every_wheel_sounds_at_its_published_frequency() {
    for wheel in 1..=91_usize {
        // The pedals' 16' reaches the lowest twelve, the manual's 8' and 1' the
        // rest.
        let x = if wheel <= 12 {
            let mut s = silent();
            s.pedals[0] = 8;
            keys(s, Manual::Pedals, &[23 + wheel as u8], 2.0)
        } else if wheel <= 73 {
            keys(one_bar(2, 8), Manual::Upper, &[23 + wheel as u8], 1.0)
        } else {
            keys(one_bar(8, 8), Manual::Upper, &[wheel as u8 - 13], 1.0)
        };
        let x = &x[4800..];
        let want = published(wheel);
        let got = frequency(x, want);
        // The published figures are rounded.
        assert!(
            (got - want).abs() < 2.0e-5 * want,
            "wheel {wheel}: {got} not {want}"
        );
        assert!((height(x, got) - FULL).abs() < 1.0e-4, "wheel {wheel}");
        // Close to equal temperament, A4 being wheel 46.
        let even = 440.0 * ((wheel as f64 - 46.0) / 12.0).exp2();
        let cents = 1200.0 * (got / even).log2();
        let most = if wheel > 84 { 2.0 } else { 0.75 };
        assert!(cents.abs() < most, "wheel {wheel}: {cents} cents");
    }
    // Close to it, not on it: G#1 is 0.7 cents flat.
    assert!((tonewood_dsp::tonewheel_hz(9) - 51.913).abs() > 0.015);
}

#[test]
fn drawbars_are_the_nine_partials_of_a_key() {
    let mut settings = silent();
    settings.upper = [8; 9];
    // Middle C: its 8' is wheel 37. 16', 5 1/3', 8' and so on up to 1'.
    let x = keys(settings, Manual::Upper, &[60], 2.0);
    let x = &x[4800..];
    let wheels = [25, 44, 37, 49, 56, 61, 65, 68, 73];
    let mut sum = 0.0;
    for wheel in wheels {
        let got = height(x, published(wheel));
        assert!((got - FULL).abs() < 2.0e-4, "wheel {wheel}: {got}");
        sum += FULL * FULL / 2.0;
    }
    let level = rms(x);
    assert!(
        (level / sum.sqrt() - 1.0).abs() < 0.002,
        "something else sounds: {level}"
    );
}

#[test]
fn each_drawbar_step_is_three_decibels_and_zero_is_silent() {
    for bar in 0..9 {
        let levels: Vec<f64> = (1..=8)
            .map(|d| rms(&keys(one_bar(bar, d), Manual::Upper, &[60], 0.5)[2400..]))
            .collect();
        for pair in levels.windows(2) {
            let step = 20.0 * (pair[1] / pair[0]).log10();
            assert!((step - 3.0).abs() < 0.02, "bar {bar}: {step} dB");
        }
        let none = keys(one_bar(bar, 0), Manual::Upper, &[60], 0.1);
        assert!(none.iter().all(|&x| x == 0.0));
    }
}

#[test]
fn pitches_past_either_end_of_a_manual_fold_back() {
    // Bar, key, and the wheel it comes to: the lowest octave of 16' repeats the
    // second, and past wheel 91 it is an octave down again, or two.
    for (bar, key, wheel) in [
        (0, 36, 13),
        (0, 47, 24),
        (0, 48, 13),
        (8, 78, 91),
        (8, 79, 80),
        (8, 96, 85),
        (5, 96, 85),
        (7, 96, 80),
        (2, 96, 73),
    ] {
        for manual in [Manual::Upper, Manual::Lower] {
            let mut settings = silent();
            (settings.upper[bar], settings.lower[bar]) = (8, 8);
            let x = keys(settings, manual, &[key], 1.0);
            let got = height(&x[4800..], published(wheel));
            assert!((got - FULL).abs() < 1.0e-4, "bar {bar} key {key}: {got}");
        }
    }
    // The pedals' two drawbars are an octave apart.
    for (bar, wheel) in [(0, 13), (1, 25)] {
        let mut settings = silent();
        settings.pedals[bar] = 8;
        let x = keys(settings, Manual::Pedals, &[36], 1.0);
        assert!((height(&x[4800..], published(wheel)) - FULL).abs() < 1.0e-4);
    }
}

#[test]
fn keys_that_a_manual_does_not_have_are_ignored() {
    let mut settings = silent();
    (settings.upper, settings.pedals) = ([8; 9], [8; 2]);
    for (manual, key) in [
        (Manual::Upper, 35),
        (Manual::Upper, 97),
        (Manual::Pedals, 49),
    ] {
        let x = keys(settings, manual, &[key], 0.1);
        assert!(x.iter().all(|&x| x == 0.0), "{key}");
    }
}

#[test]
fn contacts_close_one_by_one_and_the_same_way_every_time() {
    let first_sound = |bar: usize| {
        let x = keys(one_bar(bar, 8), Manual::Upper, &[60], 0.05);
        x.iter().position(|&x| x != 0.0).unwrap() - 31
    };
    let times: Vec<usize> = (0..9).map(first_sound).collect();
    // Within 4 ms, and spread out inside that.
    assert!(times.iter().all(|&t| t <= 192), "{times:?}");
    let spread = times.iter().max().unwrap() - times.iter().min().unwrap();
    assert!(spread > 48, "{times:?}");
    assert_eq!(times, (0..9).map(first_sound).collect::<Vec<_>>());
}

/// The largest step from one frame to the next.
fn steepest(x: &[f32]) -> f64 {
    x.windows(2)
        .map(|w| f64::from(w[1] - w[0]).abs())
        .fold(0.0, f64::max)
}

/// The largest second difference, which a jump or a corner makes large.
fn roughest(x: &[f32]) -> f64 {
    x.windows(3)
        .map(|w| f64::from(w[2] - 2.0 * w[1] + w[0]).abs())
        .fold(0.0, f64::max)
}

#[test]
fn key_click_is_there_when_asked_for_and_not_otherwise() {
    // A low wheel alone changes slowly, so an edge stands out.
    let onset = |click: f64| {
        let settings = OrganSettings {
            click,
            ..one_bar(2, 8)
        };
        let mut organ = Organ::new(RATE, settings);
        let x = render(&mut organ, 24_000, &[on(Manual::Upper, 36, 4800)]);
        steepest(&x[..12_000]) / steepest(&x[12_000..])
    };
    let (hard, soft) = (onset(1.0), onset(0.0));
    println!("onset against steady tone: {hard:.0} times with click, {soft:.2} without");
    assert!(hard > 20.0, "{hard}");
    assert!(soft < 2.0, "{soft}");
}

#[test]
fn drawbars_and_switches_move_without_clicks() {
    let mut settings = silent();
    settings.upper = [0, 0, 8, 0, 0, 0, 0, 0, 0];
    let mut organ = Organ::new(RATE, settings);
    render(&mut organ, 4800, &[on(Manual::Upper, 48, 0)]);
    let steady = roughest(&render(&mut organ, 4800, &[]));
    let mut moving = Vec::new();
    for round in 0..40 {
        let mut s = settings;
        s.upper[2] = [0, 8, 3, 8][round % 4];
        if round >= 20 {
            s.vibrato = [Vibrato::Off, Vibrato::C3][round % 2];
            s.percussion.on = round % 3 == 0;
            s.percussion.third = round % 6 == 0;
        }
        organ.set(s);
        moving.extend(render(&mut organ, 613, &[]));
    }
    let ratio = roughest(&moving) / steady;
    println!("drawbars and switches jumping: {ratio:.2} times a steady tone");
    // The octave and twelfth of the percussion are a little steeper.
    assert!(ratio < 2.0, "{ratio}");
}

fn percussion(third: bool, soft: bool, slow: bool) -> OrganSettings {
    OrganSettings {
        percussion: Percussion {
            on: true,
            third,
            soft,
            slow,
        },
        ..silent()
    }
}

/// The height of a tone over 50 ms from `secs`.
fn at(x: &[f32], secs: f64, hz: f64) -> f64 {
    let from = (secs * SR) as usize;
    height(&x[from..from + 2400], hz)
}

#[test]
fn percussion_decays_in_the_stated_times() {
    for (third, wheel) in [(false, 49), (true, 56)] {
        for (slow, secs) in [(false, 1.0), (true, 4.0)] {
            let x = keys(percussion(third, false, slow), Manual::Upper, &[60], 1.0);
            let hz = published(wheel);
            let fall = 20.0 * (at(&x, 0.6, hz) / at(&x, 0.1, hz)).log10();
            let want = -60.0 * 0.5 / secs;
            assert!((fall - want).abs() < 0.2, "{fall} dB, not {want}");
            let other = published(if third { 49 } else { 56 });
            assert!(at(&x, 0.1, other) < 1.0e-4);
        }
    }
    let normal = keys(percussion(false, false, false), Manual::Upper, &[60], 0.3);
    let soft = keys(percussion(false, true, false), Manual::Upper, &[60], 0.3);
    let down = 20.0 * (rms(&soft) / rms(&normal)).log10();
    assert!((down + 6.0).abs() < 0.05, "{down}");
    // Neither the lower manual nor the pedals have it.
    let lower = keys(percussion(false, false, false), Manual::Lower, &[60], 0.1);
    assert!(lower.iter().all(|&x| x == 0.0));
}

#[test]
fn percussion_takes_the_one_foot_drawbar() {
    let mut settings = percussion(false, false, false);
    settings.upper[8] = 8;
    let x = keys(settings, Manual::Upper, &[60], 0.3);
    assert!(at(&x, 0.1, published(73)) < 1.0e-4);
}

#[test]
fn percussion_strikes_again_only_after_all_keys_are_up() {
    let mut organ = Organ::new(RATE, percussion(false, false, false));
    let half = 24_000;
    let c = published(49);
    let e = published(53);
    let events = [
        on(Manual::Upper, 60, 0),
        // A second key, legato, half a second in: 30 dB down by then.
        on(Manual::Upper, 64, half),
        off(Manual::Upper, 60, half + 9600),
        // E is still held, so C again does not strike.
        on(Manual::Upper, 60, 2 * half),
        off(Manual::Upper, 60, 2 * half + 9600),
        off(Manual::Upper, 64, 2 * half + 9600),
        // Everything was up: it strikes.
        on(Manual::Upper, 64, 3 * half),
    ];
    let x = render(&mut organ, 4 * half as usize, &events);
    let first = at(&x, 0.05, c);
    let late = 20.0 * (at(&x, 0.55, e) / first).log10();
    assert!((late + 30.0).abs() < 0.3, "{late} dB");
    let again = 20.0 * (at(&x, 1.05, c) / first).log10();
    assert!((again + 60.0).abs() < 0.5, "{again} dB");
    let struck = 20.0 * (at(&x, 1.55, e) / first).log10();
    assert!(struck.abs() < 0.1, "{struck} dB");
}

/// The highest and lowest frequency of a tone about `hz`, 2 ms at a time.
fn swing(x: &[f32], hz: f64) -> (f64, f64) {
    let mut ups = Vec::new();
    for (i, w) in x.windows(2).enumerate() {
        if w[0] < 0.0 && w[1] >= 0.0 {
            ups.push(i as f64 + f64::from(w[0] / (w[0] - w[1])));
        }
    }
    // Over two periods, to even out the interpolation.
    let each = ups.windows(3).map(|w| 2.0 * SR / (w[2] - w[0]));
    each.fold((hz, hz), |(low, high), f| (low.min(f), high.max(f)))
}

#[test]
fn the_scanner_bends_the_pitch_more_at_each_step() {
    let hz = published(61);
    let mut last = 0.0;
    for (vibrato, delay) in [
        (Vibrato::V1, 0.000_35),
        (Vibrato::V2, 0.000_65),
        (Vibrato::V3, 0.001),
    ] {
        let settings = OrganSettings {
            vibrato,
            ..one_bar(2, 8)
        };
        let x = keys(settings, Manual::Upper, &[84], 1.0);
        let (low, high) = swing(&x[4800..], hz);
        // A delay that runs up and down again 6.87 times a second.
        let want = hz * 2.0 * delay * 6.87;
        let got = (high - low) / 2.0;
        println!("{vibrato:?}: {got:.1} Hz to either side of {hz:.0} Hz");
        assert!((got / want - 1.0).abs() < 0.1, "{got} not {want}");
        assert!(got > last);
        last = got;
    }
    // Chorus keeps the steady tone, so the sum beats.
    let settings = OrganSettings {
        vibrato: Vibrato::C3,
        ..one_bar(2, 8)
    };
    let x = keys(settings, Manual::Upper, &[84], 1.0);
    let parts: Vec<f64> = x[4800..].chunks_exact(240).map(rms).collect();
    let (low, high) = parts
        .iter()
        .fold((f64::MAX, 0.0_f64), |(l, h), &p| (l.min(p), h.max(p)));
    assert!(low < 0.3 * high, "{low} {high}");
}

/// What is left of `x` once the tones at `hz` are taken out, against all of it.
fn rest_db(x: &[f32], hz: &[f64]) -> f64 {
    let mut left = x.to_vec();
    for _ in 0..3 {
        for &hz in hz {
            let (a, phase) = tone(&left, hz);
            for (i, x) in left.iter_mut().enumerate() {
                *x -= (a * (TAU * hz * i as f64 / SR + phase).cos()) as f32;
            }
        }
    }
    // Through the same window as the measurement.
    let windowed = |x: &[f32]| -> Vec<f32> {
        let n = x.len() as f64;
        x.iter()
            .enumerate()
            .map(|(i, &x)| x * (0.5 - 0.5 * (2.0 * PI * i as f64 / n).cos()) as f32)
            .collect()
    };
    20.0 * (rms(&windowed(&left)) / rms(&windowed(x))).log10()
}

#[test]
fn drive_adds_harmonics_and_almost_no_wrong_notes() {
    // The top wheel, whose harmonics pass half the sample rate the soonest.
    // As checked against the published figure above, to all its decimals.
    let top = tonewood_dsp::tonewheel_hz(91);
    let driven = |drive: f64| {
        let settings = OrganSettings {
            drive,
            ..one_bar(8, 8)
        };
        keys(settings, Manual::Upper, &[78], 1.5)[24_000..].to_vec()
    };
    let (clean, hot) = (driven(0.0), driven(1.0));
    assert!(height(&clean, 2.0 * top) < 1.0e-6);
    let second = 20.0 * (height(&hot, 2.0 * top) / height(&hot, top)).log10();
    assert!(second > -30.0, "{second}");
    // Harmonics 2 to 4 are below 24 kHz. Whatever else there is came back from
    // above it, or is left of the constant offset.
    let wrong = rest_db(&hot, &[top, 2.0 * top, 3.0 * top, 4.0 * top]);
    println!("second harmonic {second:.1} dB, everything that should not be there {wrong:.1} dB");
    assert!(wrong < -70.0, "{wrong} dB");
}

/// A number stream that is the same every run.
fn random(state: &mut u64) -> u32 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1);
    (*state >> 33) as u32
}

fn everything() -> OrganSettings {
    OrganSettings {
        upper: [8; 9],
        lower: [8; 9],
        pedals: [8; 2],
        percussion: Percussion {
            on: true,
            ..Percussion::default()
        },
        vibrato: Vibrato::C3,
        click: 1.0,
        drive: 0.5,
    }
}

/// Keys going up and down at random, many of them outliving no contact.
fn playing(frames: u32, state: &mut u64) -> Vec<TimedOrganEvent> {
    let mut events = Vec::new();
    let mut offset = 0;
    loop {
        offset += random(state) % 40;
        if offset >= frames {
            return events;
        }
        let manual = [Manual::Upper, Manual::Lower, Manual::Pedals][random(state) as usize % 3];
        let low = if manual == Manual::Pedals { 24 } else { 36 };
        // Few keys, so that they are often struck again.
        let key = low + (random(state) % 7) as u8;
        events.push(if random(state) % 2 == 0 {
            on(manual, key, offset)
        } else {
            off(manual, key, offset)
        });
    }
}

#[test]
fn no_key_sticks_and_an_idle_organ_is_silent() {
    let mut organ = Organ::new(RATE, everything());
    let idle = render(&mut organ, 24_000, &[]);
    assert!(idle.iter().all(|&x| x == 0.0));
    let mut state = 7;
    for round in 0..20 {
        let events = playing(9600, &mut state);
        render(&mut organ, 9600, &events);
        // Let go, by name or all at once.
        let up: Vec<_> = if round % 2 == 0 {
            let all = [Manual::Upper, Manual::Lower, Manual::Pedals];
            all.iter()
                .flat_map(|&m| (24..=96).map(move |k| off(m, k, 0)))
                .collect()
        } else {
            vec![TimedOrganEvent {
                offset: 0,
                event: OrganEvent::AllOff,
            }]
        };
        // The preamp's offset filter takes a while to run out.
        let after = render(&mut organ, 144_000, &up);
        assert!(after[96_000..].iter().all(|&x| x == 0.0), "round {round}");
    }
}

#[test]
fn the_same_at_any_block_size_and_every_time() {
    let frames = 24_000;
    let mut state = 3;
    let events = playing(frames as u32, &mut state);
    let run = |block: usize| {
        let mut organ = Organ::new(RATE, everything());
        let mut out = Vec::new();
        // Settings change at fixed frames.
        for (part, from) in (0..frames).step_by(8000).enumerate() {
            let mut s = everything();
            s.upper[part] = 2;
            s.drive = [0.0, 0.8, 0.3][part];
            organ.set(s);
            let mut at = from;
            while at < from + 8000 {
                let n = block.min(from + 8000 - at);
                let here: Vec<_> = events
                    .iter()
                    .filter(|e| (at..at + n).contains(&(e.offset as usize)))
                    .map(|e| TimedOrganEvent {
                        offset: e.offset - at as u32,
                        ..*e
                    })
                    .collect();
                out.extend(render(&mut organ, n, &here));
                at += n;
            }
        }
        out
    };
    let whole = run(8000);
    assert!(rms(&whole) > 0.05);
    for block in [8000, 1, 64, 441] {
        assert!(run(block) == whole, "blocks of {block}");
    }
}

#[test]
fn reset_starts_over_and_nothing_ever_stops_being_a_number() {
    for rate in SampleRate::ALL {
        let settings = OrganSettings {
            click: f64::NAN,
            drive: f64::INFINITY,
            upper: [200; 9],
            ..everything()
        };
        let mut organ = Organ::new(rate, settings);
        assert_eq!(organ.settings().upper, [8; 9]);
        assert_eq!(organ.settings().drive, 1.0);
        let notes = [on(Manual::Upper, 60, 5), on(Manual::Pedals, 30, 9)];
        let first = render(&mut organ, 4096, &notes);
        assert!(first.iter().all(|x| x.is_finite()) && rms(&first) > 0.01);
        organ.reset();
        assert!(render(&mut organ, 4096, &notes) == first, "{rate:?}");
    }
}
