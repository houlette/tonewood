use tonewood_dsp::{compute_null_report, DEFAULT_NULL_GATE_DBFS};
use tonewood_ffi::{
    tonewood_engine_create, tonewood_engine_destroy, tonewood_engine_poll_meter,
    tonewood_engine_process_planar_f32, tonewood_engine_set_param, tonewood_engine_set_transport,
    TonewoodMeterSnapshot,
};
use tonewood_kernel::{assert_zero_allocations, CountingAllocator, PARAM_MASTER_GAIN};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

#[test]
fn ffi_planar_process_is_zero_alloc_and_unity_null() {
    let handle = tonewood_engine_create(48_000, 2, 64);
    assert!(!handle.is_null());

    let in_l: Vec<f32> = (0..64).map(|i| (i as f32 * 0.17).sin() * 0.5).collect();
    let in_r: Vec<f32> = (0..64).map(|i| (i as f32 * 0.23).cos() * 0.45).collect();
    let mut out_l = vec![0.0_f32; 64];
    let mut out_r = vec![0.0_f32; 64];

    unsafe {
        assert_eq!(tonewood_engine_set_transport(handle, 1), 0);
        assert_eq!(
            tonewood_engine_set_param(handle, PARAM_MASTER_GAIN.0, 1.0, 1),
            0
        );

        assert_zero_allocations("ffi_process_planar_f32 x256", || {
            let in_ptrs = [in_l.as_ptr(), in_r.as_ptr()];
            let out_ptrs = [out_l.as_mut_ptr(), out_r.as_mut_ptr()];
            for _ in 0..256 {
                let rc = tonewood_engine_process_planar_f32(
                    handle,
                    in_ptrs.as_ptr(),
                    out_ptrs.as_ptr(),
                    2,
                    64,
                );
                assert_eq!(rc, 0);
            }
        });

        let rep_l = compute_null_report(&in_l, &out_l);
        let rep_r = compute_null_report(&in_r, &out_r);
        assert!(rep_l.passes_gate(DEFAULT_NULL_GATE_DBFS));
        assert!(rep_r.passes_gate(DEFAULT_NULL_GATE_DBFS));

        let mut snap = TonewoodMeterSnapshot::default();
        assert_eq!(tonewood_engine_poll_meter(handle, &mut snap), 1);
        assert_eq!(snap.playing, 1);
        assert_eq!(snap.frames_processed, 64);
        assert!(snap.peak_linear > 0.1);

        tonewood_engine_destroy(handle);
    }
}
