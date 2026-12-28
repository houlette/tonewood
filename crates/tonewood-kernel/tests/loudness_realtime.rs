//! The loudness meter can run on the audio thread: nothing after `new`
//! allocates (RTSan checks the rest when enabled).

use tonewood_dsp::{LoudnessMeter, SampleRate};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn metering_does_not_allocate() {
    let mut meter = LoudnessMeter::new(SampleRate::Hz48000);
    let audio: Vec<f32> = (0..1024).map(|i| (i as f32 * 0.3).sin() * 0.2).collect();
    assert_zero_allocations("loudness meter", || {
        for _ in 0..60 {
            meter.process(&audio, &audio);
            std::hint::black_box((meter.momentary(), meter.short_term(), meter.true_peak()));
        }
        assert!(meter.integrated() > -30.0);
        meter.finish();
        meter.reset();
    });
}
