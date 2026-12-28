//! What the tempo map's queries cost (measurement only):
//! `cargo test --release -p tonewood-dsp --test tempo_timing -- --ignored --nocapture`

use std::hint::black_box;
use std::time::Instant;

use tonewood_dsp::{
    ClickConfig, MapClick, MeterChange, SampleRate, SectionCues, TempoChange, TempoMap,
};

const BAR: i64 = 3840;

fn time(name: &str, calls: u32, mut f: impl FnMut(i64)) {
    let start = Instant::now();
    for i in 0..calls {
        // Scattered over the song, so that nothing stays in cache by luck.
        f(i64::from(i).wrapping_mul(7_919));
    }
    let ns = start.elapsed().as_nanos() as f64 / f64::from(calls);
    println!("  {name:<28} {ns:>9.1} ns");
}

#[test]
#[ignore = "measurement"]
fn query_costs() {
    for (label, sections, bend) in [("a song", 12, Some(200)), ("a heavy map", 2_000, Some(200))] {
        // A curve in every section of 8 bars, and its meter.
        let tempo: Vec<_> = (0..sections)
            .map(|i| TempoChange {
                tick: i * 8 * BAR,
                milli_bpm: 90_000 + (i % 40) as u32 * 1_000,
                bend,
            })
            .collect();
        let meters: Vec<_> = (0..sections)
            .map(|i| MeterChange {
                tick: i * 8 * BAR,
                beats: 4,
                unit: 4,
            })
            .collect();
        let built = Instant::now();
        let map = TempoMap::new(SampleRate::Hz48000, &tempo, &meters).expect("map");
        println!(
            "{label}: {sections} curves, built in {:.2} ms",
            built.elapsed().as_secs_f64() * 1e3
        );
        let ticks = sections * 8 * BAR;
        let samples = map.sample_of(ticks);
        let at = |i: i64, n: i64| i.rem_euclid(n);
        time("sample_of", 2_000_000, |i| {
            black_box(map.sample_of(at(i, ticks)));
        });
        time("tick_at", 1_000_000, |i| {
            black_box(map.tick_at(at(i, samples)));
        });
        time("bpm_at", 2_000_000, |i| {
            black_box(map.bpm_at(at(i, ticks)));
        });
        time("beat_at", 2_000_000, |i| {
            black_box(map.beat_at(at(i, ticks)));
        });
        let click = MapClick::new(ClickConfig::default());
        let starts: Vec<i64> = (0..sections).map(|i| i * 8 * BAR).collect();
        let mut cues = SectionCues::new(&map, &starts, None);
        cues.set_enabled(true);
        let (mut out, mut left, mut right) = ([0.0_f32; 64], [0.0_f32; 64], [0.0_f32; 64]);
        time("click, 64-frame block", 500_000, |i| {
            click.render(&map, at(i, samples), &mut out);
            black_box(&out);
        });
        time("cues, 64-frame stereo block", 500_000, |i| {
            cues.mix_into_cue(at(i, samples), &mut [&mut left, &mut right]);
            black_box(&left);
        });
    }
}
