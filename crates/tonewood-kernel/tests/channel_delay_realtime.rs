//! The channel delay can run, and be changed, on the audio thread: nothing
//! allocates (RTSan checks the rest when enabled).

use tonewood_dsp::{ChannelDelay, DelaySettings, DelayTime, NoteFeel, NoteLength, SampleRate};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn delay_and_changing_settings_do_not_allocate() {
    let audio: Vec<f32> = (0..256).map(|i| (i as f32 * 0.3).sin() * 0.9).collect();
    let (mut left, mut right) = (audio.clone(), audio.clone());
    let mut delay = ChannelDelay::new(SampleRate::Hz48000, DelaySettings::default(), 120.0);
    assert_zero_allocations("channel delay", || {
        for round in 0..200 {
            delay.set(DelaySettings {
                on: round % 17 < 14,
                time: if round % 40 < 20 {
                    DelayTime::Ms(1.0 + (round / 5) as f64)
                } else {
                    DelayTime::Note(NoteLength::Sixteenth, NoteFeel::Triplet)
                },
                feedback: (round % 20) as f64 / 20.0,
                low_cut_hz: 20.0 + 4.0 * round as f64,
                high_cut_hz: 1000.0 + 50.0 * round as f64,
                ping_pong: round % 12 < 6,
                duck_db: (round % 25) as f64,
                duck_threshold_db: -(round as f64 % 60.0),
                duck_release_ms: 20.0 + round as f64,
                blend: (round % 10) as f64 / 9.0,
            });
            delay.set_bpm(300.0 + 0.5 * round as f64);
            left.copy_from_slice(&audio);
            right.copy_from_slice(&audio);
            delay.process(&mut left, &mut right);
        }
        std::hint::black_box((delay.settings(), delay.ducking_db(), &left, &right));
        delay.reset();
    });
}
