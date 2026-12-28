//! Tempo map queries, the click that follows it and section cues never touch
//! the heap (RTSan checks the rest when enabled).

use tonewood_dsp::{
    ClickConfig, MapClick, MeterChange, SampleRate, SectionCues, TempoChange, TempoMap,
};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn following_the_map_does_not_allocate() {
    let tempo: Vec<_> = (0..64)
        .map(|i| TempoChange {
            tick: i * 3840,
            milli_bpm: 90_000 + i as u32 * 1_000,
            bend: (i % 2 == 0).then_some(300),
        })
        .collect();
    let meters = [MeterChange {
        tick: 0,
        beats: 4,
        unit: 4,
    }];
    let map = TempoMap::new(SampleRate::Hz48000, &tempo, &meters).expect("map");
    let click = MapClick::new(ClickConfig::default());
    let starts: Vec<i64> = (0..8).map(|i| i * 8 * 3840).collect();
    let mut cues = SectionCues::new(&map, &starts, None);
    let (mut out, mut left, mut right) = ([0.0_f32; 64], [0.0_f32; 64], [0.0_f32; 64]);
    let end = map.sample_of(64 * 3840);
    assert_zero_allocations("tempo map, click and cues", || {
        cues.set_enabled(true);
        let mut frame = -4_800;
        while frame < end {
            click.render(&map, frame, &mut out);
            cues.mix_into_cue(frame, &mut [&mut left, &mut right]);
            let tick = map.tick_at(frame);
            std::hint::black_box((map.sample_of(tick), map.bpm_at(tick), map.beat_at(tick)));
            frame += 64;
        }
    });
    assert!(left.iter().chain(&out).all(|x| x.is_finite()));
}
