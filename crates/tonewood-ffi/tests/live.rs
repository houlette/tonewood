//! Playing an instrument from a MIDI keyboard through the C functions.

mod common;

use common::*;
use tonewood_dsp::{write_bwf_wav, SampleRate, WavBitDepth, WavSpec};
use tonewood_ffi::*;
use tonewood_kernel::{assert_zero_allocations, CountingAllocator};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator::new();

/// The part that has the keys in a new song.
const KEYS: u64 = 4;

fn live(bridge: &Bridge, part: u64, or_piano: bool) -> u64 {
    // SAFETY: a live bridge.
    unsafe { tonewood_set_live_part(bridge.ptr, part, or_piano.into()) }
}

struct Rig {
    dir: std::path::PathBuf,
    bridge: Bridge,
    song: Song,
    host: u64,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Rig {
    /// A song of silence, open and stopped.
    fn new(tag: &str) -> Self {
        let dir = temp(tag);
        let file = recorded_song(&dir, "Song", &vec![0.0; 240_000], SampleRate::Hz48000);
        let song = Song::open(&file).expect("open");
        let bridge = Bridge::manual();
        bridge.ok(bridge.output_alias(0, TONEWOOD_OUTPUT_MAINS));
        bridge.open(&[]);
        bridge.ok(bridge.give(&song));
        bridge.wait_event(TONEWOOD_EVENT_SONG);
        let mut rig = Self {
            dir,
            bridge,
            song,
            host: 0,
        };
        // Past the opening of the speakers.
        rig.peak(200);
        rig
    }

    /// Runs so many blocks without allocating, and returns the speaker's peak.
    fn peak(&mut self, blocks: usize) -> f32 {
        self.bridge.status();
        for _ in 0..blocks {
            // MIDI is stamped with the time it comes, so all of it is due.
            self.host = tonewood_host_time_ns();
            let step = || self.bridge.rust().sim_step(self.host, |_, _| 0.0);
            assert!(assert_zero_allocations("live", step));
            std::thread::sleep(std::time::Duration::from_micros(100));
        }
        self.bridge.status().output_peak[0]
    }

    fn midi(&self, bytes: &[u8]) {
        assert!(self.bridge.rust().sim_midi(bytes));
    }
}

#[test]
fn a_keyboard_sounds_through_everything_the_transport_does() {
    let mut rig = Rig::new("live");
    rig.midi(&[0x90, 60, 100]);
    assert_eq!(rig.peak(50), 0.0, "no part was chosen");
    rig.midi(&[0x80, 60, 0]);
    rig.bridge.ok(live(&rig.bridge, KEYS, false));
    rig.midi(&[0x90, 60, 100]);
    assert_eq!(rig.peak(50), 0.0, "it has no instrument");
    rig.midi(&[0x80, 60, 0]);
    let organ = r#"[{"set_instrument":{"owner":4,"kind":"organ","settings":{}}}]"#;
    rig.song.edit("Organ", organ).expect("edit");
    rig.bridge.ok(rig.bridge.give(&rig.song));
    rig.midi(&[0x90, 60, 100]);
    assert!(rig.peak(50) > 0.01, "stopped");
    // One key held from here on.
    rig.bridge.ok(rig.bridge.play());
    for _ in 0..20 {
        assert!(rig.peak(5) > 0.01, "starting");
    }
    assert!(rig.bridge.status().transport_frame > 0);
    rig.bridge.ok(rig.bridge.locate(100_000));
    for _ in 0..20 {
        assert!(rig.peak(5) > 0.01, "moving");
    }
    // Another song on the audio thread, as when recording over some bars.
    let looped = rig.bridge.give_looped(&rig.song, 1, 100_000, 110_000);
    rig.bridge.ok(looped);
    for _ in 0..20 {
        assert!(rig.peak(5) > 0.01, "looping");
    }
    rig.bridge.ok(rig.bridge.stop());
    for _ in 0..20 {
        assert!(rig.peak(5) > 0.01, "stopping");
    }
    let mute = r#"[{"set_mute":{"part":4,"mute":true}}]"#;
    rig.song.edit("Mute", mute).expect("edit");
    rig.bridge.ok(rig.bridge.give(&rig.song));
    rig.peak(300);
    assert!(rig.peak(5) < 1.0e-5, "muted");
    rig.song.undo(0).expect("undo");
    rig.bridge.ok(rig.bridge.give(&rig.song));
    rig.peak(300);
    assert!(rig.peak(5) > 0.01, "heard again, with the key still down");
    // Another part, with the key still down.
    rig.bridge.ok(live(&rig.bridge, 1, false));
    rig.peak(50);
    assert_eq!(rig.peak(50), 0.0, "it hangs");
}

#[test]
fn the_choice_is_kept_from_device_to_device() {
    let mut rig = Rig::new("live_devices");
    rig.bridge.ok(live(&rig.bridge, KEYS, true));
    rig.midi(&[0x90, 60, 100]);
    assert!(rig.peak(50) > 0.01);
    rig.bridge.ok(rig.bridge.close());
    rig.bridge.open(&[]);
    // The key was held on the other device.
    rig.peak(200);
    assert_eq!(rig.peak(50), 0.0, "it hangs");
    rig.midi(&[0x90, 60, 100]);
    assert!(rig.peak(50) > 0.01);
    rig.bridge.ok(live(&rig.bridge, 0, true));
    rig.peak(50);
    rig.midi(&[0x90, 62, 100]);
    assert_eq!(rig.peak(50), 0.0);
    // A song without that part, or none.
    rig.bridge.ok(live(&rig.bridge, 99, true));
    // SAFETY: a live bridge.
    rig.bridge
        .ok(unsafe { tonewood_set_song(rig.bridge.ptr, std::ptr::null()) });
    rig.midi(&[0x90, 64, 100]);
    assert_eq!(rig.peak(50), 0.0);
}

#[test]
fn the_apps_own_keys_are_one_more_keyboard() {
    let mut rig = Rig::new("live_typed");
    rig.bridge.ok(live(&rig.bridge, KEYS, true));
    rig.bridge.play_midi(&[0x90, 60, 100]);
    assert!(rig.peak(50) > 0.01);
    // The same key let go on another keyboard is not this one.
    rig.midi(&[0x90, 60, 100, 0x80, 60, 0]);
    assert!(rig.peak(50) > 0.01);
    // Its pedal holds the note, and is no knob to be taught.
    rig.bridge.play_midi(&[0xB0, 64, 127, 0x80, 60, 0]);
    assert!(rig.peak(50) > 0.01);
    rig.bridge.play_midi(&[0xB0, 64, 0]);
    rig.peak(1_500);
    assert!(rig.peak(50) < 1.0e-3, "it hangs");
    rig.midi(&[0xB0, 21, 5]);
    rig.peak(5);
    let moved = rig.bridge.wait_event(TONEWOOD_EVENT_CONTROL);
    assert_eq!((moved.value0, moved.value1), (21, 5));

    rig.bridge.ok(rig.bridge.close());
    let bytes = [0x90, 60, 100];
    // SAFETY: a live bridge and bytes, or null.
    unsafe {
        let send = |bytes, count| tonewood_play_midi(rig.bridge.ptr, bytes, count);
        assert_eq!(send(bytes.as_ptr(), 3), TONEWOOD_ERR_RANGE);
        assert_eq!(send(std::ptr::null(), 3), TONEWOOD_ERR_NULL);
        assert_eq!(send(bytes.as_ptr(), 1_025), TONEWOOD_ERR_RANGE);
        let none = tonewood_play_midi(std::ptr::null(), bytes.as_ptr(), 3);
        assert_eq!(none, TONEWOOD_ERR_NULL);
    }
}

#[test]
fn samples_that_are_not_there_are_told_apart_from_recordings() {
    let mut rig = Rig::new("live_samples");
    let library = rig.dir.join("Kit");
    let sampler = format!(
        r#"[{{"set_instrument":{{"owner":4,"kind":"sampler","settings":{{"library":{library:?}}}}}}}]"#
    );
    rig.song.edit("Sampler", &sampler).expect("edit");
    rig.bridge.ok(live(&rig.bridge, KEYS, false));
    rig.bridge.ok(rig.bridge.give(&rig.song));
    let told = rig.bridge.wait_event(TONEWOOD_EVENT_SONG);
    assert_eq!(told.code, TONEWOOD_CODE_OK);
    assert_eq!((told.value0, told.value1, told.value2), (0, 0, 1));
    let said = text(&told.text);
    assert!(
        said.contains("Kit cannot be played (it is not there)"),
        "{said}"
    );

    // Once they are there, the next edit finds them, and they play live.
    std::fs::create_dir(&library).expect("folder");
    let spec = WavSpec::new(SampleRate::Hz48000, 1, WavBitDepth::Float32);
    write_bwf_wav(library.join("C4.wav"), &spec, &[&[0.5; 8_000]]).expect("wav");
    let quieter = r#"[{"change_instrument":{"owner":4,"settings":{"level_centi_db":-100}}}]"#;
    rig.song.edit("Level", quieter).expect("edit");
    rig.bridge.ok(rig.bridge.give(&rig.song));
    assert_eq!(rig.bridge.wait_event(TONEWOOD_EVENT_SONG).value2, 0);
    // Its sampler is made on another thread.
    let start = std::time::Instant::now();
    loop {
        rig.midi(&[0x90, 60, 100]);
        if rig.peak(20) > 0.05 {
            break;
        }
        rig.midi(&[0x80, 60, 0]);
        assert!(start.elapsed().as_secs() < 20, "never heard");
    }
}
