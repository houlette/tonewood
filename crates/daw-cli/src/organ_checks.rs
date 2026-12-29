//! P3.4 headless checks of the tonewheel organ and the rotary speaker.

use std::f64::consts::TAU;
use std::path::Path;
use std::time::Instant;

use tonewood_dsp::{
    Manual, Organ, OrganEvent, OrganSettings, Percussion, RotarySpeaker, RotarySpeed, SampleRate,
    TimedOrganEvent, Vibrato, MANUAL_KEYS, PEDAL_KEYS,
};

use crate::graph_checks::GraphCheck;
use crate::project_checks::{ensure, run, Outcome};

fn on(manual: Manual, key: u8, offset: u32) -> TimedOrganEvent {
    let event = OrganEvent::NoteOn { manual, key };
    TimedOrganEvent { offset, event }
}

/// Every key of both manuals and the pedals.
fn every_key() -> Vec<TimedOrganEvent> {
    let all = [
        (Manual::Upper, MANUAL_KEYS),
        (Manual::Lower, MANUAL_KEYS),
        (Manual::Pedals, PEDAL_KEYS),
    ];
    all.iter()
        .flat_map(|&(manual, [low, high])| (low..=high).map(move |k| on(manual, k, 0)))
        .collect()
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
        drive: 1.0,
    }
}

fn check_pitch(_: &Path) -> Outcome {
    // A above middle C, its 8' alone, is the one wheel exactly at pitch.
    let settings = OrganSettings {
        upper: [0, 0, 8, 0, 0, 0, 0, 0, 0],
        ..OrganSettings::default()
    };
    let mut worst = 0.0_f64;
    for rate in SampleRate::ALL {
        let sr = rate.as_f64();
        let (mut l, mut r) = (vec![0.0; rate.as_hz() as usize], Vec::new());
        r.clone_from(&l);
        Organ::new(rate, settings).process(&mut l, &mut r, &[on(Manual::Upper, 69, 0)]);
        let x = &l[l.len() / 2..];
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &x) in x.iter().enumerate() {
            let (sin, cos) = (TAU * 440.0 * i as f64 / sr).sin_cos();
            re += f64::from(x) * cos;
            im += f64::from(x) * sin;
        }
        let height = 2.0 * re.hypot(im) / x.len() as f64;
        worst = worst.max((height - 0.08).abs());
    }
    ensure(worst < 1.0e-4, &format!("440 Hz off by {worst}"))?;
    Ok("A4 at 440 Hz and -22 dBFS through one drawbar, at every rate".to_string())
}

fn check_null(_: &Path) -> Outcome {
    for rate in SampleRate::ALL {
        let (mut l, mut r) = (vec![1.0; 9600], vec![1.0; 9600]);
        Organ::new(rate, everything()).process(&mut l, &mut r, &[]);
        ensure(l.iter().chain(&r).all(|&x| x == 0.0), "no key, but a sound")?;
        let x: Vec<f32> = (0..9600).map(|i| (i as f32 * 0.21).sin()).collect();
        let (mut l, mut r) = (x.clone(), x.clone());
        let mut rotary = RotarySpeaker::new(rate);
        rotary.set_on(false);
        rotary.reset();
        rotary.process(&mut l, &mut r);
        ensure(l == x && r == x, "the rotary speaker is heard while off")?;
    }
    Ok("no key down: silence; rotary speaker off: bit-identical".to_string())
}

/// Two seconds of every key with everything on, in blocks of `block`.
fn worst_case(block: usize) -> Vec<f32> {
    let mut organ = Organ::new(SampleRate::Hz48000, everything());
    let mut rotary = RotarySpeaker::new(SampleRate::Hz48000);
    rotary.set_speed(RotarySpeed::Fast);
    let events = every_key();
    let (mut l, mut r) = (vec![0.0; 96_000], vec![0.0; 96_000]);
    for (i, (l, r)) in l.chunks_mut(block).zip(r.chunks_mut(block)).enumerate() {
        organ.process(l, r, if i == 0 { &events } else { &[] });
        rotary.process(l, r);
    }
    l.extend(r);
    l
}

fn check_blocks(_: &Path) -> Outcome {
    let whole = worst_case(96_000);
    ensure(whole == worst_case(96_000), "two renders differ")?;
    for block in [1, 64, 977] {
        ensure(
            worst_case(block) == whole,
            &format!("depends on blocks of {block}"),
        )?;
    }
    Ok("147 keys with everything on: the same every time and at any block size".to_string())
}

fn check_cost(_: &Path) -> Outcome {
    // The fastest of three, the least disturbed by whatever else is running.
    let secs = (0..3)
        .map(|_| {
            let start = Instant::now();
            std::hint::black_box(worst_case(64));
            start.elapsed().as_secs_f64()
        })
        .fold(f64::MAX, f64::min);
    let share = 100.0 * secs / 2.0;
    // Unoptimised builds say nothing about the cost.
    ensure(
        cfg!(debug_assertions) || share < 50.0,
        &format!("{share:.1}% of real time"),
    )?;
    Ok(format!(
        "147 keys, percussion, C3, drive and rotary at 48 kHz: {share:.1}% of one core{}",
        if cfg!(debug_assertions) {
            " (debug build)"
        } else {
            ""
        }
    ))
}

pub fn run_organ_checks() -> Vec<GraphCheck> {
    vec![
        run("organ_pitch", check_pitch),
        run("organ_null", check_null),
        run("organ_determinism", check_blocks),
        run("organ_cost", check_cost),
    ]
}
