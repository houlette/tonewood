//! The tempo map, the click that follows it and the section cues.

use std::sync::Arc;

use tonewood_dsp::{
    ClickConfig, ClickGenerator, CueVoice, MapClick, MeterChange, SampleRate, SectionCues,
    SpokenCues, TempoChange, TempoMap, TempoMapError, MAX_MAP_TICK,
};

const BAR: i64 = 3840;

fn tempo(tick: i64, milli_bpm: u32, bend: Option<i32>) -> TempoChange {
    TempoChange {
        tick,
        milli_bpm,
        bend,
    }
}

fn meter(tick: i64, beats: u32, unit: u32) -> MeterChange {
    MeterChange { tick, beats, unit }
}

fn map(rate: SampleRate, tempos: &[TempoChange], meters: &[MeterChange]) -> TempoMap {
    TempoMap::new(rate, tempos, meters).expect("map")
}

/// A small seeded generator (xorshift64*).
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: i64) -> i64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) % n as u64) as i64
    }
}

/// Holds and curves of all lengths, across the whole tempo range.
fn random_map(rng: &mut Rng, rate: SampleRate) -> (TempoMap, Vec<i64>) {
    let mut tempos = Vec::new();
    let mut ticks = Vec::new();
    let mut tick = 0;
    for _ in 0..1 + rng.below(12) {
        let extreme = [20_000, 400_000];
        let milli = match rng.below(4) {
            0 => extreme[rng.below(2) as usize],
            _ => 20_000 + rng.below(380_001) as u32,
        };
        let bend = (rng.below(3) > 0).then(|| rng.below(2001) as i32 - 1000);
        tempos.push(tempo(tick, milli, bend));
        ticks.push(tick);
        // Sometimes nothing, a few ticks, or many bars.
        tick += match rng.below(4) {
            0 => rng.below(3),
            1 => 1 + rng.below(200),
            _ => 1 + rng.below(20 * BAR),
        };
    }
    let mut meters = vec![meter(0, 4, 4)];
    let mut at = 0;
    for _ in 0..rng.below(8) {
        at += 1 + rng.below(6 * BAR);
        let unit = [2, 4, 8, 16, 32][rng.below(5) as usize];
        meters.push(meter(at, 1 + rng.below(12) as u32, unit));
        ticks.push(at);
    }
    (map(rate, &tempos, &meters), ticks)
}

fn assert_exact(map: &TempoMap, tick: i64) {
    let (here, next) = (map.sample_of(tick), map.sample_of(tick + 1));
    assert!(next > here, "tick {tick}: {here} then {next}");
    assert_eq!(map.tick_at(here), tick, "sample {here}");
    assert_eq!(map.tick_at(next - 1), tick, "sample {}", next - 1);
}

#[test]
fn every_tick_survives_the_round_trip_and_samples_only_move_forward() {
    let mut rng = Rng(0x7E4F_0001);
    for i in 0..400 {
        let rate = SampleRate::ALL[i % 4];
        let (map, edges) = random_map(&mut rng, rate);
        for &edge in &edges {
            for tick in edge - 3..=edge + 3 {
                assert_exact(&map, tick);
            }
        }
        for _ in 0..200 {
            assert_exact(&map, rng.below(400 * BAR) - 10 * BAR);
        }
    }
}

#[test]
fn every_tick_of_a_whole_song_round_trips_at_every_rate() {
    let tempos = [
        tempo(0, 92_000, None),
        tempo(4 * BAR, 92_000, Some(1000)),
        tempo(5 * BAR, 400_000, Some(-700)),
        tempo(8 * BAR, 20_000, Some(0)),
        tempo(8 * BAR + 7, 400_000, None),
        tempo(20 * BAR, 118_500, Some(300)),
        tempo(24 * BAR, 61_000, None),
    ];
    for rate in SampleRate::ALL {
        let map = map(rate, &tempos, &[meter(0, 4, 4)]);
        let mut previous = map.sample_of(-BAR - 1);
        for tick in -BAR..26 * BAR {
            let sample = map.sample_of(tick);
            assert!(sample > previous, "{rate:?} tick {tick}");
            assert_eq!(map.tick_at(sample), tick, "{rate:?}");
            assert_eq!(map.tick_at(sample - 1), tick - 1, "{rate:?}");
            previous = sample;
        }
    }
}

#[test]
fn a_linear_ramp_lands_where_the_integral_says() {
    // 60 to 120 BPM over one bar at 48 kHz. Tempo is linear in ticks, so the
    // time up to tick x is 192000 * ln(tempo(x) / 60) samples.
    let map = map(
        SampleRate::Hz48000,
        &[tempo(0, 60_000, Some(0)), tempo(BAR, 120_000, None)],
        &[meter(0, 4, 4)],
    );
    for (tick, sample) in [
        (0, 0),
        (960, 42_844),   // 192000 ln 1.25 = 42843.56
        (1920, 77_850),  // 192000 ln 1.5  = 77849.29
        (2880, 107_447), // 192000 ln 1.75 = 107446.23
        (3840, 133_085), // 192000 ln 2    = 133084.26
        (4800, 157_085), // then 24000 a beat
    ] {
        assert_eq!(map.sample_of(tick), sample, "tick {tick}");
    }
    for tick in (0..=BAR).step_by(7) {
        let exact = 192_000.0 * (1.0 + tick as f64 / BAR as f64).ln();
        let off = map.sample_of(tick) - (exact - 1e-4).ceil() as i64;
        assert_eq!(off, 0, "tick {tick}");
    }
    assert_eq!(map.bpm_at(0), 60.0);
    assert_eq!(map.bpm_at(1920), 90.0);
    assert_eq!(map.bpm_at(BAR), 120.0);
}

#[test]
fn a_bend_moves_early_or_late_and_stays_between_the_ends() {
    let at = |bend| {
        map(
            SampleRate::Hz48000,
            &[tempo(0, 60_000, Some(bend)), tempo(BAR, 120_000, None)],
            &[meter(0, 4, 4)],
        )
    };
    assert_eq!(at(1000).bpm_at(1920), 105.0);
    assert_eq!(at(-1000).bpm_at(1920), 75.0);
    assert_eq!(at(0).bpm_at(1920), 90.0);
    assert!(at(1000).sample_of(BAR) < at(0).sample_of(BAR));
    assert!(at(0).sample_of(BAR) < at(-1000).sample_of(BAR));
    // Without a bend the tempo holds until the next change.
    let held = map(
        SampleRate::Hz48000,
        &[tempo(0, 60_000, None), tempo(BAR, 120_000, None)],
        &[meter(0, 4, 4)],
    );
    assert_eq!(held.bpm_at(BAR - 1), 60.0);
    assert_eq!(held.bpm_at(BAR), 120.0);
    assert_eq!(held.sample_of(BAR), 4 * 48_000);
}

#[test]
fn three_hours_of_changes_do_not_drift() {
    // Bars alternating between two awkward tempos, against exact fractions.
    let (a, b) = (97_300_i128, 143_700_i128);
    let changes: Vec<_> = (0..6_000)
        .map(|i| {
            let milli = if i % 2 == 0 { a } else { b };
            tempo(i * BAR, milli as u32, None)
        })
        .collect();
    let rate = SampleRate::Hz96000;
    let map = map(rate, &changes, &[meter(0, 4, 4)]);
    // Samples per tick are rate * 125 / (2 * milli-BPM).
    let exact_ceil = |ticks_a: i128, ticks_b: i128| {
        let num = i128::from(rate.as_hz()) * 125 * (ticks_a * b + ticks_b * a);
        let den = 2 * a * b;
        ((num + den - 1) / den) as i64
    };
    for bar in 0..6_000_i64 {
        let (in_a, in_b) = (i128::from((bar + 1) / 2 * BAR), i128::from(bar / 2 * BAR));
        for extra in [0, 1, 1919] {
            let (x, y) = if bar % 2 == 0 {
                (in_a + i128::from(extra), in_b)
            } else {
                (in_a, in_b + i128::from(extra))
            };
            assert_eq!(
                map.sample_of(bar * BAR + extra),
                exact_ceil(x, y),
                "bar {bar}"
            );
        }
    }
    assert!(map.sample_of(6_000 * BAR) > 3 * 3600 * 96_000);
}

#[test]
fn three_hours_of_curves_do_not_drift() {
    // Each pair of bars goes from one tempo to the other and back.
    let changes: Vec<_> = (0..5_000)
        .map(|i| {
            let milli = if i % 2 == 0 { 80_000 } else { 130_000 };
            tempo(i * BAR, milli, Some(0))
        })
        .collect();
    let map = map(SampleRate::Hz96000, &changes, &[meter(0, 4, 4)]);
    let one_bar = 96_000.0 * 62.5 * BAR as f64 / 50_000.0 * (13.0_f64 / 8.0).ln();
    for bar in (0..4_999).step_by(13) {
        let exact = bar as f64 * one_bar;
        let got = map.sample_of(bar * BAR) as f64;
        assert!((got - exact).abs() < 1.5, "bar {bar}: {got} for {exact}");
    }
    assert!(4_999.0 * one_bar > 3.0 * 3600.0 * 96_000.0);
}

#[test]
fn before_the_start_and_past_the_end_the_outer_changes_carry_on() {
    let map = map(
        SampleRate::Hz48000,
        &[tempo(0, 60_000, Some(500)), tempo(BAR, 120_000, Some(500))],
        &[meter(0, 3, 4), meter(2880, 4, 4)],
    );
    // 60 BPM is 50 samples a tick.
    assert_eq!(map.sample_of(-960), -48_000);
    assert_eq!(map.bpm_at(-960), 60.0);
    let end = map.sample_of(BAR);
    assert_eq!(map.sample_of(BAR + 960), end + 24_000);
    assert_eq!(map.bpm_at(100 * BAR), 120.0);
    let pickup = map.beat_at(-1);
    assert_eq!((pickup.bar, pickup.beat, pickup.tick), (0, 3, -960));
    assert_eq!(pickup.next_tick, 0);
    let late = map.beat_at(2880 + 10 * BAR);
    assert_eq!((late.bar, late.beat, late.beats), (12, 1, 4));
}

#[test]
fn the_far_ends_neither_overflow_nor_panic() {
    for (rate, milli) in [
        (SampleRate::Hz96000, 20_000),
        (SampleRate::Hz44100, 400_000),
    ] {
        let map = map(
            rate,
            &[tempo(0, milli, Some(1000)), tempo(1 << 40, 90_000, None)],
            &[meter(0, 32, 1), meter(MAX_MAP_TICK, 1, 32)],
        );
        for tick in [-MAX_MAP_TICK, -(1 << 40), 1 << 40, MAX_MAP_TICK - 1] {
            assert_exact(&map, tick);
        }
        assert_eq!(map.sample_of(i64::MAX), map.sample_of(MAX_MAP_TICK));
        assert_eq!(map.sample_of(i64::MIN), map.sample_of(-MAX_MAP_TICK));
        assert_eq!(map.tick_at(i64::MAX), MAX_MAP_TICK);
        assert_eq!(map.tick_at(i64::MIN), -MAX_MAP_TICK);
        map.beat_at(i64::MIN);
        map.beat_at(i64::MAX);
        let click = MapClick::new(ClickConfig::default());
        let mut out = [0.0_f32; 64];
        for frame in [i64::MIN, i64::MAX - 10, map.sample_of(MAX_MAP_TICK)] {
            click.render(&map, frame, &mut out);
        }
    }
}

#[test]
fn bad_input_is_refused() {
    let new =
        |t: &[TempoChange], m: &[MeterChange]| TempoMap::new(SampleRate::Hz48000, t, m).map(|_| ());
    let (t, m) = ([tempo(0, 120_000, None)], [meter(0, 4, 4)]);
    assert_eq!(new(&t, &m), Ok(()));
    assert_eq!(new(&[], &m), Err(TempoMapError::BadTicks));
    assert_eq!(new(&t, &[]), Err(TempoMapError::BadTicks));
    let late = [tempo(1, 120_000, None)];
    assert_eq!(new(&late, &m), Err(TempoMapError::BadTicks));
    let back = [t[0], tempo(9, 100_000, None), tempo(8, 100_000, None)];
    assert_eq!(new(&back, &m), Err(TempoMapError::BadTicks));
    for milli in [19_999, 400_001] {
        let bad = [tempo(0, milli, None)];
        assert_eq!(new(&bad, &m), Err(TempoMapError::BadTempo));
    }
    let bent = [tempo(0, 120_000, Some(1001))];
    assert_eq!(new(&bent, &m), Err(TempoMapError::BadBend));
    for bad in [meter(0, 0, 4), meter(0, 33, 4), meter(0, 4, 3)] {
        assert_eq!(new(&t, &[bad]), Err(TempoMapError::BadSignature));
    }
}

#[test]
fn odd_bars_keep_later_downbeats_on_their_bar_lines() {
    // Two bars of 4/4, a 2/4, a 4/4 cut short by the next section, then 6/8.
    let map = map(
        SampleRate::Hz48000,
        &[tempo(0, 120_000, None)],
        &[
            meter(0, 4, 4),
            meter(2 * BAR, 2, 4),
            meter(2 * BAR + 1920, 4, 4),
            meter(2 * BAR + 1920 + 2400, 6, 8),
        ],
    );
    let downbeat = |tick: i64| {
        let b = map.beat_at(tick);
        (b.bar, b.beat, b.bar_tick)
    };
    assert_eq!(downbeat(2 * BAR), (3, 1, 2 * BAR));
    assert_eq!(downbeat(2 * BAR + 1920), (4, 1, 2 * BAR + 1920));
    let cut = map.beat_at(2 * BAR + 1920 + 2399);
    assert_eq!((cut.bar, cut.beat), (4, 3));
    assert_eq!(cut.next_tick, 2 * BAR + 1920 + 2400);
    let next = 2 * BAR + 1920 + 2400;
    assert_eq!(downbeat(next), (5, 1, next));
    assert_eq!(map.beat_at(next + 480).beat, 2);
    assert_eq!(downbeat(next + 2880), (6, 1, next + 2880));
}

/// The click from `from` to `to` in blocks of the given sizes, over and over.
fn render(map: &TempoMap, from: i64, to: i64, blocks: &[usize]) -> Vec<f32> {
    let click = MapClick::new(ClickConfig {
        sample_rate: map.sample_rate(),
        ..ClickConfig::default()
    });
    let mut out = vec![9.0_f32; (to - from) as usize];
    let mut done = 0;
    for &block in blocks.iter().cycle() {
        if done == out.len() {
            break;
        }
        let n = block.min(out.len() - done);
        click.render(map, from + done as i64, &mut out[done..done + n]);
        done += n;
    }
    out
}

/// Samples where a click starts, and whether it is accented.
fn onsets(audio: &[f32], from: i64) -> Vec<(i64, bool)> {
    let config = ClickConfig::default();
    audio
        .iter()
        .enumerate()
        .filter(|(_, &x)| x == config.accent_level || x == config.beat_level)
        .map(|(i, &x)| (from + i as i64, x == config.accent_level))
        .collect()
}

#[test]
fn the_click_lands_on_every_beat_with_the_downbeat_accented() {
    let map = map(
        SampleRate::Hz48000,
        &[tempo(0, 100_000, Some(400)), tempo(2 * BAR, 140_000, None)],
        &[meter(0, 4, 4), meter(BAR, 6, 8), meter(BAR + 2880, 2, 4)],
    );
    // From a bar before the start: the count-in side.
    let (from, to) = (map.sample_of(-BAR), map.sample_of(2 * BAR));
    let mut expected: Vec<(i64, bool)> = Vec::new();
    for (bar_tick, beats, len) in [
        (-BAR, 4, 960),
        (0, 4, 960),
        (BAR, 6, 480),
        (BAR + 2880, 1, 960),
    ] {
        expected.extend((0..beats).map(|b| (map.sample_of(bar_tick + b * len), b == 0)));
    }
    assert_eq!(onsets(&render(&map, from, to, &[64]), from), expected);
}

#[test]
fn the_click_is_the_same_at_any_block_size_and_after_any_jump() {
    let mut rng = Rng(0x7E4F_0002);
    for i in 0..12 {
        let (map, _) = random_map(&mut rng, SampleRate::ALL[i % 4]);
        let (from, to) = (map.sample_of(-BAR), map.sample_of(-BAR) + 600_000);
        let whole = render(&map, from, to, &[600_000]);
        assert!(whole.iter().any(|&x| x != 0.0));
        for blocks in [&[1][..], &[64], &[1024], &[7, 480, 33]] {
            assert_eq!(render(&map, from, to, blocks), whole, "{blocks:?}");
        }
        for _ in 0..20 {
            let at = from + rng.below(590_000);
            let part = render(&map, at, at + 4_000, &[128]);
            assert_eq!(part, whole[(at - from) as usize..][..4_000], "jump to {at}");
        }
    }
}

#[test]
fn at_a_constant_tempo_it_is_the_click_generator_bit_for_bit() {
    let config = ClickConfig {
        sample_rate: SampleRate::Hz44100,
        bpm: 97.0,
        ..ClickConfig::default()
    };
    let map = map(
        config.sample_rate,
        &[tempo(0, 97_000, None)],
        &[meter(0, 4, 4)],
    );
    let mut generator = ClickGenerator::new(config);
    let mut expected = vec![0.0_f32; 44_100 * 20];
    let click = MapClick::new(config);
    let mut got = expected.clone();
    generator.process(0, &mut expected);
    click.render(&map, 0, &mut got);
    assert_eq!(got, expected);
}

/// A buffer of one value, so that it can be told apart.
fn said(value: f32, len: usize) -> Option<Arc<[f32]>> {
    Some(vec![value; len].into())
}

/// Sections of 2 bars, then 6 beats (a short last bar), then 2 bars.
fn cue_map() -> (TempoMap, [i64; 3]) {
    let starts = [0, 2 * BAR, 2 * BAR + 5760];
    let meters = starts.map(|t| meter(t, 4, 4));
    let map = map(SampleRate::Hz48000, &[tempo(0, 120_000, None)], &meters);
    (map, starts)
}

fn cue(cues: &SectionCues, from: i64, len: usize, block: usize) -> (Vec<f32>, Vec<f32>) {
    let (mut left, mut right) = (vec![0.0_f32; len], vec![0.0_f32; len]);
    for (i, (l, r)) in left
        .chunks_mut(block)
        .zip(right.chunks_mut(block))
        .enumerate()
    {
        cues.mix_into_cue(from + (i * block) as i64, &mut [l, r]);
    }
    (left, right)
}

#[test]
fn cues_say_the_name_and_count_in_the_last_bar_before_a_section() {
    let (map, starts) = cue_map();
    let spoken = SpokenCues {
        names: vec![said(0.9, 100), said(0.1, 100), said(0.2, 100)],
        counts: vec![said(0.3, 100), said(0.4, 100), said(0.5, 100)],
    };
    let mut cues = SectionCues::new(&map, &starts, Some(&spoken));
    let len = map.sample_of(starts[2] + BAR) as usize;
    let off = cue(&cues, 0, len, 64).0;
    assert!(off.iter().all(|&x| x == 0.0), "cues are off until enabled");
    cues.set_enabled(true);
    let (left, right) = cue(&cues, 0, len, 64);
    assert_eq!(left, right);
    let mut expected = vec![0.0_f32; len];
    // At 120 BPM a beat is 24000 samples. Before section 1, a whole bar of
    // beats 4 to 7; before section 2, a bar cut to beats 12 and 13.
    for (beat, value) in [(4, 0.1), (5, 0.3), (6, 0.4), (7, 0.5), (12, 0.2), (13, 0.3)] {
        expected[beat * 24_000..][..100].fill(value);
    }
    assert_eq!(left, expected);
    for block in [1, 333, len] {
        assert_eq!(cue(&cues, 0, len, block).0, expected, "block {block}");
    }
    // Landing in the middle of a word.
    let from = 4 * 24_000 + 50;
    assert_eq!(
        cue(&cues, from, 4_000, 128).0,
        expected[from as usize..][..4_000]
    );
}

#[test]
fn a_long_name_goes_on_instead_of_the_count() {
    let (map, starts) = cue_map();
    let render = |frames: usize| {
        let spoken = SpokenCues {
            names: vec![None, said(0.5, frames)],
            counts: vec![said(0.25, 10), said(0.25, 10), said(0.25, 10)],
        };
        let mut cues = SectionCues::new(&map, &starts[..2], Some(&spoken));
        cues.set_enabled(true);
        cue(&cues, 0, 9 * 24_000, 64).0
    };
    let beat = |n: usize| n * 24_000;
    // Into the second beat: no "2", but "3" and "4".
    let audio = render(30_000);
    let mut expected = vec![0.0_f32; beat(9)];
    expected[beat(4)..][..30_000].fill(0.5);
    expected[beat(6)..][..10].fill(0.25);
    expected[beat(7)..][..10].fill(0.25);
    assert_eq!(audio, expected);

    // Longer than the bar: full until 30 ms before the section, then a
    // straight line down to nothing.
    let audio = render(200_000);
    let (start, section) = (beat(4), beat(8));
    assert_eq!(audio[start], 0.5);
    assert_eq!(audio[section - 1441], 0.5);
    assert_eq!(audio[section - 721], 0.25);
    assert!(audio[start..section].windows(2).all(|w| w[1] <= w[0]));
    assert!(audio[section - 1..].iter().all(|&x| x == 0.0));
}

#[test]
fn a_stop_or_a_jump_fades_a_word_instead_of_cutting_it() {
    let (map, starts) = cue_map();
    let spoken = SpokenCues {
        names: vec![None, said(0.5, 20_000)],
        counts: Vec::new(),
    };
    let mut cues = SectionCues::new(&map, &starts[..2], Some(&spoken));
    cues.set_enabled(true);
    let word = 4 * 24_000_i64;
    for block in [1, 64, 1000] {
        let mut voice = CueVoice::new(SampleRate::Hz48000);
        let mut out = vec![0.0_f32; 6_000];
        // Up to the word and into it, to elsewhere in it, then a stop.
        for (i, out) in out.chunks_mut(block).enumerate() {
            match i * block {
                at if at < 2_000 => voice.render(Some(&cues), word - 1_000 + at as i64, out),
                at if at < 4_000 => voice.render(Some(&cues), word + 8_000 + at as i64, out),
                _ => voice.rest(Some(&cues), out),
            }
        }
        // Exactly as offline where the transport just goes on.
        assert_eq!(out[999], 0.0);
        assert_eq!(out[1_000..2_000], [0.5; 1_000], "block {block}");
        assert!(out[2_240..4_000].iter().all(|&x| (x - 0.5).abs() < 1e-6));
        // The stop comes at the start of a block.
        assert!(out[4_300..].iter().all(|&x| x == 0.0));
        let steps = out[1_000..].windows(2).map(|w| (w[1] - w[0]).abs());
        assert!(steps.fold(0.0, f32::max) < 0.003, "block {block}");
    }
}

#[test]
fn missing_speech_and_chime_cues_use_the_chime() {
    let (map, starts) = cue_map();
    let spoken = SpokenCues {
        names: vec![None, None, None],
        counts: vec![said(0.3, 100)],
    };
    let len = 8 * 24_000;
    let render = |spoken: Option<&SpokenCues>| {
        let mut cues = SectionCues::new(&map, &starts, spoken);
        cues.set_enabled(true);
        cue(&cues, 0, len, 64).0
    };
    let (chimes, mixed) = (render(None), render(Some(&spoken)));
    let beat = |audio: &[f32], n: usize| audio[n * 24_000..(n + 1) * 24_000].to_vec();
    assert!(beat(&chimes, 3).iter().all(|&x| x == 0.0));
    // The name's chime, and the count's, which differ from each other and
    // from the click.
    for n in 4..8 {
        assert!(beat(&chimes, n).iter().any(|&x| x.abs() > 0.05), "beat {n}");
    }
    assert_ne!(beat(&chimes, 4), beat(&chimes, 5));
    assert!(chimes[4 * 24_000].abs() < 1e-6, "a soft attack, no click");
    // Missing name, "3" and "4" fall back; "2" is spoken.
    assert_eq!(beat(&mixed, 4), beat(&chimes, 4));
    assert_eq!(mixed[5 * 24_000], 0.3);
    assert_eq!(beat(&mixed, 6), beat(&chimes, 6));
    assert_eq!(beat(&mixed, 7), beat(&chimes, 7));
}
