//! Metronome relocation, tempo history and Tap Tempo range.

use tonewood_dsp::{ClickConfig, ClickGenerator, SampleRate, TapTempo};

/// Runs from `from` to `to`, returning `(sample, accent)` of every onset.
fn onsets(g: &mut ClickGenerator, from: u64, to: u64) -> Vec<(u64, bool)> {
    let mut out = [0.0_f32; 64];
    let mut found = Vec::new();
    let mut pos = from;
    while pos < to {
        let n = 64.min(to - pos) as usize;
        let before = g.onsets_emitted();
        g.process(pos, &mut out[..n]);
        if g.onsets_emitted() != before {
            found.push(g.last_onset().unwrap());
        }
        pos += n as u64;
    }
    found
}

fn samples(found: &[(u64, bool)]) -> Vec<u64> {
    found.iter().map(|o| o.0).collect()
}

#[test]
fn locating_on_a_rounded_up_onset_keeps_that_click() {
    let mut g = ClickGenerator::new(ClickConfig {
        sample_rate: SampleRate::Hz44100,
        bpm: 97.0,
        ..ClickConfig::default()
    });
    assert_eq!(samples(&onsets(&mut g, 27_279, 27_343)), [27_279]);
    let spb = 60.0 * 44_100.0 / 97.0;
    for k in 1..500_u64 {
        let onset = (k as f64 * spb - 1e-7).ceil() as u64;
        assert_eq!(samples(&onsets(&mut g, onset, onset + 64)), [onset]);
    }
}

#[test]
fn rewind_replays_the_tempo_history_and_accents() {
    let mut g = ClickGenerator::new(ClickConfig::default());
    let mut first = onsets(&mut g, 0, 64);
    g.set_bpm(100.0);
    first.extend(onsets(&mut g, 64, 100_000));
    g.set_bpm(150.0);
    first.extend(onsets(&mut g, 100_000, 300_000));
    assert_eq!(samples(&first[..4]), [0, 24_000, 52_800, 81_600]);

    assert_eq!(onsets(&mut g, 0, 300_000), first);
    // Jumping into the middle picks up the same grid.
    let tail: Vec<_> = first.iter().copied().filter(|o| o.0 >= 110_400).collect();
    assert_eq!(onsets(&mut g, 110_400, 300_000), tail);
    assert_eq!(onsets(&mut g, 0, 300_000), first);
}

#[test]
fn live_change_after_rewind_replaces_later_segments() {
    let mut g = ClickGenerator::new(ClickConfig::default());
    onsets(&mut g, 0, 64);
    g.set_bpm(100.0);
    onsets(&mut g, 64, 100_000);

    onsets(&mut g, 0, 64);
    g.set_bpm(60.0);
    let expected = [24_000, 72_000, 120_000];
    assert_eq!(samples(&onsets(&mut g, 64, 130_000)), expected);
    assert_eq!(
        samples(&onsets(&mut g, 0, 130_000)),
        [0, 24_000, 72_000, 120_000]
    );
}

#[test]
fn tempo_set_while_stopped_applies_to_the_whole_grid() {
    let mut g = ClickGenerator::new(ClickConfig::default());
    onsets(&mut g, 0, 64);
    g.set_bpm(140.0);
    onsets(&mut g, 64, 50_000);
    // Stopped: change tempo, then start elsewhere.
    g.set_bpm(100.0);
    assert_eq!(onsets(&mut g, 230_400, 230_464), [(230_400, true)]);
    assert_eq!(
        samples(&onsets(&mut g, 0, 60_000)),
        [0, 28_800, 57_600],
        "history cleared"
    );

    let mut fresh = ClickGenerator::new(ClickConfig::default());
    fresh.set_bpm(100.0);
    assert_eq!(onsets(&mut fresh, 230_400, 230_464), [(230_400, true)]);
}

#[test]
fn steady_slow_taps_work_down_to_min_bpm() {
    for (bpm, interval) in [(20.0, 144_000_u64), (25.0, 115_200)] {
        let mut t = TapTempo::new(SampleRate::Hz48000);
        assert_eq!(t.tap(0), None);
        for i in 1..6 {
            let got = t.tap(i * interval).expect("steady taps");
            assert!((got - bpm).abs() < 1e-9, "{got} != {bpm}");
        }
        // Slightly late at the slowest tempo still counts; much later does not.
        assert!(t.tap(5 * interval + 144_000 + 2_400).is_some());
        assert_eq!(t.tap(5 * interval + 288_000 + 2_400 + 12_000), None);
    }
}
