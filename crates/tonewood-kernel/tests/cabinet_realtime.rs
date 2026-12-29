//! A cabinet can run, be changed and be swapped for another on the audio
//! thread: nothing allocates or frees (RTSan checks the rest when enabled).

use tonewood_dsp::{Cabinet, CabinetIr, CabinetSettings, SampleRate};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn playing_changing_and_swapping_does_not_allocate() {
    let audio: Vec<f32> = (0..256).map(|i| (i as f32 * 0.1).sin() * 0.7).collect();
    let (mut left, mut right) = (audio.clone(), audio.clone());
    for rate in [SampleRate::Hz48000, SampleRate::Hz96000] {
        let mut waiting = [1, 2].map(|sides| {
            let channels: Vec<Vec<f32>> = (0..sides)
                .map(|s| (s..9000).map(|i| (-0.002 * i as f32).exp()).collect())
                .collect();
            let len = channels.iter().map(Vec::len).min().unwrap_or(0);
            let channels: Vec<_> = channels.iter().map(|c| c[..len].to_vec()).collect();
            Some(Box::new(CabinetIr::new(rate, rate, &channels).unwrap()))
        });
        let mut cab = Cabinet::new(rate, CabinetSettings::default());
        let mut swaps = 0;
        assert_zero_allocations("cabinet", || {
            for round in 0..200 {
                cab.set(CabinetSettings {
                    on: round % 30 < 25,
                    blend: (round % 5) as f64 / 4.0,
                    output_db: (round % 12) as f64 - 6.0,
                });
                for slot in &mut waiting {
                    if let Some(ir) = slot.take() {
                        match cab.load(ir) {
                            Ok(()) => swaps += 1,
                            Err(ir) => *slot = Some(ir),
                        }
                    } else {
                        *slot = cab.take_retired();
                    }
                }
                left.copy_from_slice(&audio);
                right.copy_from_slice(&audio);
                cab.process(&mut left, &mut right);
            }
            std::hint::black_box((cab.settings(), cab.latency_frames()));
            cab.reset();
        });
        assert!(swaps > 10, "only {swaps} swaps");
    }
}
