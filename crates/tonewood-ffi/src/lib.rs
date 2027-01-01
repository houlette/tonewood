//! The C ABI the macOS app uses to drive the audio engine. The app never
//! processes audio: CoreAudio's callback stays in Rust.
//!
//! One bridge owns one control thread, which alone owns the device, the session
//! and MIDI. The functions here only queue commands for it and copy out what it
//! published, so none of them waits for it, except
//! [`tonewood_bridge_destroy`].
//!
//! # Threads
//!
//! Every function may be called from any thread, concurrently, except
//! `tonewood_bridge_destroy`, which must be the last call on a bridge. Status
//! meters and events are consumed by reading, so give each to one reader.
//!
//! # Commands
//!
//! A command returns a request id, or 0 if it was not queued (queue full, bad
//! argument or null handle). Its outcome arrives as a `TONEWOOD_EVENT_RESULT`
//! carrying that id. Commands run in order, except that a punch-in may be
//! answered after later commands while it waits for the speakers to mute.
//! Destroying the bridge discards queued commands, apart from alias edits,
//! loads and saves.
//!
//! # Songs
//!
//! A `TonewoodSong` is an open song file. It is separate from the bridge and
//! needs no audio device; see `tonewood_song_open`.

mod bridge;
mod control;
mod layout;
mod player;
mod publish;
mod sim;
mod song;
mod types;

use std::ffi::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

use tonewood_kernel::{InputKind, MonitoringMode, OutputRole};

pub use bridge::{BridgeOptions, TonewoodBridge};
pub use layout::*;
pub use sim::SimOptions;
pub use song::*;
pub use types::*;

use bridge::Command;

/// No unwinding leaves this library.
fn guard<T>(failed: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(failed)
}

/// # Safety
/// `bridge` must be null or a live bridge.
unsafe fn command(bridge: *const TonewoodBridge, make: impl FnOnce() -> Option<Command>) -> u64 {
    guard(0, || {
        // SAFETY: per the caller.
        match (unsafe { bridge.as_ref() }, make()) {
            (Some(bridge), Some(command)) => bridge.submit(command),
            _ => 0,
        }
    })
}

#[no_mangle]
pub extern "C" fn tonewood_abi_version() -> u32 {
    TONEWOOD_ABI_VERSION
}

/// The clock of `TonewoodStatus.transport_host_ns`.
#[no_mangle]
pub extern "C" fn tonewood_host_time_ns() -> u64 {
    guard(0, sim::host_time_ns)
}

/// `flags` is zero or `TONEWOOD_CREATE_*` bits. Returns null for unknown bits
/// or if no thread could be started. Device enumeration happens afterwards;
/// wait for `TONEWOOD_EVENT_DEVICES_CHANGED`.
#[no_mangle]
pub extern "C" fn tonewood_bridge_create(flags: u32) -> *mut TonewoodBridge {
    guard(std::ptr::null_mut(), || {
        if flags & !(TONEWOOD_CREATE_SIMULATED | TONEWOOD_CREATE_SIMULATED_LOOPBACK) != 0 {
            return std::ptr::null_mut();
        }
        let simulated = (flags & TONEWOOD_CREATE_SIMULATED != 0).then(|| SimOptions {
            loopback: flags & TONEWOOD_CREATE_SIMULATED_LOOPBACK != 0,
            ..SimOptions::default()
        });
        TonewoodBridge::new(BridgeOptions { simulated })
            .map_or(std::ptr::null_mut(), |b| Box::into_raw(Box::new(b)))
    })
}

/// Stops audio, finalizes a take being recorded and joins the control thread.
/// Waits for a device that is still opening.
///
/// # Safety
/// `bridge` must be null or from `tonewood_bridge_create`, not destroyed
/// before, with no other call on it running or to come.
#[no_mangle]
pub unsafe extern "C" fn tonewood_bridge_destroy(bridge: *mut TonewoodBridge) -> i32 {
    guard(TONEWOOD_ERR_INTERNAL, || {
        if bridge.is_null() {
            return TONEWOOD_ERR_NULL;
        }
        // SAFETY: per the caller.
        drop(unsafe { Box::from_raw(bridge) });
        TONEWOOD_OK
    })
}

/// Opens a device. `capture_inputs` are the 0-based input channels a take
/// records, in file order; null is allowed if `capture_count` is 0. If the
/// device lacks any of them, it opens all the same, but `tonewood_arm` answers
/// `TONEWOOD_CODE_CHANNEL_OUT_OF_RANGE` and nothing is kept to be saved later.
///
/// `uid` may also be `TONEWOOD_PAIR_PREFIX`, the UID of a device with outputs
/// only, a line feed and the UID of a mic: the two are then used as one device,
/// as a headset needs whose mic is a device of its own.
///
/// # Safety
/// `bridge` must be null or live, `uid` null or a C string, and
/// `capture_inputs` readable for `capture_count` elements.
#[no_mangle]
pub unsafe extern "C" fn tonewood_open_device(
    bridge: *const TonewoodBridge,
    uid: *const c_char,
    sample_rate_hz: u32,
    buffer_frames: u32,
    capture_inputs: *const u32,
    capture_count: u32,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            let count = capture_count as usize;
            if count > TONEWOOD_MAX_CHANNELS || (count > 0 && capture_inputs.is_null()) {
                return None;
            }
            let capture_inputs = (0..count)
                .map(|i| capture_inputs.add(i).read() as usize)
                .collect();
            Some(Command::Open {
                uid: input(uid, TONEWOOD_UID_MAX)?,
                rate_hz: sample_rate_hz,
                buffer_frames,
                capture_inputs,
            })
        })
    }
}

/// Stops audio, finalizing a take being recorded.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_close_device(bridge: *const TonewoodBridge) -> u64 {
    // SAFETY: per the caller.
    unsafe { command(bridge, || Some(Command::Close)) }
}

/// Starts the transport.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_play(bridge: *const TonewoodBridge) -> u64 {
    // SAFETY: per the caller.
    unsafe { command(bridge, || Some(Command::Play)) }
}

/// Stops the transport.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_stop(bridge: *const TonewoodBridge) -> u64 {
    // SAFETY: per the caller.
    unsafe { command(bridge, || Some(Command::Stop)) }
}

/// Moves the transport to `frame`.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_locate(bridge: *const TonewoodBridge, frame: u64) -> u64 {
    // SAFETY: per the caller.
    unsafe { command(bridge, || Some(Command::Locate(frame))) }
}

/// The click's tempo while no song is set; refused unless finite and positive, then clamped to the
/// engine's range.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_set_bpm(bridge: *const TonewoodBridge, bpm: f64) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            (bpm.is_finite() && bpm > 0.0).then_some(Command::Bpm(bpm))
        })
    }
}

/// How the song's sections are announced, in the headphones only: one of
/// `TONEWOOD_CUES_*`. Holds for songs and devices still to come.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_set_section_cues(
    bridge: *const TonewoodBridge,
    cues: u32,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            (cues <= TONEWOOD_CUES_SPOKEN).then_some(Command::Cues(cues))
        })
    }
}

/// Hands in how `text` sounds when spoken: a section's name, or "2", "3" and so
/// on for the count. `count` mono frames at any rate; silence around the word
/// and its loudness do not matter. A later one for the same text replaces it.
/// Returns 0 if it is empty or too long.
///
/// # Safety
/// `bridge` must be null or live, `text` null or a C string, and `samples` null
/// or readable for `count` floats.
#[no_mangle]
pub unsafe extern "C" fn tonewood_add_cue_word(
    bridge: *const TonewoodBridge,
    text: *const c_char,
    sample_rate_hz: u32,
    samples: *const f32,
    count: u32,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            let fits = (1..=TONEWOOD_CUE_WORD_MAX).contains(&count);
            if samples.is_null() || !fits || !(8_000..=192_000).contains(&sample_rate_hz) {
                return None;
            }
            Some(Command::CueWord {
                text: input(text, TONEWOOD_PATH_MAX)?,
                rate_hz: sample_rate_hz,
                samples: std::slice::from_raw_parts(samples, count as usize).to_vec(),
            })
        })
    }
}

/// Creates the take file at `path`, which must not exist, and record-arms the
/// capture inputs.
///
/// # Safety
/// `bridge` must be null or live and `path` null or a C string.
#[no_mangle]
pub unsafe extern "C" fn tonewood_arm(bridge: *const TonewoodBridge, path: *const c_char) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            input(path, TONEWOOD_PATH_MAX).map(|p| Command::Arm(PathBuf::from(p)))
        })
    }
}

/// Starts the armed take. If a microphone is armed, waits up to 2 s for the
/// speakers to mute; punch-out, disarm and close cancel the wait.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_punch_in(bridge: *const TonewoodBridge) -> u64 {
    // SAFETY: per the caller.
    unsafe { command(bridge, || Some(Command::PunchIn)) }
}

/// Starts the transport and the armed take on the same frame, where the
/// transport stands. `count_in_beats`, at most `TONEWOOD_COUNT_IN_MAX`, first
/// counts that many beats of the click that lead up to there, and moves the
/// start back to the bar line; it needs a song to count by
/// (`TONEWOOD_CODE_SONG_ERROR`). Refused while the transport runs
/// (`TONEWOOD_CODE_NOT_APPLIED`).
///
/// Answered when the take has started. Waits for the speakers to mute, as
/// `tonewood_punch_in` does, and for a song that is still being read. Stop,
/// locate, punch-out, disarm and close call it off, which stops the transport
/// and leaves the take armed and empty.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_start_take(
    bridge: *const TonewoodBridge,
    count_in_beats: u32,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            (count_in_beats <= TONEWOOD_COUNT_IN_MAX).then_some(Command::StartTake(count_in_beats))
        })
    }
}

/// As `tonewood_start_take`, to record what is played on MIDI keyboards, or with
/// `tonewood_play_midi`, instead of an input: nothing is armed, no speaker is
/// muted and there is no file. `tonewood_end_notes` ends it, and answers this
/// with `TONEWOOD_CODE_CANCELLED` if it comes before the start.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_start_notes(
    bridge: *const TonewoodBridge,
    count_in_beats: u32,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            (count_in_beats <= TONEWOOD_COUNT_IN_MAX).then_some(Command::StartNotes(count_in_beats))
        })
    }
}

/// Ends what `tonewood_start_notes` began, and leaves the transport as it is,
/// unless that has yet to start. Answered with what `tonewood_song_add_notes`
/// needs: `value1` frames from frame `value0` on, which the transport was at
/// frame `value2` for; no frames if it had not started. Keys still down are let
/// go. Also works after a fault, or once the device was closed. Answers
/// `TONEWOOD_CODE_NOT_ARMED` if nothing was begun.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_end_notes(bridge: *const TonewoodBridge) -> u64 {
    // SAFETY: per the caller.
    unsafe { command(bridge, || Some(Command::EndNotes)) }
}

/// Ends the take. Answered once its file is finalized, with `value0` frames
/// starting at frame `value1`; no frames if it had not started, which leaves it
/// armed.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_punch_out(bridge: *const TonewoodBridge) -> u64 {
    // SAFETY: per the caller.
    unsafe { command(bridge, || Some(Command::PunchOut)) }
}

/// Disarms the capture inputs; refused while recording. An armed take that was
/// never punched in has its file removed.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_disarm(bridge: *const TonewoodBridge) -> u64 {
    // SAFETY: per the caller.
    unsafe { command(bridge, || Some(Command::Disarm)) }
}

/// Writes the last two minutes of the capture inputs to a new file at `path`
/// (without any, there is only what was played on keys, and never a file):
/// they are kept from when the device was opened, armed or not, playing or not,
/// and so can be had after something was played without recording. Also works
/// after a fault, until the device is closed. Nothing is used up by it.
///
/// Answered once the file is written, with the part of it that was just played:
/// the last stretch with the song or without that holds a few seconds of sound,
/// or of keys held down on a MIDI keyboard. `text` is the file's path, or empty
/// if there was no sound: then there is no file, only what was played on keys.
/// It is `value1` frames from frame `value0` of the file on, and was played with
/// the transport at frame `value2`, or `TONEWOOD_NO_POSITION` if that stood
/// still. `tonewood_song_add_played` puts it in a song. If nothing was played
/// at all, it answers `TONEWOOD_CODE_NOTHING_PLAYED`.
///
/// # Safety
/// `bridge` must be null or live and `path` null or a C string.
#[no_mangle]
pub unsafe extern "C" fn tonewood_keep_played(
    bridge: *const TonewoodBridge,
    path: *const c_char,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            input(path, TONEWOOD_PATH_MAX).map(|p| Command::KeepPlayed(PathBuf::from(p)))
        })
    }
}

/// Software monitoring of one input channel; `on` is 0 or 1.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_set_monitored(
    bridge: *const TonewoodBridge,
    channel: u32,
    on: u32,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            (on <= 1).then_some(Command::Monitored {
                channel: channel as usize,
                on: on == 1,
            })
        })
    }
}

/// `mode` is a `TONEWOOD_MONITOR_*` value.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_set_monitoring_mode(
    bridge: *const TonewoodBridge,
    mode: u32,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || match mode {
            TONEWOOD_MONITOR_SOFTWARE => Some(Command::Mode(MonitoringMode::Software)),
            TONEWOOD_MONITOR_HARDWARE_DIRECT => Some(Command::Mode(MonitoringMode::HardwareDirect)),
            _ => None,
        })
    }
}

/// Where the click goes. `to_mains` and `to_cue` are 0 or 1; gains are linear.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_set_click_routing(
    bridge: *const TonewoodBridge,
    to_mains: u32,
    to_cue: u32,
    mains_gain: f32,
    cue_gain: f32,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            (to_mains <= 1 && to_cue <= 1).then_some(Command::Click {
                to_mains: to_mains == 1,
                to_cue: to_cue == 1,
                mains_gain,
                cue_gain,
            })
        })
    }
}

/// "More Me (-1) <-> More Band (+1)".
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_set_tilt(bridge: *const TonewoodBridge, tilt: f32) -> u64 {
    // SAFETY: per the caller.
    unsafe { command(bridge, || tilt.is_finite().then_some(Command::Tilt(tilt))) }
}

/// Headphone-only Comfort Reverb, 0 to 1.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_set_reverb_level(
    bridge: *const TonewoodBridge,
    level: f32,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            level.is_finite().then_some(Command::Reverb(level))
        })
    }
}

/// Rebuilds the device and MIDI port lists.
///
/// # Safety
/// `bridge` must be null or live.
#[no_mangle]
pub unsafe extern "C" fn tonewood_refresh_devices(bridge: *const TonewoodBridge) -> u64 {
    // SAFETY: per the caller.
    unsafe { command(bridge, || Some(Command::Refresh)) }
}

fn input_kind(kind: u32) -> Option<InputKind> {
    Some(match kind {
        TONEWOOD_INPUT_MIC => InputKind::Mic,
        TONEWOOD_INPUT_INSTRUMENT => InputKind::Instrument,
        TONEWOOD_INPUT_LINE => InputKind::Line,
        TONEWOOD_INPUT_DIGITAL => InputKind::Digital,
        TONEWOOD_INPUT_UNKNOWN => InputKind::Unknown,
        _ => return None,
    })
}

fn output_role(role: u32) -> Option<OutputRole> {
    Some(match role {
        TONEWOOD_OUTPUT_MAINS => OutputRole::Mains,
        TONEWOOD_OUTPUT_HEADPHONES => OutputRole::Headphones,
        TONEWOOD_OUTPUT_OTHER => OutputRole::Other,
        TONEWOOD_OUTPUT_UNKNOWN => OutputRole::Unknown,
        _ => return None,
    })
}

/// Names a 0-based input channel and says what is plugged in.
///
/// A device that is open keeps the kind it was opened with. When the new one
/// differs (`TonewoodStatus.aliases_pending`, result `value0` = 1), software
/// monitoring of every input is switched off, also during a take, and stays
/// off until turned on again, even if the label is changed back. Meanwhile arm,
/// punch-in and turning monitoring on answer
/// `TONEWOOD_CODE_ALIASES_PENDING`, and a waiting punch-in is cancelled with
/// it; a take already recording, punch-out, disarm and stop are unaffected.
/// Playback and click keep their routing. Reopen the device, or change the
/// label back.
///
/// # Safety
/// `bridge` must be null or live; `uid` and `name` null or C strings.
#[no_mangle]
pub unsafe extern "C" fn tonewood_set_input_alias(
    bridge: *const TonewoodBridge,
    uid: *const c_char,
    channel: u32,
    name: *const c_char,
    kind: u32,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            if channel as usize >= TONEWOOD_MAX_CHANNELS {
                return None;
            }
            Some(Command::InputAlias {
                uid: input(uid, TONEWOOD_UID_MAX)?,
                channel,
                name: input(name, TONEWOOD_NAME_MAX)?,
                kind: input_kind(kind)?,
            })
        })
    }
}

/// Names a 0-based output channel and says where it goes. A new role on an
/// open device waits for the next open and switches software monitoring off,
/// as for `tonewood_set_input_alias`.
///
/// # Safety
/// `bridge` must be null or live; `uid` and `name` null or C strings.
#[no_mangle]
pub unsafe extern "C" fn tonewood_set_output_alias(
    bridge: *const TonewoodBridge,
    uid: *const c_char,
    channel: u32,
    name: *const c_char,
    role: u32,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            if channel as usize >= TONEWOOD_MAX_CHANNELS {
                return None;
            }
            Some(Command::OutputAlias {
                uid: input(uid, TONEWOOD_UID_MAX)?,
                channel,
                name: input(name, TONEWOOD_NAME_MAX)?,
                role: output_role(role)?,
            })
        })
    }
}

/// Replaces the alias table with the file's; a missing file is an empty table.
/// Do this before editing: it is what allows saving back to the file. Changed
/// kinds or roles of an open device wait, as for `tonewood_set_input_alias`.
///
/// # Safety
/// `bridge` must be null or live and `path` null or a C string.
#[no_mangle]
pub unsafe extern "C" fn tonewood_load_aliases(
    bridge: *const TonewoodBridge,
    path: *const c_char,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            input(path, TONEWOOD_PATH_MAX).map(|p| Command::LoadAliases(p.into()))
        })
    }
}

/// Atomically writes the alias table. An existing file is replaced only if it
/// is the one this bridge last loaded or saved, compared by canonical path
/// (`TONEWOOD_CODE_ALIAS_NOT_LOADED` otherwise). A corrupt or newer file is
/// not replaced either.
///
/// # Safety
/// `bridge` must be null or live and `path` null or a C string.
#[no_mangle]
pub unsafe extern "C" fn tonewood_save_aliases(
    bridge: *const TonewoodBridge,
    path: *const c_char,
) -> u64 {
    // SAFETY: per the caller.
    unsafe {
        command(bridge, || {
            input(path, TONEWOOD_PATH_MAX).map(|p| Command::SaveAliases(p.into()))
        })
    }
}

/// Copies the current status. Lock-free; meant to be called every frame.
/// Returns `TONEWOOD_OK`, or a negative code leaving `out` untouched.
///
/// # Safety
/// `bridge` must be null or live and `out` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_status(
    bridge: *const TonewoodBridge,
    out: *mut TonewoodStatus,
) -> i32 {
    guard(TONEWOOD_ERR_INTERNAL, || {
        // SAFETY: per the caller.
        let Some(bridge) = (unsafe { bridge.as_ref() }) else {
            return TONEWOOD_ERR_NULL;
        };
        if out.is_null() {
            return TONEWOOD_ERR_NULL;
        }
        match bridge.status() {
            Some(status) => {
                // SAFETY: per the caller.
                unsafe { out.write(status) };
                TONEWOOD_OK
            }
            None => TONEWOOD_ERR_BUSY,
        }
    })
}

/// Takes the oldest event. Returns 1 if `out` was written, 0 if there is none,
/// or a negative code.
///
/// # Safety
/// `bridge` must be null or live and `out` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_poll_event(
    bridge: *const TonewoodBridge,
    out: *mut TonewoodEvent,
) -> i32 {
    guard(TONEWOOD_ERR_INTERNAL, || {
        // SAFETY: per the caller.
        let Some(bridge) = (unsafe { bridge.as_ref() }) else {
            return TONEWOOD_ERR_NULL;
        };
        if out.is_null() {
            return TONEWOOD_ERR_NULL;
        }
        match bridge.shared.events.pop() {
            Some(event) => {
                // SAFETY: per the caller.
                unsafe { out.write(event) };
                1
            }
            None => 0,
        }
    })
}

/// The current generation of the lists and their sizes.
///
/// # Safety
/// `bridge` must be null or live and `out` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_snapshot(
    bridge: *const TonewoodBridge,
    out: *mut TonewoodSnapshot,
) -> i32 {
    guard(TONEWOOD_ERR_INTERNAL, || {
        // SAFETY: per the caller.
        let Some(bridge) = (unsafe { bridge.as_ref() }) else {
            return TONEWOOD_ERR_NULL;
        };
        if out.is_null() {
            return TONEWOOD_ERR_NULL;
        }
        let lists = bridge.shared.lists.get();
        let snapshot = TonewoodSnapshot {
            generation: lists.generation,
            device_count: lists.devices.len() as u32,
            midi_port_count: lists.midi_ports.len() as u32,
            alias_count: lists.aliases.len() as u32,
            reserved: 0,
        };
        // SAFETY: per the caller.
        unsafe { out.write(snapshot) };
        TONEWOOD_OK
    })
}

/// # Safety
/// `bridge` must be null or live and `out` null or writable.
unsafe fn item<T: Copy>(
    bridge: *const TonewoodBridge,
    generation: u64,
    index: u32,
    out: *mut T,
    list: impl FnOnce(&publish::Lists) -> &[T],
) -> i32 {
    guard(TONEWOOD_ERR_INTERNAL, || {
        // SAFETY: per the caller.
        let Some(bridge) = (unsafe { bridge.as_ref() }) else {
            return TONEWOOD_ERR_NULL;
        };
        if out.is_null() {
            return TONEWOOD_ERR_NULL;
        }
        let lists = bridge.shared.lists.get();
        if lists.generation != generation {
            return TONEWOOD_ERR_STALE;
        }
        match list(&lists).get(index as usize) {
            Some(&value) => {
                // SAFETY: per the caller.
                unsafe { out.write(value) };
                TONEWOOD_OK
            }
            None => TONEWOOD_ERR_RANGE,
        }
    })
}

/// Device `index` of the lists at `generation`.
///
/// # Safety
/// `bridge` must be null or live and `out` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_device_at(
    bridge: *const TonewoodBridge,
    generation: u64,
    index: u32,
    out: *mut TonewoodDevice,
) -> i32 {
    // SAFETY: per the caller.
    unsafe { item(bridge, generation, index, out, |l| &l.devices) }
}

/// MIDI port `index` of the lists at `generation`.
///
/// # Safety
/// `bridge` must be null or live and `out` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_midi_port_at(
    bridge: *const TonewoodBridge,
    generation: u64,
    index: u32,
    out: *mut TonewoodMidiPort,
) -> i32 {
    // SAFETY: per the caller.
    unsafe { item(bridge, generation, index, out, |l| &l.midi_ports) }
}

/// Plays `count` bytes of MIDI 1.0 (at most 1024) on the open device, as of now:
/// what the app's own keys play. They count as a MIDI keyboard of their own,
/// both for `tonewood_set_live_part` and `tonewood_keep_played`, but cause no
/// `TONEWOOD_EVENT_CONTROL`. Does not wait for the control thread. Returns
/// `TONEWOOD_ERR_RANGE` if no device is open. Keys that are down when the device
/// closes are let go.
///
/// # Safety
/// `bridge` must be null or live, and `bytes` null or readable for `count`.
#[no_mangle]
pub unsafe extern "C" fn tonewood_play_midi(
    bridge: *const TonewoodBridge,
    bytes: *const u8,
    count: u32,
) -> i32 {
    // SAFETY: per the caller.
    unsafe { send_midi(bridge, bytes, count, TonewoodBridge::play_midi) }
}

/// As if the open simulated device's keyboard sent `count` bytes of MIDI 1.0
/// (at most 1024). Returns `TONEWOOD_ERR_RANGE` if no such device is open.
///
/// # Safety
/// `bridge` must be null or live, and `bytes` null or readable for `count`.
#[no_mangle]
pub unsafe extern "C" fn tonewood_simulate_midi(
    bridge: *const TonewoodBridge,
    bytes: *const u8,
    count: u32,
) -> i32 {
    // SAFETY: per the caller.
    unsafe { send_midi(bridge, bytes, count, TonewoodBridge::sim_midi) }
}

/// # Safety
/// As for the functions that call it.
unsafe fn send_midi(
    bridge: *const TonewoodBridge,
    bytes: *const u8,
    count: u32,
    send: impl FnOnce(&TonewoodBridge, &[u8]) -> bool,
) -> i32 {
    guard(TONEWOOD_ERR_INTERNAL, || {
        // SAFETY: per the caller.
        let Some(bridge) = (unsafe { bridge.as_ref() }) else {
            return TONEWOOD_ERR_NULL;
        };
        if bytes.is_null() {
            return TONEWOOD_ERR_NULL;
        }
        if count > 1024 {
            return TONEWOOD_ERR_RANGE;
        }
        // SAFETY: per the caller.
        let bytes = unsafe { std::slice::from_raw_parts(bytes, count as usize) };
        if send(bridge, bytes) {
            TONEWOOD_OK
        } else {
            TONEWOOD_ERR_RANGE
        }
    })
}

/// Alias `index` of the lists at `generation`.
///
/// # Safety
/// `bridge` must be null or live and `out` null or writable.
#[no_mangle]
pub unsafe extern "C" fn tonewood_alias_at(
    bridge: *const TonewoodBridge,
    generation: u64,
    index: u32,
    out: *mut TonewoodAlias,
) -> i32 {
    // SAFETY: per the caller.
    unsafe { item(bridge, generation, index, out, |l| &l.aliases) }
}
