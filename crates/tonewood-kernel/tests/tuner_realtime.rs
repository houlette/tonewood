//! The tuner never allocates once it is made (RTSan checks the rest when
//! enabled).

use tonewood_dsp::{SampleRate, Tuner};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn tuning_does_not_allocate() {
    let audio: Vec<f32> = (0..48_000)
        .map(|i| (i as f32 * 0.0144).sin() * 0.3)
        .collect();
    let mut tuner = Tuner::new(SampleRate::Hz48000);
    let mut heard = false;
    assert_zero_allocations("tuner", || {
        for (round, block) in audio.chunks(128).enumerate() {
            tuner.set_a4_hz(430.0 + (round % 20) as f64);
            tuner.process(block);
            heard |= tuner.reading().is_some();
        }
        tuner.reset();
    });
    assert!(heard);
}
