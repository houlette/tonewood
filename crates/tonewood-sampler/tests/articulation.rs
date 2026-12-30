//! Which regions play. Every sample has a level of its own, and the levels of
//! those that sound together add up, so the output tells which they are.

mod common;

use common::*;
use tonewood_kernel::MidiMessage;

/// Samples `1.wav`, `2.wav`, `4.wav` ... at levels of as many hundredths.
fn folder() -> Folder {
    let folder = Folder::new();
    for bit in 0..6 {
        let n = 1 << bit;
        folder.wav(&format!("{n}.wav"), &level(n as f32 / 100.0, 480_000));
    }
    folder
}

/// What sounds at each of these frames, as the sum of the samples' numbers.
fn sounding(sfz: &str, events: &[(u64, MidiMessage)], at: &[usize]) -> Vec<i32> {
    let folder = folder();
    // A second global header would undo the first.
    let sfz = sfz.replace("<global>", "");
    let plain = "<global> pitch_keytrack=0 amp_veltrack=0";
    let instrument = folder.load(&format!("{plain} {sfz}")).unwrap();
    let report = instrument.report();
    assert_eq!(
        (report.problem_count, report.ignored.len()),
        (0, 0),
        "{report:?}"
    );
    let (audio, _) = play(&instrument, events, at.iter().max().unwrap() + 1);
    at.iter()
        .map(|&i| (100.0 * audio[0][i]).round() as i32)
        .collect()
}

/// Presses keys one after the other, each let go before the next, and returns
/// what each plays.
fn each(sfz: &str, presses: &[(u8, u8)]) -> Vec<i32> {
    let events: Vec<_> = (0..)
        .zip(presses)
        .flat_map(|(i, (key, velocity))| {
            [
                (i * 10_000, on(*key, *velocity)),
                (i * 10_000 + 5_000, off(*key)),
            ]
        })
        .collect();
    let at: Vec<usize> = (0..presses.len()).map(|i| i * 10_000 + 4_000).collect();
    sounding(sfz, &events, &at)
}

#[test]
fn headers_inherit_and_keys_and_velocities_choose() {
    let sfz = "<global> hivel=99
        <master> lokey=40
        <group> hikey=50 <region> sample=1.wav <region> sample=2.wav lovel=60 hivel=127
        <group> key=c4 <region> sample=4.wav
        <master> <region> sample=8.wav key=70 hivel=127";
    let presses = [
        (39, 50),
        (40, 50),
        (50, 80),
        (50, 100),
        (60, 99),
        (60, 100),
        (70, 127),
        (80, 1),
    ];
    assert_eq!(each(sfz, &presses), [0, 1, 3, 2, 4, 0, 8, 0]);
}

#[test]
fn round_robins_take_turns_for_each_key_range() {
    let sfz = "<group> key=60 seq_length=3
        <region> sample=1.wav seq_position=1
        <region> sample=2.wav seq_position=2
        <region> sample=4.wav seq_position=3
        <group> key=61 seq_length=2 <region> sample=8.wav <region> sample=16.wav seq_position=2";
    let keys = [60, 60, 61, 60, 60, 61, 61].map(|k| (k, 100));
    assert_eq!(each(sfz, &keys), [1, 2, 8, 4, 1, 16, 8]);
}

#[test]
fn chance_picks_one_and_always_the_same_way() {
    let sfz = "<region> sample=1.wav hirand=0.25 <region> sample=2.wav lorand=0.25";
    let presses = [(60, 100); 60];
    let first = each(sfz, &presses);
    assert!(first.iter().all(|n| *n == 1 || *n == 2));
    let ones = first.iter().filter(|n| **n == 1).count();
    assert!((5..=25).contains(&ones), "{ones}");
    assert_eq!(first, each(sfz, &presses));
}

#[test]
fn a_hi_hat_chokes_itself() {
    let sfz = "<group> group=1 off_by=1 loop_mode=one_shot
        <region> sample=1.wav key=42 <region> sample=2.wav key=42
        <region> sample=4.wav key=46 locc4=64 <region> sample=8.wav key=46 hicc4=63
        <region> sample=16.wav key=50 group=0 off_by=9";
    let events = [
        (0, on(50, 100)),
        (1_000, cc(4, 127)),
        (2_000, on(46, 100)),
        (10_000, off(46)),
        (20_000, on(42, 100)),
        (30_000, cc(4, 0)),
        (30_001, on(46, 100)),
    ];
    // Two samples of one hit do not choke each other.
    assert_eq!(
        sounding(sfz, &events, &[19_000, 29_000, 39_000]),
        [20, 19, 24]
    );
}

#[test]
fn the_pedal_holds_notes_and_what_plays_after_them() {
    let sfz = "<region> sample=1.wav key=60 <region> sample=2.wav key=60 trigger=release
        <region> sample=4.wav key=60 sustain_sw=off
        <region> sample=8.wav key=60 trigger=release_key end=3000
        <region> sample=16.wav on_locc64=64 on_hicc64=127 key=-1 end=3000";
    let events = [
        (0, on(60, 100)),
        (5_000, cc(64, 127)),
        (10_000, off(60)),
        (20_000, cc(64, 0)),
    ];
    let at = [4_000, 7_000, 9_000, 12_000, 19_000, 21_000];
    assert_eq!(sounding(sfz, &events, &at), [5, 21, 5, 9, 1, 2]);
    // Without the pedal, all at once.
    let events = [(0, on(60, 100)), (10_000, off(60))];
    assert_eq!(sounding(sfz, &events, &[9_000, 12_000, 19_000]), [5, 10, 2]);
}

#[test]
fn a_release_is_softer_the_longer_the_note_was() {
    let folder = folder();
    let instrument = folder
        .load("<region> sample=32.wav key=60 trigger=release rt_decay=6 amp_veltrack=0")
        .unwrap();
    for (held, want) in [(48, 0.32), (48_000, 0.1604), (96_000, 0.0804)] {
        let events = [(0, on(60, 100)), (held, off(60))];
        let (audio, _) = play(&instrument, &events, held as usize + 1_000);
        let got = audio[0][held as usize + 500];
        assert!((got - want).abs() < 3.0e-3, "{held}: {got}");
    }
}

#[test]
fn switches_first_notes_and_legato() {
    let sfz = "<group> sw_lokey=24 sw_hikey=25 sw_default=24 lokey=60
        <region> sample=1.wav sw_last=24 trigger=first
        <region> sample=2.wav sw_last=25 trigger=first
        <region> sample=4.wav trigger=legato";
    let events = [
        (0, on(60, 100)),
        (1_000, on(62, 100)),
        (10_000, off(60)),
        (10_000, off(62)),
        (20_000, on(25, 100)),
        (20_100, off(25)),
        (21_000, on(60, 100)),
    ];
    assert_eq!(
        sounding(sfz, &events, &[900, 9_000, 19_000, 29_000]),
        [1, 5, 0, 2]
    );
}

#[test]
fn layers_fade_into_each_other() {
    let sfz = "<global> xf_velcurve=gain xf_cccurve=gain
        <region> sample=32.wav key=60 xfout_lovel=40 xfout_hivel=60
        <region> sample=16.wav key=60 xfin_lovel=40 xfin_hivel=60
        <region> sample=32.wav key=61 xfin_locc1=0 xfin_hicc1=127";
    let presses = [(60, 40), (60, 50), (60, 60), (61, 100)];
    assert_eq!(each(sfz, &presses), [32, 24, 16, 0]);
}

#[test]
fn odd_events_do_no_harm() {
    let folder = folder();
    let instrument = folder
        .load("<region> sample=1.wav <region> sample=2.wav trigger=release")
        .unwrap();
    let events = [
        (0, off(60)),
        (0, on(255, 255)),
        (0, on(60, 0)),
        (10, on(60, 1)),
        (10, on(60, 127)),
        (11, off(60)),
        (12, off(60)),
        (13, cc(255, 255)),
        (13, bend(u16::MAX)),
        (14, cc(123, 0)),
        (15, MidiMessage::SystemReset),
        (
            15,
            MidiMessage::ProgramChange {
                channel: 99,
                program: 200,
            },
        ),
        (1_000_000, on(60, 100)),
    ];
    let (audio, _) = play(&instrument, &events, 2_000);
    assert!(audio[0].iter().all(|x| x.is_finite()));
    assert_eq!(audio[0][1_999], 0.0);
}
