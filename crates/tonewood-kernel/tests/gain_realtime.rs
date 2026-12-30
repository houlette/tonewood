//! The gain utility can run, and be changed, on the audio thread: nothing
//! allocates (RTSan checks the rest when enabled).

use tonewood_dsp::{Gain, GainSettings, SampleRate};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn gain_and_changing_settings_does_not_allocate() {
    let audio: Vec<f32> = (0..256).map(|i| (i as f32 * 0.1).sin() * 0.3).collect();
    let (mut left, mut right) = (audio.clone(), audio.clone());
    let mut gain = Gain::new(SampleRate::Hz48000, GainSettings::default());
    assert_zero_allocations("gain", || {
        for round in 0..200 {
            gain.set(GainSettings {
                on: round % 7 != 0,
                gain_db: (round % 84) as f64 - 60.0,
                trim_db: [(round % 24) as f64 - 12.0, 12.0 - (round % 17) as f64],
                invert: [round % 2 == 0, round % 3 == 0],
            });
            left.copy_from_slice(&audio);
            right.copy_from_slice(&audio);
            gain.process(&mut left, &mut right);
            std::hint::black_box(&left);
        }
        std::hint::black_box(gain.settings());
        gain.reset();
    });
}
