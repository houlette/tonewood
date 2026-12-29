//! A convolution reverb can run, be changed and be given another response on
//! the audio thread: nothing allocates or frees (RTSan checks the rest when
//! enabled).

use tonewood_dsp::{ConvolutionIr, ConvolutionReverb, ConvolutionSettings, SampleRate};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn playing_changing_and_swapping_does_not_allocate() {
    let audio: Vec<f32> = (0..256).map(|i| (i as f32 * 0.1).sin() * 0.7).collect();
    let (mut left, mut right) = (audio.clone(), audio.clone());
    for rate in [SampleRate::Hz48000, SampleRate::Hz96000] {
        // Mono and stereo, and long enough for blocks of every size.
        let mut waiting = [1, 2].map(|sides| {
            let side: Vec<f32> = (0..40_000).map(|i| (-0.0002 * i as f32).exp()).collect();
            let channels = vec![side; sides];
            Some(Box::new(ConvolutionIr::new(rate, rate, &channels).unwrap()))
        });
        let mut reverb = ConvolutionReverb::new(rate, ConvolutionSettings::default());
        let mut swaps = 0;
        assert_zero_allocations("convolution reverb", || {
            for round in 0..1000 {
                reverb.set(ConvolutionSettings {
                    on: round % 300 < 280,
                    predelay_ms: (round / 10 % 4) as f64 * 9.0,
                    low_cut_hz: 50.0 + (round % 7) as f64 * 40.0,
                    blend: (round % 5) as f64 / 4.0,
                });
                for slot in &mut waiting {
                    if let Some(ir) = slot.take() {
                        match reverb.load(ir) {
                            Ok(()) => swaps += 1,
                            Err(ir) => *slot = Some(ir),
                        }
                    } else {
                        *slot = reverb.take_retired();
                    }
                }
                left.copy_from_slice(&audio);
                right.copy_from_slice(&audio);
                reverb.process(&mut left, &mut right);
            }
            std::hint::black_box((reverb.settings(), reverb.latency_frames()));
            reverb.reset();
        });
        assert!(swaps > 8, "only {swaps} swaps");
    }
}
