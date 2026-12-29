//! Saturation can run, and be changed, on the audio thread: nothing allocates
//! (RTSan checks the rest when enabled).

use tonewood_dsp::{SampleRate, Saturation, Saturator, Warmth};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn saturating_and_changing_settings_does_not_allocate() {
    let audio: Vec<f32> = (0..256).map(|i| (i as f32 * 0.1).sin() * 0.7).collect();
    let (mut left, mut right) = (audio.clone(), audio.clone());
    for rate in [SampleRate::Hz48000, SampleRate::Hz96000] {
        let mut sat = Saturator::new(rate, Saturation::default());
        assert_zero_allocations("saturation", || {
            for round in 0..200 {
                sat.set(Saturation {
                    on: round % 7 != 0,
                    character: Warmth::ALL[round / 3 % 2],
                    drive_db: (round % 25) as f64,
                    blend: (round % 5) as f64 / 4.0,
                    output_db: (round % 12) as f64 - 6.0,
                });
                left.copy_from_slice(&audio);
                right.copy_from_slice(&audio);
                sat.process(&mut left, &mut right);
            }
            std::hint::black_box((sat.settings(), sat.latency_frames()));
            sat.reset();
        });
    }
}
