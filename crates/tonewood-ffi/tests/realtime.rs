//! The audio callback, as the bridge builds it, does not allocate. Under
//! `RTSAN_ENABLE=1` it is also checked for locks and system calls.

mod common;

use common::*;
use tonewood_ffi::*;
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn a_recording_block_is_allocation_free_and_metered() {
    let dir = temp("realtime");
    let bridge = Bridge::manual();
    bridge.label(TONEWOOD_INPUT_LINE);
    bridge.open(&[0]);
    let mut block = 0;
    bridge.ok(bridge.play());
    bridge.ok(bridge.arm(&dir.join("take.wav")));
    assert_eq!(
        bridge.stepped(bridge.punch_in(), &mut block).code,
        TONEWOOD_CODE_OK
    );
    bridge.status();
    // The stepping thread stands in for the audio thread.
    assert_zero_allocations("sim_step while recording", || {
        for n in 0..256 {
            assert!(bridge.rust().sim_step(n, |channel, _| match channel {
                0 => -0.5,
                3 => 0.25,
                _ => 0.0,
            }));
        }
    });
    let status = bridge.status();
    assert_eq!(
        status.input_peak[..5],
        [0.5, 0.0, 0.0, 0.25, 0.0],
        "raw inputs, by channel"
    );
    assert!(status.input_peak[10..].iter().all(|&p| p == 0.0));
    // Consumed by the read above; nothing has run since.
    assert!(bridge.status().input_peak.iter().all(|&p| p == 0.0));
    bridge.ok(bridge.close());
    let _ = std::fs::remove_dir_all(dir);
}
