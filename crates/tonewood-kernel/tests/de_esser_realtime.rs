//! The de-esser can run, and be changed, on the audio thread: nothing
//! allocates (RTSan checks the rest when enabled).

use tonewood_dsp::{DeEsser, DeEssing, SampleRate};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn de_essing_and_changing_settings_does_not_allocate() {
    let audio: Vec<f32> = (0..256).map(|i| (i as f32 * 1.3).sin() * 0.9).collect();
    let (mut left, mut right) = (audio.clone(), audio.clone());
    let mut de = DeEsser::new(SampleRate::Hz48000, DeEssing::default());
    assert_zero_allocations("de-esser", || {
        for round in 0..200 {
            de.set(DeEssing {
                on: round % 7 != 0,
                hz: 3000.0 + 20.0 * round as f64,
                threshold_db: -20.0 + (round % 15) as f64,
                most_db: (round % 20) as f64,
                listen: round % 11 == 0,
            });
            left.copy_from_slice(&audio);
            right.copy_from_slice(&audio);
            de.process(&mut left, &mut right);
            std::hint::black_box((de.reduction_db(), de.take_reduction_db()));
        }
        std::hint::black_box(de.settings());
        de.reset();
    });
}
