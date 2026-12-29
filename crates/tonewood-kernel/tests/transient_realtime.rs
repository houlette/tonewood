//! The transient shaper can run, and be changed, on the audio thread: nothing
//! allocates (RTSan checks the rest when enabled).

use tonewood_dsp::{SampleRate, Shaping, TransientShaper};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn shaping_and_changing_settings_does_not_allocate() {
    let audio: Vec<f32> = (0..256).map(|i| (i as f32 * 0.1).sin() * 0.3).collect();
    let (mut left, mut right) = (audio.clone(), audio.clone());
    let mut shaper = TransientShaper::new(SampleRate::Hz48000, Shaping::default());
    assert_zero_allocations("transient shaper", || {
        for round in 0..200 {
            shaper.set(Shaping {
                on: round % 7 != 0,
                attack_db: (round % 48) as f64 - 24.0,
                sustain_db: 24.0 - (round % 37) as f64,
                attack_ms: 1.0 + (round % 30) as f64,
                sustain_ms: 20.0 + (round % 90) as f64,
                output_db: -((round % 12) as f64),
            });
            left.copy_from_slice(&audio);
            right.copy_from_slice(&audio);
            shaper.process(&mut left, &mut right);
            std::hint::black_box(shaper.gain_db());
        }
        std::hint::black_box(shaper.settings());
        shaper.reset();
    });
}
