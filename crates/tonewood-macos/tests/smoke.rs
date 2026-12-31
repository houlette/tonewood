//! Runs against whatever the machine has, including nothing at all (CI
//! runners have no audio or MIDI devices).

use tonewood_kernel::{midi_input, MAX_MIDI_PORTS};
#[cfg(target_os = "macos")]
use tonewood_macos::pair_uid;
use tonewood_macos::{devices, midi_sources, Error, HardwareConfig, HardwareSession, MidiHub};

#[cfg(target_os = "macos")]
#[test]
fn enumeration_runs_and_a_missing_device_is_reported() {
    for device in devices().expect("enumerate") {
        assert!(!device.uid.is_empty());
        println!("{device:?}");
    }
    println!("{:?}", midi_sources().expect("sources"));
    let missing = HardwareSession::open(HardwareConfig::new("tonewood-no-such-device"));
    assert!(matches!(missing, Err(Error::NoSuchDevice(_))));
    assert!(tonewood_macos::host_time_ns() > 0);
}

/// Joins what there is to join, at a rate both have. Opens no mic for longer
/// than that takes, and records nothing.
#[cfg(target_os = "macos")]
#[test]
fn a_mic_and_an_output_open_as_one() {
    let missing = HardwareSession::open(HardwareConfig::new(pair_uid("no-output", "no-mic")));
    assert!(matches!(missing, Err(Error::NoSuchDevice(_))));
    let all = devices().expect("enumerate");
    let mics = || {
        all.iter()
            .filter(|d| d.input_channels > 0 && d.output_channels == 0)
    };
    let outputs = all
        .iter()
        .filter(|d| d.input_channels == 0 && d.output_channels > 0);
    let pair = outputs
        .flat_map(|output| mics().map(move |mic| (output, mic)))
        .find(|(o, m)| o.sample_rates.contains(&48_000) && m.sample_rates.contains(&48_000));
    let Some((output, mic)) = pair else {
        return println!("nothing to join");
    };
    let uid = pair_uid(&output.uid, &mic.uid);
    let mut session = HardwareSession::open(HardwareConfig {
        buffer_frames: 128,
        ..HardwareConfig::new(uid.clone())
    })
    .expect("joined");
    let info = session.info();
    println!("{info:?}");
    assert_eq!(info.uid, uid);
    assert_eq!(info.input_channels, mic.input_channels);
    assert_eq!(info.output_channels, output.output_channels);
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(session.poll(), None);
    assert_eq!(
        devices().expect("enumerate").len(),
        all.len(),
        "it is private"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn the_midi_hub_starts_and_stops() {
    let (ports, _merger) = midi_input(MAX_MIDI_PORTS, 64, 2_048, 48_000);
    // A headless machine may have no MIDI server; an error is then expected,
    // not a crash.
    match MidiHub::start(ports) {
        Ok(hub) => {
            std::thread::sleep(std::time::Duration::from_millis(600));
            while let Some(change) = hub.next_change() {
                println!("{change:?}");
            }
        }
        Err(e) => println!("CoreMIDI unavailable: {e}"),
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn other_platforms_report_unsupported() {
    assert!(matches!(devices(), Err(Error::Unsupported)));
    assert!(matches!(midi_sources(), Err(Error::Unsupported)));
    assert!(matches!(
        HardwareSession::open(HardwareConfig::new("any")),
        Err(Error::Unsupported)
    ));
    let (ports, _merger) = midi_input(MAX_MIDI_PORTS, 64, 2_048, 48_000);
    assert!(matches!(MidiHub::start(ports), Err(Error::Unsupported)));
    assert!(Error::Unsupported.to_string().contains("macOS"));
}
