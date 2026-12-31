//! Bad arguments are refused at the boundary.

mod common;

use std::ffi::c_char;
use std::ptr::{null, null_mut};

use common::*;
use tonewood_ffi::*;

#[test]
fn null_pointers() {
    let none: *const TonewoodBridge = null();
    // SAFETY: null is what every function accepts.
    unsafe {
        assert_eq!(tonewood_bridge_destroy(null_mut()), TONEWOOD_ERR_NULL);
        let ids = [
            tonewood_open_device(none, null(), 48_000, 64, null(), 0),
            tonewood_close_device(none),
            tonewood_play(none),
            tonewood_stop(none),
            tonewood_locate(none, 0),
            tonewood_set_bpm(none, 120.0),
            tonewood_arm(none, null()),
            tonewood_punch_in(none),
            tonewood_start_take(none, 0),
            tonewood_punch_out(none),
            tonewood_disarm(none),
            tonewood_keep_played(none, null()),
            tonewood_set_monitored(none, 0, 1),
            tonewood_set_monitoring_mode(none, 0),
            tonewood_set_click_routing(none, 0, 0, 1.0, 1.0),
            tonewood_set_tilt(none, 0.0),
            tonewood_set_live_part(none, 1, 1),
            tonewood_set_reverb_level(none, 0.0),
            tonewood_refresh_devices(none),
            tonewood_set_input_alias(none, null(), 0, null(), 0),
            tonewood_set_output_alias(none, null(), 0, null(), 0),
            tonewood_load_aliases(none, null()),
            tonewood_save_aliases(none, null()),
            tonewood_set_song_without(none, null(), 0, 48_000, 0, 0),
            tonewood_set_song_looped(none, null(), 0, 48_000, 0, 0),
        ];
        assert_eq!(ids, [0; 25]);

        assert_eq!(tonewood_status(none, null_mut()), TONEWOOD_ERR_NULL);
        assert_eq!(tonewood_poll_event(none, null_mut()), TONEWOOD_ERR_NULL);
        assert_eq!(tonewood_snapshot(none, null_mut()), TONEWOOD_ERR_NULL);
        assert_eq!(
            tonewood_device_at(none, 0, 0, null_mut()),
            TONEWOOD_ERR_NULL
        );
        assert_eq!(
            tonewood_midi_port_at(none, 0, 0, null_mut()),
            TONEWOOD_ERR_NULL
        );
        assert_eq!(tonewood_alias_at(none, 0, 0, null_mut()), TONEWOOD_ERR_NULL);

        // A live bridge with null arguments.
        let bridge = Bridge::manual();
        let b = bridge.ptr;
        let uid = cstr("x");
        assert_eq!(tonewood_open_device(b, null(), 48_000, 64, null(), 0), 0);
        assert_eq!(
            tonewood_open_device(b, uid.as_ptr(), 48_000, 64, null(), 1),
            0
        );
        assert_eq!(tonewood_arm(b, null()), 0);
        assert_eq!(tonewood_set_input_alias(b, uid.as_ptr(), 0, null(), 0), 0);
        assert_eq!(tonewood_load_aliases(b, null()), 0);
        assert_eq!(tonewood_set_song_without(b, null(), 0, 48_000, 0, 1), 0);
        assert_eq!(tonewood_set_song_looped(b, null(), 0, 48_000, 0, 1), 0);
        // No song, nor anywhere to say so.
        tonewood_song_add_punched(null(), null(), 0, null(), null(), 0, 0, 1, null_mut());
        assert_eq!(tonewood_simulate_midi(null(), null(), 9), TONEWOOD_ERR_NULL);
        tonewood_song_add_looped(null(), null(), 0, null(), null(), 0, 0, 1, null_mut());
        tonewood_song_choose_take(null(), null(), 0, 0, 1, null_mut());
        tonewood_song_shape(null(), null(), null(), null(), 9, null(), null_mut());
        assert_eq!(tonewood_status(b, null_mut()), TONEWOOD_ERR_NULL);
        assert_eq!(tonewood_poll_event(b, null_mut()), TONEWOOD_ERR_NULL);
        assert_eq!(tonewood_snapshot(b, null_mut()), TONEWOOD_ERR_NULL);
        assert_eq!(tonewood_device_at(b, 0, 0, null_mut()), TONEWOOD_ERR_NULL);
    }
}

#[test]
fn bad_values() {
    assert!(tonewood_bridge_create(4).is_null());
    assert!(tonewood_bridge_create(u32::MAX).is_null());
    let bridge = Bridge::manual();
    let b = bridge.ptr;
    let (uid, name) = (cstr("x"), cstr("n"));
    let many = [0_u32; 65];
    // SAFETY: live arguments.
    unsafe {
        let ids = [
            tonewood_open_device(b, uid.as_ptr(), 48_000, 64, many.as_ptr(), 65),
            tonewood_set_bpm(b, f64::NAN),
            tonewood_set_bpm(b, f64::INFINITY),
            tonewood_set_bpm(b, 0.0),
            tonewood_set_monitored(b, 0, 2),
            tonewood_set_monitoring_mode(b, 2),
            tonewood_set_click_routing(b, 2, 0, 1.0, 1.0),
            tonewood_set_tilt(b, f32::NAN),
            tonewood_set_reverb_level(b, f32::INFINITY),
            tonewood_set_input_alias(b, uid.as_ptr(), 0, name.as_ptr(), 5),
            tonewood_set_input_alias(b, uid.as_ptr(), 64, name.as_ptr(), 0),
            tonewood_set_output_alias(b, uid.as_ptr(), 0, name.as_ptr(), 4),
            tonewood_set_output_alias(b, uid.as_ptr(), u32::MAX, name.as_ptr(), 0),
        ];
        assert_eq!(ids, [0; 13]);
    }
    bridge.wait_event(TONEWOOD_EVENT_DEVICES_CHANGED);
    // SAFETY: zero is valid and the pointers are live.
    unsafe {
        let mut snapshot = TonewoodSnapshot::default();
        tonewood_snapshot(b, &mut snapshot);
        let mut device: TonewoodDevice = std::mem::zeroed();
        let generation = snapshot.generation;
        for index in [snapshot.device_count, u32::MAX] {
            assert_eq!(
                tonewood_device_at(b, generation, index, &mut device),
                TONEWOOD_ERR_RANGE
            );
        }
        assert_eq!(
            tonewood_device_at(b, generation + 1, 0, &mut device),
            TONEWOOD_ERR_STALE
        );
    }
}

/// `length` bytes of `a` with no terminator, and nothing readable promised
/// past them.
fn unterminated(length: usize) -> Vec<c_char> {
    vec![b'a' as c_char; length]
}

#[test]
fn strings_are_bounded_and_utf8() {
    let bridge = Bridge::manual();
    let b = bridge.ptr;
    let name = cstr("n");
    let long_uid = unterminated(TONEWOOD_UID_MAX + 1);
    let long_name = unterminated(TONEWOOD_NAME_MAX + 1);
    let long_path = unterminated(TONEWOOD_PATH_MAX + 1);
    let not_utf8 = [0xff_u8 as c_char, 0];
    let uid = cstr("x");
    // SAFETY: each unterminated string is readable for `max + 1` bytes, the
    // most the library may read.
    unsafe {
        assert_eq!(
            tonewood_open_device(b, long_uid.as_ptr(), 48_000, 64, null(), 0),
            0
        );
        assert_eq!(
            tonewood_set_input_alias(b, uid.as_ptr(), 0, long_name.as_ptr(), 0),
            0
        );
        assert_eq!(tonewood_arm(b, long_path.as_ptr()), 0);
        assert_eq!(tonewood_load_aliases(b, not_utf8.as_ptr()), 0);
        assert_eq!(
            tonewood_set_input_alias(b, not_utf8.as_ptr(), 0, name.as_ptr(), 0),
            0
        );
    }
    // Exactly the limit is accepted, and comes back whole.
    let uid = cstr(&"u".repeat(TONEWOOD_UID_MAX));
    // 126 bytes and a two-byte character overruns by one.
    let fits = cstr(&format!("{}\u{e9}", "n".repeat(TONEWOOD_NAME_MAX - 2)));
    let over = cstr(&format!("{}\u{e9}", "n".repeat(TONEWOOD_NAME_MAX - 1)));
    // SAFETY: live strings.
    unsafe {
        assert_eq!(
            tonewood_set_input_alias(b, uid.as_ptr(), 0, over.as_ptr(), 0),
            0
        );
        bridge.ok(tonewood_set_input_alias(
            b,
            uid.as_ptr(),
            0,
            fits.as_ptr(),
            0,
        ));
        let mut snapshot = TonewoodSnapshot::default();
        tonewood_snapshot(b, &mut snapshot);
        let mut alias: TonewoodAlias = std::mem::zeroed();
        assert_eq!(
            tonewood_alias_at(b, snapshot.generation, 0, &mut alias),
            TONEWOOD_OK
        );
        assert_eq!(text(&alias.device_uid), uid.to_str().unwrap());
        assert_eq!(text(&alias.name), fits.to_str().unwrap());
    }
    // Longer text going out is cut between characters and terminated.
    bridge.open(&[0]);
    let file = format!("/nonexistent/{}.wav", "\u{e9}".repeat(300));
    let event = bridge.result(bridge.arm(std::path::Path::new(&file)));
    assert_eq!(event.code, TONEWOOD_CODE_FILE_ERROR);
    assert_eq!(event.text[TONEWOOD_TEXT_LEN - 1], 0);
    let cut = text(&event.text);
    assert!(cut.len() < TONEWOOD_TEXT_LEN, "{cut}");
}
