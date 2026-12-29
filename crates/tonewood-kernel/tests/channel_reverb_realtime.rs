//! The channel reverb can run, and be changed, on the audio thread: nothing
//! allocates (RTSan checks the rest when enabled).

use tonewood_dsp::{ChannelReverb, ReverbKind, ReverbSettings, SampleRate};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn reverb_and_changing_settings_do_not_allocate() {
    let audio: Vec<f32> = (0..256).map(|i| (i as f32 * 0.3).sin() * 0.9).collect();
    let (mut left, mut right) = (audio.clone(), audio.clone());
    let mut verb = ChannelReverb::new(SampleRate::Hz48000, ReverbSettings::default());
    assert_zero_allocations("channel reverb", || {
        for round in 0..200 {
            verb.set(ReverbSettings {
                on: round % 17 < 14,
                kind: ReverbKind::ALL[round / 5 % 4],
                decay_secs: 0.2 + (round % 30) as f64 * 0.3,
                predelay_ms: (round % 11) as f64 * 15.0,
                damping_hz: 1000.0 + 50.0 * round as f64,
                low_cut_hz: 20.0 + 4.0 * round as f64,
                blend: (round % 10) as f64 / 9.0,
            });
            left.copy_from_slice(&audio);
            right.copy_from_slice(&audio);
            verb.process(&mut left, &mut right);
        }
        std::hint::black_box((verb.settings(), &left, &right));
        verb.reset();
    });
}
