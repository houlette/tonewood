//! The channel EQ can run, and be changed, on the audio thread: nothing after
//! `new` allocates (RTSan checks the rest when enabled).

use tonewood_dsp::{Band, BandKind, Dynamics, ParametricEq, Placement, SampleRate, MAX_EQ_BANDS};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn equalizing_and_changing_bands_does_not_allocate() {
    let kinds = [
        BandKind::Bell,
        BandKind::LowShelf,
        BandKind::HighShelf,
        BandKind::Tilt,
        BandKind::Notch,
        BandKind::LowCut { slope: 96 },
        BandKind::HighCut { slope: 24 },
    ];
    let dynamics = Dynamics {
        threshold_db: -40.0,
        ratio: 4.0,
        range_db: -12.0,
        attack_ms: 1.0,
        release_ms: 50.0,
    };
    let audio: Vec<f32> = (0..256).map(|i| (i as f32 * 0.3).sin() * 0.5).collect();
    let (mut left, mut right) = (audio.clone(), audio.clone());
    let mut eq = ParametricEq::new(SampleRate::Hz48000);
    assert_zero_allocations("channel EQ", || {
        for round in 0..200 {
            let band = Band {
                placement: [Placement::Stereo, Placement::Mid, Placement::Side][round % 3],
                dynamics: (round % 2 == 0).then_some(dynamics),
                ..Band::new(kinds[round % 7], 50.0 + 90.0 * round as f64, 6.0, 1.0)
            };
            eq.set_band(round % MAX_EQ_BANDS, band);
            eq.set_solo((round % 10 == 0).then_some(round % MAX_EQ_BANDS));
            left.copy_from_slice(&audio);
            right.copy_from_slice(&audio);
            eq.process(&mut left, &mut right);
            std::hint::black_box((eq.dynamic_offset_db(0), eq.band(0)));
        }
        eq.reset();
    });
}
