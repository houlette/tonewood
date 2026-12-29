//! The channel compressor can run, and be changed, on the audio thread:
//! nothing allocates (RTSan checks the rest when enabled).

use tonewood_dsp::{Character, Compression, Compressor, SampleRate};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn compressing_and_changing_settings_does_not_allocate() {
    let audio: Vec<f32> = (0..256).map(|i| (i as f32 * 0.3).sin() * 0.9).collect();
    let (mut left, mut right) = (audio.clone(), audio.clone());
    let starts = Character::ALL.map(Character::starting_point);
    let mut comp = Compressor::new(SampleRate::Hz48000, starts[0]);
    assert_zero_allocations("channel compressor", || {
        for round in 0..200 {
            comp.set(Compression {
                on: round % 7 != 0,
                threshold_db: -40.0 + (round % 30) as f64,
                key_low_cut_hz: 20.0 + round as f64,
                ..starts[round / 3 % 4]
            });
            left.copy_from_slice(&audio);
            right.copy_from_slice(&audio);
            comp.process(&mut left, &mut right);
            std::hint::black_box((comp.reduction_db(), comp.take_reduction_db()));
        }
        std::hint::black_box(comp.settings());
        comp.reset();
    });
}
