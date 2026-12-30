//! The master chain and the correlation meter can run, and be changed, on the
//! audio thread: nothing allocates (RTSan checks the rest when enabled).

use tonewood_dsp::{CorrelationMeter, MasterChain, MasterSettings, SampleRate};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn mastering_and_changing_settings_does_not_allocate() {
    let audio: Vec<f32> = (0..256).map(|i| (i as f32 * 1.3).sin() * 0.9).collect();
    let (mut left, mut right) = (audio.clone(), audio.clone());
    let rate = SampleRate::Hz48000;
    let mut chain = MasterChain::new(rate, MasterSettings::default(), 4, Some(-1.0));
    let mut meter = CorrelationMeter::new(rate);
    assert_zero_allocations("master chain", || {
        for round in 0..200 {
            let mut settings = MasterSettings::default();
            settings.mono.on = round % 7 != 0;
            settings.mono.hz = 40.0 + round as f64;
            settings.multiband.on = round % 11 != 0;
            settings.multiband.crossovers_hz[0] = 80.0 + round as f64;
            settings.multiband.bands[2].ratio = 1.0 + (round % 5) as f64;
            settings.glue.on = round % 3 == 0;
            settings.width = (round % 4) as f64 * 0.5;
            chain.set(settings);
            left.copy_from_slice(&audio);
            right.copy_from_slice(&audio);
            chain.process(&mut left, &mut right);
            meter.process(&left, &right);
            std::hint::black_box((
                chain.take_reductions_db(),
                chain.latency_frames(),
                meter.value(),
                meter.overall(),
                meter.lowest(),
            ));
        }
        chain.reset();
        meter.reset();
    });
}
