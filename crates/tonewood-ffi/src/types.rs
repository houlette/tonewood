//! Everything that crosses the C boundary. `include/tonewood.h` is generated
//! from this file and `lib.rs`; see `tests/c_abi.rs`.

use std::ffi::c_char;

/// Changes whenever a struct, constant or function here changes incompatibly.
pub const TONEWOOD_ABI_VERSION: u32 = 6;

/// Channels a status reports meters for; also the most a device can use.
pub const TONEWOOD_MAX_CHANNELS: usize = 64;
/// Array sizes of the strings written to the caller, terminator included.
pub const TONEWOOD_UID_LEN: usize = 256;
pub const TONEWOOD_NAME_LEN: usize = 128;
pub const TONEWOOD_TEXT_LEN: usize = 256;
/// Longest count-in, in beats.
pub const TONEWOOD_COUNT_IN_MAX: u32 = 32;
/// Longest strings accepted from the caller, in bytes without the terminator.
pub const TONEWOOD_UID_MAX: usize = 255;
pub const TONEWOOD_NAME_MAX: usize = 127;
pub const TONEWOOD_PATH_MAX: usize = 1023;

/// `tonewood_set_section_cues`: sections begin unannounced, as at first.
pub const TONEWOOD_CUES_OFF: u32 = 0;
/// A chime on each beat of the bar before a section.
pub const TONEWOOD_CUES_CHIME: u32 = 1;
/// The section's name, then a count, with a chime for what has no word yet.
pub const TONEWOOD_CUES_SPOKEN: u32 = 2;
/// Longest word that is taken, in frames.
pub const TONEWOOD_CUE_WORD_MAX: u32 = 960_000;

/// UID of the simulated device. It records nothing real.
pub const TONEWOOD_SIMULATED_UID: &str = "tonewood-simulated";
/// What the simulated device's MIDI keyboard is called.
pub const TONEWOOD_SIMULATED_KEYBOARD: &str = "Oxygen 25 (simulated)";

/// `tonewood_bridge_create` flag: list and allow the simulated device.
pub const TONEWOOD_CREATE_SIMULATED: u32 = 1;
/// `tonewood_bridge_create` flag: the simulated device's inputs carry its
/// outputs of the block before, instead of silence.
pub const TONEWOOD_CREATE_SIMULATED_LOOPBACK: u32 = 2;

/// Function return codes.
pub const TONEWOOD_OK: i32 = 0;
/// A pointer argument was null.
pub const TONEWOOD_ERR_NULL: i32 = -1;
/// The list changed since the generation was read; take a new snapshot.
pub const TONEWOOD_ERR_STALE: i32 = -2;
/// The index is past the end of the list.
pub const TONEWOOD_ERR_RANGE: i32 = -3;
/// Nothing consistent could be read this time; keep the last value.
pub const TONEWOOD_ERR_BUSY: i32 = -4;
/// A bug was caught at the boundary.
pub const TONEWOOD_ERR_INTERNAL: i32 = -5;

/// `TonewoodEvent.kind`: the outcome of the request `request_id`. Every
/// accepted request gets exactly one.
pub const TONEWOOD_EVENT_RESULT: u32 = 1;
/// A take file was finalized: `value0` frames starting at transport frame
/// `value1`, `text` its path.
pub const TONEWOOD_EVENT_TAKE_FINISHED: u32 = 2;
/// Writing a take failed (`code`, `text`). What reached the disk is kept.
pub const TONEWOOD_EVENT_TAKE_ERROR: u32 = 3;
/// The session stopped for good; `value0` is the fault code. Close or open.
pub const TONEWOOD_EVENT_FAULT: u32 = 4;
/// The device list was rebuilt.
pub const TONEWOOD_EVENT_DEVICES_CHANGED: u32 = 5;
/// A MIDI source (`value0`) connected (`value1` = 1) or disconnected (0).
pub const TONEWOOD_EVENT_MIDI_CHANGED: u32 = 6;
/// The bridge itself stopped. Nothing further will be answered.
pub const TONEWOOD_EVENT_BRIDGE_FAILED: u32 = 7;

/// The song given to `tonewood_set_song` was made ready for the open device,
/// taken in again after an edit, or found to have audio that cannot be played.
/// `code` is OK if it plays: then `value0` recordings are silent, `value1` of
/// them because their files are missing, `value2` sample libraries cannot be
/// played, and `text` says which. Else `code` and
/// `text` say why none of it plays, or why an edit is not heard.
pub const TONEWOOD_EVENT_SONG: u32 = 8;

/// A button, knob or slider of a MIDI keyboard was moved to `value1`, 0 to 127:
/// controller number `value0 % 256` on channel `value0 / 256`, counted from 0.
/// `text` is what the system calls the keyboard. Of a knob that moves fast only
/// the latest value may be told; a press and its release always are.
pub const TONEWOOD_EVENT_CONTROL: u32 = 9;

/// `TonewoodEvent.code`.
pub const TONEWOOD_CODE_OK: i32 = 0;
pub const TONEWOOD_CODE_NOT_OPEN: i32 = 1;
pub const TONEWOOD_CODE_ALREADY_OPEN: i32 = 2;
pub const TONEWOOD_CODE_NO_SUCH_DEVICE: i32 = 3;
pub const TONEWOOD_CODE_NOT_DUPLEX: i32 = 4;
pub const TONEWOOD_CODE_UNSUPPORTED_RATE: i32 = 5;
pub const TONEWOOD_CODE_UNSUPPORTED_FORMAT: i32 = 6;
pub const TONEWOOD_CODE_TIMEOUT: i32 = 7;
pub const TONEWOOD_CODE_DEVICE_ERROR: i32 = 8;
/// Audio hardware needs macOS.
pub const TONEWOOD_CODE_UNSUPPORTED: i32 = 9;
pub const TONEWOOD_CODE_CHANNEL_OUT_OF_RANGE: i32 = 10;
/// Try again: a queue was full, or a punch-in is already waiting.
pub const TONEWOOD_CODE_BUSY: i32 = 11;
pub const TONEWOOD_CODE_FAULTED: i32 = 12;
pub const TONEWOOD_CODE_NO_CAPTURE_INPUTS: i32 = 13;
pub const TONEWOOD_CODE_NOT_ARMED: i32 = 14;
pub const TONEWOOD_CODE_ALREADY_ARMED: i32 = 15;
pub const TONEWOOD_CODE_NOT_APPLIED: i32 = 16;
/// A microphone is armed and the speakers are not fully muted.
pub const TONEWOOD_CODE_NOT_MUTED: i32 = 17;
pub const TONEWOOD_CODE_RECORDING: i32 = 18;
pub const TONEWOOD_CODE_REFUSED: i32 = 19;
pub const TONEWOOD_CODE_FILE_ERROR: i32 = 20;
/// The take file already exists; it is never overwritten.
pub const TONEWOOD_CODE_FILE_EXISTS: i32 = 21;
pub const TONEWOOD_CODE_MONITOR_ERROR: i32 = 22;
/// A punch-in was cancelled by punch-out, disarm or close.
pub const TONEWOOD_CODE_CANCELLED: i32 = 23;
pub const TONEWOOD_CODE_ALIAS_FILE: i32 = 24;
pub const TONEWOOD_CODE_SESSION_ERROR: i32 = 25;
pub const TONEWOOD_CODE_INTERNAL: i32 = 26;
/// The open device's kinds or roles were relabelled since it was opened. Close
/// and reopen it.
pub const TONEWOOD_CODE_ALIASES_PENDING: i32 = 27;
/// Saving would replace a file this bridge has not loaded. Load it first.
pub const TONEWOOD_CODE_ALIAS_NOT_LOADED: i32 = 28;
/// The song has recordings at another sample rate than the device's.
pub const TONEWOOD_CODE_SONG_RATE: i32 = 29;
/// The song cannot be played for another reason.
pub const TONEWOOD_CODE_SONG_ERROR: i32 = 30;
/// Nothing was heard on the capture inputs in the last two minutes.
pub const TONEWOOD_CODE_NOTHING_PLAYED: i32 = 31;

/// `TonewoodEvent.value2` for something played while the transport stood still.
pub const TONEWOOD_NO_POSITION: u64 = u64::MAX;

/// `TonewoodStatus.state`.
pub const TONEWOOD_STATE_CLOSED: u32 = 0;
pub const TONEWOOD_STATE_OPENING: u32 = 1;
pub const TONEWOOD_STATE_OPEN: u32 = 2;
pub const TONEWOOD_STATE_CLOSING: u32 = 3;
pub const TONEWOOD_STATE_FAULTED: u32 = 4;
pub const TONEWOOD_STATE_BRIDGE_FAILED: u32 = 5;

/// `TonewoodStatus.fault`.
pub const TONEWOOD_FAULT_NONE: u32 = 0;
pub const TONEWOOD_FAULT_DEVICE_REMOVED: u32 = 1;
pub const TONEWOOD_FAULT_SAMPLE_RATE_CHANGED: u32 = 2;
pub const TONEWOOD_FAULT_BUFFER_SIZE_CHANGED: u32 = 3;
pub const TONEWOOD_FAULT_STREAM_CONFIG_CHANGED: u32 = 4;
pub const TONEWOOD_FAULT_FORMAT_CHANGED: u32 = 5;
pub const TONEWOOD_FAULT_SLEPT: u32 = 6;
pub const TONEWOOD_FAULT_IO_STOPPED: u32 = 7;
pub const TONEWOOD_FAULT_STALLED: u32 = 8;
pub const TONEWOOD_FAULT_CALLBACK_PANICKED: u32 = 9;

/// `TonewoodStatus.latch_reason`: why the speakers are (not) muted.
pub const TONEWOOD_LATCH_NO_CONFIGURATION: u32 = 0;
pub const TONEWOOD_LATCH_MIC_ARMED: u32 = 1;
pub const TONEWOOD_LATCH_UNKNOWN_INPUT_ARMED: u32 = 2;
pub const TONEWOOD_LATCH_RELEASE_HOLD: u32 = 3;
pub const TONEWOOD_LATCH_FADING_IN: u32 = 4;
pub const TONEWOOD_LATCH_OPEN: u32 = 5;

/// Input kinds. Unknown is treated like a microphone.
pub const TONEWOOD_INPUT_MIC: u32 = 0;
pub const TONEWOOD_INPUT_INSTRUMENT: u32 = 1;
pub const TONEWOOD_INPUT_LINE: u32 = 2;
pub const TONEWOOD_INPUT_DIGITAL: u32 = 3;
pub const TONEWOOD_INPUT_UNKNOWN: u32 = 4;

/// Output roles. Only Headphones is left alone by the safety latch.
pub const TONEWOOD_OUTPUT_MAINS: u32 = 0;
pub const TONEWOOD_OUTPUT_HEADPHONES: u32 = 1;
pub const TONEWOOD_OUTPUT_OTHER: u32 = 2;
pub const TONEWOOD_OUTPUT_UNKNOWN: u32 = 3;

pub const TONEWOOD_MONITOR_SOFTWARE: u32 = 0;
pub const TONEWOOD_MONITOR_HARDWARE_DIRECT: u32 = 1;

/// `TonewoodDevice.sample_rates` bits.
pub const TONEWOOD_RATE_44100: u32 = 1;
pub const TONEWOOD_RATE_48000: u32 = 2;
pub const TONEWOOD_RATE_88200: u32 = 4;
pub const TONEWOOD_RATE_96000: u32 = 8;

/// `TonewoodAlias.direction`.
pub const TONEWOOD_ALIAS_INPUT: u32 = 0;
pub const TONEWOOD_ALIAS_OUTPUT: u32 = 1;

/// The engine's state, copied out whole. The meters are the exception: each is
/// the peak since the previous `tonewood_status` call, whoever made it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TonewoodStatus {
    /// Counts publications; unchanged means nothing new.
    pub sequence: u64,
    /// Transport frame at the start of the last audio block...
    pub transport_frame: u64,
    /// ...and when that block's input was captured, on the clock of
    /// `tonewood_host_time_ns`. While playing and not waiting, the frame at time `t` is
    /// `transport_frame + (t - transport_host_ns) * sample_rate_hz / 1e9`,
    /// heard later by the output latency.
    pub transport_host_ns: u64,
    pub callbacks: u64,
    /// Recorded frames lost since the session opened.
    pub capture_dropped_frames: u64,
    /// Events lost because the app did not poll, since the bridge was created.
    pub events_dropped: u64,
    /// MIDI events received since the session opened, and those lost.
    pub midi_events: u64,
    pub midi_dropped: u64,
    /// Frames of the song that were silent because the disk was late, summed
    /// over what plays at once, since the song was made ready.
    pub song_missed_frames: u64,
    /// Current generation of the device, MIDI and alias lists.
    pub snapshot_generation: u64,
    pub state: u32,
    pub fault: u32,
    pub sample_rate_hz: u32,
    pub buffer_frames: u32,
    pub input_channels: u32,
    pub output_channels: u32,
    /// Audio dropouts reported by the device.
    pub overloads: u32,
    pub latch_reason: u32,
    /// How many frames late a take is against what was heard while it was
    /// played, as the device reports it. `tonewood_song_add_take` wants it.
    pub latency_frames: u32,
    /// Beats left before a take starts, the one being counted included; 0
    /// when none is counted in.
    pub count_in: u32,
    /// Each 0 or 1.
    pub playing: u8,
    pub recording: u8,
    pub armed: u8,
    pub latch_engaged: u8,
    /// Every output that is not headphones is at exactly zero.
    pub fully_muted: u8,
    /// A mic is armed under hardware direct monitoring, which software cannot
    /// mute. Warn the user.
    pub hardware_direct_mic_risk: u8,
    /// The open device is the simulated one.
    pub simulated: u8,
    pub punch_in_pending: u8,
    /// The labels give a channel of the open device another kind or role than
    /// the one in force, which lasts until the next open. Software monitoring
    /// was switched off when this began; arm, punch-in and turning it on are
    /// refused meanwhile. Names don't count.
    pub aliases_pending: u8,
    /// Told to play, but the song is still being read: the transport stands
    /// still until it is ready.
    pub waiting: u8,
    pub reserved: [u8; 6],
    pub input_peak: [f32; TONEWOOD_MAX_CHANNELS],
    pub output_peak: [f32; TONEWOOD_MAX_CHANNELS],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TonewoodEvent {
    /// The request this answers; 0 if it answers none.
    pub request_id: u64,
    pub value0: u64,
    pub value1: u64,
    /// Only used by `tonewood_keep_played` and `TONEWOOD_EVENT_SONG`.
    pub value2: u64,
    pub kind: u32,
    pub code: i32,
    /// UTF-8, NUL-terminated.
    pub text: [c_char; TONEWOOD_TEXT_LEN],
}

/// Sizes of the lists at one generation.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct TonewoodSnapshot {
    pub generation: u64,
    pub device_count: u32,
    pub midi_port_count: u32,
    pub alias_count: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TonewoodDevice {
    pub uid: [c_char; TONEWOOD_UID_LEN],
    pub name: [c_char; TONEWOOD_NAME_LEN],
    pub input_channels: u32,
    pub output_channels: u32,
    /// `TONEWOOD_RATE_*` bits.
    pub sample_rates: u32,
    pub min_buffer_frames: u32,
    pub max_buffer_frames: u32,
    pub sample_rate_hz: u32,
    pub buffer_frames: u32,
    /// Not real hardware: nothing recorded from it is a performance.
    pub simulated: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TonewoodMidiPort {
    /// The system's permanent identifier of the source.
    pub source_id: i32,
    /// Port slot while a session is open, else -1.
    pub port: i32,
    pub connected: u32,
    pub name: [c_char; TONEWOOD_NAME_LEN],
}

/// A user's label for one channel of one device.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TonewoodAlias {
    pub device_uid: [c_char; TONEWOOD_UID_LEN],
    pub name: [c_char; TONEWOOD_NAME_LEN],
    pub direction: u32,
    /// 0-based.
    pub channel: u32,
    /// `TONEWOOD_INPUT_*` or `TONEWOOD_OUTPUT_*` by direction.
    pub kind_or_role: u32,
}

/// Array size of `TonewoodSongResult.text` and `TonewoodSaveStatus.text`.
pub const TONEWOOD_SONG_TEXT_LEN: usize = 2048;

/// `TonewoodSongResult.code`.
pub const TONEWOOD_SONG_OK: i32 = 0;
/// The file system refused; `text` says what was being done and why it failed.
pub const TONEWOOD_SONG_IO: i32 = 1;
/// Not a song, or one that could lead outside its own folder.
pub const TONEWOOD_SONG_NOT_A_SONG: i32 = 2;
/// Saved by a newer Tonewood; it was not changed.
pub const TONEWOOD_SONG_NEWER: i32 = 3;
/// `project.json` cannot be read; it was not changed.
pub const TONEWOOD_SONG_DAMAGED: i32 = 4;
/// Something else has the song open.
pub const TONEWOOD_SONG_IN_USE: i32 = 5;
/// The edit or name was refused and nothing changed.
pub const TONEWOOD_SONG_REFUSED: i32 = 6;
/// The disk is failing, so edits are refused until `tonewood_song_save`
/// succeeds.
pub const TONEWOOD_SONG_NOT_SAVED: i32 = 7;
/// The undo history did not fit the song and was dropped; the song is
/// unchanged.
pub const TONEWOOD_SONG_HISTORY_LOST: i32 = 8;
/// The disk has not answered yet.
pub const TONEWOOD_SONG_TIMEOUT: i32 = 9;
/// A null or malformed argument.
pub const TONEWOOD_SONG_BAD_ARGUMENT: i32 = 10;
/// A bug was caught at the boundary.
pub const TONEWOOD_SONG_INTERNAL: i32 = 11;
/// There was nothing to undo or redo.
pub const TONEWOOD_SONG_NOTHING: i32 = 12;
/// The recording's file is not in the song.
pub const TONEWOOD_SONG_AUDIO_MISSING: i32 = 13;
/// The recording's file is damaged, too short or not the one that was
/// recorded; `text` says which.
pub const TONEWOOD_SONG_AUDIO_UNUSABLE: i32 = 14;

/// Frames a second in what `tonewood_song_layout` and `tonewood_song_grid`
/// return.
pub const TONEWOOD_LAYOUT_RATE: u32 = 48_000;

/// `TonewoodSaveStatus.state`.
pub const TONEWOOD_SAVE_SAVED: u32 = 0;
pub const TONEWOOD_SAVE_SAVING: u32 = 1;
pub const TONEWOOD_SAVE_FAILED: u32 = 2;

/// What became of a call on a song.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TonewoodSongResult {
    pub code: i32,
    /// UTF-8, NUL-terminated; empty on success.
    pub text: [c_char; TONEWOOD_SONG_TEXT_LEN],
}

/// Whether the song in memory is the song on disk.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct TonewoodSaveStatus {
    /// Edits not on disk yet.
    pub unsaved: u64,
    /// `TONEWOOD_SAVE_*`.
    pub state: u32,
    pub reserved: u32,
    /// Why saving failed.
    pub text: [c_char; TONEWOOD_SONG_TEXT_LEN],
}

/// A moment of a song as musicians count it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct TonewoodPlace {
    /// How much of the bar has gone by, from 0 up to 1.
    pub bar_part: f64,
    /// The first bar is 1; bars before the song count down from 0.
    pub bar: i64,
    /// From 1. It turns on the sample its click starts at.
    pub beat: u32,
    /// Beats in this bar.
    pub beats: u32,
}

// The status is published as 64-bit words, so it must have no padding.
const _: () = assert!(
    std::mem::size_of::<TonewoodStatus>() == 10 * 8 + 10 * 4 + 16 + 2 * 4 * TONEWOOD_MAX_CHANNELS
);

/// `text`, cut at a character boundary (and at any NUL) to fit and terminate.
pub(crate) fn fixed<const N: usize>(text: &str) -> [c_char; N] {
    let mut out = [0; N];
    let text = text.split('\0').next().unwrap_or_default();
    let mut end = text.len().min(N - 1);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    for (out, byte) in out.iter_mut().zip(&text.as_bytes()[..end]) {
        *out = *byte as c_char;
    }
    out
}

/// What [`fixed`] made fixed.
pub(crate) fn unfixed(chars: &[c_char]) -> String {
    let bytes: Vec<u8> = (chars.iter())
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A NUL-terminated UTF-8 string of at most `max` bytes. Never reads past the
/// terminator or past `max + 1` bytes.
///
/// # Safety
/// `text` must be null or readable up to its NUL or for `max + 1` bytes.
pub(crate) unsafe fn input(text: *const c_char, max: usize) -> Option<String> {
    if text.is_null() {
        return None;
    }
    let mut bytes = Vec::new();
    for i in 0..=max {
        // SAFETY: every byte before this one was not the terminator.
        let byte = unsafe { text.add(i).read() } as u8;
        if byte == 0 {
            return String::from_utf8(bytes).ok();
        }
        bytes.push(byte);
    }
    None
}
