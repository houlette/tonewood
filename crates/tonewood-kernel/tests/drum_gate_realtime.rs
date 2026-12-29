//! The drum gate can run, and be changed, on the audio thread: nothing
//! allocates (RTSan checks the rest when enabled).

use tonewood_dsp::{DrumGate, Gating, SampleRate};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn gating_and_changing_settings_does_not_allocate() {
    let audio: Vec<f32> = (0..256).map(|i| (i as f32 * 0.1).sin() * 0.3).collect();
    let (mut left, mut right) = (audio.clone(), audio.clone());
    let mut gate = DrumGate::new(SampleRate::Hz48000, Gating::default());
    assert_zero_allocations("drum gate", || {
        for round in 0..200 {
            gate.set(Gating {
                on: round % 7 != 0,
                threshold_db: -30.0 + (round % 30) as f64,
                hysteresis_db: (round % 9) as f64,
                ratio: 1.0 + (round % 20) as f64,
                most_db: (round % 80) as f64,
                attack_ms: 0.1 + (round % 5) as f64,
                hold_ms: (round % 10) as f64,
                release_ms: 5.0 + (round % 50) as f64,
                key_low_cut_hz: 20.0 + round as f64,
                key_high_cut_hz: 2000.0 + 50.0 * round as f64,
                listen: round % 11 == 0,
            });
            left.copy_from_slice(&audio);
            right.copy_from_slice(&audio);
            gate.process(&mut left, &mut right);
            std::hint::black_box((gate.reduction_db(), gate.is_open()));
        }
        std::hint::black_box(gate.settings());
        gate.reset();
    });
}
