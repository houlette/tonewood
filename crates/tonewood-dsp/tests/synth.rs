//! The synth, measured by what comes out of it.

mod keys_common;

use keys_common::*;
use tonewood_dsp::{
    KeyEvent, SampleRate, Synth, SynthEnvelope, SynthFilter, SynthFilterKind, SynthLfo,
    SynthOscillator, SynthPreset, SynthSettings, SynthWave, STEAL_SECS, SYNTH_VOICES,
};

const RATE: SampleRate = SampleRate::Hz48000;
const PRESETS: [SynthPreset; 5] = [
    SynthPreset::Saw,
    SynthPreset::Bass,
    SynthPreset::Pad,
    SynthPreset::Pluck,
    SynthPreset::Glass,
];

fn synth(settings: SynthSettings) -> Synth {
    Synth::new(RATE, settings)
}

/// One oscillator alone, the filter as open as it goes, held at full level.
fn bare(wave: SynthWave, position: f64) -> SynthSettings {
    let start = SynthSettings::default();
    let osc = |level| SynthOscillator {
        wave,
        position,
        level,
        semitones: 0,
        cents: 0.0,
    };
    SynthSettings {
        oscillators: [osc(1.0), osc(0.0)],
        filter: SynthFilter {
            kind: SynthFilterKind::SoftLowPass,
            cutoff_hz: 20_000.0,
            resonance: 0.0,
            envelope: 0.0,
            follow_keys: 0.0,
            velocity: 0.0,
        },
        envelope: SynthEnvelope {
            attack: 0.001,
            decay: 1.0,
            sustain: 1.0,
            release: 0.01,
        },
        velocity: 0.0,
        ..start
    }
}

fn sine() -> SynthSettings {
    bare(SynthWave::Analog, 0.0)
}

#[test]
fn every_note_is_in_tune() {
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        for key in 21..=120 {
            let sr = rate.as_f64();
            let x = Synth::new(rate, sine()).left(sr as usize, &[on(key, 100, 0)]);
            worst = worst.max(cents_off(&x[4800..], pitch(key), sr).abs());
        }
    }
    println!("worst: {worst:.4} cents");
    assert!(worst < 0.01, "{worst}");
    // Semitones and cents.
    let mut s = sine();
    (s.oscillators[0].semitones, s.oscillators[0].cents) = (-12, 50.0);
    let x = synth(s).left(48_000, &[on(69, 100, 0)]);
    let half_up = 220.0 * (50.0_f64 / 1200.0).exp2();
    assert!(cents_off(&x[4800..], half_up, SR).abs() < 0.01);
}

#[test]
fn almost_nothing_comes_back_from_above_half_the_sample_rate() {
    let mut worst = Vec::new();
    for wave in SynthWave::ALL {
        let mut here = (-300.0, 0, 0.0, RATE);
        for rate in [SampleRate::Hz44100, RATE, SampleRate::Hz96000] {
            for position in [0.17, 1.0 / 3.0, 2.0 / 3.0, 1.0] {
                for key in (24..=127).step_by(7) {
                    let sr = rate.as_f64();
                    // Low overtones are close together.
                    let frames = if key < 31 { 1 << 17 } else { 1 << 16 };
                    let events = [on(key, 127, 0)];
                    let x = Synth::new(rate, bare(wave, position)).left(4800 + frames, &events);
                    let wrong =
                        wrong_notes_db(&x[4800..], pitch(key), 7.0 * sr / frames as f64, sr);
                    if wrong > here.0 {
                        here = (wrong, key, position, rate);
                    }
                }
            }
        }
        println!("{wave:?}: {here:?}");
        worst.push(here.0);
    }
    assert!(worst.iter().all(|&w| w < -65.0), "{worst:?}");
}

#[test]
fn a_bending_note_brings_nothing_back_either() {
    // The highest key whose overtones just fit, pushed up by all there is.
    let mut s = bare(SynthWave::Analog, 2.0 / 3.0);
    s.lfo = SynthLfo {
        hz: 0.5,
        cents: 100.0,
        octaves: 0.0,
        position: 0.0,
    };
    for key in [84, 91, 98, 103] {
        // Around the top of the bend, half a second in, it is nearly steady.
        let x = synth(s).left(32_768, &[on(key, 127, 0)]);
        let x = &x[24_000 - 2048..24_000 + 2048];
        let hz = pitch(key + 1);
        let wrong = wrong_notes_db(x, hz, 200.0, SR);
        println!("key {key}: {wrong:.0} dB");
        assert!(wrong < -70.0, "{wrong}");
    }
}

#[test]
fn waves_have_the_overtones_they_should() {
    let hz = pitch(57);
    let level = |wave, position, n: usize| {
        let x = synth(bare(wave, position)).left(28_800, &[on(57, 100, 0)]);
        height(&x[4800..], n as f64 * hz) / height(&x[4800..], hz)
    };
    let third = 1.0 / 3.0;
    for n in 2..=7_usize {
        let nth = n as f64;
        let odd = (n % 2) as f64;
        for (position, want) in [
            (0.0, 0.0),
            (third, odd / (nth * nth)),
            (2.0 * third, 1.0 / nth),
            (1.0, odd / nth),
        ] {
            let got = level(SynthWave::Analog, position, n);
            assert!(
                (got - want).abs() < 0.003,
                "{position} {n}: {got} not {want}"
            );
        }
    }
    // Every shape is as loud as the others.
    for wave in SynthWave::ALL {
        for shape in 0..4 {
            let s = bare(wave, f64::from(shape) / 3.0);
            let x = synth(s).left(48_000, &[on(57, 100, 0)]);
            let level = db(rms(&x[4800..]) / 0.125);
            assert!(level.abs() < 0.2, "{wave:?} {shape}: {level} dB");
        }
    }
}

#[test]
fn filters_cut_where_and_how_they_say() {
    // A sine through the filter against a sine through none.
    let gain = |kind, hz: f64, resonance, key| {
        let mut s = sine();
        s.filter.kind = kind;
        s.filter.cutoff_hz = hz;
        s.filter.resonance = resonance;
        let x = synth(s).left(48_000, &[on(key, 100, 0)]);
        db(height(&x[24_000..], pitch(key)) / 0.176_777)
    };
    let cut = pitch(72);
    for (kind, at, far) in [
        (
            SynthFilterKind::LowPass,
            -3.0,
            [(24, 0.0), (96, -48.2), (108, -73.5)],
        ),
        (
            SynthFilterKind::SoftLowPass,
            -3.0,
            [(24, 0.0), (96, -24.1), (108, -36.7)],
        ),
        (
            SynthFilterKind::HighPass,
            -3.0,
            [(24, -48.2), (48, -24.1), (108, 0.0)],
        ),
        (
            SynthFilterKind::BandPass,
            0.0,
            [(36, -15.1), (48, -9.0), (96, -9.1)],
        ),
    ] {
        let here = gain(kind, cut, 0.0, 72);
        assert!((here - at).abs() < 0.05, "{kind:?}: {here}");
        for (key, want) in far {
            let got = gain(kind, cut, 0.0, key);
            assert!((got - want).abs() < 1.0, "{kind:?} {key}: {got} not {want}");
        }
        assert!(gain(kind, cut, 1.0, 72) > here + 5.0 || kind == SynthFilterKind::BandPass);
    }
}

#[test]
fn envelopes_keep_their_times() {
    let mut s = sine();
    s.envelope = SynthEnvelope {
        attack: 0.1,
        decay: 0.3,
        sustain: 0.25,
        release: 0.2,
    };
    let x = synth(s).left(96_000, &[on(105, 100, 0), off(105, 48_000)]);
    // Over 10 ms, against the full level.
    let level = |secs: f64| {
        let i = (secs * SR) as usize;
        rms(&x[i - 240..i + 240]) / 0.125
    };
    assert!((level(0.05) - 0.5).abs() < 0.01, "{}", level(0.05));
    let half = 0.25 + 0.75 * 10.0_f64.powf(-1.5);
    assert!((level(0.25) - half).abs() < 0.01, "{}", level(0.25));
    assert!((level(0.9) - 0.25).abs() < 0.002, "{}", level(0.9));
    let fall = db(level(1.05) / level(0.9));
    assert!((fall + 15.0).abs() < 0.5, "{fall}");
    // The filter has one too: up three octaves and back.
    let mut s = bare(SynthWave::Analog, 2.0 / 3.0);
    s.filter.cutoff_hz = 300.0;
    s.filter.envelope = 3.0;
    s.filter_envelope = SynthEnvelope {
        attack: 0.05,
        decay: 0.2,
        sustain: 0.0,
        release: 0.1,
    };
    let x = synth(s).left(48_000, &[on(45, 100, 0)]);
    let bright = |i: usize| height(&x[i..i + 1200], 10.0 * pitch(45));
    assert!(bright(2400) > 5.0 * bright(24_000));
}

#[test]
fn harder_notes_are_louder_and_brighter() {
    for preset in PRESETS {
        let mut last = 0.0;
        for velocity in [1, 30, 60, 90, 127] {
            let x = synth(SynthSettings::of(preset)).left(24_000, &[on(48, velocity, 0)]);
            let level = rms(&x);
            assert!(level > 1.05 * last, "{preset:?} {velocity}");
            last = level;
        }
    }
    let mut s = bare(SynthWave::Analog, 2.0 / 3.0);
    s.velocity = 0.0;
    (s.filter.cutoff_hz, s.filter.velocity) = (2000.0, 4.0);
    let bright = |velocity| {
        let x = synth(s).left(24_000, &[on(48, velocity, 0)]);
        height(&x[4800..], 8.0 * pitch(48)) / height(&x[4800..], pitch(48))
    };
    assert!(bright(127) > 8.0 * bright(20));
}

#[test]
fn the_slow_wave_bends_the_pitch_by_its_cents() {
    let mut s = sine();
    s.lfo = SynthLfo {
        hz: 5.0,
        cents: 50.0,
        octaves: 0.0,
        position: 0.0,
    };
    let x = synth(s).left(96_000, &[on(93, 100, 0)]);
    let mut ups = Vec::new();
    for (i, w) in x.windows(2).enumerate().skip(4800) {
        if w[0] < 0.0 && w[1] >= 0.0 {
            ups.push(i as f64 + f64::from(w[0] / (w[0] - w[1])));
        }
    }
    let cents = |w: &[f64]| 1200.0 * (8.0 * SR / (w[8] - w[0]) / pitch(93)).log2();
    let (low, high) = ups
        .windows(9)
        .map(cents)
        .fold((0.0_f64, 0.0_f64), |(l, h), c| (l.min(c), h.max(c)));
    println!("{low:.1} to {high:.1} cents");
    assert!((low + 50.0).abs() < 1.5 && (high - 50.0).abs() < 1.5);
}

#[test]
fn unison_spreads_without_getting_louder() {
    let saw = bare(SynthWave::Analog, 2.0 / 3.0);
    let one = synth(saw).stereo(96_000, &[on(57, 100, 0)]);
    assert!(one[0] == one[1]);
    for unison in 2..=5 {
        let s = SynthSettings {
            unison,
            detune: 25.0,
            width: 1.0,
            ..saw
        };
        let [l, r] = synth(s).stereo(96_000, &[on(57, 100, 0)]);
        assert!(l != r);
        let both = (rms(&l).powi(2) + rms(&r).powi(2)).sqrt();
        let level = db(both / (rms(&one[0]) * 2.0_f64.sqrt()));
        assert!(level.abs() < 1.0, "{unison}: {level} dB");
        // The outermost are where they should be.
        for cents in [-25.0, 25.0] {
            let side = if cents < 0.0 { &l } else { &r };
            let hz = pitch(57) * (cents / 1200.0_f64).exp2();
            assert!(height(&side[14_464..], hz) > 0.05, "{unison} {cents}");
        }
    }
}

#[test]
fn one_note_too_many_takes_the_oldest_without_a_click() {
    // Low sines change slowly, so an edge stands out.
    let mut s = sine();
    s.envelope.attack = 0.05;
    let key = |i: usize| 51 - i as u8;
    let mut events: Vec<_> = (0..SYNTH_VOICES)
        .map(|i| on(key(i), 100, i * 100))
        .collect();
    let steady = {
        let x = synth(s).left(48_000, &events);
        roughest(&x[9600..])
    };
    for i in 0..SYNTH_VOICES {
        events.push(on(key(SYNTH_VOICES + i), 100, 24_000 + 301 * i));
    }
    let mut p = synth(s);
    let x = p.left(48_000, &events);
    assert_eq!(p.sounding(), SYNTH_VOICES);
    let ratio = roughest(&x[9600..]) / steady;
    println!("taking 16 voices: {ratio:.2} times a steady chord");
    // Cut off at once, it would be hundreds of times.
    assert!(ratio < 3.0, "{ratio}");
    // All that is left is the 16 last.
    let mut p = synth(s);
    p.left(48_000, &events);
    let x = p.left(96_000, &[]);
    for i in 0..2 * SYNTH_VOICES {
        let there = height(&x, pitch(key(i))) > 0.1;
        assert_eq!(there, i >= SYNTH_VOICES, "note {i}");
    }
}

#[test]
fn a_taken_voice_starts_its_new_note_in_time() {
    let mut s = sine();
    s.envelope.attack = 0.001;
    let mut events: Vec<_> = (0..16).map(|i| on(24 + i, 100, 0)).collect();
    events.push(on(100, 100, 24_003));
    let x = synth(s).left(28_800, &events);
    // From when the new note's pitch is half as loud as it gets.
    let level = |i: usize| height(&x[i - 96..i + 96], pitch(100));
    let full = level(26_000);
    let start = (24_003..).find(|&i| level(i) > 0.5 * full).unwrap() - 24_003;
    println!("{:.1} ms late", start as f64 / 48.0);
    assert!(start as f64 / SR < STEAL_SECS + 0.002, "{start}");
}

#[test]
fn notes_that_were_let_go_are_taken_first() {
    let mut s = sine();
    s.envelope.release = 10.0;
    let mut events: Vec<_> = (0..16).map(|i| on(60 + i, 100, 0)).collect();
    // The newest is let go, so it is the one to go.
    events.push(off(75, 9600));
    events.push(on(90, 100, 14_400));
    let mut p = synth(s);
    p.left(24_000, &events);
    let x = p.left(48_000, &[]);
    for key in 60..75 {
        assert!(height(&x, pitch(key)) > 0.1, "{key}");
    }
    assert!(height(&x, pitch(75)) < 1.0e-3);
    assert!(height(&x, pitch(90)) > 0.1);
}

#[test]
fn a_key_struck_again_goes_on_without_a_click() {
    let s = sine();
    let mut p = synth(s);
    let once = p.left(9600, &[on(48, 40, 0)]);
    let events: Vec<_> = (0..40)
        .flat_map(|i| {
            [
                off(48, i * 1003),
                on(48, [127, 20][i % 2], i * 1003 + 97 * (i % 4)),
            ]
        })
        .collect();
    let x = p.left(48_000, &events);
    assert_eq!(p.sounding(), 1);
    let ratio = roughest(&x) / roughest(&once);
    println!("struck again: {ratio:.2} times as rough");
    assert!(ratio < 3.0, "{ratio}");
}

#[test]
fn settings_change_without_clicks() {
    let s = SynthSettings {
        filter: SynthFilter {
            kind: SynthFilterKind::LowPass,
            cutoff_hz: 600.0,
            ..sine().filter
        },
        ..sine()
    };
    let mut p = synth(s);
    p.left(9600, &[on(48, 100, 0)]);
    let steady = roughest(&p.left(4800, &[]));
    let mut x = Vec::new();
    for round in 0..60 {
        let mut s = s;
        s.oscillators[0].level = [1.0, 0.2][round % 2];
        s.filter.cutoff_hz = [600.0, 60.0, 2000.0][round % 3];
        s.oscillators[0].cents = [0.0, 100.0, -100.0][round / 2 % 3];
        // Those that wait for the next note.
        s.unison = 1 + (round % 5) as u8;
        s.oscillators[0].semitones = (round % 12) as i8;
        s.oscillators[0].wave = SynthWave::ALL[round % 4];
        p.set(s);
        x.extend(p.left(613, &[]));
    }
    let ratio = roughest(&x) / steady;
    println!("settings jumping: {ratio:.2} times a steady tone");
    assert!(ratio < 2.0, "{ratio}");
}

#[test]
fn the_pedal_holds_notes() {
    let s = sine();
    let run = |events: &[_]| synth(s).left(48_000, events);
    let held = run(&[on(60, 100, 0)]);
    let x = run(&[
        at(0, KeyEvent::Sustain(true)),
        on(60, 100, 0),
        off(60, 9600),
        at(24_000, KeyEvent::Sustain(false)),
    ]);
    assert!(x[..24_000] == held[..24_000]);
    assert!(x[26_400..].iter().all(|&x| x == 0.0));
}

#[test]
fn an_idle_synth_is_silent_and_no_note_sticks() {
    let mut state = 9;
    for preset in PRESETS {
        let mut s = SynthSettings::of(preset);
        s.envelope.release = 0.1;
        let mut p = synth(s);
        assert!(p.left(4800, &[]).iter().all(|&x| x == 0.0));
        for apart in [3, 60, 900] {
            let events = playing(9600, apart, &mut state);
            assert!(peak(&p.left(9600, &events)) > 0.0);
            let x = p.left(24_000, &[at(0, KeyEvent::AllOff)]);
            assert_eq!(p.sounding(), 0, "{preset:?}");
            assert!(x[12_000..].iter().all(|&x| x == 0.0));
        }
    }
}

#[test]
fn a_held_note_that_has_died_away_frees_its_voice() {
    let mut s = sine();
    (s.envelope.decay, s.envelope.sustain) = (0.2, 0.0);
    let mut p = synth(s);
    p.left(9600, &[on(60, 100, 0)]);
    assert_eq!(p.sounding(), 1);
    let x = p.left(48_000, &[]);
    assert_eq!(p.sounding(), 0);
    assert!(x[40_000..].iter().all(|&x| x == 0.0));
    // Letting it go now does nothing, and it can be struck again.
    let x = p.left(9600, &[off(60, 0), on(60, 100, 10)]);
    assert!(peak(&x) > 0.1);
}

#[test]
fn the_same_at_any_block_size_and_every_time() {
    let mut state = 21;
    for preset in PRESETS {
        let s = SynthSettings {
            unison: 3,
            lfo: SynthLfo {
                hz: 6.0,
                cents: 20.0,
                octaves: 0.5,
                position: 0.1,
            },
            ..SynthSettings::of(preset)
        };
        let events = playing(24_000, 150, &mut state);
        let whole = synth(s).in_blocks(24_000, 24_000, &events);
        assert!(rms(&whole) > 0.005);
        for block in [24_000, 1, 64, 441] {
            let x = synth(s).in_blocks(24_000, block, &events);
            assert!(x == whole, "{preset:?}: blocks of {block}");
        }
    }
}

#[test]
fn bad_settings_a_reset_and_every_rate() {
    for rate in SampleRate::ALL {
        let mut bad = SynthSettings::default();
        bad.oscillators[0].position = f64::NAN;
        bad.oscillators[1].semitones = 127;
        bad.oscillators[1].cents = f64::INFINITY;
        bad.unison = 200;
        bad.detune = f64::NAN;
        bad.filter.cutoff_hz = f64::INFINITY;
        bad.filter.resonance = 9.0;
        bad.filter.envelope = 1.0e300;
        bad.envelope.attack = f64::NAN;
        bad.envelope.release = -1.0;
        bad.lfo.hz = f64::NAN;
        bad.lfo.position = 7.0;
        let mut p = Synth::new(rate, bad);
        assert_eq!(
            (p.settings().unison, p.settings().filter.resonance),
            (5, 1.0)
        );
        let events = [
            on(127, 255, 1),
            on(0, 1, 2),
            on(255, 100, 3),
            on(60, 100, 5),
        ];
        let first = p.left(9600, &events);
        assert!(first.iter().all(|x| x.is_finite()) && rms(&first) > 0.01);
        assert_eq!(p.sounding(), 3);
        p.reset();
        assert!(p.left(9600, &events) == first, "{rate:?}");
    }
}
