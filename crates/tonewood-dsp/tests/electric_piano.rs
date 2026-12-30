//! The electric piano, measured by what comes out of it.

mod keys_common;

use keys_common::*;
use tonewood_dsp::{ElectricPiano, KeyEvent, PianoKind, PianoSettings, SampleRate};

const RATE: SampleRate = SampleRate::Hz48000;
const KINDS: [PianoKind; 2] = [PianoKind::Tine, PianoKind::Reed];

fn piano(settings: PianoSettings) -> ElectricPiano {
    ElectricPiano::new(RATE, settings)
}

fn note(settings: PianoSettings, key: u8, velocity: u8, secs: f64) -> Vec<f32> {
    piano(settings).left((secs * SR) as usize, &[on(key, velocity, 0)])
}

#[test]
fn every_key_is_in_tune_at_every_velocity() {
    let mut worst = 0.0_f64;
    for kind in KINDS {
        let [low, high] = kind.keys();
        for key in low..=high {
            for velocity in [30, 127] {
                let x = note(PianoSettings::of(kind), key, velocity, 0.9);
                let off = cents_off(&x[4800..], pitch(key), SR);
                worst = worst.max(off.abs());
            }
        }
    }
    println!("worst: {worst:.4} cents");
    assert!(worst < 0.05, "{worst} cents");
}

#[test]
fn keys_that_the_kind_does_not_have_are_ignored() {
    for kind in KINDS {
        let [low, high] = kind.keys();
        for key in [0, low - 1, high + 1, 127, 255] {
            let x = note(PianoSettings::of(kind), key, 100, 0.1);
            assert!(x.iter().all(|&x| x == 0.0), "{kind:?} {key}");
        }
    }
}

/// The overtones 2 to 8 of a note against the note itself.
fn overtones_db(x: &[f32], key: u8) -> f64 {
    let hz = pitch(key);
    let over: f64 = (2..=8).map(|n| height(x, n as f64 * hz).powi(2)).sum();
    db(over.sqrt() / height(x, hz))
}

#[test]
fn harder_notes_are_louder_and_bark() {
    for kind in KINDS {
        for key in [40, 52, 64, 76, 88] {
            let (mut level, mut bright) = (-200.0, -200.0);
            let mut all = Vec::new();
            for velocity in [16, 40, 64, 96, 127] {
                let x = note(PianoSettings::of(kind), key, velocity, 0.6);
                let (now, over) = (db(rms(&x)), overtones_db(&x[4800..], key));
                assert!(now > level + 2.0, "{kind:?} {key} {velocity}: {now} dB");
                // The hardest reeds go right past the pickup, and the note
                // itself grows again: allow for a little.
                assert!(over > bright - 2.5, "{kind:?} {key} {velocity}: {over}");
                (level, bright) = (now, over);
                all.push(over);
            }
            println!("{kind:?} {key}: overtones {all:.0?} dB");
            assert!(all[4] > all[0] + 15.0, "{kind:?} {key}: {all:?}");
        }
    }
}

#[test]
fn bark_and_bell_do_what_they_say() {
    for kind in KINDS {
        let start = PianoSettings::of(kind);
        let bark = |bark| {
            overtones_db(
                &note(PianoSettings { bark, ..start }, 52, 90, 0.6)[4800..],
                52,
            )
        };
        let (clean, middle, near) = (bark(0.0), bark(0.5), bark(1.0));
        assert!(
            clean + 6.0 < middle && middle + 1.0 < near,
            "{clean} {middle} {near}"
        );
        // The second mode, far from any overtone of the note.
        let hz = pitch(64)
            * if kind == PianoKind::Tine {
                6.267
            } else {
                6.972
            };
        let bell = |bell| {
            let x = note(
                PianoSettings {
                    bell,
                    bark: 0.0,
                    ..start
                },
                64,
                110,
                0.2,
            );
            height(&x[480..5280], hz)
        };
        let (none, half, full) = (bell(0.0), bell(0.5), bell(1.0));
        println!(
            "{kind:?}: bell {:.0} {:.0} {:.0} dB",
            db(none),
            db(half),
            db(full)
        );
        assert!(
            (full / half - 2.0).abs() < 0.1 && none < 0.1 * half,
            "{none} {half} {full}"
        );
    }
}

/// How fast a note falls between two moments, in dB a second.
fn fall(x: &[f32], hz: f64, from: f64, to: f64) -> f64 {
    let at = |secs: f64| {
        let i = (secs * SR) as usize;
        db(height(&x[i..i + 2400], hz))
    };
    (at(from) - at(to)) / (to - from)
}

#[test]
fn notes_ring_down_and_dampers_stop_them() {
    // The stated 60 dB times of middle C.
    for (kind, ring, damp) in [(PianoKind::Tine, 9.0, 0.18), (PianoKind::Reed, 4.0, 0.12)] {
        let settings = PianoSettings {
            bell: 0.0,
            bark: 0.0,
            ..PianoSettings::of(kind)
        };
        let hz = pitch(60);
        let held = note(settings, 60, 60, 3.0);
        let slow = fall(&held, hz, 0.5, 2.5);
        assert!(
            (slow * ring / 60.0 - 1.0).abs() < 0.02,
            "{kind:?}: {slow} dB/s"
        );
        let x = piano(settings).left(48_000, &[on(60, 60, 0), off(60, 24_000)]);
        let fast = fall(&x, hz, 0.51, 0.56);
        assert!(
            (fast * damp / 60.0 - 1.0).abs() < 0.05,
            "{kind:?}: {fast} dB/s"
        );
        // Higher notes are shorter.
        let high = note(settings, 84, 60, 2.0);
        assert!(fall(&high, pitch(84), 0.5, 1.5) > 1.5 * slow);
    }
}

#[test]
fn the_pedal_holds_notes_and_letting_it_go_damps_them() {
    let settings = PianoSettings::of(PianoKind::Tine);
    let run = |events: &[_]| piano(settings).left(96_000, events);
    let held = run(&[on(60, 90, 0)]);
    let pedal = run(&[
        at(0, KeyEvent::Sustain(true)),
        on(60, 90, 0),
        off(60, 9600),
        at(48_000, KeyEvent::Sustain(false)),
    ]);
    assert!(held[..48_000] == pedal[..48_000]);
    assert!(rms(&pedal[72_000..]) < 1.0e-3 * rms(&held[72_000..]));
    // The pedal going up does not damp a key that is still down.
    let both = run(&[
        at(0, KeyEvent::Sustain(true)),
        on(60, 90, 0),
        at(48_000, KeyEvent::Sustain(false)),
    ]);
    assert!(both == held);
    // Going down again, it catches what is left of a note.
    let caught = run(&[
        on(60, 90, 0),
        off(60, 24_000),
        at(26_400, KeyEvent::Sustain(true)),
    ]);
    assert!(rms(&caught[72_000..]) > 100.0 * rms(&pedal[84_000..]));
}

#[test]
fn every_key_sounds_at_once_and_none_takes_from_another() {
    // Two hands and the pedal: 73 keys, one after the other.
    for kind in KINDS {
        let [low, high] = kind.keys();
        let settings = PianoSettings::of(kind);
        let mut events = vec![at(0, KeyEvent::Sustain(true))];
        for key in low..=high {
            events.push(on(key, 60, usize::from(key - low) * 100));
        }
        let together = piano(settings).left(24_000, &events);
        let mut apart = vec![0.0_f64; 24_000];
        for e in &events[1..] {
            for (sum, x) in apart.iter_mut().zip(piano(settings).left(24_000, &[*e])) {
                *sum += f64::from(x);
            }
        }
        let left: Vec<f32> = together
            .iter()
            .zip(&apart)
            .map(|(&a, &b)| (f64::from(a) - b) as f32)
            .collect();
        let off = db(peak(&left) / peak(&together));
        println!("{kind:?}: all keys at once against one by one: {off:.0} dB");
        assert!(off < -90.0, "{off} dB");
    }
}

#[test]
fn a_key_struck_again_and_again_stays_in_bounds() {
    for kind in KINDS {
        for key in [40, 60, 80] {
            let events: Vec<_> = (0..200).map(|i| on(key, 127, i * 1201)).collect();
            let once = piano(PianoSettings::of(kind)).left(9600, &events[..1]);
            let x = piano(PianoSettings::of(kind)).left(240_000, &events);
            let ratio = peak(&x) / peak(&once);
            let rough = roughest(&x) / roughest(&once);
            println!("{kind:?} {key}: {ratio:.2} times one note, {rough:.2} times as rough");
            assert!(ratio < 2.0, "{ratio}");
            // How sharply the signal bends goes with the square of how fast the
            // bar passes the pickup.
            assert!(rough < 3.5, "{rough}");
        }
    }
}

#[test]
fn almost_nothing_comes_back_from_above_half_the_sample_rate() {
    let mut worst = (-300.0, 0, PianoKind::Tine, RATE);
    for rate in [SampleRate::Hz44100, RATE, SampleRate::Hz96000] {
        for kind in KINDS {
            // Without the upper modes, all that sounds is a multiple of the
            // note.
            let settings = PianoSettings {
                bell: 0.0,
                bark: 1.0,
                ..PianoSettings::of(kind)
            };
            for key in (60..=kind.keys()[1]).step_by(4) {
                let sr = rate.as_f64();
                let events = [on(key, 127, 0)];
                let x = ElectricPiano::new(rate, settings).left(70_336, &events);
                // The rest is the note's own fall, which widens its lines.
                let wrong = wrong_notes_db(&x[4800..], pitch(key), 80.0, sr);
                if wrong > worst.0 {
                    worst = (wrong, key, kind, rate);
                }
            }
        }
    }
    println!("worst: {worst:?}");
    assert!(worst.0 < -80.0, "{worst:?}");
}

#[test]
fn settings_and_kinds_change_without_clicks() {
    let start = PianoSettings {
        bell: 0.0,
        ..PianoSettings::of(PianoKind::Tine)
    };
    let struck = |settings| {
        let mut p = piano(settings);
        p.left(9600, &[on(48, 100, 0)]);
        p
    };
    // The nearer the pickup, the rougher the tone by itself.
    let steady = |settings| roughest(&struck(settings).left(4800, &[]));
    let near = steady(PianoSettings { bark: 1.0, ..start });
    let mut p = struck(start);
    let mut x = Vec::new();
    for round in 0..40 {
        p.set(PianoSettings {
            bark: [0.0, 1.0, 0.3][round % 3],
            tremolo: [0.0, 1.0][round % 2],
            tremolo_hz: [1.0, 12.0][round / 2 % 2],
            ..start
        });
        x.extend(p.left(613, &[]));
    }
    let ratio = roughest(&x) / near;
    println!("settings jumping: {ratio:.2} times a steady tone");
    assert!(ratio < 1.5, "{ratio}");

    // To the reeds and back: silence in between, then what is struck next.
    let mut p = struck(start);
    p.set(PianoSettings::of(PianoKind::Reed));
    let x = p.left(9600, &[]);
    assert!(roughest(&x) < 1.5 * steady(start));
    assert!(x[4800..].iter().all(|&x| x == 0.0));
    let after = p.left(9600, &[on(60, 100, 0)]);
    let fresh = note(PianoSettings::of(PianoKind::Reed), 60, 100, 0.2);
    assert!(after == fresh);
}

#[test]
fn the_tremolo_moves_the_level_or_the_place() {
    for (kind, pan) in [(PianoKind::Tine, true), (PianoKind::Reed, false)] {
        let still = PianoSettings {
            pan,
            ..PianoSettings::of(kind)
        };
        let moving = PianoSettings {
            tremolo: 0.8,
            tremolo_hz: 4.0,
            ..still
        };
        let events = [on(60, 100, 0)];
        let dry = piano(still).left(48_000, &events);
        let [l, r] = piano(moving).stereo(48_000, &events);
        let gains = |x: &[f32]| -> Vec<f64> {
            x.chunks(600)
                .zip(dry.chunks(600))
                .map(|(x, dry)| rms(x) / rms(dry))
                .collect()
        };
        let (l, r) = (gains(&l), gains(&r));
        let low = l.iter().copied().fold(1.0, f64::min);
        assert!((low - 0.2).abs() < 0.02, "{low}");
        assert_eq!(l == r, !pan);
        if pan {
            // One side is down while the other is up.
            for (l, r) in l.iter().zip(&r) {
                assert!((l + r - 1.2).abs() < 0.03, "{l} {r}");
            }
        }
    }
}

#[test]
fn an_idle_piano_is_silent_and_no_key_sticks() {
    let mut state = 5;
    for kind in KINDS {
        let mut p = piano(PianoSettings {
            tremolo: 0.5,
            ..PianoSettings::of(kind)
        });
        assert!(p.left(4800, &[]).iter().all(|&x| x == 0.0));
        for _ in 0..10 {
            let events = playing(9600, 60, &mut state);
            p.left(9600, &events);
            let x = p.left(96_000, &[at(0, KeyEvent::AllOff)]);
            assert!(x[72_000..].iter().all(|&x| x == 0.0), "{kind:?}");
        }
    }
}

#[test]
fn the_same_at_any_block_size_and_every_time() {
    let mut state = 11;
    for kind in KINDS {
        let settings = PianoSettings {
            tremolo: 0.6,
            ..PianoSettings::of(kind)
        };
        let events = playing(24_000, 200, &mut state);
        let whole = piano(settings).in_blocks(24_000, 24_000, &events);
        assert!(rms(&whole) > 0.02);
        for block in [24_000, 1, 64, 441] {
            let x = piano(settings).in_blocks(24_000, block, &events);
            assert!(x == whole, "{kind:?}: blocks of {block}");
        }
    }
}

#[test]
fn the_same_at_every_sample_rate_and_after_a_reset() {
    for kind in KINDS {
        let mut levels = Vec::new();
        for rate in SampleRate::ALL {
            let bad = PianoSettings {
                bark: f64::NAN,
                bell: f64::INFINITY,
                tremolo: -1.0,
                tremolo_hz: f64::NAN,
                ..PianoSettings::of(kind)
            };
            let mut p = ElectricPiano::new(rate, bad);
            assert_eq!((p.settings().bark, p.settings().bell), (0.0, 1.0));
            p.set(PianoSettings::of(kind));
            p.reset();
            let events = [
                at(0, KeyEvent::Sustain(true)),
                on(64, 100, 3),
                on(255, 255, 9),
            ];
            let frames = rate.as_hz() as usize / 2;
            let first = p.left(frames, &events);
            assert!(first.iter().all(|x| x.is_finite()));
            levels.push(db(rms(&first)));
            assert!(first[..3 + p.latency_frames() - 10]
                .iter()
                .all(|&x| x.abs() < 1.0e-3));
            p.reset();
            assert!(p.left(frames, &events) == first, "{rate:?}");
        }
        println!("{kind:?}: {levels:.2?} dBFS at the sample rates");
        assert!(levels.iter().all(|l| (l - levels[0]).abs() < 0.3));
    }
}
