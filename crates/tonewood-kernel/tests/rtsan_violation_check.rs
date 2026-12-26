use std::process::Command;

use rtsan_standalone::nonblocking;

#[nonblocking]
#[inline(never)]
fn allocate_on_realtime_thread() -> usize {
    let buf = std::hint::black_box(vec![0_u8; 128]);
    buf.len()
}

#[test]
#[ignore = "invoked in a subprocess by rtsan_detects_heap_allocation_when_enabled"]
fn intentional_rtsan_violation_child() {
    if std::env::var_os("TONEWOOD_RUN_INTENTIONAL_VIOLATION").is_some() {
        let len = allocate_on_realtime_thread();
        assert_eq!(len, 128);
    }
}

#[test]
fn rtsan_detects_heap_allocation_when_enabled() {
    if std::env::var_os("RTSAN_ENABLE").is_none() {
        eprintln!("Skipping RTSan negative check (RTSAN_ENABLE not set)");
        return;
    }

    let exe = std::env::current_exe().expect("failed to resolve current test executable");
    let output = Command::new(exe)
        .args([
            "--exact",
            "intentional_rtsan_violation_child",
            "--ignored",
            "--nocapture",
        ])
        .env("TONEWOOD_RUN_INTENTIONAL_VIOLATION", "1")
        .env("RTSAN_OPTIONS", "halt_on_error=true")
        .output()
        .expect("failed to spawn RTSan child test process");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "expected RTSan to abort child allocation, got status {:?}\nstderr: {stderr}",
        output.status
    );
    assert!(
        stderr.contains("RealtimeSanitizer"),
        "expected stderr to contain 'RealtimeSanitizer', got:\n{stderr}"
    );
}
