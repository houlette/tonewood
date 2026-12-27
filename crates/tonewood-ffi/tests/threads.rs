//! Alone in its process, so that every thread of the bridge can be counted.

#![cfg(target_os = "linux")]

mod common;

use std::time::{Duration, Instant};

use common::*;
use tonewood_ffi::*;

fn threads(name: &str) -> usize {
    std::fs::read_dir("/proc/self/task")
        .expect("tasks")
        .filter_map(|task| std::fs::read_to_string(task.ok()?.path().join("comm")).ok())
        .filter(|comm| comm.trim() == name)
        .count()
}

/// Waits for exactly one of each. A new thread bears its creator's name until
/// it has renamed itself.
fn one_of_each() {
    let start = Instant::now();
    while (threads("tw-bridge"), threads("tw-sim")) != (1, 1) {
        assert!(start.elapsed() < PATIENCE, "threads");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// A joined thread can linger in `/proc` for a moment.
fn gone(name: &str) {
    let start = Instant::now();
    while threads(name) > 0 {
        assert!(start.elapsed() < PATIENCE, "{name} leaked");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn repeated_create_and_destroy_leaves_no_thread() {
    for round in 0..50 {
        let bridge = Bridge::paced();
        if round % 2 == 0 {
            bridge.open(&[0]);
            one_of_each();
            if round % 4 == 0 {
                bridge.ok(bridge.close());
                gone("tw-sim");
            }
        } else if round % 3 == 0 {
            bridge.open_request(TONEWOOD_SIMULATED_UID, 48_000, 64, &[]);
        }
        bridge.destroy();
        gone("tw-bridge");
        gone("tw-sim");
    }
}
