//! What an instrument sounds like: exact where it can be, in tune, and free of
//! clicks.

mod common;

use std::f64::consts::TAU;
use std::sync::Arc;

use common::*;
use tonewood_dsp::SampleRate;
use tonewood_sampler::{render, Sampler, SamplerEvent};

/// Longer than what is kept in memory and a ring together.
const LONG: usize = 60_000;

#[test]
fn a_sample_at_its_own_pitch_comes_out_bit_for_bit() {
    let folder = Folder::new();
    for (bits, channels) in [(16, 1), (16, 2), (24, 2), (32, 1), (32, 2)] {
        let scale = f32::from(1_u16 << 15);
        let mut wav = Wav::new(noise(LONG * channels));
        (wav.bits, wav.channels) = (bits, channels);
        // Values that 16 bits hold.
        wav.audio
            .iter_mut()
            .for_each(|x| *x = (*x * scale).round() / scale);
        folder.wav("a.wav", &wav);
        let instrument = folder
            .load("<region> sample=a.wav key=60 loop_mode=one_shot")
            .unwrap();
        let (audio, stats) = play(&instrument, &[(100, on(60, 127))], LONG + 1_000);
        assert_eq!((stats.missed_frames, stats.disk_errors), (0, 0));
        assert!(stats.frames_read > 50_000);
        for (side, out) in audio.iter().enumerate() {
            assert!(out[..100].iter().all(|x| *x == 0.0));
            for i in 0..LONG {
                let want = wav.audio[i * channels + side.min(channels - 1)];
                let near = if bits == 24 { 1.0e-6 } else { 0.0 };
                assert!(
                    (out[100 + i] - want).abs() <= near,
                    "{bits} bits, frame {i}"
                );
            }
            // The end is not cut off hard, but soon over.
            assert!(out[100 + LONG].abs() < want_last(&wav));
            assert_eq!(out[LONG + 999], 0.0);
        }
    }
}

fn want_last(wav: &Wav) -> f32 {
    wav.audio[wav.audio.len() - wav.channels..]
        .iter()
        .fold(1.0e-6, |a, x| a.max(x.abs()))
}

/// The level of the best fitting sine, and of what is left without it, in dB
/// of it.
fn fit(audio: &[f32], hz: f64, rate: f64) -> (f64, f64) {
    let (mut ss, mut cc, mut sc, mut xs, mut xc) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (i, x) in audio.iter().enumerate() {
        let (s, c) = (TAU * hz * i as f64 / rate).sin_cos();
        let x = f64::from(*x);
        (ss, cc, sc) = (ss + s * s, cc + c * c, sc + s * c);
        (xs, xc) = (xs + x * s, xc + x * c);
    }
    let det = ss * cc - sc * sc;
    let (a, b) = ((xs * cc - xc * sc) / det, (xc * ss - xs * sc) / det);
    let left: f64 = audio
        .iter()
        .enumerate()
        .map(|(i, x)| {
            let (s, c) = (TAU * hz * i as f64 / rate).sin_cos();
            (f64::from(*x) - a * s - b * c).powi(2)
        })
        .sum();
    let level = a.hypot(b);
    let noise = (2.0 * left / audio.len() as f64).sqrt();
    (level, 20.0 * (noise / level).log10())
}

#[test]
fn other_keys_and_rates_are_in_tune_and_clean() {
    let folder = Folder::new();
    let mut worst = f64::NEG_INFINITY;
    for source in [22_050_u32, 44_100, 48_000, 96_000] {
        let mut wav = Wav::new(sine(1_000.0, source, 3 * source as usize));
        wav.rate = source;
        folder.wav("a.wav", &wav);
        let instrument = folder.load("<region> sample=a.wav").unwrap();
        for rate in [SampleRate::Hz44100, SampleRate::Hz48000] {
            for key in [36, 53, 60, 61, 67, 79] {
                let (mut sampler, mut streamer) =
                    Sampler::new(Arc::clone(&instrument), config(rate));
                let audio = render(&mut sampler, &mut streamer, &[(0, on(key, 127))], 30_000);
                assert_eq!(sampler.stats().read().missed_frames, 0);
                let hz = 1_000.0 * (f64::from(i32::from(key) - 60) / 12.0).exp2();
                let (level, noise) = fit(&audio[0][2_000..], hz, rate.as_f64());
                let what = format!("{source} Hz at {rate:?}, key {key}: {level:.5}, {noise:.1} dB");
                assert!((level - 0.5).abs() < 1.0e-3, "{what}");
                assert!(noise < -85.0, "{what}");
                worst = worst.max(noise);
            }
        }
    }
    println!("anything but the note: {worst:.1} dB at most");
}

#[test]
fn what_a_faster_sample_cannot_hold_is_filtered_out() {
    let folder = Folder::new();
    // An octave up, 17 kHz would come back as 14.
    folder.wav("a.wav", &Wav::new(sine(17_000.0, 48_000, 48_000)));
    let instrument = folder.load("<region> sample=a.wav").unwrap();
    for (key, most) in [(72, 1.0e-3), (96, 1.0e-3), (108, 1.0e-3)] {
        let (audio, _) = play(&instrument, &[(0, on(key, 127))], 2_900);
        let peak = audio[0][1_000..]
            .iter()
            .fold(0.0_f32, |p, x| p.max(x.abs()));
        assert!(peak < most, "key {key}: {peak}");
    }
}

#[test]
fn blocks_of_any_size_sound_the_same() {
    let folder = Folder::new();
    let mut wav = Wav::new(noise(2 * LONG));
    wav.channels = 2;
    folder.wav("a.wav", &wav);
    let mut mono = Wav::new(sine(440.0, 44_100, LONG));
    mono.rate = 44_100;
    folder.wav("b.wav", &mono);
    let instrument = folder
        .load(
            "<global> ampeg_release=0.05 pan_oncc10=100 volume_oncc1=-12 tune_oncc1=30
             <region> sample=a.wav hikey=59 loop_mode=loop_sustain loop_start=9000 loop_end=21000
             <region> sample=b.wav lokey=60 pitch_keycenter=69 ampeg_attack=0.01 ampeg_decay=0.1
               ampeg_sustain=50 offset_random=500 pitch_random=20 amp_random=3
             <region> sample=b.wav lokey=60 trigger=release rt_decay=3 pitch_keycenter=65",
        )
        .unwrap();
    let mut events = Vec::new();
    for i in 0..40_u64 {
        let key = 40 + (i * 7 % 45) as u8;
        events.push((i * 2_003, on(key, 40 + 2 * i as u8)));
        events.push((i * 2_003 + 5_001, off(key)));
        events.push((i * 2_003 + 77, cc(1, (i * 13 % 128) as u8)));
        events.push((i * 2_003 + 700, bend((i * 997 % 16_384) as u16)));
        events.push((i * 2_003 + 900, cc(64, if i % 5 == 1 { 127 } else { 0 })));
    }
    events.sort_by_key(|e| e.0);
    // Few voices, so that they are also stolen.
    let (whole, stats) = play_in_blocks(&instrument, &events, 100_000, 64, 6);
    assert_eq!(stats.missed_frames, 0);
    assert!(stats.stolen > 0);
    for block in [1, 17, 441, 1_000] {
        let (audio, stats) = play_in_blocks(&instrument, &events, 100_000, block, 6);
        assert_eq!(stats.missed_frames, 0, "blocks of {block}");
        assert!(audio == whole, "blocks of {block}");
    }
}

/// `frames` of a loop, let go after `release`; the sampler leaves it at the
/// first end of a turn from `leave` on.
fn turned(audio: &[f32], first: usize, end: usize, leave: usize, frames: usize) -> Vec<f32> {
    let mut at = 0;
    let mut out = Vec::new();
    while out.len() < frames {
        if at == end && out.len() < leave {
            at = first;
        }
        out.push(audio.get(at).copied().unwrap_or(0.0));
        at += 1;
    }
    out
}

#[test]
fn loops_turn_exactly_from_memory_and_from_the_disk() {
    let folder = Folder::new();
    let wav = Wav::new(noise(30_000));
    folder.wav("a.wav", &wav);
    for (first, last) in [
        (100, 5_099),
        (7_000, 7_100),
        (3_000, 12_000),
        (20_000, 20_015),
        (15_000, 29_999),
    ] {
        let sfz = format!(
            "<region> sample=a.wav key=60 loop_mode=loop_continuous loop_start={first} loop_end={last}"
        );
        let instrument = folder.load(&sfz).unwrap();
        let (audio, stats) = play(&instrument, &[(0, on(60, 127))], 90_000);
        assert_eq!(stats.missed_frames, 0);
        let want = turned(&wav.audio, first, last + 1, usize::MAX, 90_000);
        let differs = (0..90_000).find(|&i| audio[0][i] != want[i]);
        assert_eq!(differs, None, "loop from {first} to {last}");
    }

    // A long release, to hear how the loop is left.
    for (first, last) in [(100, 5_099), (12_000, 15_000)] {
        let sfz = format!(
            "<region> sample=a.wav key=60 loop_mode=loop_sustain loop_start={first} loop_end={last}
             ampeg_release=100"
        );
        let instrument = folder.load(&sfz).unwrap();
        let (audio, stats) = play(&instrument, &[(0, on(60, 127)), (20_000, off(60))], 90_000);
        assert_eq!(stats.missed_frames, 0);
        // From memory at the end of the turn; from the disk, once the ring
        // has been played.
        let leave = if last < 8_192 {
            20_000
        } else {
            20_000 + 32_768
        };
        let want = turned(&wav.audio, first, last + 1, leave, 90_000);
        let turns = (leave - last - 1).div_ceil(last + 1 - first);
        let end = 30_000 + turns * (last + 1 - first);
        assert!(end < 90_000);
        for i in 0..end {
            let fallen = (i as f32 - 20_000.0).max(0.0) * 9.0 / 4_800_000.0;
            let want = want[i] * (-fallen).exp();
            let off = (audio[0][i] - want).abs();
            assert!(off < 2.0e-3, "loop to {last}, frame {i}: {off}");
        }
    }
}

#[test]
fn the_end_of_a_note_does_not_click() {
    let folder = Folder::new();
    folder.wav("a.wav", &level(0.5, 48_000));
    // Nothing falls faster than in some 40 frames.
    let most = 0.5 / 30.0;
    for (opcodes, last) in [
        ("", off(60)),
        ("off_by=1", on(61, 127)),
        ("off_by=1 off_mode=normal ampeg_release=0.1", on(61, 127)),
        ("off_by=1 off_time=0.05", on(61, 127)),
        ("", cc(120, 0)),
        ("end=20000 loop_mode=one_shot", off(60)),
    ] {
        let sfz = format!(
            "<region> sample=a.wav key=60 ampeg_attack=0.01 {opcodes}
             <region> sample=*silence key=61 group=1"
        );
        let instrument = folder.load(&sfz).unwrap();
        let events = [(0, on(60, 127)), (9_990, last)];
        let (audio, _) = play(&instrument, &events, 30_000);
        assert_eq!(audio[0][9_000], 0.5, "{opcodes}");
        let step = largest_step(&audio[0]);
        assert!(step < most, "{opcodes}: {step}");
        assert_eq!(audio[0][29_999], 0.0, "{opcodes}");
    }
}

#[test]
fn voices_make_room_without_a_click() {
    let folder = Folder::new();
    folder.wav("a.wav", &level(0.1, 480_000));
    let instrument = folder
        .load("<region> sample=a.wav pitch_keytrack=0 amp_veltrack=0 ampeg_attack=0.02")
        .unwrap();
    // Far more at once than there are voices to fade in.
    let events: Vec<_> = (0..120)
        .map(|i| (4_800 + u64::from(i / 40) * 100, on(i, 127)))
        .collect();
    let (audio, stats) = play_in_blocks(&instrument, &events, 48_000, 64, 8);
    assert_eq!(stats.stolen, 120 - 8);
    assert!(stats.most_voices <= 16);
    let held = audio[0][47_000];
    assert!((held - 0.8).abs() < 1.0e-5, "{held}");
    let step = largest_step(&audio[0]);
    assert!(step < 0.8 / 30.0, "{step}");
}

#[test]
fn controllers_move_the_sound_smoothly() {
    let folder = Folder::new();
    folder.wav("a.wav", &level(0.5, 480_000));
    let instrument = folder
        .load("<region> sample=a.wav volume_oncc1=-40 pan_oncc2=100 amplitude_oncc3=100 <control> set_cc3=127")
        .unwrap();
    let events = [
        (0, on(60, 127)),
        (10_000, cc(1, 127)),
        (20_000, cc(1, 0)),
        (30_000, cc(2, 127)),
    ];
    let ([left, right], _) = play(&instrument, &events, 40_000);
    assert_eq!((left[9_999], right[9_999]), (0.5, 0.5));
    assert!((left[19_999] - 0.005).abs() < 1.0e-4);
    assert_eq!(left[29_999], 0.5);
    assert!(left[39_999].abs() < 1.0e-4 && (right[39_999] - 0.5 * 2.0_f32.sqrt()).abs() < 1.0e-4);
    assert!(largest_step(&left[1..]).max(largest_step(&right[1..])) < 0.01);
}

#[test]
fn a_late_disk_costs_silence_but_no_time() {
    let folder = Folder::new();
    let wav = Wav::new(noise(LONG));
    folder.wav("a.wav", &wav);
    let instrument = folder
        .load("<region> sample=a.wav key=60 loop_mode=one_shot")
        .unwrap();
    let (mut sampler, mut streamer) = make(&instrument, 8);
    let press = [SamplerEvent {
        offset: 0,
        message: on(60, 127),
    }];
    let mut out = Vec::new();
    for i in 0..400 {
        let (mut l, mut r) = ([0.0; 100], [0.0; 100]);
        sampler.process(&mut l, &mut r, if i == 0 { &press } else { &[] });
        out.extend(l);
        if i >= 200 {
            streamer.fill();
        }
    }
    let missed = sampler.stats().read().missed_frames;
    assert_eq!(missed, 20_100 - 8_192);
    for (i, x) in out.iter().enumerate() {
        let want = if (8_192..20_100).contains(&i) {
            0.0
        } else {
            wav.audio[i]
        };
        assert_eq!(*x, want, "frame {i}");
    }
}

#[test]
fn files_that_go_or_change_fall_silent() {
    let folder = Folder::new();
    for change in 0..3 {
        let path = folder.wav("a.wav", &Wav::new(noise(LONG)));
        let instrument = folder.load("<region> sample=a.wav key=60").unwrap();
        match change {
            0 => std::fs::remove_file(&path).unwrap(),
            1 => std::fs::write(&path, b"short").unwrap(),
            _ => drop(folder.wav("a.wav", &Wav::new(noise(LONG + 7)))),
        }
        let (audio, stats) = play(&instrument, &[(0, on(60, 127))], LONG + 1_000);
        assert_eq!(stats.disk_errors, 1, "change {change}");
        assert!(audio[0][8_191] != 0.0 && audio[0][8_192..].iter().all(|x| *x == 0.0));
    }
}

#[test]
fn few_files_are_open_and_closed_again() {
    let folder = Folder::new();
    let wav = level(0.01, LONG);
    let mut sfz = String::new();
    for i in 0..40 {
        folder.wav(&format!("{i}.wav"), &wav);
        sfz += &format!("<region> sample={i}.wav key={i} ampeg_release=0.01\n");
    }
    let instrument = folder.load(&sfz).unwrap();
    let mut config = config(SampleRate::Hz48000);
    config.max_open_files = 5;
    let (mut sampler, mut streamer) = Sampler::new(instrument, config);
    let mut events: Vec<_> = (0..40).map(|key| (0, on(key, 127))).collect();
    events.extend((0..40).map(|key| (LONG as u64 / 2, off(key))));
    let audio = render(&mut sampler, &mut streamer, &events, LONG);
    let stats = sampler.stats().read();
    assert_eq!((stats.missed_frames, stats.disk_errors), (0, 0));
    assert_eq!(stats.most_open_files, 5);
    assert!((audio[0][LONG / 2] - 0.4).abs() < 1.0e-4);
    assert_eq!(streamer.open_files(), 0);
    assert!(sampler.is_silent());
}
