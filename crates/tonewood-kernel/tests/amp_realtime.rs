//! An amp can run, and be changed, on the audio thread: nothing allocates
//! (RTSan checks the rest when enabled).

use tonewood_dsp::{Amp, AmpKind, AmpSettings, SampleRate};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn playing_and_changing_settings_does_not_allocate() {
    let audio: Vec<f32> = (0..256).map(|i| (i as f32 * 0.1).sin() * 0.7).collect();
    let (mut left, mut right) = (audio.clone(), audio.clone());
    for rate in [SampleRate::Hz48000, SampleRate::Hz96000] {
        let mut amp = Amp::new(rate, AmpSettings::default());
        assert_zero_allocations("amp", || {
            for round in 0..200 {
                amp.set(AmpSettings {
                    on: round % 7 != 0,
                    kind: AmpKind::ALL[round / 3 % 4],
                    gain: (round % 11) as f64,
                    bass_db: (round % 25) as f64 - 12.0,
                    mid_db: 12.0 - (round % 25) as f64,
                    treble_db: (round % 13) as f64 - 6.0,
                    output_db: (round % 12) as f64 - 6.0,
                });
                left.copy_from_slice(&audio);
                right.copy_from_slice(&audio);
                amp.process(&mut left, &mut right);
            }
            std::hint::black_box((amp.settings(), amp.latency_frames()));
            amp.reset();
        });
    }
}
